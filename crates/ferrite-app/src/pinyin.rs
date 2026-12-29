//! The Chinese keyboard's pinyin table (九宫格): an SPI part (`pinyin.bin`, [`ferrite_core::part::PINYIN`]) that
//! keeps every syllable's keypad digits, its pinyin letters and its characters, so the MCU's flash keeps only this
//! code. Built by `tools/mkpinyin.py` (format in that tool's docstring).
//!
//! Typing works as on an old phone: 2 types abc, … 9 types wxyz. The digits typed so far select every syllable
//! they start (64: ni, mi; 426: hao, kao, …). Candidates are shown a syllable at a time, not interleaved: the
//! first page is the best syllable's characters, so 64 starts with 你 and the next pages carry 尼, 泥… before 米.
//! OK takes the selected one into the text, BACK drops a digit, * is a space; # leaves pinyin. The header shows
//! the selected character's pinyin, so a pick is never a guess between two syllables.
//!
//! 0.9.14-beta23: the keyboard used to walk all 400 table entries byte by byte on **every** key and every redraw
//! (the strip asked for the syllables, then the page, then each syllable's letters again), which is why one key
//! took seconds. Now: a compile-time keypad-prefix index (a query's first digits pick a dozen entries, not all),
//! one read per entry instead of five, and a one-query cache so redrawing and ◀▶▲▼ ask the table nothing.

use ferrite_core::part;

const BLOB: &[u8] = include_bytes!("../../../assets/pinyin/pinyin.bin");

/// `pinyin.bin` 尾部追加的键位前缀索引（3,424 B，`tools/mkpinyin.py` 写入）：把这张冷表从 MCU 闪存搬到
/// 外挂 Flash 的 PINYIN 部件尾，省 3.4 KB（1+4 MB 版要装下双页地图）。布局：
///   +0    one[11] u16     ｜ +22  two[101] u16
///   +224  one_at[400] u32 ｜ +1824 two_at[400] u32
const INDEX_OFF: usize = 18124;
const IDX_ONE: usize = INDEX_OFF;
const IDX_TWO: usize = INDEX_OFF + 22;
const IDX_ONE_AT: usize = INDEX_OFF + 224;
const IDX_TWO_AT: usize = INDEX_OFF + 1824;

fn idx_u16(off: usize) -> u16 {
    let mut b = [0u8; 2];
    if read(off, &mut b) { u16::from_le_bytes(b) } else { 0 }
}

fn idx_u32(off: usize) -> u32 {
    let mut b = [0u8; 4];
    if read(off, &mut b) { u32::from_le_bytes(b) } else { 0 }
}

/// The part's body as built with this crate (host builds only: tests and the simulators without parts).
#[cfg(not(target_os = "none"))]
pub static BODY: &[u8] = BLOB;

/// The most candidates shown at once (3 x 4 on the keypad's grid).
pub const MAX: usize = 24;

fn read(off: usize, buf: &mut [u8]) -> bool {
    #[cfg(not(target_os = "none"))]
    {
        // The host build's own copy: the tests and the simulators read the same table the part holds.
        match BLOB.get(off..off + buf.len()) {
            Some(s) => {
                buf.copy_from_slice(s);
                true
            }
            None => false,
        }
    }
    #[cfg(target_os = "none")]
    {
        part::read_body(&part::PINYIN, off as u32, buf)
    }
}

/// Whether the table is there (without the part the keyboard offers no pinyin).
pub fn present() -> bool {
    cfg!(not(target_os = "none")) || part::ok(&part::PINYIN)
}

/// The last query's answer, so a redraw or an arrow key asks the table nothing. UI-only and single-threaded; the
/// firmware touches this from the one UI task, never from a radio task.
struct Cache {
    q: [u8; 6],
    n: u8,
    nx: u8,
    xs: [u16; 8],
    off: [u16; 8],
    cnt: [u8; 8],
    py: [[u8; 8]; 8],
    pl: [u8; 8],
    chars_at: u16,
}

