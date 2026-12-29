//! Transmitting (manual chapter 15): the checks at PTT (TX-1 to TX-5, TX-20, TX-35), the Transmit screen
//! (TX-12, TX-22, TX-30; Transmit mock-up), the refused screen with its fix (TX-20; TxRefused mock-up) and the
//! emergency-frequency prompt (TX-3).
//!
//! PTT goes home first (KEY-7) and runs the checks the UI can make: the crossband repeater (XB-14), the build,
//! the battery cut-off, the region's bands or Extend TX, busy lockout, the emergency frequencies. The Radio
//! task checks again when it keys (TX-17) and any refusal of its own comes back in `LiveAll::tx`.

use super::activity::{mmss, txt};
use super::nav::Dest;
use super::parts::{self, wrap};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::slot::{band_label, mode_chip, tone_text, Item};
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, RadioCmd, SLOTS};
use ferrite_core::txplan::{self, Refusal};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// TX-30.2: the timeout bar turns to its warning colour this long before the timeout (the pre-alert is the bar,
/// decision 249); the timeout itself is 0 8 1 (`Settings::tx_timeout_s`).
pub const PREALERT_S: u32 = 10;
/// The emergency prompt waits this long for the second PTT (TX-3).
pub const EMERGENCY_MS: u32 = 5000;
/// "HF": the slot number HF mode transmits as.
pub const HF_SLOT: u8 = 3;

/// The frequency a slot transmits on: the offset applied unless reversed (TX-6 checks this one).
pub fn tx_freq(app: &App, slot: u8) -> Freq10 {
    if slot == HF_SLOT {
        return app.set.hf.freq;
    }
    app.tuned_cfg(slot).tx_of(app.tuned_freq(slot)) // the APRS frequency on the APRS slot (APRS-20)
}

/// Why this slot can't transmit now, by the checks the UI can make. An automatic transmission (a beacon, KISS)
/// is also refused while the crossband repeater runs; a person's PTT isn't ([`ptt_refusal`], XB-14).
pub fn refusal(app: &App, slot: u8) -> Option<Refusal> {
    if app.radio.mode == super::activity::Mode::Xb {
        return Some(Refusal::Crossband);
    }
    ptt_refusal(app, slot)
}

/// [`refusal`] for PTT: the same checks, but a running crossband repeater doesn't refuse it.
pub fn ptt_refusal(app: &App, slot: u8) -> Option<Refusal> {
    if app.radio.keyed.is_some() {
        return Some(Refusal::InProgress);
    }
    if !app.radio.tx_built {
        return Some(Refusal::RxOnlyBuild);
    }
    if app.radio.batt_cut {
        return Some(Refusal::Battery);
    }
    if let Some(r) = tx_block(app, slot) {
        return Some(r);
    }
    // TX-21: busy lockout, on or off as nicFW: refuse while the squelch is open.
    if slot < SLOTS as u8 && app.rx_mask & 1 << slot != 0 && app.tuned_cfg(slot).busy != 0 {
        return Some(Refusal::Busy);
    }
    None
}

/// [`ptt_refusal`] for a person's key-up (PTT, the dialer, VOX, a remote key-up): a data key-up under way (an SSTV
/// picture, an APRS frame) refuses it too, here, before anything is sent (TX-24.2, SSTV-5.6): the Radio task's own
/// refusal was answered with an unkey, which cut the picture and left the SSTV screen stuck on "Sending". The
/// automatic transmissions wait for it instead (`App::tx_busy`).
fn key_refusal(app: &App, slot: u8) -> Option<Refusal> {
    if app.radio.data_keyed {
        return Some(Refusal::InProgress);
    }
    // TX-52: with Console connected over the cable, only a remote key-up (the link's own PTT) transmits, or any
    // key-up with Dry TX on (the PA held at 0, the bench's setting).
    if app.cable_link && app.remote.is_none() && !app.dry_tx() {
        return Some(Refusal::Cable);
    }
    ptt_refusal(app, slot)
}

/// PTT down for a slot (KEY-7): home first, then refuse, prompt (emergency) or key.
pub fn ptt(app: &mut App, slot: u8) {
    if app.qmenu.is_some() || app.remote_tx_refused() {
        return; // HOME-17 (safety): never while the quick menu is up (its PTTs never get here: the last check)
    }
    if app.radio.mode != super::activity::Mode::Xb {
        app.go_home();
    } // XB-14: while the repeater runs, PTT transmits on its own slot and the repeater carries on after
    if slot < SLOTS as u8 && app.off_refuse(slot) {
        return; // HOME-15.4: an off slot is turned on first (\*)
    }
    if let Some(r) = key_refusal(app, slot) {
        return refuse(app, slot, r);
    }
    let emergency = txplan::emergency(tx_freq(app, slot));
    if emergency || app.aprs_voice_gate(slot) {
        // TX-3, APRS-21.3: the second PTT within 5 s transmits.
        app.radio.t0 = app.now.wrapping_add(EMERGENCY_MS);
        app.screen = Screen::Emergency(Emergency { slot, aprs: !emergency });
        return;
    }
    key(app, slot);
}

/// The dialer's Send (DTMF-1): the transmit checks, then the sequence to the Radio task, keyed like PTT; the
/// Radio task waits the first digit delay, sends each digit (DTMF-3) and says so, and the Transmit screen unkeys.
/// Not on an emergency frequency (its second-PTT prompt is for a person talking). True when it keyed.
pub fn dial(app: &mut App, slot: u8, keys: &[u8]) -> bool {
    if app.remote_tx_refused() {
        return false; // LINK-19: the dialer's Send from a remote key
    }
    if let Some(r) = key_refusal(app, slot) {
        refuse(app, slot, r);
        return false;
    }
    if txplan::emergency(tx_freq(app, slot)) {
        app.show_toast(b"No DTMF", b"emergency frequency", false);
        return false;
    }
    let n = keys.len().min(16);
    for chunk in 0..n.div_ceil(5) as u8 {
        let mut k = [0u8; 5];
        for (j, b) in k.iter_mut().enumerate() {
            *b = keys.get(chunk as usize * 5 + j).copied().filter(|_| chunk as usize * 5 + j < n).unwrap_or(0);
        }
        app.out.push(RadioCmd::DtmfSeq { chunk, keys: k });
    }
    key(app, slot);
    if app.radio.keyed != Some(slot) {
        return false;
    }
    app.out.push(RadioCmd::DtmfSend { len: n as u8 });
    if let Screen::Transmit(t) = &mut app.screen {
        t.dial = true;
    }
    true
}

