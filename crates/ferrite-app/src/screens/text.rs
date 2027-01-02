//! Text entry (manual chapter 7, KEY-12; SETUP-12): multi-tap on the digits, \* cycles upper case, lower case,
//! digits and symbols, # is a space, BACK deletes (with nothing left it leaves), OK keeps. The text being typed
//! is the App's one text buffer; the screen that opened it reads it back (the save form's name) or OK hands it
//! over (a channel's name, the callsign). A key tapped again within a second steps through its letters.
//! Callsigns are capitals and digits only, and * switches letters and digits (the SetupCall mock-up). ◀▶ move
//! the cursor (TEXT-12): typing, spaces and BACK work at it — the cursor moves by whole characters (input.rs),
//! so a Chinese name is never cut in half; BACK takes one whole character.

use super::forms::{field_box, para};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::{ChannelStore, ZoneId};
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// Whose text it is: where OK writes it. Every caller names its own target ([`super::nav::Dest::Text`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextFor {
    /// The channel the active slot is on, in the channel editor (A4).
    ChannelName,
    /// A stored channel by number: rename from the channel browser (C8).
    Channel(u16),
    /// The new channel in Save as channel or Add repeater (A9, A10): the form reads the buffer.
    SaveName,
    /// A zone by number: rename in the zone editor (A12).
    Zone(ZoneId),
    /// A new zone's name, made when OK is pressed: one page, one Chinese name, no unnamed "Zone 1" left behind.
    NewZone,
    /// A range preset by index: its name in the preset editor (A11).
    Preset(u8),
    /// 0 8 6 1 (SETUP-12).
    Callsign,
    /// 0 7 3 2's text, the boot screen's line (BOOT-9).
    PowerOn,
    /// A DTMF memory's name (DTMF-12).
    DtmfName(u8),
    /// A grid square (GPS-21): the fixed position (A8), or a new waypoint, or the FT8 manual grid.
    GridFixed,
    GridWaypoint,
    GridFt8,
    /// 0 4 2 3: the one pager capcode kept (DEC-4), digits only; empty keeps every capcode.
    Capcode,
    /// 报告 2b: the pager's page text, ASCII, sent with 4 on the pager page.
    PagerText,
    /// 0 6 6: the clock set by hand (GPS-23), 12 digits YYYYMMDDhhmm in local time.
    Clock,
    /// 0 5 9 2: a custom APRS path (APRS-26), capitals and digits, # for the comma.
    AprsPath,
    /// A new contact's callsign, then a contact's name (APRS-37): the App keeps the callsign between them.
    ContactCall,
    ContactName,
    /// 0 5 9 9: who auto reply answers (APRS-57.1): capitals, digits and `-`, * typing the wildcard.
    ReplyTo,
    /// 0 7 6 mode 9（Orjux，Dec 10 2026）：自定义灯串，只收 1/2/3——1 红亮 1 秒、2 绿亮 1 秒、3 熄灭 1 秒，
    /// 敲完自动从尾接到头循环；末尾补 3 就是"闪完后的间隔"。
    LedPattern,
}

/// What a text takes: any text, a channel name (the name set, CHAN-31), capitals and digits (a callsign, a grid
/// square), digits only, or a path (capitals and digits with # typing the comma between entries).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Any,
    Name,
    Caps,
    Digits,
    Path,
    /// APRS-57.1: a callsign pattern: capitals and digits, * typing the wildcard.
    Pattern,
}

impl TextFor {
    fn label(self) -> &'static str {
        match self {
            TextFor::ChannelName | TextFor::Channel(_) | TextFor::SaveName => "Channel name",
            TextFor::Zone(_) => "Zone name",
            TextFor::NewZone => "New zone name",
            TextFor::Preset(_) => "Range name",
            TextFor::Callsign => "Callsign",
            TextFor::LedPattern => "LED pattern",
            TextFor::PowerOn => "Power-on text",
            TextFor::DtmfName(_) => "DTMF memory name",
            TextFor::GridFixed | TextFor::GridWaypoint | TextFor::GridFt8 => "Grid square",
            TextFor::Capcode => "BB 机地址码",
            TextFor::PagerText => "寻呼正文",
            TextFor::Clock => "Date and time",
            TextFor::AprsPath => "APRS path",
            TextFor::ContactCall => "Contact callsign",
            TextFor::ContactName => "Contact name",
            TextFor::ReplyTo => "Reply to",
        }
    }

    pub fn max(self) -> usize {
        match self {
            TextFor::Callsign => 10,
            TextFor::LedPattern => crate::settings::LED_PATTERN_MAX,
            TextFor::Preset(_) | TextFor::ContactName => 12,
            TextFor::ContactCall | TextFor::ReplyTo => 9,
            TextFor::DtmfName(_) => 10,
            TextFor::GridFixed | TextFor::GridWaypoint | TextFor::GridFt8 => 6,
            TextFor::Capcode => 7,
            TextFor::PagerText => 40,
            TextFor::Clock => 12,
            _ => 16,
        }
    }

    /// What the text starts as: the name or callsign being changed (SaveName: the form's own, already there).
    pub(crate) fn current(self, app: &App, store: &impl ChannelStore) -> Buf<40> {
        let s = &app.slots[app.active as usize];
        match self {
            TextFor::ChannelName => s.ch.map_or(Buf::new(), |c| name_buf(c.name())),
            TextFor::Channel(n) => store.get(n).map_or(Buf::new(), |c| name_buf(c.name())),
            TextFor::SaveName => app.text,
            TextFor::Zone(z) => store.zone_name(z).map_or(Buf::new(), |b| name_buf(b.as_bytes())),
            TextFor::NewZone => Buf::new(),
            TextFor::Preset(i) => store.data().preset(i).map_or(Buf::new(), |p| name_buf(p.name.as_bytes())),
            TextFor::Callsign => Buf::from(app.set.callsign.as_bytes()),
            TextFor::LedPattern => Buf::from(app.set.led_pattern()),
            TextFor::PowerOn => Buf::from(app.set.pon_text.as_bytes()),
            TextFor::DtmfName(i) => name_buf(store.data().dtmf_name(i).as_bytes()),
            TextFor::GridFixed if app.set.fixed_on => Buf::from(&super::lists::grid(app.set.fixed)),
            TextFor::GridFt8 => Buf::from(app.set.ft8_grid.as_bytes()),
            TextFor::GridFixed | TextFor::GridWaypoint | TextFor::Clock => Buf::new(),
            TextFor::PagerText => {
                let mut b = Buf::new();
                for &c in &app.pager.text[..app.pager.n as usize] {
                    let _ = b.push(&[c]);
                }
                b
            }
            // Orjux (Dec 12 2026): 空着进编辑 —— 按几下就是几位，现值只作占位提示
            TextFor::Capcode => Buf::new(),
            TextFor::AprsPath => Buf::from(app.aprs_custom_path()),
            TextFor::ReplyTo => Buf::from(app.aprs_cfg().reply_to_text()),
            TextFor::ContactCall => Buf::from(app.contact_call.as_bytes()),
            TextFor::ContactName => store.data().contact_of(app.contact_call.as_bytes()).map_or(Buf::new(), |c| name_buf(c.name.as_bytes())),
        }
    }

    fn kind(self) -> Kind {
        match self {
            TextFor::Callsign | TextFor::GridFixed | TextFor::GridWaypoint | TextFor::GridFt8 | TextFor::ContactCall => Kind::Caps,
            TextFor::Capcode | TextFor::Clock | TextFor::LedPattern => Kind::Digits,
            TextFor::AprsPath => Kind::Path,
            TextFor::ReplyTo => Kind::Pattern,
            TextFor::ChannelName | TextFor::Channel(_) | TextFor::SaveName | TextFor::ContactName => Kind::Name,
            _ => Kind::Any,
        }
    }

    /// Capitals and digits only, * switching them (a callsign, a grid square, a path).
    fn callsign(self) -> bool {
        matches!(self.kind(), Kind::Caps | Kind::Path | Kind::Pattern)
    }

    /// 这个框能打汉字（信道名、区域名、联系人名、留言、开机字）。
    fn cjk(self) -> bool {
        matches!(self.kind(), Kind::Any | Kind::Name)
    }

    /// 计数器：`(已用, 上限)`。汉字按字算（16 字节的框是 5 个汉字、40 字节的留言是 13 个），
    /// ASCII 按字节算，两边都跟实际能打进去的一致。
    fn used(self, t: &[u8]) -> (usize, usize) {
        let n = crate::input::count(t);
        if self.cjk() && t.len() != n {
            (n, self.max() / 3)
        } else {
            (t.len(), self.max())
        }
    }
}

