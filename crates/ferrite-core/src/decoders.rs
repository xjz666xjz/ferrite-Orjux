//! The decoder slot. The radio runs one decoder at a time, so the active one lives in a single static of this
//! pool and every decoder shares its memory: the slot is as large as the largest. FT8 ([`crate::ft8rx`], about
//! 15.8 KB with its candidate queue) sits beside [`Decoder`] in [`DecoderPool`]; the budget below holds it.

use core::mem::ManuallyDrop;

use udsc::Receiver as Dsc;
use uafsk::Demodulator as Afsk;

use crate::msg::Ft8DspCfg;

/// Audio rate the DSP task feeds the decoders.
pub const RATE_HZ: u32 = 24_000;

/// RAM the slot may take: FT8's footprint (`esftx`'s 13 KB receiver, the LDPC decoder and the candidate queue).
pub const BUDGET: usize = 16 * 1024;

#[allow(clippy::large_enum_variant)] // the slot is as large as its largest decoder by design
pub enum Decoder {
    Off,
    /// APRS and other 1200-baud AFSK packet (uaprs parses the frames).
    Afsk(Afsk),
    /// Marine DSC, channel 70.
    Dsc(Dsc),
    /// SSTV pictures (chapter 27a), while the SSTV screen is open. Built in place by [`Decoder::set`]: the
    /// `MaybeUninit` keeps the build from making a value as large as the decoder on the DSP task's stack (that
    /// temporary, about 6 KB, faulted the DSP task as the screen opened, Nov 17, 2026), and as a field of the slot
    /// the decoder costs no RAM of its own (a static copy would have taken 6 KB from the stack's room: beta5 didn't
    /// start).
    Sstv(core::mem::MaybeUninit<usstv::Decoder>),
    /// ACARS (ACARS-11), while the ACARS screen is open and the radio tuned for it.
    Acars(crate::acarsrx::Demod),
    /// CW IDs (DEC-25): Morse on the slot heard while CW decode is on and APRS doesn't want the slot.
    Cw(udsp::cw::Decoder),
}

/// A screen that takes the slot while it's open, the other decoders waiting (SSTV-1, ACARS-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    None,
    Sstv,
    Acars,
}