/// Key up (after the checks): the Transmit screen over where it was.
pub fn key(app: &mut App, slot: u8) {
    key_as(app, slot, false);
}

/// [`key`], saying whether a person's second PTT on the emergency prompt confirmed it (TX-3): the Radio task
/// refuses an emergency frequency without it (TX-35, TX audit F11).
fn key_as(app: &mut App, slot: u8, confirmed: bool) {
    // HOME-17 (safety): nothing keys while the quick menu is up. Its PTTs never get this far and the side
    // connector's closes it first; this is the last check before the one key-up command.
    if app.qmenu.is_some() {
        return;
    }
    // LINK-19 (safety): nothing a remote key does keys the transmitter; the last check before the key-up too.
    if app.remote_tx_refused() {
        return;
    }
    if slot < SLOTS as u8 && app.off_refuse(slot) {
        return; // HOME-15.4: VOX, the dialer and a remote key-up too
    }
    if let Some(r) = key_refusal(app, slot) {
        return refuse(app, slot, r);
    }
    app.radio.keyed = Some(slot);
    app.last_heard = Some((slot, app.now)); // Orjux: 一发射就把橙点挪到这个槽（主页的“最后通联”点）
    app.radio.refusals_at_key = app.radio.refusals_seen; // TX-50: only a refusal after this one ends it
    app.reconcile_mode(); // MODE-1: a mode that doesn't run keyed stops before the key-up (BCR-16, SCOPE-12)
    app.radio.t0 = app.now;
    let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
    app.out.push(RadioCmd::TxPlan { tx: tx_freq(app, slot), region, extend: app.set.extend_tx, confirmed });
    app.out.push(RadioCmd::Transmit { slot, on: true });
    // Orjux beta5：人的语音 PTT 也进主发射页（首页卡的红框/写 TX 太多人看不见）。
    // 遥控、DTMF、数据发射同样走这里；数据发射（APRS/SSTV）不走 key_as，仍留在自己的页。
    app.open(Dest::Transmit);
    if let Screen::Transmit(t) = &mut app.screen {
        t.slot = slot;
    }
}

/// The refused screen (TX-20) and the refusal beep (SND-4), over the screen BACK returns to: a PTT's refusal and
/// a remote key-up's alike (LINK-20.3).
pub fn refuse(app: &mut App, slot: u8, why: Refusal) {
    // SSTV-5.6: a PTT refused while a data transmission (an SSTV picture, an APRS frame) is under way doesn't beep:
    // DAC1 is playing it. The screen still says why.
    if !(why == Refusal::InProgress && app.radio.data_keyed) {
        app.beep_refused();
    }
    app.open(Dest::TxRefused);
    app.screen = Screen::TxRefused(TxRefused { why, slot });
}

/// TX-35: an automatic transmission (beacon, KISS frame, VOX, remote KEY) on this slot may go, or is refused
/// with a toast saying why. Only a person pressing PTT twice transmits on an emergency frequency.
pub fn auto_tx(app: &mut App, slot: u8, what: &[u8]) -> bool {
    let f = tx_freq(app, slot);
    let why: &[u8] = if txplan::emergency(f) {
        b"emergency frequency"
    } else if app.set.callsign.as_bytes().is_empty() {
        b"no callsign set"
    } else if app.set.callsign.as_bytes().split(|&c| c == b'-').next().map_or(0, <[u8]>::len) > AX25_CALL && what != b"KISS" && what != b"SSTV" {
        // SETUP-13: AX.25 carries 6; KISS frames carry the client's own addresses; SSTV draws it, any length. An
        // SSID typed into the callsign isn't counted: 0 5 5 1's replaces it (APRS-30).
        b"callsign over 6"
    } else if let Some(r) = refusal(app, slot) {
        short(r).as_bytes()
    } else {
        app.last_heard = Some((slot, app.now)); // Orjux: 自动/数据发射也算，橙点跟着走
        return true;
    };
    not_sent(app, what, why);
    false
}

/// SETUP-13: an AX.25 address holds 6 characters of callsign (the SSID apart).
pub const AX25_CALL: usize = 6;

/// APRS-7, APRS-20: a data transmission on `slot` (the APRS task's frame): an automatic one's checks (TX-35,
/// [`auto_tx`]), then the plan and the data key-up at `power` (0 5 6 3). No screen opens (the card shows it).
/// True when it was asked for; the Radio task may still refuse ([`ferrite_core::msg::TxLive`]), and the caller
/// unkeys with [`data_unkey`] once the frame is out.
pub fn data_key(app: &mut App, slot: u8, power: u8, what: &[u8]) -> bool {
    // APRS-10.1: a data frame keys only while APRS mode, KISS or beacons hold C, so it goes on the APRS frequency,
    // never on C's own channel given back meanwhile (refused quietly: the frame was dropped as it was let go).
    // TX-51 (HF-6, SCOPE-13, SAT-14): none while HF mode, the scope, the counter, tone search or the satellite
    // screen runs (refused quietly: the APRS task holds its frames until the mode ends).
    if (slot == crate::aprs::APRS_SLOT && !app.aprs_c()) || app.auto_tx_paused() {
        return false;
    }
    if app.remote_tx_refused() || !auto_tx(app, slot, what) {
        return false;
    }
    data_begin(app);
    let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
    app.out.push(RadioCmd::TxPlan { tx: tx_freq(app, slot), region, extend: app.set.extend_tx, confirmed: false });
    // Orjux 0.9.16-beta21: APRS/KISS 数据发射不再打开监听喇叭。和 BB 机寻呼同理（见 `page_key` 的 sound:false）：
    // PA 发射时再叠加连续 FSK 音频功放（约 1 秒 1200/2200 Hz 满幅）会让电池瞬间下沉，弱电池/高功率档直接
    // 欠压复位（诊断日志表现为 BOOT resetRaw=0x03 POR+PIN，无 fault/WDT）。数据仍然正常发出。
    app.out.push(RadioCmd::TransmitData { slot, power, on: true, sound: false });
    true
}