/// 编辑已有名字时去掉末尾的空格补齐：原厂/旧记录常把 16 字节名字框用空格填满，
/// 若整段带入输入缓冲，看起来名字没满，但再输任何字都因 16 字节超长而塞不进去（按 OK 无反应）。
fn name_buf(s: &[u8]) -> Buf<40> {
    let mut s = s;
    while let Some((&b' ', rest)) = s.split_last() {
        s = rest;
    }
    Buf::from(s)
}

/// Multi-tap: what each key types in each mode (KEY-12). Mode 2 (digits) types the digit itself.
pub(crate) const UPPER: [&[u8]; 10] = [b"0", b".-/1", b"ABC2", b"DEF3", b"GHI4", b"JKL5", b"MNO6", b"PQRS7", b"TUV8", b"WXYZ9"];
pub(crate) const LOWER: [&[u8]; 10] = [b"0", b".-/1", b"abc2", b"def3", b"ghi4", b"jkl5", b"mno6", b"pqrs7", b"tuv8", b"wxyz9"];
const SYMBOLS: [&[u8]; 10] = [b"0", b".,?!", b"-/_'", b"()&+", b"@#*=", b":;%\"", b"<>[]", b"$^~|", b"{}\\`", b"0123"];
/// A channel name's symbols (CHAN-31): only those the name set has, on the keys that type them in [`SYMBOLS`].
const NAME_SYMBOLS: [&[u8]; 10] = [b"0", b".!", b"-/_'", b"()&+", b"#", b"5", b"6", b"7", b"8", b"9"];
const DIGITS: [&[u8]; 10] = [b"0", b"1", b"2", b"3", b"4", b"5", b"6", b"7", b"8", b"9"];
/// Callsigns' capitals (APRS-37, SETUP-12): an APRS callsign, pattern or path takes only "-" besides capitals and
/// digits (AX.25: `VE7XYZ-9`, `WIDE1-1`); the station callsign (0 8 6 1) "-" and "/" (`VE7XYZ-7`, `VE7XYZ/P`), as setup's page; a grid
/// square none.
const APRS_CALL: [&[u8]; 10] = [b"0", b"-1", b"ABC2", b"DEF3", b"GHI4", b"JKL5", b"MNO6", b"PQRS7", b"TUV8", b"WXYZ9"];
const STATION_CALL: [&[u8]; 10] = [b"0", b"-/1", b"ABC2", b"DEF3", b"GHI4", b"JKL5", b"MNO6", b"PQRS7", b"TUV8", b"WXYZ9"];
const GRID: [&[u8]; 10] = [b"0", b"1", b"ABC2", b"DEF3", b"GHI4", b"JKL5", b"MNO6", b"PQRS7", b"TUV8", b"WXYZ9"];
pub(crate) const MODES: [&str; 5] = ["ABC", "abc", "123", "Sym", "拼音"];
/// The pinyin mode's index in [`MODES`] (省内存版, the SPI table).
pub(crate) const PINYIN_MODE: u8 = 4;
/// A key tapped again within this steps through its letters.
pub(crate) const TAP_MS: u32 = 1000;

/// T9 候选区没有选中字：焦点在最上面的音节行（▲ 上去、▼ 下来，◀▶ 换音节）。
pub(crate) const SEL_SYL: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Text {
    pub to: TextFor,
    /// Index into [`MODES`].
    pub mode: u8,
    /// Pinyin: the digits typed for the syllable at hand, and which candidate is picked.
    pub pin: [u8; 6],
    pub np: u8,
    /// 选中的候选（字数不是字节数：一个汉字一个）。
    pub sel: u8,
    /// T9：选中第几个音节（候选字上方那一行）。
    pub syl: u8,
    /// Multi-tap: the last digit key + 1 (0 none) and when it was tapped.
    pub last: u8,
    /// The cursor (TEXT-12): how many **characters**（字，不是字节）are after it; 0 at the end.
    pub tail: u8,
    pub at: u32,
}