/// What a decoder found, handed to the event bus.
pub enum Found<'a> {
    Frame(&'a [u8]),
    /// An FX.25 block, collected but not corrected (APRS-44): too slow for the DSP task, so the APRS task
    /// corrects it ([`uafsk::Fx25Block::decode`]).
    Fx25(&'a uafsk::Fx25Block),
    /// A frame heard but not decoded (APRS-56): its FCS failed on every slicer.
    Miss(&'a uafsk::Miss),
    Call(&'a udsc::Call<'a>),
    /// SSTV-2: a picture started (its VIS code), a line of it, or its end (whole or not).
    SstvStart(u8),
    SstvLine(u16, &'a [u16; usstv::mode::WIDTH]),
    SstvEnd(bool),
    /// ACARS-11: a frame's bytes after SOH, up to its CRC.
    Acars(&'a [u8]),
    /// DEC-25: a Morse character (A-Z, 0-9, punctuation, b' ' between words).
    Cw(u8),
}

/// The SSTV decoder's lines, to the slot's caller.
struct SstvOut<'f, F: FnMut(Found)>(&'f mut F);

impl<F: FnMut(Found)> usstv::Sink for SstvOut<'_, F> {
    fn start(&mut self, mode: &'static usstv::Mode) {
        (self.0)(Found::SstvStart(mode.vis));
    }
    fn line(&mut self, y: u16, px: &[u16; usstv::mode::WIDTH]) {
        (self.0)(Found::SstvLine(y, px));
    }
    fn end(&mut self, complete: bool) {
        (self.0)(Found::SstvEnd(complete));
    }
}

impl Decoder {
    pub fn afsk() -> Self {
        Decoder::Afsk(Afsk::new(uafsk::fsk::Config::new(RATE_HZ)))
    }

    pub fn dsc() -> Self {
        Decoder::Dsc(Dsc::new(uafsk::fsk::Config::new(RATE_HZ)))
    }

    /// A slot holding SSTV's decoder; the firmware builds it in place with [`Decoder::set`], which keeps this
    /// 6 KB value off the stack (tests only: they can afford it).
    pub fn sstv() -> Self {
        Decoder::Sstv(core::mem::MaybeUninit::new(usstv::Decoder::new(RATE_HZ)))
    }

    /// Which screen has the slot now.
    pub fn claim(&self) -> Claim {
        match self {
            Decoder::Sstv(_) => Claim::Sstv,
            Decoder::Acars(_) => Claim::Acars,
            _ => Claim::None,
        }
    }

    /// Puts a new decoder in the slot: SSTV's or ACARS's while its screen has it (SSTV-1, ACARS-11), else `kind`. In a frame of its own:
    /// a decoder is built by value, as large as the slot, and built inline in the DSP task's poll it made that frame
    /// 12.9 KB on every poll, on top of what the DSP's interrupt preempts. Black faulted receiving SSTV (the stack ran
    /// into the statics, Nov 17, 2026); here the temporary (9.6 KB for SSTV's) is on the stack only while the slot
    /// changes, not on every block of audio.
    #[inline(never)]
    pub fn set(&mut self, claim: Claim, kind: crate::msg::DecoderKind) {
        use crate::msg::DecoderKind;
        *self = Decoder::Off; // the old one dropped first (nothing of it is kept)
        // ferrite#73: each kind built in a frame of its own, as large as that decoder: one frame for all held SSTV's
        // 11 KB for any change, APRS's on or off too, on top of whatever the DSP task's interrupt preempted.
        match (claim, kind) {
            (Claim::Sstv, _) => set_sstv(self),
            (Claim::Acars, _) => set_acars(self),
            (Claim::None, DecoderKind::Off) => {}
            (Claim::None, DecoderKind::Afsk) => set_afsk(self),
            (Claim::None, DecoderKind::Dsc) => set_dsc(self),
            (Claim::None, DecoderKind::Cw) => set_cw(self),
        }
    }

    /// DEC-25: the carrier gone or the slot changed: the CW character in progress out, the decoder afresh.
    pub fn finish(&mut self, mut found: impl FnMut(Found)) {
        if let Decoder::Cw(d) = self {
            d.finish(&mut |c| found(Found::Cw(c)));
        }
    }

    /// SSTV-2.5: a mode started by hand (its VIS code; 0 stops the picture being received).
    pub fn sstv_force(&mut self, vis: u8, mut found: impl FnMut(Found)) {
        if let Decoder::Sstv(u) = self {
            // SAFETY: this slot's own decoder (see `Sstv`), alive while the variant holds it.
            let d = unsafe { u.assume_init_mut() };
            let mut out = SstvOut(&mut found);
            match usstv::Mode::by_vis(vis) {
                Some(m) => d.force(m, &mut out),
                None => d.stop(&mut out),
            }
        }
    }

    /// The AFSK demodulator's carrier detect: 1200-baud data heard now (APRS-56.4); false for the others.
    pub fn busy(&self) -> bool {
        matches!(self, Decoder::Afsk(d) if d.busy())
    }

    /// One block of audio. Each decoder in a frame of its own (ferrite#73): inline, the AFSK path that runs on
    /// every block while APRS listens carried SSTV's and ACARS's locals too, on the stack the DSP task's interrupt
    /// adds to whatever it preempts.
    #[inline]
    pub fn push(&mut self, block: &[i16], mut found: impl FnMut(Found)) {
        match self {
            Decoder::Off => {}
            Decoder::Afsk(d) => push_afsk(d, block, &mut found),
            Decoder::Dsc(d) => push_dsc(d, block, &mut found),
            // SAFETY: as in `sstv_force`: the slot's own decoder, alive while the variant holds it.
            Decoder::Sstv(u) => push_sstv(unsafe { u.assume_init_mut() }, block, &mut found),
            Decoder::Acars(d) => push_acars(d, block, &mut found),
            Decoder::Cw(d) => push_cw(d, block, &mut found),
        }
    }
}

#[inline(never)]
fn set_sstv(d: &mut Decoder) {
    // The tag alone, then the decoder where it will live: `MaybeUninit`'s value is nothing to write, so no
    // SSTV-sized value ever sits on the stack. (Written by hand rather than `*d = Decoder::sstv()`, whose 6 KB
    // temporary is what faulted the DSP task as the screen opened, Nov 17, 2026.)
    *d = Decoder::Off;
    *d = Decoder::Sstv(core::mem::MaybeUninit::uninit());
    if let Decoder::Sstv(u) = d {
        // SAFETY: `u` is this slot's payload, never read before `init_at` writes it; the variant stays `Sstv` until
        // `set` drops it (`Off` first), so nothing else reads or writes it in between.
        usstv::Decoder::init(u, RATE_HZ);
    }
}

#[inline(never)]
fn set_acars(d: &mut Decoder) {
    *d = Decoder::Acars(crate::acarsrx::Demod::new(RATE_HZ));
}

#[inline(never)]
fn set_afsk(d: &mut Decoder) {
    // 3.5 KB 的 Decoder 值不能先在栈上搭好再搬：DSP 中断一进来就压在这条路径上，UI 任务的帧
    // 本来就有 6 KB 多（stackcheck 报 3552 B）。ptr::write 让它就地构造。
    unsafe { core::ptr::write(d, Decoder::afsk()) };
}

#[inline(never)]
fn set_dsc(d: &mut Decoder) {
    unsafe { core::ptr::write(d, Decoder::dsc()) };
}

#[inline(never)]
fn set_cw(d: &mut Decoder) {
    unsafe { core::ptr::write(d, Decoder::Cw(udsp::cw::Decoder::new(RATE_HZ))) };
}

#[inline(never)]
fn push_cw<F: FnMut(Found)>(d: &mut udsp::cw::Decoder, block: &[i16], found: &mut F) {
    d.feed(block, &mut |c| found(Found::Cw(c)));
}

#[inline(never)]
fn push_afsk<F: FnMut(Found)>(d: &mut Afsk, block: &[i16], found: &mut F) {
    block.iter().for_each(|&x| d.push(x, |f| found(Found::Frame(f))));
    // The demodulator's one block buffer: handed over (the DSP task copies it into APRS_RX's slot, which a plain
    // frame's size already sets), then freed for the next tag.
    if let Some(b) = d.pending_fx25() {
        found(Found::Fx25(b));
        d.release_fx25();
    }
    if let Some(m) = d.take_miss() {
        found(Found::Miss(&m)); // a miss's window (32 bits) is longer than a block: one at most
    }
}

#[inline(never)]
fn push_dsc<F: FnMut(Found)>(d: &mut Dsc, block: &[i16], found: &mut F) {
    block.iter().for_each(|&x| d.push(x, |c| found(Found::Call(c))));
}

#[inline(never)]
fn push_sstv<F: FnMut(Found)>(d: &mut usstv::Decoder, block: &[i16], found: &mut F) {
    d.feed(block, &mut SstvOut(found));
}

#[inline(never)]
fn push_acars<F: FnMut(Found)>(d: &mut crate::acarsrx::Demod, block: &[i16], found: &mut F) {
    d.feed(block, |f| found(Found::Acars(f)));
}

const _: () = assert!(core::mem::size_of::<Decoder>() <= BUDGET);

/// DEC-18, DEC-25.4: the decoder the slot runs when no screen claims it: what APRS wants first, else CW while a
/// slot is heard (`cw`, [`crate::msg::CW_NONE`] for none), else none.
pub fn wanted(aprs: crate::msg::DecoderKind, cw: u8) -> crate::msg::DecoderKind {
    use crate::msg::DecoderKind;
    if aprs != DecoderKind::Off {
        aprs
    } else if cw != crate::msg::CW_NONE {
        DecoderKind::Cw
    } else {
        DecoderKind::Off
    }
}
const _: () = assert!(!core::mem::needs_drop::<Decoder>());

/// The one FT8 receiver (the Wide waterfall) in the pool.
struct Ft8Decoder {
    rx: ManuallyDrop<crate::ft8rx::WaterfallReceiver>,
    cfg: Ft8DspCfg,
    wf_handed: bool,
}

const _: () = assert!(!core::mem::needs_drop::<Ft8Decoder>());

#[repr(C)]
struct OtherArm {
    dec: Decoder,
    /// SSTV-2's four-row ring (`2,560 B`), live only while `POOL_OTHER` owns the pool (`6,088 + 2,560 = 8,648 B`).
    sstv_rows: core::cell::UnsafeCell<[[u16; usstv::mode::WIDTH]; 4]>,
}

const _: () = assert!(!core::mem::needs_drop::<OtherArm>());

#[repr(C)]
union PoolInner {
    empty: u8,
    other: ManuallyDrop<OtherArm>,
    ft8: ManuallyDrop<Ft8Decoder>,
}

const POOL_OFF: u8 = 0;
const POOL_OTHER: u8 = 1;
const POOL_FT8: u8 = 2;

/// Shared memory for [`Decoder`] + SSTV's 4-row ring (~8.6 KB) and FT8 (~11.5 KB) side by side,
/// keeping [`Decoder`]'s own size untouched so `set_afsk` never allocates an oversized return slot (ferrite#73).
/// Starts in `POOL_OFF` (`empty: 0`) so a static pool sits in `.bss`, not `.data`.
pub struct DecoderPool {
    inner: PoolInner,
    state: u8,
}

const _: () = assert!(core::mem::size_of::<DecoderPool>() <= BUDGET);

impl Default for DecoderPool {
    fn default() -> Self {
        Self::new()
    }
}

impl DecoderPool {
    pub const fn new() -> Self {
        Self { inner: PoolInner { empty: 0 }, state: POOL_OFF }
    }

    pub fn is_ft8(&self) -> bool {
        self.state == POOL_FT8
    }

    pub fn claim(&self) -> Claim {
        if self.state == POOL_OTHER {
            // SAFETY: `POOL_OTHER` keeps `other.dec` live; never touches `sstv_rows`.
            unsafe { (*core::ptr::addr_of!(self.inner.other).cast::<OtherArm>()).dec.claim() }
        } else {
            Claim::None
        }
    }

    #[inline]
    pub fn set(&mut self, claim: Claim, kind: crate::msg::DecoderKind) {
        if matches!((claim, kind), (Claim::None, crate::msg::DecoderKind::Off)) {
            self.inner = PoolInner { empty: 0 };
            self.state = POOL_OFF;
            return;
        }
        let arm = core::ptr::addr_of_mut!(self.inner.other).cast::<OtherArm>();
        if self.state != POOL_OTHER {
            // SAFETY: neither union arm needs drop; initialise `dec` and zero `sstv_rows` before setting `POOL_OTHER`.
            unsafe {
                core::ptr::addr_of_mut!((*arm).dec).write(Decoder::Off);
                core::ptr::write_bytes(
                    core::ptr::addr_of_mut!((*arm).sstv_rows).cast::<u8>(),
                    0,
                    core::mem::size_of::<[[u16; usstv::mode::WIDTH]; 4]>(),
                );
            }
            self.state = POOL_OTHER;
        }
        // SAFETY: `POOL_OTHER` keeps `other.dec` live; borrows only `dec`, disjoint from `sstv_rows`.
        unsafe { (*core::ptr::addr_of_mut!((*arm).dec)).set(claim, kind) };
    }

    /// Install or retune FT8 in place with no 13 KB stack temporary (ferrite#73).
    #[inline(never)]
    pub fn set_ft8(&mut self, cfg: Ft8DspCfg) {
        let p = core::ptr::addr_of_mut!(self.inner.ft8).cast::<Ft8Decoder>();
        if self.state == POOL_FT8 {
            // SAFETY: `POOL_FT8` keeps `ft8` initialised and active.
            apply_ft8(unsafe { &mut *p }, cfg);
            return;
        }
        // SAFETY: neither arm needs drop; initialise `ft8` field by field in place before setting `POOL_FT8`.
        unsafe {
            core::ptr::addr_of_mut!((*p).cfg).write(cfg);
            core::ptr::addr_of_mut!((*p).wf_handed).write(false);
            let rx = core::ptr::addr_of_mut!((*p).rx).cast::<crate::ft8rx::WaterfallReceiver>();
            core::ptr::write_bytes(rx.cast::<u8>(), 0, core::mem::size_of::<crate::ft8rx::WaterfallReceiver>());
            (*rx).init_in_place();
            tune_waterfall(&mut *rx, cfg);
        }
        self.state = POOL_FT8;
    }

    /// The live waterfall and the handed flag, while FT8 owns the pool.
    pub fn ft8_waterfall_mut(&mut self) -> Option<(&mut crate::ft8rx::WaterfallReceiver, &mut bool)> {
        if self.state != POOL_FT8 {
            return None;
        }
        // SAFETY: `POOL_FT8` keeps `ft8` live; `wf_handed` is a disjoint field.
        let d = unsafe { &mut *self.inner.ft8 };
        let handed = core::ptr::addr_of_mut!(d.wf_handed);
        Some((&mut *d.rx, unsafe { &mut *handed }))
    }

    pub fn sstv_force(&mut self, vis: u8, found: impl FnMut(Found)) {
        if self.state == POOL_OTHER {
            let arm = core::ptr::addr_of_mut!(self.inner.other).cast::<OtherArm>();
            // SAFETY: `POOL_OTHER` keeps `other.dec` live; disjoint from `sstv_rows`.
            unsafe { (*core::ptr::addr_of_mut!((*arm).dec)).sstv_force(vis, found) };
        }
    }

    pub fn busy(&self) -> bool {
        // SAFETY: `POOL_OTHER` keeps `other.dec` live.
        self.state == POOL_OTHER && unsafe { (*core::ptr::addr_of!(self.inner.other).cast::<OtherArm>()).dec.busy() }
    }

    pub fn finish(&mut self, found: impl FnMut(Found)) {
        if self.state == POOL_OTHER {
            let arm = core::ptr::addr_of_mut!(self.inner.other).cast::<OtherArm>();
            // SAFETY: borrows only `other.dec`, disjoint from `sstv_rows`.
            unsafe { (*core::ptr::addr_of_mut!((*arm).dec)).finish(found) };
        }
    }

    #[inline]
    pub fn push(&mut self, block: &[i16], found: impl FnMut(Found), on_ft8_wf_ready: fn()) {
        match self.state {
            POOL_FT8 => push_ft8(unsafe { &mut self.inner.ft8 }, block, on_ft8_wf_ready),
            POOL_OTHER => {
                let arm = core::ptr::addr_of_mut!(self.inner.other).cast::<OtherArm>();
                // SAFETY: borrows only `other.dec`, leaving `other.sstv_rows` disjoint for `write_sstv_row`.
                unsafe { (*core::ptr::addr_of_mut!((*arm).dec)).push(block, found) };
            }
            _ => {}
        }
    }

    /// Writes SSTV row `i & 3` when `POOL_OTHER` is active, touching only `state` and `sstv_rows` (disjoint from `dec`).
    ///
    /// # Safety
    /// `pool` must be valid, and access to `sstv_rows` must be serialised (e.g. inside `critical_section::with`).
    pub unsafe fn write_sstv_row(pool: *const Self, i: usize, px: &[u16; usstv::mode::WIDTH]) {
        if unsafe { core::ptr::addr_of!((*pool).state).read() } == POOL_OTHER {
            let rows = unsafe { (*core::ptr::addr_of!((*pool).inner.other).cast::<OtherArm>()).sstv_rows.get() };
            unsafe { (*rows)[i & 3] = *px };
        }
    }

    /// Reads SSTV row `i & 3` when `POOL_OTHER` is active, or zeros otherwise.
    ///
    /// # Safety
    /// `pool` must be valid, and access to `sstv_rows` must be serialised with [`Self::write_sstv_row`].
    pub unsafe fn read_sstv_row(pool: *const Self, i: u8) -> [u16; usstv::mode::WIDTH] {
        if unsafe { core::ptr::addr_of!((*pool).state).read() } == POOL_OTHER {
            let rows = unsafe { (*core::ptr::addr_of!((*pool).inner.other).cast::<OtherArm>()).sstv_rows.get() };
            unsafe { (*rows)[usize::from(i) & 3] }
        } else {
            [0; usstv::mode::WIDTH]
        }
    }
}

fn apply_ft8(d: &mut Ft8Decoder, cfg: Ft8DspCfg) {
    let reset = d.cfg.mode != cfg.mode
        || d.cfg.band != cfg.band
        || d.cfg.seq != cfg.seq
        || d.cfg.center_hz != cfg.center_hz
        || d.cfg.invert != cfg.invert;
    d.cfg = cfg;
    d.wf_handed = false;
    let rx = &mut *d.rx;
    if reset {
        rx.reset_in_place();
    }
    tune_waterfall(rx, cfg);
}

fn tune_waterfall(rx: &mut crate::ft8rx::WaterfallReceiver, cfg: Ft8DspCfg) {
    rx.set_mode(cfg.mode);
    rx.set_center_hz(cfg.center_hz);
    rx.set_invert_tones(cfg.invert);
}

#[inline(never)]
fn push_ft8(d: &mut Ft8Decoder, block: &[i16], on_wf_ready: fn()) {
    let rx = &mut *d.rx;
    rx.push_24k(block);
    if rx.hops() >= rx.handoff_hops() && !d.wf_handed {
        d.wf_handed = true;
        on_wf_ready();
    }
}

/// A pager message's characters kept: the event log's text field holds 64.
pub const PAGE_TEXT: usize = 64;
/// The largest capcode: POCSAG addresses are 21 bits.
pub const CAPCODE_MAX: u32 = (1 << 21) - 1;

/// A decoded page, small enough to cross from the DSP task to the UI task (DEC-4, DEC-7): 72 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    /// The 21-bit address (capcode).
    pub capcode: u32,
    pub baud: u16,
    /// Function bits, 0-3.
    pub function: u8,
    /// Read as numeric characters (else 7-bit text).
    pub numeric: bool,
    pub len: u8,
    pub text: [u8; PAGE_TEXT],
}

/// 一个 UTF-8 编码的可打印字符，返回写入的字节数。
fn utf8(cp: u16, out: &mut [u8; 4]) -> usize {
    let c = cp as u32;
    if c < 0x80 {
        out[0] = c as u8;
        1
    } else if c < 0x800 {
        out[0] = 0xC0 | (c >> 6) as u8;
        out[1] = 0x80 | (c & 0x3F) as u8;
        2
    } else {
        out[0] = 0xE0 | (c >> 12) as u8;
        out[1] = 0x80 | ((c >> 6) & 0x3F) as u8;
        out[2] = 0x80 | (c & 0x3F) as u8;
        3
    }
}

/// 一对 7 位字节 → 汉字。两种发法都收：直接发区位码（区、位），以及更常见的把 GB2312 内码去掉最高位
/// （每字节减 0x20 就是区位）；字节序两种也试。
fn hanzi(a: u8, b: u8) -> Option<u16> {
    let inner = |x: u8, y: u8| {
        x.checked_sub(0x20).zip(y.checked_sub(0x20)).and_then(|(z, q)| crate::pagerzh::unicode(z, q))
    };
    inner(a, b).or_else(|| crate::pagerzh::unicode(a, b)).or_else(|| inner(b, a)).or_else(|| crate::pagerzh::unicode(b, a))
}

/// 中文寻呼：SO（0x0E）之后每两个 7 位字节一个汉字，SI（0x0F）切回。
/// 解不出至少一个汉字就返回 None，让字母/数字的判定照旧。
fn chinese_page(m: &upocsag::Message) -> Option<Page> {
    let bits = m.bits();
    let mut p = Page { capcode: m.address, baud: m.baud, function: m.function, numeric: false, len: 0, text: [0; PAGE_TEXT] };
    let mut at = 0usize;
    let mut cn = false;
    let mut cjk = 0usize;
    let mut buf = [0u8; 4];
    while at + 7 <= bits {
        let c = m.take(at, 7);
        if c == 0x0E {
            cn = true;
            at += 7;
            continue;
        }
        if c == 0x0F {
            cn = false;
            at += 7;
            continue;
        }
        if cn {
            if at + 14 > bits {
                break;
            }
            let other = m.take(at + 7, 7);
            if let Some(u) = hanzi(c, other) {
                let n = utf8(u, &mut buf);
                if p.len as usize + n <= PAGE_TEXT {
                    p.text[p.len as usize..p.len as usize + n].copy_from_slice(&buf[..n]);
                    p.len += n as u8;
                    cjk += 1;
                }
            }
            at += 14;
        } else {
            if (0x20..0x7F).contains(&c) {
                if (p.len as usize) < PAGE_TEXT {
                    p.text[p.len as usize] = c;
                    p.len += 1;
                }
            } else if c == 0 {
                // 文本末尾的 NUL 填充
                break;
            }
            at += 7;
        }
    }
    while p.len > 0 && p.text[p.len as usize - 1] == b' ' {
        p.len -= 1;
    }
    if cjk > 0 {
        return Some(p);
    }
    // 一句里没有 SO：不少国内台直接发裸 GB2312（见 [`bare_chinese`]）。
    bare_chinese(m)
}

/// 没有 SO 的中文页：整段就是 GB2312 内码去掉最高位，两字节一个汉字。
/// 只认“几乎整段都是汉字对、后面最多跟几个数字”的流；英文页（含空格、整句字母）一律照旧，
/// 免得把一句英文读成两个生僻字。
fn bare_chinese(m: &upocsag::Message) -> Option<Page> {
    let n = m.bits() / 7;
    if n < 2 || n > 96 {
        return None;
    }
    let mut bytes = [0u8; 96];
    let mut len = 0usize;
    for i in 0..n {
        let c = m.take(i * 7, 7);
        if c == 0 || c == 3 || c == 4 {
            break; // 末尾的 NUL / ETX / EOT 填充
        }
        bytes[len] = c;
        len += 1;
    }
    // 偶数长度才成对；含空格的当英文
    if len < 4 || len % 2 != 0 || bytes[..len].contains(&b' ') {
        return None;
    }
    let mut p = Page { capcode: m.address, baud: m.baud, function: m.function, numeric: false, len: 0, text: [0; PAGE_TEXT] };
    let mut buf = [0u8; 4];
    let mut cjk = 0usize;
    let mut at = 0usize;
    while at + 1 < len {
        // 两个都是数字：中文后面的编号，不再配对（0x31 0x32 会凑成一个字）
        if bytes[at].is_ascii_digit() && bytes[at + 1].is_ascii_digit() {
            break;
        }
        match hanzi(bytes[at], bytes[at + 1]) {
            Some(u) => {
                let k = utf8(u, &mut buf);
                if p.len as usize + k > PAGE_TEXT {
                    break;
                }
                p.text[p.len as usize..p.len as usize + k].copy_from_slice(&buf[..k]);
                p.len += k as u8;
                cjk += 1;
                at += 2;
            }
            None => break,
        }
    }
    // 剩下的尾巴只认可打印 ASCII（中文后面的数字/编号）
    while at < len {
        let c = bytes[at];
        if !(0x20..0x7F).contains(&c) {
            break;
        }
        if (p.len as usize) < PAGE_TEXT {
            p.text[p.len as usize] = c;
            p.len += 1;
        }
        at += 1;
    }
    while p.len > 0 && p.text[p.len as usize - 1] == b' ' {
        p.len -= 1;
    }
    // 至少两个汉字，且汉字要占去大半（4 个字符 = 2 个汉字就够；"TEST" 这种也会命中，
    // 但寻呼台的中文页远比四个字母的英文页常见，宁可显示汉字）
    (cjk >= 2 && cjk * 2 * 2 >= len).then_some(p)
}

impl Page {
    /// A message's text, read the way it most likely is (DEC-4.1): as 7-bit characters when nine in ten of them are
    /// printable (the padding senders end with, NUL, ETX and EOT, left out), else as numeric digits. Function 0 is
    /// numeric by convention, so there a clean digit reading (digits, space, '-' and '.' only) still wins; but many
    /// networks send text on function 0 too (fire and CAD pages, the sigid test pages), and going by the function
    /// bits alone showed those as digits and U, [ and ]. A tone-only page has no text.
    pub fn from(m: &upocsag::Message) -> Page {
        // 中文寻呼：7 位 ASCII 里的 SO（0x0E）切到 14 位汉字（区位码 7+7 位），SI（0x0F）切回；
        // 没有 SO 的裸 GB2312 也认（[`bare_chinese`]）。function 0 按惯例是数字页：数字读得干净时
        // 不当中文，免得把一串纯数字解成两个生僻字。
        let digits_clean = m.function == 0
            && m.numeric().filter(|&c| c != b' ').all(|c| c.is_ascii_digit() || c == b'-' || c == b'.');
        if digits_clean && !m.alpha().any(|c| c == 0x0E) {
            // 数字页
        } else if let Some(p) = chinese_page(m) {
            return p;
        }
        let mut p = Page { capcode: m.address, baud: m.baud, function: m.function, numeric: false, len: 0, text: [0; PAGE_TEXT] };
        let (mut n, mut ok, mut pad) = (0usize, 0usize, 0usize);
        for c in m.alpha() {
            n += 1;
            let printable = (0x20..0x7F).contains(&c);
            ok += printable as usize;
            pad = if matches!(c, 0 | 3 | 4) { pad + 1 } else { 0 };
        }
        let n = n - pad.min(n); // the trailing padding isn't the message
        let digits = m.numeric().filter(|&c| c != b' ').all(|c| c.is_ascii_digit() || c == b'-' || c == b'.');
        let text = n > 0 && ok * 10 >= n * 9;
        let mut put = |c: u8| {
            if (p.len as usize) < PAGE_TEXT {
                p.text[p.len as usize] = c;
                p.len += 1;
            }
        };
        // function 0 is numeric by convention: text only when the digits aren't clean; the others text first
        if text && (m.function != 0 || !digits) {
            m.alpha().filter(|c| (0x20..0x7F).contains(c)).for_each(&mut put);
        } else {
            p.numeric = true;
            m.numeric().for_each(&mut put);
        }
        while p.len > 0 && p.text[p.len as usize - 1] == b' ' {
            p.len -= 1; // numeric pages end padded with spaces
        }
        p
    }

    pub fn text(&self) -> &[u8] {
        &self.text[..self.len as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page through the codec and back, as both kinds.
    #[test]
    fn page_text() {
        extern crate std;
        use std::vec::Vec;
        for (function, content, want, numeric) in [
            (3, upocsag::encode::Content::Alpha(b"STN 4 RESPOND HWY 417"), &b"STN 4 RESPOND HWY 417"[..], false),
            (0, upocsag::encode::Content::Numeric(b"5551234"), &b"5551234"[..], true),
            (0, upocsag::encode::Content::Numeric(b"0151-234.56"), &b"0151-234.56"[..], true),
            // DEC-4.1: text on function 0, as fire and CAD networks send it
            (0, upocsag::encode::Content::Alpha(b"STN 4 RESPOND HWY 417"), &b"STN 4 RESPOND HWY 417"[..], false),
            (0, upocsag::encode::Content::Alpha(b"THE QUICK BROWN FOX\x04\0\0"), &b"THE QUICK BROWN FOX"[..], false),
            // a short text page on function 3 stays text even where its digit reading would be clean
            (3, upocsag::encode::Content::Alpha(b"OK"), &b"OK"[..], false),
        ] {
            let mut words = Vec::new();
            upocsag::encode::encode(1_234_567, function, content, |w| words.push(w));
            let mut d: upocsag::decode::Decoder = upocsag::decode::Decoder::new();
            d.baud = 1200;
            let mut got = None;
            for w in words {
                if w == upocsag::SYNC {
                    d.sync(); // a batch starts
                } else {
                    d.word(w, |m| got = Some(Page::from(m)));
                }
            }
            d.end(|m| got = got.or(Some(Page::from(m))));
            let p = got.expect("decoded");
            assert_eq!((p.capcode, p.function, p.baud, p.numeric), (1_234_567, function, 1200, numeric));
            assert_eq!(p.text(), want);
        }
    }

    /// DEC-4.1: the recordings' text pages sent on function 0 (the sigid test page, a CAD fire page) show as text,
    /// as multimon-ng's alpha reading has them, through the same path the radio takes (upocsag's receiver, then
    /// [`Page::from`]). A missing recording is skipped.
    #[test]
    fn recorded_function_0_text_pages_read_as_text() {
        extern crate std;
        use std::vec::Vec;
        for (name, want) in [("sigid_1200", &b"THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG 1234567890"[..]), ("sigid_1200_variant", b"FROM: sducad@fire.ca.gov")] {
            let Some(path) = ferrite_fuzzkit::testdata_file(&std::format!("pocsag/{name}.9600.wav")) else { continue };
            let (samples, rate) = ferrite_fuzzkit::read_wav(&path).expect("a wav");
            let mut rx: upocsag::Receiver = upocsag::Receiver::new(rate);
            let mut pages = Vec::new();
            for x in samples {
                rx.push(x, |m| pages.push(Page::from(m)));
            }
            rx.flush(|m| pages.push(Page::from(m)));
            let p = pages.iter().find(|p| p.function == 0 && p.len > 0).unwrap_or_else(|| panic!("{name}: a function 0 page"));
            assert!(!p.numeric && p.text().starts_with(want), "{name}: {:?}", std::string::String::from_utf8_lossy(p.text()));
        }
    }

    #[test]
    fn slot_size() {
        let dec = core::mem::size_of::<Decoder>();
        let pool = core::mem::size_of::<DecoderPool>();
        std::println!("decoder: {dec} B, pool: {pool} B");
        assert!(dec <= 10 * 1024);
        assert!(pool <= BUDGET);
    }

    /// ferrite#73: Off → FT8 → AFSK → Off, in place, with no 13 KiB temporary.
    #[test]
    fn ft8_switches_in_place() {
        use crate::msg::{DecoderKind, Ft8DspCfg, Ft8Mode};
        fn noop_wf() {}

        let mut pool = DecoderPool::new();
        let wide = Ft8DspCfg { mode: Ft8Mode::Wide, band: 2, center_hz: 1_500, invert: true, seq: 1 };
        pool.set_ft8(wide);
        assert!(pool.is_ft8());
        assert_eq!(pool.claim(), Claim::None);
        pool.push(&[0i16; 192], |_| {}, noop_wf);
        let (wf, handed) = pool.ft8_waterfall_mut().expect("wide waterfall");
        assert_eq!(wf.hops(), 0);
        assert!(!*handed);
        pool.push(&[0i16; 4_000], |_| {}, noop_wf);
        assert!(pool.ft8_waterfall_mut().expect("wide").0.hops() > 0);
        pool.set_ft8(Ft8DspCfg { center_hz: 800, seq: 2, ..wide });
        assert_eq!(pool.ft8_waterfall_mut().expect("wide").0.hops(), 0, "a new centre clears the waterfall");
        pool.set(Claim::None, DecoderKind::Afsk);
        assert!(!pool.is_ft8());
        pool.push(&[0i16; 32], |_| {}, noop_wf);
        pool.set(Claim::None, DecoderKind::Off);
        assert_eq!(pool.claim(), Claim::None);
    }

    /// The other slots: Off takes audio and does nothing; DSC and AFSK decode nothing from silence.
    #[test]
    fn other_slots_on_silence() {
        let mut hits = 0;
        for mut d in [Decoder::Off, Decoder::dsc(), Decoder::afsk()] {
            d.push(&[0; 2400], |_| hits += 1);
        }
        assert_eq!(hits, 0);
    }

    /// 中文寻呼：SO 之后 7+7 位的区位码（伟 = 46 区 16 位），SI 回到字母。
    #[test]
    fn chinese_page_so_si() {
        extern crate std;
        use std::vec::Vec;
        let text = [0x0E, 46, 16, 0x0F, b'O', b'K'];
        let mut words = Vec::new();
        upocsag::encode::encode(1_234_567, 3, upocsag::encode::Content::Alpha(&text), |w| words.push(w));
        let mut d: upocsag::decode::Decoder = upocsag::decode::Decoder::new();
        d.baud = 1200;
        let mut got = None;
        for w in words {
            if w == upocsag::SYNC {
                d.sync();
            } else {
                d.word(w, |m| got = got.or(Some(Page::from(m))));
            }
        }
        d.end(|m| got = got.or(Some(Page::from(m))));
        let p = got.expect("decoded");
        assert!(!p.numeric);
        assert_eq!(p.text(), "伟OK".as_bytes());
    }

    /// 实机（2026-12-05）：Bintek 台发“重庆”，流里没有 SO，四个 7 位字符就是 GB2312 内码去掉最高位
    /// （D6 D8 C7 EC → 56 58 47 6C）；以前按 ASCII 显示成 "VXGL"。裸 GB2312 和 SO 起始的内码式都要解出。
    #[test]
    fn chinese_bare_gb2312() {
        extern crate std;
        use std::vec::Vec;
        let decode = |text: &[u8]| {
            let mut words = Vec::new();
            upocsag::encode::encode(771_771, 3, upocsag::encode::Content::Alpha(text), |w| words.push(w));
            let mut d: upocsag::decode::Decoder = upocsag::decode::Decoder::new();
            d.baud = 1200;
            let mut got = None;
            for w in words {
                if w == upocsag::SYNC {
                    d.sync();
                } else {
                    d.word(w, |m| got = got.or(Some(Page::from(m))));
                }
            }
            d.end(|m| got = got.or(Some(Page::from(m))));
            got.expect("decoded")
        };
        // GB2312 “重庆” = D6D8 C7EC，去掉最高位
        let bare = decode(&[0x56, 0x58, 0x47, 0x6C]);
        assert!(!bare.numeric);
        assert_eq!(bare.text(), "重庆".as_bytes());
        // 带 SO 的内码式（同一对字节）
        let so = decode(&[0x0E, 0x56, 0x58, 0x47, 0x6C]);
        assert_eq!(so.text(), "重庆".as_bytes());
        // 中文后面跟数字
        let mixed = decode(&[0x56, 0x58, 0x47, 0x6C, b'1', b'2']);
        assert_eq!(mixed.text(), "重庆12".as_bytes());
        // 英文页（有空格）保持原文
        let en = decode(b"STN 4 RESPOND");
        assert_eq!(en.text(), b"STN 4 RESPOND");
    }

    /// DEC-4: a text page longer than the event log's field keeps its first [`PAGE_TEXT`] characters.
    #[test]
    fn long_page_cut_to_the_field() {
        extern crate std;
        use std::vec::Vec;
        let text: Vec<u8> = (0..90u8).map(|i| b'A' + i % 26).collect();
        let mut words = Vec::new();
        upocsag::encode::encode(42, 3, upocsag::encode::Content::Alpha(&text), |w| words.push(w));
        let mut d: upocsag::decode::Decoder = upocsag::decode::Decoder::new();
        d.baud = 1200;
        let mut got = None;
        for w in words {
            if w == upocsag::SYNC {
                d.sync();
            } else {
                d.word(w, |m| got = Some(Page::from(m)));
            }
        }
        d.end(|m| got = got.or(Some(Page::from(m))));
        let p = got.expect("decoded");
        assert!(!p.numeric);
        assert_eq!(p.text(), &text[..PAGE_TEXT]);
    }
}