/// SSTV-5.2: a picture's data transmission on `slot`, any slot (no APRS gate): the automatic transmission's checks
/// (TX-35), then the plan and the data key-up at `power`. Unkey with [`data_unkey`].
pub fn sstv_key(app: &mut App, slot: u8, power: u8) -> bool {
    if app.remote_tx_refused() || !auto_tx(app, slot, b"SSTV") {
        return false;
    }
    data_begin(app); // TX-24.1: the broadcast stops first
    let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
    app.out.push(RadioCmd::TxPlan { tx: tx_freq(app, slot), region, extend: app.set.extend_tx, confirmed: false });
    app.out.push(RadioCmd::TransmitData { slot, power, on: true, sound: true });
    true
}

/// Orjux (Dec 12 2026): a pager page's data transmission on `slot`, as [`sstv_key`]'s, with the automatic
/// transmission's checks said in Chinese: the refusal is the toast "BB 机未发射: 未设置呼号".
pub fn page_key(app: &mut App, slot: u8, power: u8) -> bool {
    if app.remote_tx_refused() {
        return false;
    }
    let f = tx_freq(app, slot);
    let why: &str = if txplan::emergency(f) {
        "应急频点"
    } else if app.set.callsign.as_bytes().is_empty() {
        "未设置呼号"
    } else if let Some(r) = refusal(app, slot) {
        short(r)
    } else {
        data_begin(app); // TX-24.1: the broadcast stops first
        let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
        app.out.push(RadioCmd::TxPlan { tx: f, region, extend: tx_extend(app, slot), confirmed: false });
        app.out.push(RadioCmd::TransmitData { slot, power, on: true, sound: false });
        return true;
    };
    app.show_toast("BB 机未发射".as_bytes(), why.as_bytes(), false);
    false
}

/// An automatic transmission refused or that couldn't be built, in a toast (TX-35): "Beacon not sent: no position".
/// Where the reason doesn't fit after that head, the head is the transmission alone ("Beacon: outside the band
/// plan"), then "Not sent:" ("Query reply" is long); the reason is cut to the line only if it fits after none of
/// them (WFM's after some: never an automatic transmission's slot but SSTV's, which fits).
#[inline(never)]
pub fn not_sent(app: &mut App, what: &[u8], why: &[u8]) {
    use ferrite_ui::widgets as w;
    let mut h = Buf::<24>::new();
    for i in 0..3 {
        h.clear();
        match i {
            0 => {
                h.push(what);
                h.push(b" not sent:");
            }
            1 => {
                h.push(what);
                h.push(b":");
            }
            _ => h.push(b"Not sent:"),
        }
        if h.as_bytes().len() <= 20 && w::toast_fits(h.as_bytes(), why, false) {
            break;
        }
    }
    app.show_toast(h.as_bytes(), w::fit(why, &ferrite_ui::assets::UI_12, w::toast_room(h.as_bytes(), false)), false);
}

/// TX-50: the Radio task's answer to a data key-up asked for when its refusal count was `at_key`: the refusal,
/// once the count has moved (a refusal from before isn't this one's), else None (keyed, or no answer yet).
pub fn data_refused(tx: &ferrite_core::msg::TxLive, at_key: u8) -> Option<Refusal> {
    tx.refused.filter(|_| tx.refusals != at_key)
}

/// The data transmission's end (after [`data_key`]).
pub fn data_unkey(app: &mut App, slot: u8) {
    app.out.push(RadioCmd::TransmitData { slot, power: 0, on: false, sound: false });
    app.radio.data_keyed = false;
    app.reconcile_mode(); // TX-24.1: the broadcast back
}

/// TX-24.1: before a data key-up (APRS, SSTV), the broadcast stops as it does before PTT's: the Radio task refuses
/// any key-up while it plays (TX-24), and a data key-up has no screen to say so. [`data_unkey`] starts it again.
pub fn data_begin(app: &mut App) {
    app.radio.data_keyed = true;
    app.reconcile_mode();
}

/// A refusal in a few words (toasts).  Chinese in the source: these are read in a toast or under the dialog's
/// heading, where a literal that missed the live table used to come out in English (0.9.9, Dec 1 2026).
pub fn short(r: Refusal) -> &'static str {
    match r {
        Refusal::OutOfBand => "超出频段规划",
        Refusal::NotCalibrated => "该频点超出校准窗口",
        Refusal::RxOnlyChannel => "此频道仅接收",
        Refusal::Busy => "频道忙",
        Refusal::Battery => "电量过低",
        Refusal::Locked => "发射已锁定",
        Refusal::InProgress => "正在发射",
        Refusal::NoCallsign => "未设置呼号",
        Refusal::RxOnlyBuild => "纯接收固件",
        Refusal::ReceiveOnlyHere => "此频段仅接收",
        Refusal::Crossband => "跨段中继运行中",
        Refusal::RelayMismatch => "缺 HF 继电器",
        Refusal::AmRxOnly => "AM 不能发射",
        Refusal::WfmRxOnly => "WFM 仅接收",
        Refusal::Emergency => "应急频点：双击 PTT",
        Refusal::ReleasePtt => "请先松开 PTT",
        Refusal::PttAtBoot => "开机时 PTT 被按住",
        Refusal::Hot => "发射机过热",
        Refusal::Broadcast => "广播还在播放",
        Refusal::Cable => "写频线已连接",    }
}