impl Text {
    pub fn new(to: TextFor) -> Self {
        let mode = if to.kind() == Kind::Digits { 2 } else { 0 };
        Text { to, mode, pin: [0; 6], np: 0, sel: 0, syl: 0, last: 0, tail: 0, at: 0 }
    }

    /// The layout the keys type in ([`legend`]): a channel name's symbols in place of the full set (CHAN-31).
    fn keys(self) -> u8 {
        match (self.to, self.to.kind(), self.mode) {
            (_, Kind::Name, 3) => 4,
            // the capitals of a callsign, grid square or path: their own key 1 (APRS-37, SETUP-12)
            (TextFor::Callsign, _, 0) => 6,
            (TextFor::GridFixed | TextFor::GridWaypoint | TextFor::GridFt8, _, 0) => 7,
            (_, Kind::Caps | Kind::Path | Kind::Pattern, 0) => 5,
            (_, _, m) => m,
        }
    }

    /// The mode # goes to: KEY-12's case and symbols; a callsign has capitals and digits only (SETUP-12). With
    /// pinyin in reach, # goes ABC -> 拼音 -> abc -> 123 -> Sym -> ABC: one press, not four, from every text field.
    fn next_mode(self) -> u8 {
        if self.to.kind() == Kind::Digits {
            return 2; // digits only: # changes nothing
        }
        match (self.to.callsign(), self.mode) {
            (true, 0) => 2,
            (true, _) => 0,
            (false, 0) if self.pinyin_ok() => PINYIN_MODE,
            (false, PINYIN_MODE) => 1,
            (false, m) => (m + 1) % 4,
        }
    }

    /// Whether pinyin is offered here: channel and zone names, and any text that takes letters (not callsigns,
    /// digits or paths).
    fn pinyin_ok(self) -> bool {
        matches!(self.to.kind(), Kind::Any | Kind::Name) && crate::pinyin::present()
    }

    /// What the keyboard is typing now: the layout [`Text::keys`] picked, not the raw mode index.  A callsign
    /// uses an uppercase layout at mode 0, a channel name at mode 3 uses its symbol set, and pinyin is only
    /// pinyin when its table is there.  The mode tag, the # key and the hint all use this, so the keyboard
    /// always says what a key will actually type.
    fn mode_label(self) -> &'static str {
        if self.mode == PINYIN_MODE && self.pinyin_ok() {
            return MODES[PINYIN_MODE as usize];
        }
        match self.keys() {
            0 => MODES[0],
            1 => MODES[1],
            2 => MODES[2],
            3 | 4 => MODES[3],
            _ => MODES[0], // 5..7: the callsign, station-call and grid layouts are uppercase
        }
    }
}

/// 呼号单独一页（MENU 0 8 6 1）：和别的文字一样走新输入法，不再用设置向导那套旧的多点触。
pub(crate) fn open_callsign(app: &mut App) {
    app.text = Buf::from(app.set.callsign.as_bytes());
    app.open(super::nav::Dest::Text(TextFor::Callsign));
}

/// Opens text entry for `to`, starting from its current text, remembering the screen that asked for BACK.
pub(crate) fn open(app: &mut App, to: TextFor, store: &impl ChannelStore) {
    app.text = to.current(app, store);
    app.open(super::nav::Dest::Text(to));
}

/// The characters key d types in a mode (4: a channel name's symbols, CHAN-31; 5-7 the capitals of an APRS
/// callsign, the station callsign and a grid square).
pub(crate) fn legend(mode: u8, d: u8) -> &'static [u8] {
    [UPPER, LOWER, DIGITS, SYMBOLS, NAME_SYMBOLS, APRS_CALL, STATION_CALL, GRID][mode as usize % 8][d as usize % 10]
}

/// One digit key into a text: a new character, or the next one on the same key within [`TAP_MS`]. Returns
/// the (last, at) pair to remember. Shared with setup's callsign page.
pub(crate) fn tap(b: &mut Buf<40>, max: usize, mode: u8, d: u8, last: u8, at: u32, now: u32) -> (u8, u32) {
    let keys = legend(mode, d);
    // Orjux (Dec 13 2026): only a one-byte (ASCII) last character can step through its key's letters. A 汉字 is
    // three bytes: replacing "the last byte" cut into it and left a box, then broke every commit after it.
    let one_byte = !b.is_empty() && b.len() - crate::input::last(b.as_bytes()) == 1;
    let again = last == d + 1 && now.wrapping_sub(at) < TAP_MS && one_byte && keys.len() > 1;
    if again {
        let cur = b.as_bytes()[b.len() - 1];
        let i = keys.iter().position(|&c| c == cur).map_or(0, |i| (i + 1) % keys.len());
        let mut t = Buf::<40>::from(&b.as_bytes()[..b.len() - 1]);
        t.push(&keys[i..i + 1]);
        *b = t;
    } else if b.len() < max {
        b.push(&keys[..1]);
    }
    (d + 1, now)
}

/// The letters a key types in pinyin (2 abc … 9 wxyz): the key's cycle, without the trailing digit.
pub(crate) fn key_letters(d: u8) -> &'static [u8] {
    let k = &LOWER[d as usize % 10];
    &k[..k.len() - 1]
}

/// One digit into the pinyin buffer: with `again` (the same key inside [`TAP_MS`]) the last letter moves on to
/// the key's next one (5: j→k→l→j), else the key's first letter is added as a new one. False when the buffer is
/// full and the key is a different one.
pub(crate) fn pinyin_step(pin: &mut [u8; 6], np: &mut u8, d: u8) -> bool {
    if !(2..=9).contains(&d) {
        return false;
    }
    let i = *np as usize;
    if i < pin.len() {
        pin[i] = d; // T9：一个字母只按一次，64 就是 ni/mi/oh
        *np += 1;
        true
    } else {
        false
    }
}