impl Cache {
    const fn new() -> Cache {
        Cache {
            q: [0; 6],
            n: 0,
            nx: 0,
            xs: [0; 8],
            off: [0; 8],
            cnt: [0; 8],
            py: [[0; 8]; 8],
            pl: [0; 8],
            chars_at: 0,
        }
    }
}

static mut CACHE: Cache = Cache::new();

fn cache() -> &'static mut Cache {
    // Single-threaded UI use (see `Cache`): the pointer never escapes `pinyin.rs`.
    unsafe { &mut *core::ptr::addr_of_mut!(CACHE) }
}

/// One syllable's place in the table: its digits are `len` bytes at the entry, then its pinyin letters, then its
/// characters' offset and count. Returns false when the entry is malformed or the table ended. One read (the
/// whole entry, 17 bytes at most) instead of five: each read is a request to the flash task.
fn entry(at: usize, code: &mut [u8; 6], py: &mut [u8; 8]) -> Option<(usize, usize, u16, u8, usize)> {
    let mut b = [0u8; 18];
    if !read(at, &mut b) {
        return None;
    }
    let l = b[0] as usize;
    if l == 0 || l > 6 {
        return None;
    }
    let pl = b[1 + l] as usize;
    if pl > 6 {
        return None;
    }
    code[..l].copy_from_slice(&b[1..1 + l]);
    py[..pl].copy_from_slice(&b[2 + l..2 + l + pl]);
    let off = u16::from_le_bytes([b[2 + l + pl], b[3 + l + pl]]);
    let count = b[4 + l + pl];
    Some((5 + l + pl, l, off, count, pl))
}

/// One entry into `list` when it matches `q`; returns the entry's step (None: the table ended).
fn look(at: usize, i: usize, q: &[u8], letters: bool, exact: bool, list: &mut [(u16, u8, u16, u16); 96], n: &mut usize) -> Option<usize> {
    let mut code = [0u8; 6];
    let mut py = [0u8; 8];
    let (step, l, off, c, pl) = entry(at, &mut code, &mut py)?;
    // A syllable shorter than what was typed is another word: never a match (and the code read below is
    // only as long as the syllable).
    // The syllables the query spells: ju takes ju, jun, juan and jue, never lu. `exact` is the syllable as
    // long as the query, the other pass its longer relatives: the exact one is listed first.
    let (len, starts) = if letters {
        (pl, q.iter().zip(&py[..pl]).all(|(&a, &b)| a == b))
    } else {
        (l, q.iter().zip(&code[..l]).all(|(&d, &c)| c == b'0' + d))
    };
    let key = starts && q.len() <= len && (if exact { len == q.len() } else { len > q.len() });
    if key && *n < list.len() {
        list[*n] = (off, c, i as u16, at as u16);
        *n += 1;
    }
    Some(step)
}