/// The screen and menu path that fix a refusal (TX-20), if one does.
/// The paths are the ones the screen shows: the eight home cells, so group 8 (发射) reads 7 and group 9 (系统) 8
/// (`groups::ui_no`; the internal numbers 8 and 9 are not what a user counts — owner, Dec 5, 2026).
pub(crate) fn fix(app: &App, r: Refusal) -> Option<(&'static str, &'static str, Dest)> {
    match r {
        Refusal::OutOfBand if app.set.region().is_none() => Some(("MENU 0 8 4", "区域", Dest::Group(9))),
        Refusal::OutOfBand => Some(("MENU 0 8 10 3", "扩展发射", Dest::Sub(8, 10))), // TX-10: the row itself, not 0 7 8
        Refusal::NotCalibrated => None, // 校准页只读：出厂校准窗口不能在这里改，别把人引过去
        Refusal::RxOnlyChannel => Some(("MENU 8", "信道编辑", Dest::ChannelEdit)),
        Refusal::Busy => Some(("MENU 0 7 7", "忙锁", Dest::Group(8))),
        Refusal::Battery => Some(("MENU 0 0", "状态页", Dest::Status)), // # is the quick help since decision 376
        Refusal::Locked | Refusal::RxOnlyBuild => Some(("MENU 0 8", "关于", Dest::About)),
        Refusal::NoCallsign => Some(("MENU 0 8 6 1", "呼号", Dest::Text(super::text::TextFor::Callsign))),
        Refusal::RelayMismatch => Some(("MENU 5", "差频", Dest::Value(Item::Offset))),
        Refusal::AmRxOnly | Refusal::WfmRxOnly => Some(("MENU 3", "模式", Dest::Value(Item::Mode))),
        Refusal::InProgress
        | Refusal::ReceiveOnlyHere
        | Refusal::Crossband
        | Refusal::Emergency
        | Refusal::ReleasePtt
        | Refusal::PttAtBoot
        | Refusal::Hot
        | Refusal::Broadcast
        | Refusal::Cable => None,
    }
}

// ---- Transmit ----

/// TX-48: the Transmit screen's note while the PA drive is held at 0.
pub const DRY_NOTE: &[u8] = b"Dry TX: no RF";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Transmit {
    /// The slot keyed (3 = HF mode).
    pub slot: u8,
    /// A dialled sequence is being sent (DTMF-1): the transmission ends by itself when the Radio task has sent it.
    pub dial: bool,
}

/// HOME-4.2: why PTT can never transmit on this slot where it is now, whatever happens meanwhile: a receive-only
/// build or channel, AM, outside the band plan or the calibration, the relay. The checks in
/// [`ptt_refusal`] that pass with time (busy, battery, cooling, keyed elsewhere) aren't these.
/// Orjux: BB 机（POCSAG）实验常用寻呼频率不在当地业余段规划内；寻呼模式持有的 C 槽发射按“扩展发射”的
/// 硬件范围检查，仍受本机校准窗口与 PA 表约束（Radio task 的 TxPlan 用同一个 extend）。
pub(crate) fn tx_extend(app: &App, slot: u8) -> bool {
    app.set.extend_tx || (slot == crate::aprs::APRS_SLOT && (app.pager_on() || matches!(app.screen, Screen::Pager(_))))
}

pub fn tx_block(app: &App, slot: u8) -> Option<Refusal> {
    if !app.radio.tx_built {
        return Some(Refusal::RxOnlyBuild);
    }
    // CHAN-4 (safety): a receive-only channel never transmits.
    if app.rx_only(slot) {
        return Some(Refusal::RxOnlyChannel);
    }
    // Orjux: AM keys (the envelope is on the PA's APC, not the chip); BCR-33: WFM is broadcast listening, receive only.
    if slot < SLOTS as u8 && app.tuned_cfg(slot).mode == crate::slot::WFM {
        return Some(Refusal::WfmRxOnly); // TX-20.6: says it's broadcast FM, not HF mode's "receive only here"
    }
    if let Err(r) = txplan::check(tx_freq(app, slot), app.set.tx_region(), tx_extend(app, slot)) {
        return Some(r);
    }
    // TX-37: the band relay never switches at key-up. A split (or a VFO retuned under one) whose TX needs the
    // other relay state from RX is refused here, as a backstop to the check when it is set.
    if slot < SLOTS as u8 && !txplan::relay_ok(app.tuned_cfg(slot).rx_of(app.tuned_freq(slot)), tx_freq(app, slot)) {
        return Some(Refusal::RelayMismatch);
    }
    None
}

/// The level name (TX-12): LOW, MID, HIGH; "禁发" where PTT can't transmit (HOME-4.2).
pub fn power_name(app: &App, slot: u8) -> &'static str {
    if tx_block(app, slot).is_some() {
        return "禁发";
    }
    let p = if slot < SLOTS as u8 { app.tuned_cfg(slot).power } else { 0 }; // the APRS power on the APRS slot (APRS-19.1)
    // TX-9: 1.25 m keys Low whatever is chosen, and says so.
    ["LOW", "MID", "HIGH"][ferrite_core::txcal::band_power(tx_freq(app, slot), p) as usize % 3]
}

/// TX-12: the mic meter's segments (10, leaving room at the right for the mic in use, TX-12.4).
const MIC_SEGS: u8 = 10;

