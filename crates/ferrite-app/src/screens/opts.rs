//! A screen's own options (MENU-25; D4): hold MENU on the event log, APRS heard, the station, messages, the GPS
//! screens or the band scope. Each list of options is a table of rows: a label and what OK does (a request to
//! the record's owner, the same after a confirm (MENU-23), or a screen). One style for every options page (FM
//! broadcast and HF mode draw theirs the same way): numbered rows, digits jump, "0 Full menu" opens advanced
//! settings, the help box names the page. BACK returns. Screens without options answer hold MENU with a toast
//! ([`crate::screens::View::options`]).

use super::nav::Dest;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use super::contacts::Sel;
use crate::data::Op;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::Row;

/// Whose options.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Of {
    Log,
    Heard,
    Messages,
    Gps,
    Waypoints,
    /// The band scope (SCOPE): its settings list.
    Scope,
    /// The channel browser: show hidden channels (decision 63).
    Channels,
    /// Home's APRS card (APRS-17).
    AprsCard,
    /// Home's pager card (DEC-21).
    PagerCard,
    /// A station's page (APRS-41) and the Contacts screen (APRS-40).
    Station,
    Contacts,
    /// One of our messages selected (APRS-13.1, APRS-13.2): being tried, or ended without an ack.
    MsgSending,
    MsgEnded,
    /// Any other message selected (one to us, or ours acked or rejected): Delete first (APRS-46.1).
    Msg,
    /// Compose (APRS-60): 发送, and the slot's frequency as a QSY in the message.
    Compose,
    /// FT8 settings' 功能: fixed/GPS grid, callsign, manual grid and the records.
    Ft8,
}