/// The syllables `q` starts: each one's characters' place in the table (offset, count), its entry number and byte
/// offset, in table order (the best syllable first), and where the characters are. `letters`: `q` holds the
/// pinyin's letters (multi-tap, `ju`), else the keypad's digits (`58`, which is ju and lu and kui alike). The
/// prefix index keeps the walk to the few entries that can start with the query's first digits.
fn matches(q: &[u8], letters: bool, exact: bool, list: &mut [(u16, u8, u16, u16); 96]) -> (usize, usize) {
    if q.is_empty() || !present() {
        return (0, 0);
    }
    let mut head = [0u8; 4];
    if !read(0, &mut head) {
        return (0, 0);
    }
    let count = u16::from_le_bytes([head[0], head[1]]) as usize;
    let chars_at = u16::from_le_bytes([head[2], head[3]]) as usize;
    let mut n = 0usize;
    if !letters && q.len() == 1 {
        let d = q[0] as usize;
        if d < 10 {
            let (a, e) = (idx_u16(IDX_ONE + d * 2) as usize, idx_u16(IDX_ONE + d * 2 + 2) as usize);
            for k in a..e {
                let p = idx_u32(IDX_ONE_AT + k * 4);
                let _ = look((p & 0xFFFF) as usize, (p >> 16) as usize, q, letters, exact, list, &mut n);
            }
        }
    } else if !letters {
        let d1 = q[0] as usize;
        let d2 = q[1] as usize;
        if d1 < 10 && d2 < 10 {
            let b = d1 * 10 + d2;
            let (a, e) = (idx_u16(IDX_TWO + b * 2) as usize, idx_u16(IDX_TWO + b * 2 + 2) as usize);
            for k in a..e {
                let p = idx_u32(IDX_TWO_AT + k * 4);
                let _ = look((p & 0xFFFF) as usize, (p >> 16) as usize, q, letters, exact, list, &mut n);
            }
        }
    } else {
        let mut at = 4usize;
        for i in 0..count {
            let Some(step) = look(at, i, q, letters, exact, list, &mut n) else { break };
            at += step;
        }
    }
    (n, chars_at)
}

/// Every character of every syllable `q` starts (its keypad digits, or with `letters` the pinyin spelled).
/// Orjux (Dec 12 2026): by rank across the syllables, as a phone's keypad does: the best character of each syllable first, then everyone's second. So 64 offers 你 and
/// 米 one step apart, where syllable by syllable 米 came after every character that reads ni. `put` gets the
/// character and the syllable's entry number; a key that stops reading ends the walk.
fn each(q: &[u8], letters: bool, mut put: impl FnMut(u16, u16) -> bool) {
    // Two passes: the syllable spelled exactly first (ju's own characters), then its longer relatives (jun,
    // juan, jue), so typing ju offers 局 before 军.
    for exact in [true, false] {
        let mut m = [(0u16, 0u8, 0u16, 0u16); 96];
        let (n, chars_at) = matches(q, letters, exact, &mut m);
        let most = m[..n].iter().map(|e| e.1).max().unwrap_or(0);
        for rank in 0..most {
            for &(off, c, entry, _at) in &m[..n] {
                if rank >= c {
                    continue;
                }
                let mut b = [0u8; 2];
                if !read(chars_at + (off as usize + rank as usize) * 2, &mut b) {
                    return;
                }
                if !put(u16::from_le_bytes(b), entry) {
                    return;
                }
            }
        }
    }
}

/// The characters of every syllable `digits` starts, into `out`, best first (the first [`MAX`]).
pub fn candidates(digits: &[u8], out: &mut [u16; MAX]) -> usize {
    page(digits, 0, out).0
}

/// The characters of every syllable the typed letters start (multi-tap's `ju`), best first.
pub fn candidates_letters(q: &[u8], out: &mut [u16; MAX]) -> usize {
    page_letters(q, 0, out).0
}

/// How many characters `digits` has in all (the pages paging steps through: [`MAX`] a page).
pub fn count(digits: &[u8]) -> usize {
    let mut n = 0;
    each(digits, false, |_, _| {
        n += 1;
        true
    });
    n
}

/// [`count`] for the typed letters.
pub fn count_letters(q: &[u8]) -> usize {
    let mut n = 0;
    each(q, true, |_, _| {
        n += 1;
        true
    });
    n
}

/// One page of them: `out` gets the characters from `skip` on, up to [`MAX`]; returns how many are in `out` and
/// how many there are in all (so the caller can clamp its pick and show the count).
pub fn page(digits: &[u8], skip: usize, out: &mut [u16; MAX]) -> (usize, usize) {
    page_q(digits, false, skip, out, None)
}

/// [`page`] for the typed letters.
pub fn page_letters(q: &[u8], skip: usize, out: &mut [u16; MAX]) -> (usize, usize) {
    page_q(q, true, skip, out, None)
}