impl View for Transmit {
    fn name(self) -> &'static str {
        "发射"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("Transmit.png")
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(b"TX");
    }

    /// TX-22: while keyed, no key does anything (hold BACK still goes home, and PTT up unkeys).
    fn key(self, _: &mut App, _: KeyEvent, _: &impl ChannelStore) {}

    /// While keyed: SIDE2 sends the tone burst for as long as it is held (TONE-13), and the digits, \* and #
    /// send DTMF live for as long as each is held (DTMF-7), with A-D on MENU, ▲, ▼ and BACK (DTMF-11, as nicFW
    /// puts them on its four non-digit keys). The tones themselves are the Radio task's (milestone 4).
    fn raw(self, app: &mut App, key: Option<Key>, _: Option<u8>, down: bool) {
        if app.radio.keyed.is_none() {
            return;
        }
        match key {
            Some(Key::Side(2)) => {
                app.keys.used(Key::Side(2)); // a tone burst, not the counter (KEY-22)
                app.out.push(RadioCmd::ToneBurst { on: down })
            }
            Some(Key::Digit(d)) => app.out.push(RadioCmd::Dtmf { key: b'0' + d, on: down }),
            Some(Key::Star) => app.out.push(RadioCmd::Dtmf { key: b'*', on: down }),
            Some(Key::Hash) => app.out.push(RadioCmd::Dtmf { key: b'#', on: down }),
            Some(Key::Menu) => app.out.push(RadioCmd::Dtmf { key: b'A', on: down }),
            Some(Key::Up) => app.out.push(RadioCmd::Dtmf { key: b'B', on: down }),
            Some(Key::Down) => app.out.push(RadioCmd::Dtmf { key: b'C', on: down }),
            Some(Key::Exit) => app.out.push(RadioCmd::Dtmf { key: b'D', on: down }),
            _ => {}
        }
    }

    fn ptt(self, app: &mut App, down: bool) {
        if !down {
            app.back(); // home, or HF mode it was keyed from
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        // DTMF-1: the dialled digits are out; unkey, back to the dialer.
        if self.dial && app.radio.keyed.is_some() && live.tx.dtmf_sent != app.radio.dtmf_seen {
            app.ptt_released();
            app.back();
            return;
        }
        // The Radio task refused (its own checks: calibration, read-back, battery under load), after this key-up
        // (TX-50: an earlier refusal still in its status isn't this one's); unkeyed all the same, in case it keyed.
        if let Some(r) = live.tx.refused.filter(|_| live.tx.slot == self.slot && app.radio.keyed.is_some() && live.tx.refusals != app.radio.refusals_at_key) {
            app.out.push(RadioCmd::Transmit { slot: self.slot, on: false });
            app.radio.keyed = None;
            app.beep_refused(); // SND-4: the Radio task's refusals beep as the UI's do
            app.screen = Screen::TxRefused(TxRefused { why: r, slot: self.slot });
            return;
        }
        // TX-30: unkey at the timeout; PTT must come up before the next transmission.
        if app.radio.keyed.is_some() && app.now.wrapping_sub(app.radio.t0) >= app.set.tx_timeout_s() * 1000 {
            app.ptt_released();
            app.back();
            app.show_toast(b"TX timeout", b"release PTT", false);
            app.timeout_beep = app.now.wrapping_add(400).max(1); // TX-30.2: a beep once it is off
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let live = cx.live;
        let s = self.slot;
        let hf = s == super::transmit::HF_SLOT;
        let secs = if app.radio.keyed.is_some() { app.now.wrapping_sub(app.radio.t0) / 1000 } else { 0 };
        let remote = app.remote_keyed();
        let f = tx_freq(app, s);
        let rx = if hf { f } else { app.slot(s).cfg().rx_of(app.slot(s).freq()) }; // reverse listens on the TX side
        // 1) The red band on top: who transmits, and for how long.
        let mut clock = Buf::<16>::new();
        mmss(secs, &mut clock);
        if app.dirty(1, Mix::new().h(&clock).h(&remote).get()) {
            lcd.fill(0, 25, 240, 40, RED);
            if hf {
                lcd.text4_rows(12, 58, b"HF", &UI_15B, WHITE, RED, 27, 59);
                lcd.text4_rows(30, 58, "发射".as_bytes(), &UI_15B, WHITE, RED, 27, 59);
            } else {
                lcd.text4_rows(12, 58, &[b'A' + s], &UI_15B, WHITE, RED, 27, 59);
                lcd.text4_rows(30, 58, "发射".as_bytes(), &UI_15B, WHITE, RED, 27, 59);
            }
            if remote {
                lcd.text4_rows(72, 56, "遥控".as_bytes(), &UI_12, WHITE, RED, 44, 58);
            }
            lcd.text4_rows(230 - text4_width(clock.as_bytes(), &UI_15B), 57, clock.as_bytes(), &UI_15B, WHITE, RED, 25 + 8, 25 + 33);
        }
        // 2) Slot, VFO/channel and band; what it listens on.
        let mut head = Buf::<32>::new();
        if hf {
            head.set(b"HF mode");
        } else {
            app.head_text(s, live, cx.store, &mut head);
            let name = app.chan_name(s, live);
            if !name.is_empty() {
                let sl = app.slot(s);
                head.clear();
                crate::slot::chan_num(sl.ch.map_or(0, |c| c.num), &mut head);
                head.push(b" ");
                head.push(name.as_bytes());
            }
        }
        let mut r = Buf::<16>::new();
        r.push(b"RX ");
        r.push(w::freq3(rx).as_bytes());
        if app.dirty(2, Mix::new().h(&head).h(&r).get()) {
            lcd.fill(6, 66, 228, 18, BG);
            if hf {
                lcd.fill(10, 68, 14, 14, SURFACE);
            } else {
                w::badge(lcd, 10, 68, s, true, BG);
            }
            w::field(lcd, 30, 118, 66, 84, 81, w::fit(head.as_bytes(), &UI_12, 116), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            w::field(lcd, 152, 78, 66, 84, 81, r.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Right) });
        }
        // 3) The frequency sent, as large as it goes.
        if app.dirty(3, Mix::new().h(&f).get()) {
            w::freq_centred(lcd, 8, 232, 131, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
        }
        // 4) Mode, the tone sent (red), the power level name (TX-12).
        let (mut m, mut tone) = (Buf::<16>::new(), Buf::<16>::new());
        if hf {
            m.set(super::hf::mode_name(app.set.hf.mode).as_bytes());
        } else {
            let c = app.slot(s).cfg();
            mode_chip(c, &mut m);
            tone_text(c.sent_tone(), &mut tone);
        }
        let pw = power_name(app, s);
        if app.dirty(4, Mix::new().h(&m).h(&tone).h(&pw).get()) {
            lcd.fill(6, 139, 228, 17, BG);
            w::chip_slot(lcd, (10, 40), 139, m.as_bytes(), TEXT, LINE, BG);
            w::chip_slot(lcd, (56, 60), 139, tone.as_bytes(), RED, RED, BG);
            let pwd = text4_width(pw.as_bytes(), &UI_12) + 10;
            w::chip_slot(lcd, (230 - pwd, pwd), 139, pw.as_bytes(), if pw.len() > 4 { AMBER } else { TEXT }, LINE, BG);
        }
        // 5) Mic level (TX-12): how hard you are modulating; amber near full deviation.
        let mine = live.tx.keyed && live.tx.slot == s;
        let mic = if mine { live.tx.mic } else { 0 };
        let src = if mine { live.tx.mic_src } else { ferrite_core::msg::MIC_SRC_NONE };
        if app.dirty(5, Mix::new().h(&mic).h(&src).get()) {
            lcd.fill(6, 160, 228, 21, BG);
            w::field(lcd, 10, 44, 161, 180, 176, "话筒".as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            let lit = ((mic as u32 * MIC_SEGS as u32 + 50) / 100) as u8;
            parts::segs(lcd, 58, 166, MIC_SEGS, lit, 8, 10, 9, if mic >= 90 { AMBER } else { GREEN }, BG);
            let which: &[u8] = match src {
                ferrite_core::msg::MIC_SRC_SPK => "手咪".as_bytes(),
                ferrite_core::msg::MIC_SRC_RADIO => "本机".as_bytes(),
                _ => b"",
            };
            w::field(lcd, 168, 64, 161, 180, 176, which, const { &w::st(&UI_12, TEXT, BG, Align::Right) });
        }
        // 6) Timeout: the bar fills to the limit; amber from the pre-alert (TX-30).
        if app.dirty(6, Mix::new().h(&secs).get()) {
            lcd.fill(6, 185, 228, 21, BG);
            w::field(lcd, 10, 44, 186, 205, 201, "时限".as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            let limit = app.set.tx_timeout_s();
            let c = if secs + PREALERT_S >= limit { AMBER } else { SUB };
            parts::bar(lcd, 58, 193, 96, 6, secs, limit, c, BG);
            let mut b = Buf::<24>::new();
            mmss(secs, &mut b);
            b.push(b" / ");
            mmss(limit, &mut b);
            w::field(lcd, 150, 82, 186, 205, 201, b.as_bytes(), const { &w::st(&UI_12, TEXT, BG, Align::Right) });
        }
        // 7) The battery, with Dry TX said first (TX-48: the PA is at 0, so no load).
        let mv = cx.dev.battery_mv as u32;
        let dry = app.dry_tx();
        if app.dirty(7, Mix::new().h(&mv).h(&dry).get()) {
            lcd.fill(6, 207, 228, 20, BG);
            let mut b = Buf::<32>::new();
            let c = if cx.dev.battery_low { AMBER } else { SUB };
            if dry {
                w::field(lcd, 10, 120, 208, 227, 223, "干发射（PA 关）".as_bytes(), const { &w::st(&UI_12B, AMBER, BG, Align::Left) });
                let _ = uwrite!(b, "{}.{} V", mv / 1000, mv % 1000 / 100);
                w::field(lcd, 160, 70, 208, 227, 223, b.as_bytes(), &w::st(&UI_12, c, BG, Align::Right));
            } else {
                let _ = uwrite!(b, "电池 {}.{} V", mv / 1000, mv % 1000 / 100);
                w::field(lcd, 10, 218, 208, 227, 223, b.as_bytes(), &w::st(&UI_12, c, BG, Align::Left));
            }
        }
        // 8) The other slots, one row each: they pause while a slot transmits (TX-34).
        fn row(app: &App, o: u8) -> Buf<40> {
            let sl = app.slot(o);
            let mut t = Buf::<40>::new();
            t.push(w::freq3(sl.freq()).as_bytes());
            t.push(" \u{b7} ".as_bytes());
            match sl.ch.filter(|_| sl.on_channel()) {
                Some(c) => t.push(c.name()),
                None => t.push(band_label(sl.freq())),
            }
            t
        }
        if !hf {
            let mut key = Mix::new().h(&s).h(&app.watch_mask());
            for o in (0..SLOTS as u8).filter(|&o| o != s) {
                key = key.b(row(app, o).as_bytes());
            }
            if app.dirty(8, key.get()) {
                let mut by = 232;
                for o in (0..SLOTS as u8).filter(|&o| o != s) {
                    ferrite_ui::canvas::banded(lcd, 6, by, 228, 27, BG, |lcd| {
                        lcd.frame_r(6, by, 228, 27, 3, LINE);
                        w::badge(lcd, 12, by + 4, o, false, BG);
                        let t = row(app, o);
                        w::field(lcd, 32, 158, by + 3, by + 23, by + 18, w::fit(t.as_bytes(), &UI_12, 156), const { &w::st(&UI_12, DIM, BG, Align::Left) });
                        let watched = app.watch_mask() & 1 << o != 0;
                        let st: &[u8] = if watched { "暂停".as_bytes() } else { "关闭".as_bytes() };
                        w::field(lcd, 190, 36, by + 3, by + 23, by + 18, st, const { &w::st(&UI_12, DIM, BG, Align::Right) });
                    });
                    by += 31;
                }
            }
        }
    }


    fn hints(self, app: &App) -> Hints {
        if app.remote_keyed() {
            return Hints::new(&[("PTT", "Stop remote")]); // LINK-20: a press on the radio ends it
        }
        Hints::new(&[("PTT", "按住即发，松开停")])
    }
}

const TOP: i32 = 25;
const CARD_H: i32 = 164;
const ROW_H: i32 = 23;
const GAP: i32 = 6;

/// Where slot `o` sits while slot `s` transmits: A, B, C keep their order (HOME-11) and the keyed slot's card
/// grows in its own place. HF mode's card is not a slot, so it goes on top with A, B, C below.
pub(crate) fn place(s: u8, o: u8) -> (i32, i32) {
    let h = |i: u8| if i == s { CARD_H } else { ROW_H };
    if o == HF_SLOT {
        return (TOP, CARD_H);
    }
    let top = if s == HF_SLOT { TOP + CARD_H + GAP } else { TOP };
    (top + (0..o).map(|i| h(i) + GAP).sum::<i32>(), h(o))
}

// ---- Refused ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TxRefused {
    pub why: Refusal,
    pub slot: u8,
}

impl View for TxRefused {
    fn name(self) -> &'static str {
        "Transmit refused"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("TxRefused.png")
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(b"Refused");
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match (e.key, e.press) {
            (Key::Menu, Press::Short) => {
                // The fix replaces this screen: its BACK returns to where the refusal came over.
                match fix(app, self.why) {
                    Some(_) if self.why == Refusal::NoCallsign => {
                        app.back();
                        super::setup::callsign(app); // just the callsign page
                    }
                    Some((_, _, d)) => {
                        app.back();
                        app.open(d);
                    }
                    None => {}
                }
            }
            (Key::Exit, Press::Short) => app.back(),
            _ => {}
        }
    }

    /// PTT again tries again (home first).
    fn ptt(self, app: &mut App, down: bool) {
        if down {
            if self.slot == HF_SLOT {
                app.back();
                return super::hf::transmit(app);
            }
            ptt(app, self.slot);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let f = tx_freq(app, self.slot);
        let mut a = Buf::<96>::new();
        let mut more: &[u8] = b"";
        let fq = w::freq3(f);
        match self.why {
            Refusal::OutOfBand => {
                let b = txplan::nearest(f, app.set.tx_region());
                let _ = uwrite!(a, "{} MHz 超出{}频段规划（", txt(fq.as_bytes()), b.name);
                mhz_text(b.lo, &mut a);
                a.push(b"-");
                mhz_text(b.hi, &mut a);
                a.push("）。".as_bytes());
                more = if app.set.region().is_none() {
                    "未设置区域。设置方法：".as_bytes()
                } else {
                    "要允许本机已校准的全部频段：".as_bytes()
                };
            }
            Refusal::NotCalibrated => {
                let _ = uwrite!(a, "{} MHz 不在本机已校准的任何频段内。", txt(fq.as_bytes()));
                more = "校准数据（只读）：".as_bytes();
            }
            Refusal::RxOnlyChannel => a.set("此频道设为仅接收。".as_bytes()),
            Refusal::Busy => a.set("频道忙锁：该频道正在使用。".as_bytes()),
            Refusal::Battery => {
                a.set("电量低于发射门限。".as_bytes());
                more = "请充电或换电池。当前电量：".as_bytes();
            }
            // CAL-20 (issue #40): which check, so the owner isn't told "就绪" on About and "locked" here
            Refusal::Locked => {
                use ferrite_core::msg::CalState;
                let t = &cx.dev.selftest;
                (a, more) = match (t.mcu_ok, t.cal) {
                    (false, _) => (Buf::from("发射已锁定：MCU 与本机不符。".as_bytes()), "检查项：".as_bytes()),
                    (_, CalState::Blank) => (Buf::from("发射已锁定：校准数据为空白。".as_bytes()), "检查项：".as_bytes()),
                    // CAL-6.1: the sector stands; this band's curves failed a check
                    (_, CalState::Ok) if super::groups::band_locked(t).is_some() => {
                        let mut w = Buf::<40>::new();
                        super::groups::cal_fault_text(t.cal_fault, t.cal_at, &mut w);
                        let mut x = Buf::<96>::new();
                        let _ = uwrite!(x, "此频段发射已锁定：该频段校准未通过检查（{}）。", super::lists::Txt(w.as_bytes()));
                        (x, "其他频段可发射。检查项：".as_bytes())
                    }
                    (_, CalState::Invalid) => {
                        // CAL-20.4: which check, and where
                        let mut w = Buf::<40>::new();
                        super::groups::cal_fault_text(t.cal_fault, t.cal_at, &mut w);
                        let mut x = Buf::<96>::new();
                        let _ = uwrite!(x, "发射已锁定：校准值未通过检查（{}）。", super::lists::Txt(w.as_bytes()));
                        (x, "检查项：".as_bytes())
                    }
                    (_, CalState::CrcMismatch) if t.cal_fault == ferrite_core::msg::CalFault::Unchecked => (
                        Buf::from("发射已锁定：校准数据无法校验（存储未就绪）。".as_bytes()),
                        "请关机再开机。检查项：".as_bytes(),
                    ),
                    (_, CalState::CrcMismatch) => (
                        Buf::from("发射已锁定：校准数据自 Ferrite 首次读取后被改动。".as_bytes()),
                        "关于页按 OK 可使用当前数据（若校验通过）：".as_bytes(),
                    ),
                    _ => (Buf::from("发射已锁定：某项校准或硬件检查未通过。".as_bytes()), "哪项检查未通过：".as_bytes()),
                };
            }
            Refusal::InProgress => a.set("另一个发射正在进行。".as_bytes()),
            Refusal::NoCallsign => {
                a.set("自动发射需要呼号。".as_bytes());
                more = "按 OK 单独设置呼号：".as_bytes();
            }
            Refusal::RxOnlyBuild => {
                a.set("本版 Ferrite 不含发射代码。".as_bytes());
                more = "请刷入带发射的版本。当前版本：".as_bytes();
            }
            Refusal::ReceiveOnlyHere => {
                a.set("此频段仅接收：18 MHz 以下以及 USB、LSB、CW 由 SI4732 负责。".as_bytes());
            }
            Refusal::Crossband => a.set("跨段中继正在运行，在其界面按任意键即可停止。".as_bytes()),
            Refusal::RelayMismatch => {
                a.set("差频发射需要 HF 继电器：当前接收频率下不允许。".as_bytes());
                more = "请让收发都在 64 MHz 的同一侧。".as_bytes();
            }
            Refusal::AmRxOnly => a.set("AM 只能接收：本机没有 AM 调制器。".as_bytes()),
            Refusal::WfmRxOnly => a.set("WFM 是广播调频，只能接收。25 kHz 双向请用 FM，12.5 kHz 用 NFM。".as_bytes()),
            Refusal::Emergency => a.set("应急频点：只有人工连按两次 PTT 才能在此发射。".as_bytes()),
            Refusal::ReleasePtt => a.set("超时已结束上次发射。请松开 PTT 后再按。".as_bytes()),
            Refusal::Broadcast => a.set("按下 PTT 时广播仍在播放。请松开 PTT 后再按。".as_bytes()),
            Refusal::PttAtBoot => a.set("开机时有 PTT 被按住。请松开所有 PTT 后再按。".as_bytes()),
            Refusal::Cable => a.set("写频线已连接：断开前不能发射。(TX-52)".as_bytes()),
            Refusal::Hot => {
                a.set("发射机正在冷却。".as_bytes());
                more = "约几分钟后可再次发射。".as_bytes();
            }
        }
        // Keyed on its text, not only the refusal: the frequency can move while it's up (broadcast FM's station).
        let fx = fix(app, self.why);
        let (path, name) = fx.map_or(("", ""), |(p, n, _)| (p, n));
        if !app.dirty(1, Mix::new().any(&self).b(a.as_bytes()).b(more).b(path.as_bytes()).b(name.as_bytes()).get()) {
            return;
        }
        lcd.fill(0, w::SBAR_H, 240, w::HINT_Y - w::SBAR_H, BG);
        // The dialog sized to its text: title, the reason, what fixes it, the path.
        let n = parts::lines(a.as_bytes(), &UI_12, 204, 4);
        let m = parts::lines(more, &UI_12, 204, 2);
        let fixes = fx.is_some();
        let h = 38 + 17 * n + if m > 0 { 15 * m + 4 } else { 0 } + if fixes { 26 } else { 0 };
        let y = 150 - h / 2;
        parts::dialog(lcd, y, h, "无法发射".as_bytes(), RED);
        wrap(lcd, 19, 204, y + 45, 17, n, a.as_bytes(), &UI_12, TEXT, SURFACE);
        let mut ty = y + 45 + 17 * n + 4;
        if m > 0 {
            wrap(lcd, 19, 204, ty, 15, m, more, &UI_12, SUB, SURFACE);
            ty += 15 * m - 8;
        }
        if fixes {
            let wd = parts::path_chip(lcd, 19, ty, path.as_bytes(), SURFACE);
            lcd.text4_rows(19 + wd + 6, ty + 13, name.as_bytes(), &UI_12, TEXT, SURFACE, ty, ty + 18);
        }
    }

    fn hints(self, app: &App) -> Hints {
        if fix(app, self.why).is_some() {
            Hints::new(&[("OK", "Go there"), ("BACK", "Close")])
        } else {
            Hints::new(&[("BACK", "Close")])
        }
    }
}

/// "430" or "24.89": a band edge in MHz, as short as it goes.
fn mhz_text(f: Freq10, b: &mut Buf<96>) {
    let (m, k) = (f / 100_000, f % 100_000 / 1000);
    let _ = uwrite!(b, "{}", m);
    if k != 0 {
        let _ = uwrite!(b, ".{}{}", k / 10, k % 10);
    }
}

// ---- Emergency prompt ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Emergency {
    pub slot: u8,
    /// APRS-21.3: the APRS frequency's prompt (data only), not an emergency frequency's.
    pub aprs: bool,
}

impl View for Emergency {
    fn name(self) -> &'static str {
        if self.aprs { "APRS frequency" } else { "Emergency frequency" }
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(if self.aprs { b"APRS" as &[u8] } else { b"Distress" }); // 8 or fewer (SBAR-5)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        if (e.key, e.press) == (Key::Exit, Press::Short) {
            app.back();
        }
    }

    /// TX-3: the second PTT within 5 s transmits; the first one's release does nothing. VOX and remote PTT never
    /// confirm it (TX-35, LINK-20): neither is a person pressing PTT.
    fn ptt(self, app: &mut App, down: bool) {
        if down && !app.vox_on && !app.virtual_ptt {
            app.screen = Screen::Home;
            key_as(app, self.slot, true);
        }
    }

    fn tick(self, app: &mut App, _: &LiveAll) {
        if crate::after(app.now, app.radio.t0) {
            app.go_home();
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        let (y, h) = (80, 120);
        let f = tx_freq(app, self.slot);
        if app.dirty(1, Mix::new().h(&f).get()) {
            let mut a = Buf::<64>::new();
            // 文案走 text pack（SPI 的 FTXT），字面量不进 MCU flash；中英对照在 zh.tsv
            let (title, body) = if self.aprs {
                // APRS-21.3: data only while C is the APRS slot.
                (txt!("APRS frequency: data only"), txt!("MHz carries APRS packets; voice blocks them."))
            } else {
                (txt!("Emergency frequency"), txt!("MHz is kept for calls."))
            };
            parts::dialog(lcd, y, h, crate::text::load(title).as_bytes(), AMBER);
            let _ = uwrite!(a, "{} {}", txt(w::freq3(f).as_bytes()), crate::text::load(body).as_str());
            wrap(lcd, 19, 204, y + 45, 17, 2, a.as_bytes(), &UI_12, TEXT, SURFACE);
            let hint = crate::text::load(txt!("PTT again to transmit"));
            w::field(lcd, 19, 204, y + 70, y + 92, y + 86, hint.as_bytes(), const { &w::st(&UI_12B, AMBER, SURFACE, Align::Left) });
        }
        let left = app.radio.t0.wrapping_sub(app.now).min(EMERGENCY_MS);
        let s = left.div_ceil(1000);
        if app.dirty(2, Mix::new().h(&(left / 100)).get()) {
            parts::bar(lcd, 19, y + 100, 170, 6, left, EMERGENCY_MS, AMBER, SURFACE);
            let mut b = Buf::<8>::new();
            let _ = uwrite!(b, "{} s", s);
            w::field(lcd, 192, 30, y + 95, y + 111, y + 107, b.as_bytes(), const { &w::st(&UI_12, SUB, SURFACE, Align::Right) });
        }
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[("PTT", "发射"), ("BACK", "取消")])
    }
}