impl Of {
    pub fn screen(self) -> Screen {
        Screen::Options(Options { of: self, row: 0, confirm: false })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Simple {
    ReadAll,
    ClearLog,
    MessagesReadAll,
    ClearMessages,
    MarkHere,
    BeaconNow,
    ClearHeard,
}

impl Simple {
    fn op(self) -> Op {
        match self {
            Simple::ReadAll => Op::ReadAll,
            Simple::ClearLog => Op::ClearLog,
            Simple::MessagesReadAll => Op::MessagesReadAll,
            Simple::ClearMessages => Op::ClearMessages,
            Simple::MarkHere => Op::MarkHere,
            Simple::BeaconNow => Op::BeaconNow,
            Simple::ClearHeard => Op::ClearHeard,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    /// A small kind, not the `Op` itself: `Op` is about 96 bytes (it carries drafts and buffers), and each one
    /// in a table was that size in flash (the flash audit's #10, Nov 1).
    Do(Simple),
    /// Asks first (MENU-23).
    Confirm(Simple),
    Open(Dest),
    /// Show hidden channels in the lists, or not (a setting, kept).
    ShowHidden,
    /// A waypoint typed as a grid square (GPS-21): text entry.
    Grid,
    /// The arrival alarm's next radius (GPS-12, 0 6 7): off, 50 m ... 1 km.
    Arrival,
    /// APRS-13.6: message retries, the next of 0 (off) to 4.
    Retries,
    /// On the station, contact or waypoint under the page; true asks first (MENU-23).
    Sel(super::contacts::Sel, bool),
    /// On the message selected under the page: stop sending it (APRS-13.1), or send it again (APRS-13.2).
    MsgStop,
    MsgResend,
    /// On the message selected under the page: delete it, after a confirm (APRS-46.1, MENU-23).
    MsgDelete,
    /// APRS-60: the slot's frequency into the message being written, as "QSY 145.500".
    Qsy,
    /// FT8: pin the current GPS/fix grid as the fixed FT8 grid.
    Ft8FixHere,
    /// FT8: drop the fixed grid and follow GPS again.
    Ft8UseGps,
    /// FT8 records, reached from the FT8 features list.
    Ft8Records,
    /// FT8/FT4: switch the receive mode between FT8 and receive-only FT4.
    Ft8Mode,
    /// DEC-20: C's page decoding on or off, from its card: the way out of Pager mode without the menus.
    PagerDecode,
    /// beta43: APRS 聊天卡片。
    Chat,
}

pub(crate) type Opt = (&'static str, Act, crate::text::Txt);

/// The rows: label, action, help line.
const LOG: [Opt; 3] = [
    ("Mark all read", Act::Do(Simple::ReadAll), txt!("Clears the log's new count")),
    ("清空记录", Act::Confirm(Simple::ClearLog), txt!("All events, unread ones too")),
    ("解码设置", Act::Open(Dest::Group(4)), txt!("Pagers, DTMF, popups, weather")),
];
const MESSAGES: [Opt; 8] = [
    ("Write a message", Act::Open(Dest::Compose), txt!("Recipient, then the text")),
    ("Quick messages", Act::Open(Dest::QuickMessages), txt!("The nine shown on an empty message")),
    ("联系人", Act::Open(Dest::Contacts), txt!("Saved stations and their names")),
    ("Mark all read", Act::Do(Simple::MessagesReadAll), txt!("Clears the unread count")), // APRS-46
    ("删除全部报文", Act::Confirm(Simple::ClearMessages), txt!("收件与已发，含未读")), // APRS-46
    ("APRS 设置", Act::Open(Dest::Group(5)), txt!("Ringer, path, beacons")),
    ("APRS 聊天", Act::Chat, txt!("Messages by station, as chat cards")),
    // APRS-13.6: last, so the message pages' rows (MESSAGES[0..=5]) keep their digits
    ("Message retries", Act::Retries, txt!("Tries after the first, until an ack")),
];
/// APRS-46.1: deletes the message under the page.
const MSG_DELETE: Opt = ("删除报文", Act::MsgDelete, txt!("This one only, either way"));
/// APRS-13.1, APRS-13.2, APRS-46.1: the messages' rows under one of ours that is being tried, or ended without an
/// ack, or under any other message.
const MSG_SENDING: [Opt; 8] = [
    ("Stop sending", Act::MsgStop, txt!("No more tries; it stays, cancelled")),
    MSG_DELETE,
    MESSAGES[0],
    MESSAGES[1],
    MESSAGES[2],
    MESSAGES[3],
    MESSAGES[4],
    MESSAGES[5],
];
const MSG_ENDED: [Opt; 8] = [
    ("Send again", Act::MsgResend, txt!("As a new message, tried afresh")),
    MSG_DELETE,
    MESSAGES[0],
    MESSAGES[1],
    MESSAGES[2],
    MESSAGES[3],
    MESSAGES[4],
    MESSAGES[5],
];
const MSG: [Opt; 7] = [MSG_DELETE, MESSAGES[0], MESSAGES[1], MESSAGES[2], MESSAGES[3], MESSAGES[4], MESSAGES[5]];
/// APRS-60: the compose page's row: its value is the frequency it puts in.
const COMPOSE: [Opt; 1] = [("插入 QSY", Act::Qsy, txt!("Puts your frequency in the message"))];
const GPS: [Opt; 3] = [
    ("Mark here", Act::Do(Simple::MarkHere), txt!("A waypoint at this fix")),
    ("Waypoints", Act::Open(Dest::Waypoints), txt!("Distance and bearing to each")),
    ("GPS 设置", Act::Open(Dest::Group(6)), txt!("On or off, format, units, time zone")),
];
const SCOPE: [Opt; 1] = [("Scope settings", Act::Open(Dest::Sub(3, 1)), txt!("Bars, step, speed, trigger, waterfall"))];
/// APRS-17.7 (decision 257): the one APRS list, the same from the APRS slot (OK or hold MENU on home) and from the
/// heard list (hold MENU). OK on the APRS slot opens it on its "听到的" row (APRS mode, KISS) or its "立即发信标"
/// row (beacons alone hold C); a digit opens a row that opens a screen (MENU-25), so OK 1 reads the messages.
pub(crate) const APRS_ROW_HEARD: u8 = 1;
pub(crate) const APRS_ROW_BEACON_NOW: u8 = 3;
const APRS: [Opt; 8] = [
    ("Messages", Act::Open(Dest::AprsMessages), txt!("Inbox, sent and compose")),
    ("听到的", Act::Open(Dest::AprsHeard), txt!("Stations heard, newest first")),
    ("Sent", Act::Open(Dest::AprsSent), txt!("Your beacons and who repeated them")),
    ("立即发信标", Act::Do(Simple::BeaconNow), txt!("Sends your position once (needs a callsign)")),
    ("Event log", Act::Open(Dest::EventLog), txt!("Everything decoded and logged")),
    ("清空听到列表", Act::Confirm(Simple::ClearHeard), txt!("Stations return when heard")),
    ("APRS 设置", Act::Open(Dest::Group(5)), txt!("Beacon, path, symbol, frequency")),
    // APRS-59: at the end, so the rows before keep their numbers (MENU-6.1)
    ("Traffic", Act::Open(Dest::AprsTraffic), txt!("Every packet heard lately, newest first")),
];
/// DEC-21: the pager list, from C's pager card (OK or hold MENU), opened on Pages.
const PAGER: [Opt; 5] = [
    ("寻呼页", Act::Open(Dest::Pages), txt!("Pages heard, newest first")),
    ("Event log", Act::Open(Dest::EventLog), txt!("Everything decoded and logged")),
    ("Capcode filter", Act::Open(Dest::Text(super::text::TextFor::Capcode)), txt!("Only this capcode; # in it clears")),
    ("Pager settings", Act::Open(Dest::Sub(4, 2)), txt!("Decode, frequency, capcode")),
    // Orjux (Dec 12 2026): the quick way out of Pager mode — C's decode off from its own card, the mode it held
    // (APRS's) back at once. The settings row does the same, further down.
    ("解码", Act::PagerDecode, txt!("关闭或打开 C 槽的寻呼解码")),
];
const CHANNELS: [Opt; 1] = [("Show hidden channels", Act::ShowHidden, txt!("Hidden channels stay reachable by number"))];
const WAYPOINTS: [Opt; 6] = [
    ("Mark here", Act::Do(Simple::MarkHere), txt!("A waypoint at this fix")),
    ("添加网格", Act::Grid, txt!("A waypoint at a square's centre: FN31pr")),
    ("到达警报", Act::Arrival, txt!("Off, 50 m to 1 km from the one you go to")),
    ("Use as fixed position", Act::Sel(Sel::Fixed, false), txt!("This waypoint, used when there's no fix")),
    ("GPS 位置", Act::Open(Dest::GpsPosition), txt!("Fix, satellites, grid square")),
    ("删除", Act::Sel(Sel::Delete, true), txt!("This waypoint only; the rest move up")), // GPS-10.2
];
const STATION: [Opt; 3] = [
    ("报文", Act::Sel(Sel::Message, false), txt!("Write this station a message")),
    ("Save contact", Act::Sel(Sel::Name, false), txt!("Its callsign and a name; renames a saved one")),
    ("Save waypoint", Act::Sel(Sel::Waypoint, false), txt!("Its last position, named with its callsign")),
];
/// FT8 features, from the settings page's fifth row (功能): the quick coordinates and callsign the
/// operator needs before calling CQ, and the records page.
const FT8: [Opt; 6] = [
    ("固定为当前坐标", Act::Ft8FixHere, txt!("把当前 GPS 位置固定成 FT8 格网")),
    ("使用 GPS 坐标", Act::Ft8UseGps, txt!("清除固定格网，重新跟随 GPS")),
    ("设置呼号", Act::Open(Dest::Text(super::text::TextFor::Callsign)), txt!("FT8 与 APRS 共用的呼号")),
    ("手动输入格网", Act::Open(Dest::Text(super::text::TextFor::GridFt8)), txt!("4 位或 6 位梅登黑德格网")),
    ("通联记录", Act::Ft8Records, txt!("已保存的 FT8 通联")),
    ("模式", Act::Ft8Mode, txt!("FT8 / FT4 接收监听切换；FT4 仅接收")),
];
const CONTACTS: [Opt; 3] = [
    ("改名称", Act::Sel(Sel::Name, false), txt!("Up to 12 characters")),
    ("删除", Act::Sel(Sel::Delete, true), txt!("Contact goes; messages stay")),
    ("Station", Act::Sel(Sel::Station, false), txt!("Its page, when it is in the heard list")),
];

pub(crate) fn rows(of: Of) -> &'static [Opt] {
    match of {
        Of::Log => &LOG,
        Of::Heard | Of::AprsCard => &APRS,
        Of::PagerCard => &PAGER,
        Of::Messages => &MESSAGES,
        Of::MsgSending => &MSG_SENDING,
        Of::MsgEnded => &MSG_ENDED,
        Of::Msg => &MSG,
        Of::Compose => &COMPOSE,
        Of::Gps => &GPS,
        Of::Waypoints => &WAYPOINTS,
        Of::Scope => &SCOPE,
        Of::Channels => &CHANNELS,
        Of::Station => &STATION,
        Of::Contacts => &CONTACTS,
        Of::Ft8 => &FT8,
    }
}

/// The page's name, for the help box ("事件记录 MENU").
pub(crate) fn title(of: Of) -> &'static [u8] {
    match of {
        Of::Log => b"Event log",
        Of::Heard => "APRS 听到的".as_bytes(),
        Of::Messages => "APRS 报文".as_bytes(),
        Of::MsgSending | Of::MsgEnded | Of::Msg => "APRS 报文".as_bytes(),
        Of::Compose => "写信".as_bytes(),
        Of::Gps => "GPS 位置".as_bytes(),
        Of::Waypoints => b"Waypoints",
        Of::Scope => b"Scope",
        Of::Channels => "信道".as_bytes(),
        Of::AprsCard => b"APRS slot",
        Of::PagerCard => b"Pager slot",
        Of::Station => b"APRS station",
        Of::Contacts => "联系人".as_bytes(),
        Of::Ft8 => "FT8/FT4 功能".as_bytes(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Options {
    pub of: Of,
    pub row: u8,
    pub confirm: bool,
}

impl View for Options {
    fn name(self) -> &'static str {
        "Options"
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let all = rows(self.of);
        let (label, act, _) = all[self.row as usize % all.len()];
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) if !self.confirm => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            // MENU-25: 0 the full menu; as in the menus (MENU-5) a digit picks its row and opens a row that opens a
            // screen; a row that does something waits for OK.
            (Key::Digit(0), Short) if !self.confirm => app.open(Dest::Advanced),
            (Key::Digit(d), Short) if !self.confirm && (d as usize) <= all.len() => {
                let o = Options { row: d - 1, ..self };
                app.screen = Screen::Options(o);
                if matches!(all[d as usize - 1].1, Act::Open(_)) {
                    o.key(app, KeyEvent { key: Key::Menu, press: Short }, store);
                }
            }
            (Key::Menu, Short) => match act {
                Act::Confirm(_) | Act::Sel(_, true) | Act::MsgDelete if !self.confirm => app.screen = Screen::Options(Options { confirm: true, ..self }),
                Act::Sel(s, _) => {
                    app.back();
                    super::contacts::sel(app, s, store);
                }
                Act::Do(Simple::BeaconNow) => {
                    app.back();
                    beacon_now(app, store);
                }
                Act::Qsy => {
                    app.back();
                    super::msgs::qsy_insert(app, store);
                }
                Act::MsgStop | Act::MsgResend => {
                    app.back();
                    super::msgs::stop_or_resend(app, store, act == Act::MsgStop);
                }
                Act::MsgDelete => {
                    app.back();
                    super::msgs::delete(app, store);
                }
                Act::Chat => {
                    app.back();
                    app.open_screen(Screen::Chat(super::chat::Chat::new()));
                }
                Act::PagerDecode => {
                    let on = !app.set.pocsag_on;
                    app.set_pager(on);
                    app.back();
                    app.show_toast("解码".as_bytes(), if on { "开".as_bytes() } else { "关".as_bytes() }, false);
                }
                Act::Do(k) | Act::Confirm(k) => {
                    let op = k.op();
                    if matches!(op, Op::BeaconNow | Op::Send) && app.remote_tx_refused() {
                        return; // LINK-19: a beacon or message now is a transmission
                    }
                    if let Some(why) = app.kiss_holds_aprs().filter(|_| matches!(op, Op::BeaconNow | Op::Send)) {
                        app.back();
                        return app.show_toast(b"Not sent", why.as_bytes(), false); // KISS-10
                    }
                    app.back();
                    if store.data().request(op) {
                        match op {
                            // the log's: the mail badge counts messages (INBOX-3.1); an emptied log has none new (INBOX-3.2)
                            Op::ReadAll | Op::ClearLog => (app.log_unread, app.pages_unread) = (0, 0), // DEC-22: pages are log entries
                            // INBOX-3.2: each message read takes its log entry with it (INBOX-7.1), as one read does
                            // DEC-22: and the pages among them
                            Op::MessagesReadAll => (app.log_unread, app.inbox, app.pages_unread) = (app.log_unread.saturating_sub(app.badge()), 0, 0),
                            Op::ClearMessages => app.inbox = 0, // APRS-46
                            _ => {}
                        }
                        app.show_toast(label.as_bytes(), b"done", false);
                    } else {
                        let why: &[u8] = match op {
                            Op::BeaconNow if !app.set.callsign.as_bytes().is_empty() => b"callsign over 6", // SETUP-13.1
                            Op::BeaconNow => b"set a callsign first", // APRS-8
                            Op::MarkHere => b"needs a GPS fix",
                            _ => b"not possible now",
                        };
                        app.show_toast(label.as_bytes(), why, false);
                    }
                }
                Act::Open(d) => {
                    app.back();
                    // the heard list's own row from the heard list: back to it, not a second one over it
                    if !(d == Dest::AprsHeard && matches!(app.screen, Screen::Aprs(a) if !a.station)) {
                        // Orjux (Dec 13 2026): a text page opened from a menu starts from its own value, not
                        // from whatever the last text entry left in the buffer.
                        match d {
                            Dest::Text(to) => super::text::open(app, to, store),
                            _ => app.open(d),
                        }
                    }
                }
                Act::Grid => {
                    app.back();
                    super::text::open(app, super::text::TextFor::GridWaypoint, store);
                }
                Act::Arrival => {
                    let n = crate::settings::ARRIVAL_M.len() as u8;
                    app.set.arrival = (app.set.arrival + 1) % n;
                    app.back();
                    let m = crate::settings::ARRIVAL_M[app.set.arrival as usize];
                    let mut v = Buf::<12>::new();
                    match m {
                        0 => v.set(b"off"),
                        1000 => v.set(b"1 km"),
                        _ => {
                            let _ = ufmt::uwrite!(v, "{} m", m);
                        }
                    }
                    app.show_toast("到达警报".as_bytes(), v.as_bytes(), false);
                }
                Act::Retries => {
                    let c = app.aprs_cfg();
                    let n = (c.retries.min(crate::aprs::RETRIES_DEFAULT) + 1) % (crate::aprs::RETRIES_DEFAULT + 1);
                    app.edit_aprs(n as i32, |c, v| c.retries = v as u8);
                    app.back();
                    app.show_toast(b"Message retries", retries_text(n).as_bytes(), false);
                }
                Act::ShowHidden => {
                    app.set.show_hidden = !app.set.show_hidden;
                    app.back();
                    let on: &[u8] = if app.set.show_hidden { b"shown" } else { b"left out" };
                    app.show_toast(b"Hidden channels", on, false);
                }
                Act::Ft8FixHere => {
                    let grid = crate::ft8::current_grid4(app, store.data());
                    app.back();
                    if let Some(g) = grid {
                        let mut t = crate::settings::Text::EMPTY;
                        for &b in &g {
                            t.push(b);
                        }
                        app.set.ft8_grid = t;
                        let mut shown = Buf::<8>::new();
                        shown.set(&g);
                        app.show_toast("FT8 固定坐标".as_bytes(), shown.as_bytes(), false);
                    } else {
                        app.show_toast("FT8 固定坐标".as_bytes(), "无 GPS 定位".as_bytes(), false);
                    }
                }
                Act::Ft8UseGps => {
                    app.set.ft8_grid = crate::settings::Text::EMPTY;
                    app.back();
                    app.show_toast("FT8 坐标".as_bytes(), "自动 GPS".as_bytes(), false);
                }
                Act::Ft8Records => {
                    app.back();
                    let next = super::ft8_rec::open(app);
                    app.open_screen(next);
                }
                Act::Ft8Mode => {
                    crate::ft8::toggle_mode(app, store.data());
                }
            },
            (Key::Exit, Short) if self.confirm => app.screen = Screen::Options(Options { confirm: false, ..self }),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        if !self.confirm {
            let n = rows(self.of).len() as i32;
            app.screen = Screen::Options(Options { row: (self.row as i32 + d).rem_euclid(n) as u8, ..self });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let all = rows(self.of);
        app.page(lcd, (self.of, self.confirm));
        let retries = retries_text(app.aprs_cfg().retries); // APRS-13.6: the row shows its value
        let c = &app.slots[app.active as usize].cfg; // APRS-60: the row shows the frequency, tone and shift
        let mut qsy = ferrite_ui::text::Buf::<24>::new();
        crate::qsy::short(&crate::qsy::Qsy { freq: app.slots[app.active as usize].vfo, tone: c.tx_tone, offset: c.offset }, &mut qsy);
        // APRS-59.10: the APRS list's Traffic row counts the packets dropped as malformed, its help says the last
        // one's reason
        let bad = malformed(self.of, cx.store.data());
        let decode: &[u8] = if app.set.pocsag_on { "开".as_bytes() } else { "关".as_bytes() };
        let ft8_mode: &'static [u8] = crate::ft8::view(app).map_or(b"FT8".as_slice(), |s| s.mode.name().as_bytes());
        let right = |a: &Act| -> &[u8] {
            match a {
                Act::Open(Dest::AprsTraffic) if bad.0 > 0 => bad.1.as_bytes(),
                Act::Open(_) => b">",
                Act::Ft8Records => b">",
                Act::Ft8Mode => ft8_mode,
                Act::PagerDecode => decode,
                Act::Retries => retries.as_bytes(),
                Act::Qsy => qsy.as_bytes(),
                _ => b"",
            }
        };
        options_page(app, lcd, all.iter().map(|(l, a, _)| (l.as_bytes(), right(a))), self.row);
        let (label, _, help) = all[self.row as usize % all.len()];
        if self.confirm {
            let mut q = Buf::<32>::new();
            q.push(label.as_bytes());
            q.push(b"?");
            app.confirm_box_t(lcd, q.as_bytes(), help);
        } else {
            let mut p = Buf::<24>::new();
            p.set(title(self.of));
            p.push(b" MENU");
            // under the rows and "0 Full menu": six or seven rows push it down
            let y = opts_help_y(all.len());
            match all[self.row as usize % all.len()].1 {
                Act::Open(Dest::AprsTraffic) if bad.0 > 0 => {
                    if app.dirty(crate::screens::shared::R_HELP, crate::screens::shared::Mix::new().h(&3u8).h(&bad.2).h(&p).get()) {
                        ferrite_ui::widgets::help_box(lcd, y, 46, bad.2.as_bytes(), p.as_bytes());
                    }
                }
                _ => app.help_txt(lcd, y, 46, help, p.as_bytes()),
            }
        }
    }

    fn hints(self, _: &App) -> Hints {
        if self.confirm {
            Hints::new(&[("OK", "Confirm"), ("BACK", "Keep")])
        } else {
            Hints::new(&[("OK", "执行"), ("0", "完整菜单"), ("BACK", "返回")])
        }
    }
}

/// APRS-59.10: on the APRS list, the packets dropped as malformed since power-on: the count, the Traffic row's
/// value ("3 malformed") and its help ("3 malformed since power-on, the last: bad Mic-E"); a count of 0 elsewhere.
pub(crate) fn malformed(of: Of, d: &dyn crate::data::Data) -> (u16, Buf<16>, Buf<64>) {
    let (n, why) = if matches!(of, Of::Heard | Of::AprsCard) { d.aprs_malformed() } else { (0, "") };
    let (mut row, mut help) = (Buf::<16>::new(), Buf::<64>::new());
    if n > 0 {
        let _ = ufmt::uwrite!(row, "{} malformed", n);
        let _ = ufmt::uwrite!(help, "{} malformed since power-on, the last: {}", n, why);
    }
    (n, row, help)
}

/// APRS-13.6: message retries as shown: "off", or the count.
fn retries_text(n: u8) -> Buf<4> {
    let mut b = Buf::<4>::new();
    if n == 0 {
        b.set(b"off");
    } else {
        let _ = ufmt::uwrite!(b, "{}", n.min(crate::aprs::RETRIES_DEFAULT));
    }
    b
}

/// Where an options page's help box goes (under five rows and "0 Full menu"; lower under more).
pub(crate) const OPTS_HELP_Y: i32 = 140;
/// An options page's rows (decision 372: the menus' 14 px text in 25 px rows).
pub(crate) const OPTS_ROW_H: i32 = 25;

/// The help box's place under `rows` rows and "0 Full menu".
pub(crate) fn opts_help_y(rows: usize) -> i32 {
    OPTS_HELP_Y.max(23 + OPTS_ROW_H * (rows as i32 + 1) + 6)
}

/// An options page's rows, the one style (MENU-25): numbered 1-n with their values, the selected one
/// highlighted, then "0 Full menu".
pub(crate) fn options_page<'a>(app: &mut App, lcd: &mut impl Panel, rows: impl Iterator<Item = (&'a [u8], &'a [u8])>, sel: u8) {
    let mut n = 0;
    for (i, (name, value)) in rows.enumerate() {
        let r = Row { num: Some(i as u8 + 1), name, value, dot: false, selected: i as u8 == sel, grey: false };
        app.menu_row(lcd, i, 23 + OPTS_ROW_H * i as i32, OPTS_ROW_H, &r);
        n = i + 1;
    }
    let r = Row { num: Some(0), name: "完整菜单".as_bytes(), value: b">", dot: false, selected: n as u8 == sel, grey: false };
    app.menu_row(lcd, n, 23 + OPTS_ROW_H * n as i32, OPTS_ROW_H, &r);
}

/// Beacon now (APRS-17.7, APRS-17.8): from the APRS list, hold V/M on the APRS card and V/M in compose. Refused while the link
/// may not transmit (LINK-19) or KISS holds C (KISS-10); a refusal says why.
pub(crate) fn beacon_now(app: &mut App, store: &impl ChannelStore) {
    if app.remote_tx_refused() {
        return;
    }
    if let Err((head, why)) = send_beacon(app, store) {
        app.show_toast(head.as_bytes(), why.as_bytes(), false);
    }
}

/// A beacon now (APRS-17.8), from the radio's keys or the link's `BEACON` (LINK-69): asked of the APRS task and
/// "Beacon now / done" shown, or refused with the toast's two lines and nothing asked.
pub(crate) fn send_beacon(app: &mut App, store: &impl ChannelStore) -> Result<(), (&'static str, &'static str)> {
    if let Some(why) = app.kiss_holds_aprs() {
        return Err(("Not sent", why));
    }
    // APRS-17.9: with neither APRS mode nor beacons holding C nothing may send, so the beacon isn't asked for
    // (asked for, it would wait and go the moment either came on).
    if app.aprs_holder().is_none() {
        return Err(("Not sent", "APRS 与信标关闭"));
    }
    if !store.data().request(Op::BeaconNow) {
        return Err(("立即发信标", if app.set.callsign.as_bytes().is_empty() { "set a callsign first" } else { "callsign over 6" }));
    }
    app.show_toast("立即发信标".as_bytes(), b"done", false);
    Ok(())
}