/// [`page`], and the table entry (syllable) each character came from. The keyboard shows the selected entry's
/// pinyin in its header, so 64's 你 says ni and a later 米 says mi.
pub fn page_with_syllables(digits: &[u8], skip: usize, out: &mut [u16; MAX], syl: Option<&mut [u16; MAX]>) -> (usize, usize) {
    page_q(digits, false, skip, out, syl)
}

/// [`page_with_syllables`] for the typed letters.
pub fn page_with_syllables_letters(q: &[u8], skip: usize, out: &mut [u16; MAX], syl: Option<&mut [u16; MAX]>) -> (usize, usize) {
    page_q(q, true, skip, out, syl)
}

fn page_q(q: &[u8], letters: bool, skip: usize, out: &mut [u16; MAX], mut syl: Option<&mut [u16; MAX]>) -> (usize, usize) {
    let (mut seen, mut n) = (0, 0);
    each(q, letters, |c, entry| {
        let i = seen;
        seen += 1;
        if i >= skip && n < MAX {
            out[n] = c;
            if let Some(s) = syl.as_deref_mut() {
                s[n] = entry;
            }
            n += 1;
        }
        // The whole table is walked: the count is the caller's too, and the table is small (a few dozen entries).
        true
    });
    (n, seen)
}

/// T9（0.9.14-beta11）：数字串能读出的**音节**，精确匹配的先来，其次是以它开头的长音节；最多 8 个。
/// 64 给 ni、mi、oh——候选字上方那一行就是它们，左右选一个再看字。
/// beta23: one indexed pass per query, then the cache: a redraw and every arrow key after it ask the table nothing.
pub fn syllables(digits: &[u8], out: &mut [u16; 8]) -> usize {
    let c = cache();
    if c.n as usize == digits.len() && c.q[..digits.len()] == *digits {
        out[..c.nx as usize].copy_from_slice(&c.xs[..c.nx as usize]);
        return c.nx as usize;
    }
    let mut n = 0usize;
    let mut chars_at = 0usize;
    for exact in [true, false] {
        let mut m = [(0u16, 0u8, 0u16, 0u16); 96];
        let (k, ca) = matches(digits, false, exact, &mut m);
        chars_at = ca;
        for &(off, cnt, e, at) in &m[..k] {
            if n >= out.len() {
                break;
            }
            if out[..n].contains(&e) {
                continue;
            }
            out[n] = e;
            // 直接进缓存（少一份 8 项的栈副本：stackcheck 只剩几十字节余量）；音节字母顺手读一次，
            // 之后每帧的 cand_grid 不再为每个音节框去扫表。
            c.xs[n] = e;
            c.off[n] = off;
            c.cnt[n] = cnt;
            let mut code = [0u8; 6];
            let mut py = [0u8; 8];
            if let Some((_, _, _, _, pl)) = entry(at as usize, &mut code, &mut py) {
                c.pl[n] = pl as u8;
                c.py[n] = py;
            } else {
                c.pl[n] = 0;
            }
            n += 1;
        }
        if n > 0 {
            break; // 有精确的这一串就够短了，别再跟上 ning 这类长音节
        }
    }
    c.q = [0; 6];
    c.q[..digits.len()].copy_from_slice(digits);
    c.n = digits.len() as u8;
    c.nx = n as u8;
    c.chars_at = chars_at as u16;
    n
}

/// 一个音节在表里的位置（字符区地址、字符偏移、字数、条目的字节偏移）；缓存里没有时用。
fn find_entry(entry_no: u16) -> Option<(u16, u16, u8, u32)> {
    let mut head = [0u8; 4];
    if !read(0, &mut head) {
        return None;
    }
    let count = u16::from_le_bytes([head[0], head[1]]) as usize;
    let chars_at = u16::from_le_bytes([head[2], head[3]]);
    let mut at = 4usize;
    for i in 0..count {
        let mut code = [0u8; 6];
        let mut py = [0u8; 8];
        let Some((step, _, off, c, _)) = entry(at, &mut code, &mut py) else { return None };
        if i as u16 == entry_no {
            return Some((chars_at, off, c, at as u32));
        }
        at += step;
    }
    None
}