/// T9：这一串数字的音节表和第几个（两个编辑页共用）。
pub(crate) fn t9_syl(pin: &[u8; 6], np: u8, syl: u8) -> Option<(u16, u8)> {
    let mut xs = [0u16; 8];
    let n = crate::pinyin::syllables(&pin[..np as usize], &mut xs) as u8;
    (n > 0).then(|| (xs[(syl as usize).min(n as usize - 1)], n))
}

/// T9：那个音节有几个字。
pub(crate) fn t9_total(pin: &[u8; 6], np: u8, syl: u8) -> u8 {
    let Some((e, _)) = t9_syl(pin, np, syl) else { return 0 };
    crate::pinyin::page_syl(&pin[..np as usize], e, usize::MAX, &mut [0u16; crate::pinyin::MAX]).1.min(255) as u8
}

/// T9：候选区的方向键（两个编辑页共用）。格子是 8 列 × 3 行，最上面单独一行音节：
/// ▲▼ 上下换行（第一行再往上到音节行、音节行往下回第一行），◀▶ 行内左右走；
/// 只有焦点在音节行时 ◀▶ 才换音节。选中值 `SEL_SYL` 表示焦点在音节行。
pub(crate) fn t9_move(pin: &[u8; 6], np: u8, syl: &mut u8, sel: &mut u8, key: Key) {
    let Some((_, ns)) = t9_syl(pin, np, *syl) else { return };
    let total = t9_total(pin, np, *syl) as u16;
    if total == 0 {
        return;
    }
    match key {
        Key::Left => {
            if *sel == SEL_SYL {
                *syl = (*syl).saturating_sub(1);
            } else if *sel % 8 > 0 {
                *sel -= 1;
            }
        }
        Key::Right => {
            if *sel == SEL_SYL {
                if (*syl as u16) + 1 < ns as u16 {
                    *syl += 1;
                }
            } else if *sel % 8 < 7 && (*sel as u16) + 1 < total {
                *sel += 1;
            }
        }
        Key::Up => {
            if *sel != SEL_SYL {
                if *sel % 24 < 8 {
                    *sel = SEL_SYL;
                } else {
                    *sel -= 8;
                }
            }
        }
        Key::Down => {
            if *sel == SEL_SYL {
                *sel = 0;
            } else if (*sel as u16) + 8 < total {
                *sel += 8;
            }
        }
        _ => {}
    }
}

/// T9：按音节取字。
pub(crate) fn pick_t9(pin: &[u8; 6], np: u8, syl: u8, sel: u8) -> Option<(u16, usize)> {
    let (e, _) = t9_syl(pin, np, syl)?;
    crate::pinyin::pick_syl(&pin[..np as usize], e, sel as usize)
}

/// T9：输入框里显示当前音节对应的拼音字母，不能把 2..9 的数字键码直接当文本字节推进去（会被画成一串 ?）。
/// 读不出音节时退回显示键号，至少让用户看见自己按了什么。
pub(crate) fn pin_text(pin: &[u8; 6], np: u8, syl: u8, out: &mut [u8; 8]) -> usize {
    let mut xs = [0u16; 8];
    let n = crate::pinyin::syllables(&pin[..np as usize], &mut xs);
    if n > 0 {
        return crate::pinyin::syllable(xs[(syl as usize).min(n - 1)], out);
    }
    let k = (np as usize).min(out.len());
    for i in 0..k {
        out[i] = b'0' + pin[i];
    }
    k
}

/// BACK in a text: the last **character** goes — 3 bytes for a Chinese one, so half a character is never left
/// behind (that half is what showed as a box and then broke the next commit).
pub(crate) fn delete(b: &mut Buf<40>) {
    let n = crate::input::last(b.as_bytes());
    *b = Buf::from(&b.as_bytes()[..n]);
}

impl View for Text {
    fn name(self) -> &'static str {
        "Text entry"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("文字".as_bytes());
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        let mut s = self;
        // TEXT-12: the keys work on the text before the cursor; what is after it is put back after.
        // 光标数的是字（input.rs）：先在字边界上把文本切成前缀/后缀，再按键。
        let chars = crate::input::count(&app.text.as_bytes());
        let kchars = (s.tail as usize).min(chars);
        let k = crate::input::cut(app.text.as_bytes(), kchars);
        let after = Buf::<40>::from(&app.text.as_bytes()[k..]);
        app.text = Buf::from(&app.text.as_bytes()[..k]);
        let max = self.to.max(); // 整条文本的字节上限
        let room = max.saturating_sub(after.len()); // 光标之前还剩多少字节
        if s.mode == PINYIN_MODE && s.pinyin_ok() {
            let mut done = true;
            match (e.key, e.press) {
                // 0 不是音节码：没候选时当空格，有候选时上屏（下面那条），不再塞进拼音串里变成"没有这个拼音"
                (Key::Digit(0), Press::Short) if s.np == 0 => {
                    if app.text.len() < room {
                        app.text.push(b" ");
                    }
                }
                // 老手机的多点触：一个键连按走它的一组字母（5: j→k→l→j），打得多了就接下一个键。
                (Key::Digit(d), Press::Short) if d >= 2 => {
                    if pinyin_step(&mut s.pin, &mut s.np, d) {
                        (s.sel, s.syl) = (0, 0);
                    }
                }
                // T9（beta23）：◀▶▲▼ 在候选格子里按方向走（音节行在最上面，▲ 上去 ◀▶ 换音节，▼ 回来）；
                // 不再让 ▼ 一格一格地加索引（那在屏幕上看就是"按下却往右跑"）。
                (Key::Left | Key::Right | Key::Up | Key::Down, Press::Short | Press::Repeat) if s.np > 0 => {
                    t9_move(&s.pin, s.np, &mut s.syl, &mut s.sel, e.key);
                }
                // 上屏：选中的那个字（pinyin::pick 一处算，越界取最后一个），整字放得下才放
                (Key::Menu | Key::Digit(0), Press::Short) if s.np > 0 => {
                    let sel = if s.sel == SEL_SYL { 0 } else { s.sel };
                    if let Some((ch, _)) = pick_t9(&s.pin, s.np, s.syl, sel) {
                        let (b, len) = crate::pinyin::utf8(ch);
                        if app.text.len() + len <= room {
                            app.text.push(&b[..len]);
                        }
                    }
                    s.np = 0;
                    (s.sel, s.syl) = (0, 0);
                }
                // * 带候选时：先上屏再空格（旧版只加空格，候选还挂在数字上）
                (Key::Star, Press::Short) if s.np > 0 => {
                    let sel = if s.sel == SEL_SYL { 0 } else { s.sel };
                    if let Some((ch, _)) = pick_t9(&s.pin, s.np, s.syl, sel) {
                        let (b, len) = crate::pinyin::utf8(ch);
                        if app.text.len() + len < room {
                            app.text.push(&b[..len]);
                            app.text.push(b" ");
                        }
                    }
                    s.np = 0;
                    (s.sel, s.syl) = (0, 0);
                }
                (Key::Star, Press::Short) => {
                    if app.text.len() < room {
                        app.text.push(b" ");
                    }
                }
                (Key::Exit, Press::Short) if s.np > 0 => {
                    s.np -= 1;
                    (s.sel, s.syl) = (0, 0);
                    s.last = 0; // 删掉一位就不再是同一个键的连按
                }
                (Key::Hash, Press::Short) => {
                    (s.np, s.sel, s.syl, s.last) = (0, 0, 0, 0);
                    s.mode = s.next_mode();
                }
                _ => done = false,
            }
            if done {
                app.text.push(after.as_bytes());
                app.screen = Screen::Text(s);
                return;
            }
        }
        match (e.key, e.press) {
            (Key::Left, Press::Short | Press::Repeat) => {
                // 一个字一个字往回走：走到 0 也停在开头（旧版按字节加一，会跨进汉字中间）
                s.tail = (kchars + 1).min(chars) as u8;
                s.last = 0;
            }
            (Key::Right, Press::Short | Press::Repeat) => {
                s.tail = kchars.saturating_sub(1) as u8;
                s.last = 0;
            }
            (Key::Digit(d), Press::Short) => {
                (s.last, s.at) = tap(&mut app.text, room, s.keys(), d, s.last, s.at, app.now);
            }
            (Key::Hash, Press::Short) => {
                // KEY-12: # (marked ^) case and symbols; a callsign has capitals and digits only (SETUP-12).
                s.mode = self.next_mode();
                s.last = 0;
            }
            // KEY-12: * (marked _) the space; a path's comma.
            (Key::Star, Press::Short) if matches!(self.to.kind(), Kind::Any | Kind::Name | Kind::Path | Kind::Pattern) => {
                if app.text.len() < room {
                    app.text.push(match self.to.kind() {
                        Kind::Path => b",",
                        Kind::Pattern => b"*", // APRS-57.1: the wildcard
                        _ => b" ",
                    });
                }
                s.last = 0;
            }
            (Key::Exit, Press::Short) if app.text.is_empty() && after.is_empty() => return app.back(),
            (Key::Exit, Press::Short) => {
                delete(&mut app.text); // at the start, nothing before the cursor to delete
                s.last = 0;
            }
            (Key::Menu, Press::Short) => {
                app.text.push(after.as_bytes());
                return keep(self.to, app, store);
            }
            _ => {}
        }
        app.text.push(after.as_bytes());
        app.screen = Screen::Text(s);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        // FT8 is still under BACK, so the decoder keeps running. A band buffer on this page
        // sits inside `fresh` and overflows the main stack.
        if self.to == TextFor::GridFt8 {
            draw_ft8_grid(self, app, lcd);
            return;
        }
        let t = app.text;
        if app.dirty(R_TOP, Mix::new().any(&self.to).h(&t).h(&self.mode).h(&self.tail).h(&self.np).h(&self.sel).h(&self.syl).h(&self.pin).get()) {
            w::field(lcd, 8, 224, 24, 41, 37, self.to.label().as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
            // 拼音还没上屏时，已打的字母跟在文本框里（JU），上屏或者删掉才消失。
            let mut shown = Buf::<48>::new();
            shown.push(t.as_bytes());
            if self.np > 0 && self.tail == 0 {
                let mut py = [0u8; 8];
                let n = pin_text(&self.pin, self.np, self.syl, &mut py);
                shown.push(&py[..n]);
            }
            field_box(lcd, 8, 44, 224, 30, b"", shown.as_bytes(), true, self.tail == 0);
            if self.tail > 0 {
                // TEXT-12: the cursor inside the text, where field_box draws it (8 px in, baseline 64);
                // 按字切（一个汉字 3 字节），否则光标会插在字中间
                let k = crate::input::cut(t.as_bytes(), self.tail as usize);
                let x = 16 + text4_width(&t.as_bytes()[..k], &UI_12B);
                lcd.fill(x, 64 - 12, 2, 15, TEXT);
            }
            let mut c = Buf::<24>::new();
            // Orjux（12-13）：拼音条自己显示音节和页码，计数器始终显示字数，避免两行重复。
            let (used, cap) = self.to.used(t.as_bytes());
            let _ = uwrite!(c, "{}", used);
            if self.to.cjk() {
                let _ = uwrite!(c, "/{}字", cap);
            } else {
                let _ = uwrite!(c, "/{}", cap);
            }
            w::field(lcd, 8, 118, 78, 95, 91, c.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            ferrite_ui::canvas::banded(lcd, 108, 78, 132, 17, BG, |lcd| {
                w::tag(lcd, 232, 78, self.mode_label().as_bytes(), BLUE, BG);
            });
        }
        if app.dirty(R_HELP, Mix::new().h(&self.mode).any(&self.to).h(&self.np).h(&self.sel).h(&self.syl).h(&self.pin).get()) {
            if self.mode == PINYIN_MODE && self.pinyin_ok() {
                pin_keys(lcd, &app.text, self.np, &self.pin, self.syl, self.sel);
                return;
            }
            // Orjux（12-13）：屏幕上不再画那座 12 键大键盘 —— 键就在手台上，画出来只占半屏，还挡提示。
            // 只留三行用法：连按怎么走、# 和 * 是什么、光标和保存怎么用。
            lcd.fill(0, 100, 240, 106, BG);
            if self.to.kind() == Kind::Digits {
                lcd.text4(10, 122, "数字键直接打数字。".as_bytes(), &UI_12, SUB, BG);
                lcd.text4(10, 146, "BACK 删除，OK 保存。".as_bytes(), &UI_12, SUB, BG);
            } else {
                lcd.text4(10, 118, "数字键连按：2 就是 A、B、C 轮着来".as_bytes(), &UI_12, SUB, BG);
                let second: &[u8] = if self.to.callsign() {
                    "# 换字母和数字，1 是 - 或 /".as_bytes()
                } else if self.pinyin_ok() {
                    "# 换 ABC、拼音、abc、123，* 是空格".as_bytes()
                } else {
                    "# 换大小写和符号，* 是空格".as_bytes()
                };
                lcd.text4(10, 142, second, &UI_12, SUB, BG);
                lcd.text4(10, 166, "左右移光标，BACK 删除，OK 保存".as_bytes(), &UI_12, SUB, BG);
            }
            let tip = if self.to == TextFor::Clock {
                txt!("Year, month, day, hour, minute: 202610081430. Local time.")
            } else if self.to == TextFor::Capcode {
                txt!("The capcode's digits. Empty keeps every capcode.")
            } else if self.to == TextFor::ReplyTo {
                txt!("* alone: everyone. VE7*: every call starting VE7. Else one callsign-SSID.")
            } else if self.to == TextFor::AprsPath {
                txt!("Like WIDE1-1,WIDE2-1: up to 2 entries, * between.")
            } else if self.to == TextFor::Callsign {
                txt!("APRS 和 CW ID 都用这个呼号，最长 10 位。")
            } else if self.to.callsign() {
                txt!("Tap a key again for its next letter. Capitals only.")
            } else if self.pinyin_ok() {
                txt!("Tap a key again for its next letter; * is a space. # for pinyin.")
            } else {
                txt!("Tap a key again for its next letter; # changes case, * is a space.")
            };
            para(lcd, 8, 206, 224, 2, 17, crate::text::load(tip).as_bytes(), &UI_12, SUB, BG);
        }
    }

    fn hints(self, app: &App) -> Hints {
        let back = if app.text.is_empty() { ("BACK", "返回") } else { ("BACK", "删除") };
        if self.mode == PINYIN_MODE && self.pinyin_ok() {
            return Hints::new(&[("OK", "选字"), ("#", self.mode_label()), back]);
        }
        if self.to.kind() == Kind::Digits {
            return Hints::new(&[("OK", "Keep"), back]);
        }
        Hints::new(&[("#", if self.mode == 0 && self.pinyin_ok() { "拼音" } else { self.mode_label() }), ("OK", "Keep"), back])
    }
}

/// Pinyin's strip: the same two-row strip as the APRS compose page (beta20's input): syllable and page above,
/// the candidates in one row below, the picked one filled. Digits spell, ◀▶ (or ▲▼) pick, OK puts it in, BACK
/// drops a digit. With no digit typed, a short instruction in the strip's place.
fn pin_keys(lcd: &mut impl Panel, _t: &Buf<40>, np: u8, pin: &[u8; 6], syl: u8, sel: u8) {
    const Y: i32 = 100;
    lcd.fill(0, Y, 240, 140, BG); // 连同上一帧的英文提示一起清掉
    if np == 0 {
        lcd.text4(8, Y + 18, "T9：上到音节行，左右选拼音。".as_bytes(), &UI_12, SUB, BG);
        return;
    }
    // 0.9.14-beta9: 候选三行（一行 8 个，一页 24 个），共用的 cand_grid 画。
    if !cand_grid(lcd, Y, np, pin, syl, sel) {
        lcd.text4(8, Y + 18, "没有这个拼音。BACK 删字母。".as_bytes(), &UI_12, AMBER, BG);
        return;
    }
}

/// The FT8 grid editor, drawn with panel primitives only (no `canvas::banded`).
fn draw_ft8_grid(s: Text, app: &mut App, lcd: &mut impl Panel) {
    let t = app.text;
    if app.dirty(R_TOP, Mix::new().any(&s.to).h(&t).h(&s.mode).h(&s.tail).get()) {
        w::field(lcd, 8, 224, 24, 41, 37, s.to.label().as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        let (x, y, w_, h) = (8, 44, 224, 30);
        let cursor = s.tail == 0;
        lcd.fill(x, y, w_, h, BG);
        lcd.fill_r(x, y, w_, h, 2, FOCUS);
        let (vx, vb) = (x + 8, y + h / 2 + 5);
        let v = w::fit(t.as_bytes(), &UI_12B, x + w_ - vx - if cursor { 14 } else { 4 });
        let vw = lcd.text4_rows(vx, vb, v, &UI_12B, TEXT, FOCUS, vb - 15, vb + 4);
        if cursor {
            lcd.fill(vx + vw + 1, vb - 12, 7, 15, TEXT);
        }
        lcd.frame_r(x, y, w_, h, 2, BLUE);
        if s.tail > 0 {
            let k = crate::input::cut(t.as_bytes(), s.tail as usize);
            let cx = 16 + text4_width(&t.as_bytes()[..k], &UI_12B);
            lcd.fill(cx, 64 - 12, 2, 15, TEXT);
        }
        let mut c = Buf::<16>::new();
        let _ = uwrite!(c, "{}/{}", t.len(), s.to.max());
        w::field(lcd, 8, 100, 78, 95, 91, c.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
        let mode = MODES[s.mode as usize % 4].as_bytes();
        lcd.fill(108, 78, 132, 17, BG);
        let tw = text4_width(mode, &UI_12B) + 10;
        let tx = 232 - tw;
        let back = if ferrite_ui::theme::get() == ferrite_ui::theme::NIGHT_RED { BLUE } else { BG };
        w::field(lcd, tx, tw, 78, 93, 90, mode, &w::st(&UI_12B, BLUE, back, Align::Center));
        lcd.frame_r(tx, 78, tw, 15, 1, BLUE);
    }
    if app.dirty(R_HELP, Mix::new().h(&s.mode).any(&s.to).get()) {
        let hash_: &[u8] = if s.mode == 0 { b"digits" } else { b"letters" };
        const ORDER: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0, 11];
        const DIGITS: [u8; 10] = *b"0123456789";
        let m = s.keys();
        for (i, &k) in ORDER.iter().enumerate() {
            let (cx, cy) = (8 + (i as i32 % 3) * 76, 104 + (i as i32 / 3) * 24);
            lcd.fill(cx, cy, 72, 22, BG);
            lcd.frame_r(cx, cy, 72, 22, 1, LINE);
            let (key, text): (&[u8], &[u8]) = match k {
                10 => (b"*", b""),
                11 => (b"#", hash_),
                d => (core::slice::from_ref(&DIGITS[d as usize]), legend(m, d)),
            };
            let kw = lcd.text4_rows(cx + 6, cy + 16, key, &UI_12B, TEXT, BG, cy + 1, cy + 21);
            let shown = w::fit(text, &UI_12, 72 - 18 - kw);
            lcd.text4_rows(cx + 12 + kw, cy + 16, shown, &UI_12, SUB, BG, cy + 1, cy + 21);
        }
        let tip = crate::text::load(txt!("Tap a key again for its next letter. Capitals only."));
        let (px, py, pw, lines, lh) = (8, 206, 224, 2, 17);
        lcd.fill(px, py, pw, lines * lh, BG);
        let (mut line, mut rest) = (0, tip.as_bytes());
        while !rest.is_empty() && line < lines {
            let mut cut = rest.len();
            if let Some(nl) = rest.iter().position(|&c| c == b'\n') {
                cut = nl;
            }
            if text4_width(&rest[..cut], &UI_12) > pw {
                let fits = |i: usize| text4_width(&rest[..i], &UI_12) <= pw;
                cut = (1..cut).rev().find(|&i| rest[i] == b' ' && fits(i)).unwrap_or_else(|| w::fit(rest, &UI_12, pw).len());
            }
            let base = py + line * lh + UI_12.ascent as i32 + (lh - UI_12.line_h as i32) / 2;
            lcd.text4_rows(px, base, &rest[..cut], &UI_12, SUB, BG, py + line * lh, py + (line + 1) * lh);
            rest = &rest[cut..];
            rest = rest.strip_prefix(b" ").or_else(|| rest.strip_prefix(b"\n")).unwrap_or(rest);
            line += 1;
        }
    }
}

/// OK: the text goes to the record it was typed for, and the screen that asked comes back.
fn keep(to: TextFor, app: &mut App, store: &impl ChannelStore) {
    let t = app.text;
    match to {
        TextFor::ContactCall | TextFor::ContactName => return super::contacts::typed(app, to, t.as_bytes(), store),
        TextFor::ChannelName => super::chedit::edit(app, |c| c.set_name(t.as_bytes())),
        TextFor::Channel(n) => {
            if let Some(mut c) = store.get(n) {
                c.set_name(t.as_bytes());
                app.write(crate::chan::ChanWrite::Put { ch: c, from: None });
                // A slot on that channel shows the new name too.
                for s in app.slots.iter_mut().filter(|s| s.ch.is_some_and(|c| c.num == n)) {
                    if let Some(sc) = &mut s.ch {
                        sc.set_name(t.as_bytes());
                    }
                }
            }
        }
        TextFor::SaveName => {}
        TextFor::Zone(z) => {
            store.data().request(crate::data::Op::RenameZone(z, Buf::<16>::from(t.as_bytes())));
        }
        TextFor::NewZone => {
            // One request makes the zone with its name: no default "Zone N" to rename afterwards, and BACK
            // before OK leaves no empty zone behind.
            if t.is_empty() {
                return app.show_toast(b"New zone", b"type a name", false);
            }
            let z = store.zones();
            if z >= crate::chan::MAX_ZONES || !store.data().request(crate::data::Op::PutZone(z, Buf::<16>::from(t.as_bytes()), super::zones::NEW_ZONE_CFG)) {
                return app.show_toast(b"New zone", b"no room", false);
            }
            app.back();
            return app.show_toast(b"New zone", t.as_bytes(), false);
        }
        TextFor::Preset(i) => {
            let d = store.data();
            if let Some(mut p) = d.preset(i) {
                p.name = Buf::from(t.as_bytes());
                d.request(crate::data::Op::Preset(i, p));
            }
        }
        TextFor::Callsign => {
            app.set.set_callsign(t.as_bytes()); // SETUP-12
            app.send_tx_tones(); // CW ID sends it (VOX-12)
        }
        TextFor::LedPattern => {
            // 0 7 6 mode 9: only 1, 2 and 3 count, the rest is dropped as it is typed.
            let digits: Buf<24> = Buf::from(t.as_bytes());
            app.set.set_led_pattern(digits.as_bytes());
            app.show_toast(b"LED pattern", digits.as_bytes(), false);
        }
        TextFor::PowerOn => {
            app.set.pon_text = crate::settings::Text::EMPTY;
            t.as_bytes().iter().for_each(|&c| _ = app.set.pon_text.push(c));
        }
        TextFor::DtmfName(i) => {
            store.data().request(crate::data::Op::DtmfName(i, Buf::from(t.as_bytes())));
        }
        TextFor::PagerText => {
            // 报告 2b: the page body; 4 on the pager page sends it
            let b = t.as_bytes();
            let n = b.len().min(app.pager.text.len());
            app.pager.text[..n].copy_from_slice(&b[..n]);
            app.pager.n = n as u8;
            // Orjux (Dec 22 2026): also keep the body in the settings, so it survives power-off.
            app.set.pager_text = crate::settings::Text::EMPTY;
            for &c in &b[..n] {
                app.set.pager_text.push(c);
            }
            app.back();
        }
        TextFor::Capcode => {
            // DEC-4: one capcode (21 bits, up to 2,097,151); empty keeps every capcode
            let v = t.as_bytes().iter().fold(0u32, |a, &c| a.saturating_mul(10).saturating_add((c - b'0') as u32));
            if v > ferrite_core::decoders::CAPCODE_MAX {
                return app.show_toast(b"Capcode", b"up to 2097151", false);
            }
            app.set.pocsag_cap = v;
        }
        TextFor::Clock => {
            // GPS-23: a manual set, in local time; GPS time takes over when a fix comes, if 0 6 6 says "GPS"
            let Some(local) = crate::gpsdata::parse_clock(t.as_bytes()) else {
                return app.show_toast(b"Date and time", b"like 202610081430", false);
            };
            let utc = crate::gpsdata::local_to_utc(local, app.set.tz);
            app.set_clock_by_hand(utc);
            app.back();
            return app.show_toast(b"Clock", b"set", false);
        }
        TextFor::ReplyTo => {
            // APRS-57.1: empty is everyone, as *
            app.set_aprs_reply_to(if t.is_empty() { b"*".as_slice() } else { t.as_bytes() });
        }
        TextFor::AprsPath => {
            // APRS-26: up to 2 entries like WIDE2-1, chosen at once
            if !crate::aprs::path_ok(t.as_bytes()) {
                return app.show_toast(b"APRS path", b"like WIDE1-1,WIDE2-1", false);
            }
            app.set_aprs_custom_path(t.as_bytes());
        }
        TextFor::GridFt8 => {
            if t.is_empty() {
                app.set.ft8_grid = crate::settings::Text::EMPTY;
                app.back();
                return app.show_toast(b"FT8 grid", b"Auto (GPS)", false);
            }
            if ferrite_core::ft8qso::parse_grid4(t.as_bytes()).is_none() {
                return app.show_toast(b"Grid square", b"like OL63 or OL63AB", false);
            }
            let mut g = crate::settings::Text::EMPTY;
            for &b in t.as_bytes() {
                g.push(b.to_ascii_uppercase());
            }
            app.set.ft8_grid = g;
            let mut shown = ferrite_ui::text::Buf::<8>::new();
            shown.set(app.set.ft8_grid.as_bytes());
            app.back();
            return app.show_toast(b"FT8 grid", shown.as_bytes(), false);
        }
        TextFor::GridFixed | TextFor::GridWaypoint => {
            // GPS-21: 4 or 6 characters, the square's centre; anything else stays here to be fixed
            let Some(p) = super::lists::grid_pos(t.as_bytes()) else {
                return app.show_toast(b"Grid square", b"like FN31 or FN31PR", false);
            };
            app.back();
            if to == TextFor::GridFixed {
                (app.set.fixed, app.set.fixed_on) = (p, true);
                return app.show_toast(b"Fixed position", &super::lists::grid(p), false);
            }
            if store.data().request(crate::data::Op::AddWaypoint(p, Buf::from(t.as_bytes()))) {
                app.show_toast(b"Waypoint added", t.as_bytes(), false);
            } else {
                app.show_toast("航点".as_bytes(), b"no room", false);
            }
            return;
        }
    }
    app.back();
}

/// Any keys on text entry and Compose, and the word lookup (ferrite-fuzzkit).
#[cfg(test)]
mod fuzz;

#[cfg(test)]
mod tests {
    use super::*;

    /// CHAN-31: a channel name's symbols page types only the name set's symbols, every one of them; other text
    /// (a zone's name, the power-on message) keeps the full symbols page.
    #[test]
    fn chan_31_name_symbols() {
        use ferrite_core::name::{name_char, NAME_SYMBOLS};
        for to in [TextFor::ChannelName, TextFor::Channel(3), TextFor::SaveName] {
            let t = Text { mode: 3, ..Text::new(to) };
            assert_eq!(t.keys(), 4);
            let all: std::vec::Vec<u8> = (0..10).flat_map(|d| legend(t.keys(), d).iter().copied()).collect();
            assert!(all.iter().all(|&c| name_char(c)), "{to:?}");
            assert!(NAME_SYMBOLS.iter().all(|c| all.contains(c) || *c == b' '), "{to:?}: a symbol missing");
        }
        for to in [TextFor::Zone(0), TextFor::PowerOn] {
            let t = Text { mode: 3, ..Text::new(to) };
            assert_eq!(t.keys(), 3);
            assert!(legend(t.keys(), 4).contains(&b'@'));
        }
    }

    /// APRS-37, APRS-26, APRS-57.1: an APRS callsign (a contact's, auto reply's pattern) or path types capitals,
    /// digits and "-" only, in both its modes; SETUP-12: the station callsign "-" and "/"; a grid square
    /// letters and digits alone. Never lower case.
    /// 左下角/右下角的模式字样必须和实际按键布局一致：小写时显示 abc，而不是它将要切到的 ABC。
    #[test]
    fn mode_label_matches_the_layout() {
        assert_eq!(Text::new(TextFor::ChannelName).mode_label(), "ABC");
        assert_eq!(Text { mode: 1, ..Text::new(TextFor::ChannelName) }.mode_label(), "abc");
        assert_eq!(Text { mode: 3, ..Text::new(TextFor::ChannelName) }.mode_label(), "Sym");
        assert_eq!(Text::new(TextFor::Callsign).mode_label(), "ABC");
    }

    #[test]
    fn callsign_keys() {
        let typed = |t: Text| -> std::vec::Vec<u8> { (0..10).flat_map(|d| legend(t.keys(), d).iter().copied()).collect() };
        for to in [TextFor::ContactCall, TextFor::ReplyTo, TextFor::AprsPath] {
            for mode in [0, Text::new(to).next_mode()] {
                let all = typed(Text { mode, ..Text::new(to) });
                assert!(all.iter().all(|&c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-'), "{to:?} mode {mode}: {:?}", core::str::from_utf8(&all));
            }
            assert!(typed(Text::new(to)).contains(&b'-'), "{to:?}: the SSID's -");
        }
        let all = typed(Text::new(TextFor::Callsign));
        assert!(all.contains(&b'/') && all.contains(&b'-') && !all.contains(&b'.'));
        let all = typed(Text::new(TextFor::GridFixed));
        assert!(all.iter().all(|c| c.is_ascii_alphanumeric()));
        // tapping 1 twice on a contact's callsign: - then 1, then - again
        let mut b = Buf::<16>::new();
        let t = Text::new(TextFor::ContactCall);
        let (l, a) = tap(&mut b, 9, t.keys(), 1, 0, 0, 0);
        let (l, a) = tap(&mut b, 9, t.keys(), 1, l, a, 100);
        assert_eq!(b.as_bytes(), b"1");
        tap(&mut b, 9, t.keys(), 1, l, a, 200);
        assert_eq!(b.as_bytes(), b"-");
    }
}