/// 一个音节里的字：第 `skip` 个起最多 [`MAX`] 个；返回（本页几个，一共几个）。
/// beta23: the syllable's character list is read in one go (and the last page kept), not character by character.
pub fn page_syl(digits: &[u8], entry_no: u16, skip: usize, out: &mut [u16; MAX]) -> (usize, usize) {
    let c = cache();
    let hit = c.n as usize == digits.len() && c.q[..digits.len()] == *digits;
    let (chars_at, off, cnt) = if hit {
        match c.xs[..c.nx as usize].iter().position(|&e| e == entry_no) {
            Some(k) => (c.chars_at, c.off[k], c.cnt[k]),
            None => match find_entry(entry_no) {
                Some((ca, o, n, _)) => (ca, o, n),
                None => return (0, 0),
            },
        }
    } else {
        match find_entry(entry_no) {
            Some((ca, o, n, _)) => (ca, o, n),
            None => return (0, 0),
        }
    };
    let total = cnt as usize;
    if skip == usize::MAX {
        return (0, total);
    }
    let start = (skip / MAX * MAX).min(total);
    let n = (total - start).min(MAX);
    if n == 0 {
        return (0, total);
    }
    let mut b = [0u8; MAX * 2];
    if !read(chars_at as usize + (off as usize + start) * 2, &mut b[..2 * n]) {
        return (0, total);
    }
    for k in 0..n {
        out[k] = u16::from_le_bytes([b[2 * k], b[2 * k + 1]]);
    }
    (n, total)
}

/// 那个音节里的第 `sel` 个字，和它的字数。
pub fn pick_syl(digits: &[u8], entry: u16, sel: usize) -> Option<(u16, usize)> {
    let mut c = [0u16; MAX];
    let (_, total) = page_syl(digits, entry, usize::MAX, &mut c);
    if total == 0 {
        return None;
    }
    let s = sel.min(total - 1);
    let start = s / MAX * MAX;
    let (n, _) = page_syl(digits, entry, start, &mut c);
    (n > 0).then(|| (c[(s - start).min(n - 1)], total))
}

/// 选中的那个字和候选总数（两个页面都只用这一处，别再各算一遍）：`sel` 越界就取最后一个。
/// 旧代码在 `(sel).min(total-1) - start` 上算页码，表格回读失败时 total/start 可能对不上，
/// 减出负数再当索引用——这就是"按 OK 没字上屏 / 上错字"的一个来源。
pub fn pick(digits: &[u8], sel: usize) -> Option<(u16, usize)> {
    pick_q(digits, false, sel)
}

/// [`pick`] for the typed letters.
pub fn pick_letters(q: &[u8], sel: usize) -> Option<(u16, usize)> {
    pick_q(q, true, sel)
}

fn pick_q(q: &[u8], letters: bool, sel: usize) -> Option<(u16, usize)> {
    let total = if letters { count_letters(q) } else { count(q) };
    if total == 0 {
        return None;
    }
    let s = sel.min(total - 1);
    let start = s / MAX * MAX;
    let mut c = [0u16; MAX];
    let (n, _) = page_q(q, letters, start, &mut c, None);
    if n == 0 {
        return None;
    }
    Some((c[(s - start).min(n - 1)], total))
}

/// The pinyin letters of table entry `entry`, into `out` (6 at most); returns their length, 0 when the entry is
/// not there. The pinyin keyboard's header uses this so the picked character is unambiguous.
/// beta23: from the query's cache when the syllable came from it (the strip asks for every chip on every draw).
pub fn syllable(entry: u16, out: &mut [u8; 8]) -> usize {
    let c = cache();
    if let Some(k) = c.xs[..c.nx as usize].iter().position(|&e| e == entry) {
        let pl = c.pl[k] as usize;
        out[..pl].copy_from_slice(&c.py[k][..pl]);
        return pl;
    }
    let Some((_, _, _, at)) = find_entry(entry) else { return 0 };
    let mut code = [0u8; 6];
    let mut py = [0u8; 8];
    let Some((_, _, _, _, pl)) = self::entry(at as usize, &mut code, &mut py) else { return 0 };
    out[..pl].copy_from_slice(&py[..pl]);
    pl
}

/// A character as the text buffer holds it (UTF-8, 3 bytes for a Chinese one).
pub fn utf8(c: u16) -> ([u8; 3], usize) {
    let cp = c as u32;
    if cp < 0x80 {
        ([cp as u8, 0, 0], 1)
    } else if cp < 0x800 {
        ([(0xC0 | (cp >> 6)) as u8, (0x80 | (cp & 0x3F)) as u8, 0], 2)
    } else {
        ([(0xE0 | (cp >> 12)) as u8, (0x80 | ((cp >> 6) & 0x3F)) as u8, (0x80 | (cp & 0x3F)) as u8], 3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 64 is ni (你) or mi (米); 426 is hao; a digit string no syllable starts has nothing.
    #[test]
    fn candidates_follow_the_digits() {
        assert!(present());
        let mut out = [0u16; MAX];
        let n = candidates(&[6, 4], &mut out);
        assert!(n > 0);
        assert_eq!(out[0], 0x4F60, "64 starts with 你: {:?}", &out[..n]);
        let n = candidates(&[4, 2, 6], &mut out);
        assert!(out[..n].contains(&0x597D), "426: {:?}", &out[..n]); // 好
        assert_eq!(candidates(&[9, 9, 9, 9, 9, 9], &mut out), 0);
        assert_eq!(candidates(&[], &mut out), 0);
    }

    /// Paging reaches every character, not only the first few of each syllable; the eleventh is not the tenth
    /// again, and a page's characters are all different from the pages before.
    #[test]
    fn pages_reach_past_the_grid() {
        assert!(present());
        let d = [6, 4];
        let total = count(&d);
        assert!(total > 40, "64: {} characters", total);
        let mut p = [0u16; MAX];
        assert_eq!(page(&d, 0, &mut p), (MAX, total));
        assert_eq!(p, {
            let mut c = [0u16; MAX];
            assert_eq!(candidates(&d, &mut c), MAX);
            c
        });
        let mut all = [0u16; 256];
        let mut k = 0;
        while k < total.min(all.len()) {
            let (n, total_now) = page(&d, k, &mut p);
            assert_eq!(total_now, total);
            assert!(n > 0);
            for &c in &p[..n] {
                assert!(!all[..k].contains(&c), "{:x} twice", c);
            }
            all[k..k + n].copy_from_slice(&p[..n]);
            k += n;
        }
        assert!(k > MAX);
    }

    /// The selected candidate's pinyin: 64's first is ni; the pinyin is in the table, not guessed from digits.
    #[test]
    fn syllable_label_is_the_pinyin() {
        assert!(present());
        let mut out = [0u16; MAX];
        let mut syl = [0u16; MAX];
        let (n, _) = page_with_syllables(&[6, 4], 0, &mut out, Some(&mut syl));
        assert!(n > 0);
        let mut py = [0u8; 8];
        let pl = syllable(syl[0], &mut py);
        assert_eq!(&py[..pl], b"ni");
    }

    #[test]
    fn utf8_is_the_char() {
        let (b, n) = utf8(0x4F60);
        assert_eq!(&b[..n], "你".as_bytes());
        let (b, n) = utf8(b'A' as u16);
        assert_eq!(&b[..n], b"A");
    }
}
