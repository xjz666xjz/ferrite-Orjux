//! APRS messages (MENU 0 5 2; manual chapter 25, APRS-6, APRS-8, APRS-13): the inbox and sent together,
//! newest first, sent ones with their state (C5); one message (C6); and compose (A16), typed with multi-tap
//! (KEY-12: digits, # case and digits, * space, BACK deletes). The draft lives with the APRS task's outgoing
//! message ([`crate::data::Draft`]), so typing costs the App no buffer. Nothing sends without a callsign
//! (APRS-8).

use super::lists::*;
use super::log::wrap;
use super::nav::Dest;
use super::opts::Of;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Draft, Message, MsgState, Op};
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::LiveAll;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Msgs {
    pub cur: Cursor,
    /// The selected message's page (C6).
    pub open: bool,
    /// APRS-61: the open message says where to move to (its QSY), so OK goes there; set as the page is drawn.
    pub qsy: bool,
}

const ALL: fn(u16) -> bool = |_| true;

/// What a list row is: a message to everyone (APRS-6.4, first), then the stored messages and the pages from the
/// event log (DEC-22), newest first.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Notice(u16),
    Msg(u16),
    /// The event log's index.
    Page(u16),
}

/// DEC-22: walks the messages and the log's pages together by age, from where it was when the row asked for is
/// further on (the list's rows ask in order), else from the start.
struct Walk<'a> {
    d: &'a dyn crate::data::Data,
    /// The rows after the notices walked so far, the next message and the next event to look at.
    pos: u16,
    k: u16,
    j: u16,
}

impl<'a> Walk<'a> {
    fn new(d: &'a dyn crate::data::Data) -> Self {
        Walk { d, pos: 0, k: 0, j: 0 }
    }

    /// The next page at or after `j`, with its age.
    fn page(&mut self) -> Option<(u16, u32)> {
        while self.j < self.d.events() {
            if let Some(e) = self.d.event(self.j).filter(|e| e.src == crate::data::Src::Pocsag) {
                return Some((self.j, e.ago_s));
            }
            self.j += 1;
        }
        None
    }

    fn at(&mut self, sel: u16) -> Option<At> {
        let g = self.d.notices();
        let Some(r) = sel.checked_sub(g) else { return Some(At::Notice(sel)) };
        if r < self.pos {
            (self.pos, self.k, self.j) = (0, 0, 0);
        }
        loop {
            let m = (self.k < self.d.messages()).then(|| self.d.message(self.k).map_or(crate::data::AGO_UNKNOWN, |m| m.ago_s));
            let p = self.page();
            let here = match (m, p) {
                (Some(ma), Some((j, pa))) if pa < ma => At::Page(j),
                (Some(_), _) => At::Msg(self.k),
                (None, Some((j, _))) => At::Page(j),
                (None, None) => return None,
            };
            if self.pos == r {
                return Some(here);
            }
            match here {
                At::Page(_) => self.j += 1,
                _ => self.k += 1,
            }
            self.pos += 1;
        }
    }
}

/// The pages in the event log (DEC-22) and how many are unread.
fn pages(d: &dyn crate::data::Data) -> (u16, u16) {
    let (mut n, mut new) = (0, 0);
    for e in (0..d.events()).filter_map(|i| d.event(i)).filter(|e| e.src == crate::data::Src::Pocsag) {
        n += 1;
        new += e.unread as u16;
    }
    (n, new)
}

/// The list's length: the notices, the messages and the pages.
fn rows_of(d: &dyn crate::data::Data) -> u16 {
    d.notices() + d.messages() + pages(d).0
}

/// The stored message at list row `sel`, if it is one.
fn msg_index(sel: u16, d: &dyn crate::data::Data) -> Option<u16> {
    match Walk::new(d).at(sel) {
        Some(At::Msg(k)) => Some(k),
        _ => None,
    }
}

/// 0.9.14-beta10：主屏上收到新短信——把它的详情页打开（谁来、几点、正文、坐标、QSY 都在那一页）。
/// 有 QSY 的那条只有按 OK 才调频，光标进来什么都不动，所以不会误跳。
#[inline(never)]
pub(crate) fn pop_new(app: &mut App, store: &impl ChannelStore) {
    if !matches!(app.screen, Screen::Home) || app.locked() {
        return;
    }
    let d = store.data();
    for k in 0..d.messages().min(8) {
        let Some(m) = d.message(k) else { continue };
        if !(m.inbound && m.state == MsgState::Unread) {
            continue;
        }
        let Some(row) = row_of_msg(k, d) else { continue };
        d.request(Op::MessageRead(k));
        (app.inbox, app.log_unread) = (app.inbox.saturating_sub(1), app.log_unread.saturating_sub(1));
        app.screen = Screen::Msgs(Msgs { cur: Cursor { sel: row, top: row.saturating_sub(2) }, open: true, qsy: false });
        return;
    }
}

/// 发信方在已听到台站里的位置（0.9.14-beta10：短信详情里显示坐标）。
#[inline(never)]
fn peer_pos(d: &dyn crate::data::Data, call: &[u8]) -> Option<crate::data::Pos> {
    (0..d.stations().min(16))
        .filter_map(|i| d.station_ram(i))
        .find(|s| s.call.as_bytes().eq_ignore_ascii_case(call))
        .and_then(|s| s.pos)
}

/// 0.9.14-beta10：第 `k` 条存储在列表里的行号（新短信到的时候用它把光标放上去）。
pub(crate) fn row_of_msg(k: u16, d: &dyn crate::data::Data) -> Option<u16> {
    (0..rows_of(d)).find(|&r| msg_index(r, d) == Some(k))
}

/// The page at list row `sel` (its event index), if it is one (DEC-22).
fn page_at(sel: u16, d: &dyn crate::data::Data) -> Option<u16> {
    match Walk::new(d).at(sel) {
        Some(At::Page(j)) => Some(j),
        _ => None,
    }
}

/// What the Messages screen shows, as its page key (DISP-31): 0 the list, 1 a notice, 2 a message, 3 none there.
fn open_page(app: &mut App, m: Msgs, d: &dyn crate::data::Data) -> u8 {
    if !m.open {
        0
    } else if notice_at(m.cur.sel, d).is_some() {
        1
    } else if msg_index(m.cur.sel, d).and_then(|k| d.message(k)).is_some() {
        2
    } else {
        3
    }
}

/// The message to everyone at list row `sel`, when it is one (APRS-6.4).
fn notice_at(sel: u16, d: &dyn crate::data::Data) -> Option<crate::data::Notice> {
    (sel < d.notices()).then(|| d.notice(sel)).flatten()
}

/// `tries`: how often a message is tried in all now (APRS-13.6), for "try 2/5".
pub(crate) fn state_text(m: &Message, tries: u8, b: &mut Buf<16>) -> u16 {
    b.clear();
    match m.state {
        MsgState::Unread => {
            b.set("新".as_bytes());
            BLUE
        }
        MsgState::Read => SUB,
        MsgState::Pending => {
            b.set("待发".as_bytes());
            SUB
        }
        MsgState::Acked => {
            b.set("已确认".as_bytes());
            GREEN
        }
        MsgState::Retrying(n) => {
            // APRS-13: the try it's on of its tries (APRS-13.6; "retry 2" read as a second retry on the first)
            let _ = uwrite!(b, "试 {}/{}", n, tries.max(n));
            AMBER
        }
        MsgState::Failed => {
            b.set("失败".as_bytes());
            RED
        }
        MsgState::Rejected => {
            b.set("拒收".as_bytes());
            RED
        }
        MsgState::Cancelled => {
            b.set("已取消".as_bytes());
            SUB
        }
    }
}

/// APRS-36: one of ours heard back, repeated by `by`: said once in a toast.
pub fn digipeated(app: &mut App, by: &[u8]) {
    let mut b = Buf::<16>::from("由 ".as_bytes());
    b.push(by);
    app.show_toast("已中继".as_bytes(), b.as_bytes(), false);
}

/// APRS-34: one of ours was rejected by `peer`: said in a toast (an ack only moves the state).
pub fn rejected(app: &mut App, peer: &[u8]) {
    app.show_toast("对方拒收".as_bytes(), peer, false);
}

/// A draft addressed to `to` (empty: a new message), then compose.
pub(crate) fn compose(app: &mut App, store: &impl ChannelStore, to: &[u8]) {
    let d = store.data();
    let mut t = Buf::<9>::new();
    t.set(to);
    d.request(Op::Draft(Draft { to: t, ..d.draft() }));
    app.open(Dest::Compose);
}

/// The message selected under the options page: stop sending it (APRS-13.1) or send it again (APRS-13.2), and say
/// so. Sending again refuses as compose does (LINK-19, KISS-10, APRS-8, APRS-13.3).
pub(crate) fn stop_or_resend(app: &mut App, store: &impl ChannelStore, stop: bool) {
    let Screen::Msgs(s) = app.screen else { return };
    let data = store.data();
    let Some(k) = msg_index(s.cur.sel, data) else { return };
    let Some(m) = data.message(k) else { return };
    if stop {
        let ok = data.request(Op::StopMessage(k));
        return app.show_toast(if ok { "已停止发送".as_bytes() } else { "未在发送".as_bytes() }, m.peer.as_bytes(), false);
    }
    if app.remote_tx_refused() {
        return;
    }
    if let Some(why) = app.kiss_holds_aprs() {
        return app.show_toast("发送失败".as_bytes(), why.as_bytes(), false);
    }
    if !data.callsign().is_some_and(|c| crate::data::ax25_call_ok(c.as_bytes())) {
        return app.show_toast("发送失败".as_bytes(), b"MENU 0 8 6 1", false); // APRS-8, SETUP-13.1
    }
    if !data.send_room() {
        return app.show_toast("未发送".as_bytes(), "还有 4 条在发".as_bytes(), false);
    }
    if data.request(Op::ResendMessage(k)) {
        // the new one is the newest: the list's first row
        app.screen = Screen::Msgs(Msgs { cur: Cursor::default(), ..s });
        app.show_toast("已排队".as_bytes(), m.peer.as_bytes(), false);
    } else {
        app.show_toast("发送失败".as_bytes(), "请重试".as_bytes(), false);
    }
}

/// APRS-46.1: the message under the list (or open) deleted; the list again, its cursor on the next one.
pub(crate) fn delete(app: &mut App, store: &impl ChannelStore) {
    let Screen::Msgs(s) = app.screen else { return };
    let data = store.data();
    let Some(k) = msg_index(s.cur.sel, data) else { return };
    let Some(m) = data.message(k) else { return };
    if !data.request(Op::DeleteMessage(k)) {
        return app.show_toast("删除失败".as_bytes(), "请重试".as_bytes(), false);
    }
    if m.inbound && m.state == MsgState::Unread {
        app.inbox = app.inbox.saturating_sub(1); // INBOX-3.1: one unread fewer
    }
    let n = rows_of(data);
    let mut cur = s.cur;
    cur.sel = cur.sel.min(n.saturating_sub(1));
    cur.top = cur.top.min(cur.sel);
    app.screen = Screen::Msgs(Msgs { cur, open: false, qsy: false });
    app.show_toast("已删除".as_bytes(), m.peer.as_bytes(), false);
}

impl View for Msgs {
    /// Hold MENU: the messages' options, with Stop sending or Send again first on one of ours (APRS-13.1, 13.2).
    fn own_hold_menu(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        if self.open { "APRS 短信" } else { "APRS 短信" }
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(if self.open { "短信".as_bytes() } else { "短信".as_bytes() });
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let d = store.data();
        let k = msg_index(self.cur.sel, d);
        let m = k.and_then(|k| d.message(k));
        let note = notice_at(self.cur.sel, d);
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Menu, Long) => {
                let of = match m.map(|m| (m.inbound, m.state)) {
                    Some((false, MsgState::Pending | MsgState::Retrying(_))) => Of::MsgSending,
                    Some((false, MsgState::Failed | MsgState::Cancelled)) => Of::MsgEnded,
                    Some(_) => Of::Msg,
                    None => Of::Messages,
                };
                app.open_screen(of.screen());
            }
            // DEC-22: a page opens as the event log's detail, read there (INBOX-7) and in the badge
            (Key::Menu, Short) if !self.open && page_at(self.cur.sel, d).is_some() => {
                let Some(j) = page_at(self.cur.sel, d) else { return };
                d.request(Op::Read(j));
                if let Some(e) = d.event(j) {
                    app.event_read(&e);
                }
                let mut log = super::log::Log::pages();
                (log.cur, log.detail) = (Cursor { sel: j, top: j }, true);
                app.open_screen(Screen::Log(log));
            }
            (Key::Menu, Short) if !self.open && note.is_some() => {
                d.notice_read(self.cur.sel); // APRS-6.4: not in the envelope's count, so nothing to take off
                app.screen = Screen::Msgs(Msgs { open: true, ..self });
            }
            (Key::Menu, Short) if !self.open && m.is_some() => {
                let unread = m.is_some_and(|m| m.inbound && m.state == MsgState::Unread);
                if k.is_some_and(|k| d.request(Op::MessageRead(k))) && unread {
                    // INBOX-3.1: one message fewer; INBOX-7.1: its log entry read with it.
                    (app.inbox, app.log_unread) = (app.inbox.saturating_sub(1), app.log_unread.saturating_sub(1));
                }
                app.screen = Screen::Msgs(Msgs { open: true, ..self });
            }
            // APRS-61: a message that says "QSY 145.500" moves the radio there on OK; a reply is #
            (Key::Menu, Short) if self.open && m.is_some_and(|m| m.inbound && crate::qsy::of(m.text.as_bytes()).is_some()) => {
                let Some(q) = m.and_then(|m| crate::qsy::of(m.text.as_bytes())) else { return };
                let slot = app.active;
                let mut tag = Buf::<24>::new();
                crate::qsy::short(&q, &mut tag);
                app.go_home(); // there, and on the air: the frequency on the page
                super::entry::tune_vfo(app, slot, q.freq);
                // APRS-60: the QSY's tone and shift come with it, as its tag says (0 clears them)
                let c = &mut app.slots[slot as usize].cfg;
                (c.offset, c.tx_tone) = (q.offset, q.tone);
                c.rx_tone = 0;
                c.split = false;
                c.reverse = false;
                app.show_toast(b"QSY", tag.as_bytes(), false);
            }
            (Key::Menu, Short) => {
                if let Some(m) = m {
                    compose(app, store, m.peer.as_bytes()); // reply
                } else if let Some(n) = note {
                    compose(app, store, n.from.as_bytes()); // APRS-6.4: a reply goes to its sender
                }
            }
            (Key::Hash, Short) if self.open => {
                if let Some(m) = m {
                    compose(app, store, m.peer.as_bytes()); // APRS-61: the reply, on #
                }
            }
            (Key::Hash, Short) => compose(app, store, b""),
            (Key::Exit, Short) if self.open => app.screen = Screen::Msgs(Msgs { open: false, ..self }),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let data = store.data();
        let cur = self.cur.step(d, rows_of(data), ROWS2, &ALL);
        if self.open && cur.sel != self.cur.sel && notice_at(cur.sel, data).is_some() {
            data.notice_read(cur.sel);
        } else if let Some(k) = msg_index(cur.sel, data).filter(|_| self.open && cur.sel != self.cur.sel) {
            let unread = data.message(k).is_some_and(|m| m.inbound && m.state == MsgState::Unread);
            if data.request(Op::MessageRead(k)) && unread {
                (app.inbox, app.log_unread) = (app.inbox.saturating_sub(1), app.log_unread.saturating_sub(1)); // INBOX-3.1, INBOX-7.1
            }
        }
        app.screen = Screen::Msgs(Msgs { cur, ..self });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let data = cx.store.data();
        // DISP-31: the list, a notice, a message and "No such message" each draw their own regions, so each is its own
        // page (ferrite#507: a message gone under the open page left its header and text behind the empty note)
        let shape = open_page(app, self, data);
        app.page(lcd, shape);
        if !app.gate((self, data.version(), cx.dev.clock_min)) {
            return;
        }
        let tries = app.aprs_cfg().tries();
        let row = |m: &Message, time: &mut Buf<12>, st: &mut Buf<16>| -> u16 {
            clock_text(cx.dev.clock_min, m.ago_s, time);
            state_text(m, tries, st)
        };
        if self.open {
            let k = msg_index(self.cur.sel, data);
            // APRS-61: the hint bar is drawn from the screen, so the page says here whether OK goes to its QSY
            let qsy = k.and_then(|k| data.message(k)).is_some_and(|m| m.inbound && crate::qsy::of(m.text.as_bytes()).is_some());
            if qsy != self.qsy {
                app.screen = Screen::Msgs(Msgs { qsy, ..self });
            }
            if let Some(n) = notice_at(self.cur.sel, data) {
                return notice_page(app, lcd, cx.dev.clock_min, &n);
            }
            if k.and_then(|k| data.message(k)).is_none() {
                app.empty(lcd, "没有这条短信".as_bytes(), b"");
            }
            if let Some(m) = k.and_then(|k| data.message(k)) {
                let (mut time, mut st, mut age) = (Buf::<12>::new(), Buf::<16>::new(), Buf::<12>::new());
                let c = row(&m, &mut time, &mut st);
                age_text(m.ago_s, &mut age);
                // APRS-6.5: a message to us says which of our addresses it was sent to (with or without the SSID)
                let mut to = Buf::<16>::new();
                if m.inbound && !m.to.is_empty() {
                    to.push("收件人 ".as_bytes());
                    to.push(m.to.as_bytes());
                } else {
                    to.push(if m.inbound { "收到".as_bytes() } else { "已发".as_bytes() });
                }
                let top = Row2 { tag: if m.inbound { "来自".as_bytes() } else { "发给".as_bytes() }, title: m.peer.as_bytes(), big: true, right: time.as_bytes(), sub: to.as_bytes(), ..Row2::default() };
                if app.dirty(R_TOP, Mix::new().any(&top).get()) {
                    row2(lcd, 22, &top, w::Cue::default());
                }
                let mut b = Buf::<40>::new();
                // The clock time is in the header: here how long ago, and for a sent message its state.
                let y = app.kv(lcd, 0, 58, 0, &w::KV_DETAIL, "时间".as_bytes(), if m.ago_s == crate::data::AGO_UNKNOWN { &"重启前".as_bytes()[..] } else { ferrite_ui::v!(b, "{}前", Txt(age.as_bytes())) }, TEXT, false);
                // APRS-61: a message that says where to go shows it here, and OK goes there
                let mut q = Buf::<24>::new();
                let qsy = m.inbound.then(|| crate::qsy::of(m.text.as_bytes())).flatten();
                if let Some(x) = qsy {
                    crate::qsy::short(&x, &mut q);
                }
                let (l, v, c): (&[u8], &[u8], u16) = match qsy {
                    Some(_) => (b"QSY", q.as_bytes(), AMBER),
                    None if m.inbound => (b"", b"", TEXT),
                    None => ("状态".as_bytes(), st.as_bytes(), c),
                };
                let y = app.kv(lcd, 1, y, 0, &w::KV_DETAIL, l, v, c, false);
                // 0.9.14-beta10：收到的短信把发信方坐标也摆在页上（GPS 有定位时连距离一起）。
                if m.inbound {
                    if let Some(p) = peer_pos(data, m.peer.as_bytes()) {
                        let mut pb = Buf::<32>::new();
                        super::lists::pos_text(p, 0, &mut pb);
                        app.kv(lcd, 2, y, 0, &w::KV_DETAIL, "位置".as_bytes(), pb.as_bytes(), SUB, false);
                    }
                }
                if app.dirty(R_NOTE, Mix::new().h(&m.text).get()) {
                    ferrite_ui::canvas::banded(lcd, 0, 100, 240, 196, BG, |b| {
                        wrap(b, 8, 104, 224, 296, m.text.as_bytes(), TEXT);
                    });
                }
            }
            return;
        }
        let g = data.notices();
        let (pn, pnew) = pages(data);
        let n = g + data.messages() + pn;
        let new = (0..data.messages()).filter(|&i| data.message(i).is_some_and(|m| m.state == MsgState::Unread)).count()
            + (0..g).filter(|&i| data.notice(i).is_some_and(|m| m.unread)).count()
            + pnew as usize;
        let mut walk = Walk::new(data);
        let mut l = Buf::<24>::new();
        let _ = uwrite!(l, "{} 条短信", n);
        if new > 0 {
            let _ = uwrite!(l, " \u{b7} {} 新", new);
        }
        app.list_head(lcd, l.as_bytes(), b"");
        let rows = self.cur.rows(n, ROWS2, &ALL, |r, i| {
            if let Some(m) = notice_at(i, data) {
                // APRS-6.4: a message to everyone: its addressee as the tag, the sender, how long ago
                let mut time = Buf::<12>::new();
                clock_text(cx.dev.clock_min, m.ago_s, &mut time);
                let r2 = Row2 { tag: m.to.as_bytes(), title: m.from.as_bytes(), big: true, right: time.as_bytes(), sub: m.text.as_bytes(), dot: m.unread, selected: i == self.cur.sel, ..Row2::default() };
                return app.row2(lcd, r, &r2);
            }
            let at = walk.at(i);
            if let Some(mut e) = match at {
                Some(At::Page(j)) => data.event(j),
                _ => None,
            } {
                // DEC-22: a page among the messages: "Page", its capcode for a sender (DEC-24.1: or its name), how
                // long ago, its text
                crate::pager::page_named(data, &mut e);
                let (mut time, mut cap) = (Buf::<12>::new(), Buf::<12>::new());
                clock_text(cx.dev.clock_min, e.ago_s, &mut time);
                if e.name.is_empty() {
                    let _ = uwrite!(cap, "{}", e.id);
                } else {
                    cap.push(e.name.as_bytes());
                }
                let r2 = Row2 { tag: "传呼".as_bytes(), title: cap.as_bytes(), big: true, right: time.as_bytes(), sub: e.text.as_bytes(), dot: e.unread, selected: i == self.cur.sel, ..Row2::default() };
                return app.row2(lcd, r, &r2);
            }
            if let Some(m) = match at {
                Some(At::Msg(k)) => data.message(k),
                _ => None,
            } {
                let (mut time, mut st) = (Buf::<12>::new(), Buf::<16>::new());
                let c = row(&m, &mut time, &mut st);
                // APRS-43: a saved contact's name leads the line
                let mut sub = Buf::<84>::new();
                if let Some(k) = cx.store.data().contact_of(m.peer.as_bytes()) {
                    sub.push(k.name.as_bytes());
                    sub.push(" \u{b7} ".as_bytes());
                }
                sub.push(m.text.as_bytes());
                let r2 = Row2 {
                    tag: if m.inbound { "来自".as_bytes() } else { "发给".as_bytes() },
                    title: m.peer.as_bytes(),
                    big: true,
                    right: time.as_bytes(),
                    sub: sub.as_bytes(),
                    sub_right: st.as_bytes(),
                    sub_c: if matches!(m.state, MsgState::Failed | MsgState::Rejected) { c } else { 0 },
                    dot: m.state == MsgState::Unread,
                    selected: i == self.cur.sel,
                    ..Row2::default()
                };
                app.row2(lcd, r, &r2);
            }
        });
        app.rows_end(lcd, rows, ROWS2, ROW2_H);
        app.list_cue(lcd, self.cur, n, ROWS2, ROW2_H, rows, &ALL);
        if n == 0 {
            app.empty(lcd, "没有短信".as_bytes(), "# 写一条".as_bytes());
        }
    }

    fn hints(self, _: &App) -> Hints {
        if self.open {
            // APRS-61: a message that says where to go offers the move, and the reply moves to #
            if self.qsy {
                Hints::new(&[("OK", "调到"), ("#", "回复"), ("BACK", "列表")])
            } else {
                Hints::new(&[("OK", "回复"), (ARROWS_UD, "下一个"), ("BACK", "列表")])
            }
        } else {
            Hints::new(&[("OK", "打开"), ("#", "新建"), ("Hold MENU", "更多")])
        }
    }
}

/// APRS-6.4: a message to everyone, opened: as a message to us, its addressee (CQ, QST or ALL) under the sender.
fn notice_page(app: &mut App, lcd: &mut impl Panel, clock_min: Option<u16>, n: &crate::data::Notice) {
    let (mut time, mut age) = (Buf::<12>::new(), Buf::<12>::new());
    clock_text(clock_min, n.ago_s, &mut time);
    age_text(n.ago_s, &mut age);
    let mut sub = Buf::<16>::new();
    sub.push("收件人 ".as_bytes());
    sub.push(n.to.as_bytes());
    let top = Row2 { tag: "来自".as_bytes(), title: n.from.as_bytes(), big: true, right: time.as_bytes(), sub: sub.as_bytes(), ..Row2::default() };
    if app.dirty(R_TOP, Mix::new().any(&top).get()) {
        row2(lcd, 22, &top, w::Cue::default());
    }
    let mut b = Buf::<40>::new();
    let y = app.kv(lcd, 0, 58, 0, &w::KV_DETAIL, "时间".as_bytes(), ferrite_ui::v!(b, "{}前", Txt(age.as_bytes())), TEXT, false);
    app.kv(lcd, 1, y, 0, &w::KV_DETAIL, b"", b"", TEXT, false);
    if app.dirty(R_NOTE, Mix::new().h(&n.text).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 100, 240, 196, BG, |b| {
            wrap(b, 8, 104, 224, 296, n.text.as_bytes(), TEXT);
        });
    }
}

// ---- compose (A16) ----

/// Multi-tap letters per digit (KEY-12); 1 has the punctuation, the same marks as predictive's (TEXT-2.1).
const TAPS: [&[u8]; 10] = [b" 0", b".,?!'/-@:+1", b"abc2", b"def3", b"ghi4", b"jkl5", b"mno6", b"pqrs7", b"tuv8", b"wxyz9"];
/// The same key again within this many ms changes the last letter instead of adding one.
pub const TAP_MS: u32 = 1000;
/// APRS limits: an addressee of 9, a message of 67 characters.
const TO_MAX: usize = 9;
const TEXT_MAX: usize = 67;
/// Predictive: what 1 cycles through (TEXT-2.1). Printable ASCII, none of APRS's | ~ { (TEXT-13).
const PUNCT: &[u8] = b".,?!'/-@:+";
/// Compose's text is the draft's, unless a quick message is being edited (TEXT-7) or the comment (APRS-50).
const DRAFT: u8 = 255;
const COMMENT: u8 = 254;
/// APRS-57: auto reply's text (0 5 9 9).
const REPLY: u8 = 253;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Compose {
    /// 0 the recipient, 1 the text.
    pub field: u8,
    /// Multi-tap: 0 lower case, 1 capitals, 2 digits (# cycles).
    pub case: u8,
    /// The last multi-tap key (its digit + 1, 0 none), how often it was tapped, and when (ms / 64).
    pub key: u8,
    pub taps: u8,
    pub at: u16,
    /// Predictive (TEXT-2): the candidate picked for the keys typed (the matches best first, each followed by
    /// its short form), the case of the next word (0 Capital, 1 CAPS, 2 lower; set by what comes before it), the punctuation mark + 1 when 1 was
    /// the last key, and the quick message highlighted on an empty message (TEXT-6). The keys typed for the
    /// word in progress are the App's text buffer, as digits.
    pub pick: u8,
    pub pcase: u8,
    pub punct: u8,
    pub quick: u8,
    /// [`DRAFT`], the quick message being edited (TEXT-7), or [`COMMENT`] (APRS-50). `quick` is also the address book's row while the
    /// recipient is empty (APRS-38): the two lists are never up together.
    pub edit: u8,
    /// [`LISTED`]: the quick list, or the address book (APRS-38), is on screen; [`SVC`]: the recipient is a
    /// service (APRS-39: its format shown, multi-tap whatever TEXT-10's choice). Set when resolved and drawn: the
    /// hint bar has no store to ask.
    pub list: u8,
    /// The cursor (TEXT-12): how many **characters**（字，不是字节）of the message are after it; 0 at the
    /// end. Kept as the count after it, it stays put while the text before it changes. 一个汉字 3 字节，
    /// 旧版按字节数，挪一下光标就落进字中间（见 input.rs）。
    pub tail: u8,
    /// 拼音输入：the digits typed as pinyin letters, how many, and the candidate picked, as the channel-name editor
    /// does it (`case` [`PINYIN_CASE`]).
    pub pin: [u8; 6],
    pub np: u8,
    pub sel: u8,
    /// T9：选中第几个音节（候选字上方那一行）。
    pub syl: u8,
    /// 插入 QSY (APRS-60): [`QSY_OFF`] closed, else the row picked; `qtop` the list's first row on screen.
    pub qsy: u16,
    pub qtop: u16,
}

/// `case` 3: 拼音 (the table in SPI, as a channel name's).
const PINYIN_CASE: u8 = 3;
/// The QSY list closed.
pub const QSY_OFF: u16 = u16::MAX;
const LISTED: u8 = 1;
const SVC: u8 = 2;
/// The quick list put away (TEXT-6.1): * ("Write") or any key that types; the knob on an empty message brings it back.
const WRITE: u8 = 4;

/// Not decided yet: the first key or draw puts the cursor on the text when the draft has a recipient.
const UNSET: u8 = 255;

impl Compose {
    pub fn new() -> Self {
        Compose { field: UNSET, case: 0, key: 0, taps: 0, at: 0, pick: 0, pcase: 0, punct: 0, quick: 0, edit: DRAFT, list: 0, tail: 0, pin: [0; 6], np: 0, sel: 0, syl: 0, qsy: QSY_OFF, qtop: 0 }
    }

    /// Quick message `i` in the editor (TEXT-7).
    pub fn quick_edit(i: u8) -> Self {
        Compose { field: 1, edit: i, ..Compose::new() }
    }

    fn resolved(self, store: &impl ChannelStore) -> Self {
        let d = store.data().draft();
        let svc = !self.quick_edit_on() && super::contacts::service(d.to.as_bytes()).is_some();
        let list = self.list & (LISTED | WRITE) | if svc { SVC } else { 0 };
        if self.field != UNSET {
            return Compose { list, ..self };
        }
        let to_set = !d.to.is_empty();
        // a message already begun goes on in lower case; a new one (or after . ? !) starts with a capital
        Compose { field: to_set as u8, case: if to_set { 0 } else { 1 }, pcase: next_case(d.text.as_bytes(), 2), list, ..self }
    }

    /// Predictive entry for this message: TEXT-10's choice, but never to a service (APRS-39).
    fn pred(self, app: &App) -> bool {
        // 拼音 spells for itself; a T9 guess on top of it would fight the candidates
        app.set.predictive && self.list & SVC == 0 && self.case != PINYIN_CASE
    }

    /// The address book is up (APRS-38): an empty recipient being typed.
    pub(crate) fn book_up(self, store: &impl ChannelStore) -> bool {
        self.field == 0 && !self.quick_edit_on() && store.data().draft().to.is_empty()
    }

    /// The editor holds a quick message or the comment (APRS-50), not the draft: no recipient, OK keeps it.
    pub(crate) fn quick_edit_on(self) -> bool {
        self.edit != DRAFT
    }

    /// 0 5 5 3's comment in the editor (APRS-50).
    pub fn comment_edit() -> Self {
        Compose { field: 1, edit: COMMENT, ..Compose::new() }
    }

    fn comment_on(self) -> bool {
        self.edit == COMMENT
    }

    /// APRS-57: auto reply's text in the editor (0 5 9 9).
    pub fn reply_edit() -> Self {
        Compose { field: 1, edit: REPLY, ..Compose::new() }
    }

    fn reply_on(self) -> bool {
        self.edit == REPLY
    }

    /// The text's limit: 67 characters (TEXT-5), the comment's 40 (APRS-50).
    fn max(self) -> usize {
        if self.comment_on() {
            crate::aprs::COMMENT_LEN
        } else if self.reply_on() {
            crate::aprs::REPLY_TEXT_LEN
        } else {
            TEXT_MAX
        }
    }
}

impl Compose {
    /// What compose shows, for the UI readback (LINK-19): the recipient, the count against the 67 (TEXT-5), the
    /// message as drawn (the word being predicted in it), and which field has the cursor (0 to, 1 text).
    pub(crate) fn shown(self, app: &App, store: &impl ChannelStore) -> (Buf<16>, Buf<12>, Buf<84>, u8) {
        let me = self.resolved(store);
        let d = store.data().draft();
        let keys = app.text;
        let head = text_of(app, store, me);
        let full = full_of(app, store, me);
        let (word, _, drop) = if me.pred(app) && !keys.is_empty() { pending(keys.as_bytes(), head.as_bytes(), me) } else { (Buf::new(), true, 0) };
        let mut c = Buf::<12>::new();
        let _ = uwrite!(c, "{}/{}", full.len() - drop + word.len(), me.max());
        let mut all = Buf::<84>::from(&head.as_bytes()[..head.len() - drop]);
        all.push(word.as_bytes());
        all.push(&full.as_bytes()[head.len().min(full.len())..]);
        let to = if me.quick_edit_on() { Buf::new() } else { Buf::from(d.to.as_bytes()) };
        (to, c, all, me.field)
    }
}

/// Quick message `i` (TEXT-7): the owner's, kept with the APRS store, or the factory text.
pub(crate) fn quick_text(store: &impl ChannelStore, i: usize) -> Buf<67> {
    store.data().quick(i).unwrap_or_else(|| Buf::from(crate::words::quick(i)))
}

/// The text being composed: the draft's, the quick message being edited, or the comment (APRS-50).
fn full_of(app: &App, store: &impl ChannelStore, s: Compose) -> Buf<67> {
    if s.comment_on() {
        Buf::from(app.aprs_cfg().comment_text())
    } else if s.reply_on() {
        Buf::from(app.aprs_cfg().reply_text())
    } else if s.quick_edit_on() {
        quick_text(store, s.edit as usize)
    } else {
        store.data().draft().text
    }
}

/// The text before the cursor (TEXT-12): what typing and deleting work on. 切在字的边界上（input.rs）。
fn text_of(app: &App, store: &impl ChannelStore, s: Compose) -> Buf<67> {
    let t = full_of(app, store, s);
    let k = crate::input::cut(t.as_bytes(), s.tail as usize);
    Buf::from(&t.as_bytes()[..k])
}

/// How many bytes are after the cursor (the suffix `put_text` puts back).
fn after_len(app: &App, store: &impl ChannelStore, s: Compose, head: &Buf<67>) -> usize {
    full_of(app, store, s).len().saturating_sub(head.len())
}

/// The text before the cursor back in, with what was after the cursor after it.
fn put_text(app: &mut App, store: &impl ChannelStore, s: Compose, head: Buf<67>) {
    let full = full_of(app, store, s);
    let k = crate::input::cut(full.as_bytes(), s.tail as usize);
    let mut t = head;
    t.push(&full.as_bytes()[k..]);
    let data = store.data();
    if s.comment_on() {
        app.set_aprs_comment(t.as_bytes());
    } else if s.reply_on() {
        app.set_aprs_reply_text(t.as_bytes());
    } else if s.quick_edit_on() {
        data.request(Op::Quick(s.edit, Some(t)));
    } else {
        data.request(Op::Draft(Draft { text: t, ..data.draft() }));
    }
}

/// APRS-60: the text with the slot's frequency in it as "QSY 145.500", a QSY already there replaced, so one
/// tag is all a message has; None when the result would not fit `max`.
pub(crate) fn with_qsy(text: &[u8], q: crate::qsy::Qsy, max: usize) -> Option<Buf<67>> {
    let tag = crate::qsy::text(q);
    let span = crate::qsy::span(text);
    let (a, b) = span.unwrap_or((text.len(), text.len()));
    let space = usize::from(span.is_none() && !text.is_empty() && text[text.len() - 1] != b' ');
    if text.len() - (b - a) + tag.len() + space > max {
        return None;
    }
    let mut t = Buf::<67>::new();
    t.push(&text[..a]);
    if space == 1 {
        t.push(b" "); // a space before the tag, as typed
    }
    t.push(tag.as_bytes());
    t.push(&text[b..]);
    Some(t)
}

/// APRS-60: the compose options' QSY row: the slot's frequency into the message, cursor at the end.
pub(crate) fn qsy_insert(app: &mut App, store: &impl ChannelStore) {
    let Screen::Compose(c) = app.screen else { return };
    let s = Compose { tail: 0, ..c.resolved(store) };
    let c = &app.slots[app.active as usize].cfg;
    let q = crate::qsy::Qsy { freq: app.slots[app.active as usize].vfo, tone: c.tx_tone, offset: c.offset };
    let Some(t) = with_qsy(full_of(app, store, s).as_bytes(), q, s.max()) else {
        return refuse_full(app, s);
    };
    put_text(app, store, s, t);
    app.screen = Screen::Compose(Compose { key: 0, pick: 0, punct: 0, ..s });
    let mut tag = Buf::<24>::new();
    crate::qsy::short(&q, &mut tag);
    app.show_toast(b"QSY", tag.as_bytes(), false);
}

/// How many rows the QSY list has: the three slots (A, B, C), then every saved channel.
fn qsy_count(store: &impl ChannelStore) -> u16 {
    3 + store.count() + 3
}

/// Row `i` of the QSY list: what to call it, and the QSY it puts in — the slot's or the channel's receive
/// frequency, its transmit tone and its shift (APRS-60).
fn qsy_row(app: &App, store: &impl ChannelStore, i: u16) -> Option<(Buf<20>, crate::qsy::Qsy)> {
    let mut label = Buf::<20>::new();
    let custom = 3 + store.count();
    if i >= custom {
        let q = app.qsy_offer;
        match i - custom {
            0 => { label.push("频率 ".as_bytes()); let _ = uwrite!(label, "{}.", q.freq / 100_000); pad3(&mut label, q.freq / 100 % 1000); }
            1 => { label.push("频差 ".as_bytes()); label.push(if q.offset < 0 { b"-" } else { b"+" }); pad3(&mut label, q.offset.unsigned_abs() / 10_000); }
            _ => { label.push("亚音 ".as_bytes()); if q.tone == 0 { label.push("无".as_bytes()); } else { let _ = uwrite!(label, "T{}.{}", q.tone / 10, q.tone % 10); } }
        }
        return Some((label, q));
    }
    if i < 3 {
        let sl = app.slot(i as u8);
        let (freq, cfg) = match (&sl.ch, sl.vfo_mode) {
            (Some(c), false) => (c.rx, c.cfg),
            _ => (sl.vfo, sl.cfg),
        };
        label.push(["A ", "B ", "C "][i as usize].as_bytes());
        label.push("当前".as_bytes());
        return Some((label, crate::qsy::Qsy { freq, tone: cfg.tx_tone, offset: cfg.offset }));
    }
    let c = store.by_number(i - 3)?;
    match c.name.iter().position(|&b| b == 0) {
        Some(n) if n > 0 => label.push(&c.name[..n]),
        _ => {
            let _ = uwrite!(label, "CH {}", c.num + 1);
        }
    }
    Some((label, crate::qsy::Qsy { freq: c.rx, tone: c.cfg.tx_tone, offset: c.cfg.offset }))
}

/// Three digits, leading zeros kept (ufmt has no `{:03}`).
fn pad3<const N: usize>(b: &mut Buf<N>, v: u32) {
    let _ = uwrite!(b, "{}{}{}", (v / 100 % 10) as u8 + b'0', (v / 10 % 10) as u8 + b'0', (v % 10) as u8 + b'0');
}

/// A custom row's value one step down (`up` false) or up: the frequency (12.5 kHz), the shift (50 kHz in 10 kHz
/// units, as the tag writes it) or the tone, through the standard table.
fn adjust_custom(app: &mut App, row: u16, up: bool) {
    let q = &mut app.qsy_offer;
    match row {
        0 => q.freq = if up { (q.freq + 125_000).min(crate::qsy::HIGH_MHZ * 100_000) } else { q.freq.saturating_sub(125_000).max(crate::qsy::LOW_MHZ * 100_000) },
        1 => q.offset = if up { (q.offset + 50_000).min(9_990_000) } else { (q.offset - 50_000).max(-9_990_000) },
        _ => q.tone = step_tone(q.tone, up),
    }
}

/// The next tone (↑) or the one before (↓) in the 50 standard CTCSS tones, 0 first and last.
fn step_tone(t: u16, up: bool) -> u16 {
    let n = crate::slot::CTCSS;
    if t == 0 {
        return if up { n[0] } else { n[n.len() - 1] };
    }
    let i = n.iter().position(|&x| x == t).unwrap_or(0);
    if up {
        if i + 1 == n.len() { 0 } else { n[i + 1] }
    } else if i == 0 {
        0
    } else {
        n[i - 1]
    }
}

/// Puts row `i`'s QSY in the message (a QSY already there is replaced) and closes the list.
fn qsy_put(app: &mut App, store: &impl ChannelStore, i: u16) {
    let Some((_, q)) = qsy_row(app, store, i) else { return };
    let Screen::Compose(c) = app.screen else { return };
    let s = Compose { tail: 0, qsy: QSY_OFF, ..c };
    let Some(t) = with_qsy(full_of(app, store, s).as_bytes(), q, s.max()) else {
        return refuse_full(app, s);
    };
    put_text(app, store, s, t);
    app.screen = Screen::Compose(Compose { key: 0, pick: 0, punct: 0, ..s });
    let mut tag = Buf::<24>::new();
    crate::qsy::short(&q, &mut tag);
    app.show_toast("QSY".as_bytes(), tag.as_bytes(), false);
}

/// The QSY list (APRS-60) in the message's place: the row picked in blue, six rows a screen, scrolled to it.
fn qsy_list(app: &mut App, lcd: &mut impl Panel, store: &impl ChannelStore, sel: u16, top: u16) {
    let n = qsy_count(store);
    let ver = store.data().version();
    if app.dirty(R_ROW, Mix::new().h(&0x51u8).h(&sel).h(&n).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 86, 240, 18, BG, |lcd| {
            lcd.text4(8, 98, "插入 QSY".as_bytes(), &UI_12, SUB, BG);
            let mut c = Buf::<12>::new();
            let _ = uwrite!(c, "{}/{}", sel + 1, n);
            let cw = text4_width(c.as_bytes(), &UI_12);
            lcd.text4(232 - cw, 98, c.as_bytes(), &UI_12, SUB, BG);
        });
    }
    for k in 0..LIST_VIS as u16 {
        let i = top + k;
        let on = i == sel;
        if !app.dirty(R_LIST_ROW + k as usize, Mix::new().h(&0x52u8).h(&i).h(&on).h(&ver).h(&(i < n)).get()) {
            continue;
        }
        let ry = 104 + k as i32 * 19;
        let (fg, dim, rb) = if on { (BLUE_FG, BLUE_FG, BLUE) } else { (TEXT, SUB, focus_fill()) };
        ferrite_ui::canvas::banded(lcd, 10, ry, 220, 19, focus_fill(), |lcd| {
            if i >= n {
                return;
            }
            let Some((label, q)) = qsy_row(app, store, i) else { return };
            if on {
                lcd.fill_r(10, ry, 220, 19, 1, BLUE);
            }
            lcd.text4(14, ry + 14, w::fit(label.as_bytes(), &UI_12, 86), &UI_12, fg, rb);
            let mut v = Buf::<24>::new();
            crate::qsy::short(&q, &mut v);
            let vw = text4_width(v.as_bytes(), &UI_12);
            lcd.text4(226 - vw, ry + 14, v.as_bytes(), &UI_12, dim, rb);
        });
    }
    // the strip under it (typing aids, who it is from) means nothing here: it shows the tag the pick would put in
    if app.dirty(R_NOTE, Mix::new().h(&0x53u8).h(&sel).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 236, 240, 60, BG, |lcd| {
            if let Some((_, q)) = qsy_row(app, store, sel) {
                let mut b = Buf::<64>::new();
                b.push("将插入 ".as_bytes());
                b.push(crate::qsy::text(q).as_bytes());
                lcd.text4(8, 249, b.as_bytes(), &UI_12, SUB, BG);
            }
        });
    }
}

/// A candidate: the word, whether it is shown in capitals, and how many bytes before it a phrase's short form
/// replaces (0 for a word).
type Cand = (Buf<16>, bool, usize);

/// Candidate `i` for `keys` after `head` (TEXT-2, TEXT-4): the dictionary's matches best first, each followed by
/// its short form, and by a phrase's when the words before it in `head` complete one (see you + later → CUL).
fn candidate(keys: &[u8], head: &[u8], i: usize) -> Option<Cand> {
    let mut k = 0;
    for n in 0.. {
        let w = crate::words::nth(keys, n)?;
        let short = crate::words::short(w.text.as_bytes()).map(|s| (s, 0));
        let phrase = crate::words::phrase(head, w.text.as_bytes());
        for c in [Some((w.text, w.caps, 0)), short.map(|(s, d)| (Buf::from(s), true, d)), phrase.map(|(s, d)| (Buf::from(s), true, d))].into_iter().flatten() {
            if k == i {
                return Some(c);
            }
            k += 1;
        }
    }
    None
}

fn candidates(keys: &[u8], head: &[u8]) -> usize {
    (0..).take_while(|&i| candidate(keys, head, i).is_some()).count()
}

/// A word as it goes in: capitals for Q-codes and shorthand, else the case chosen (Capital, CAPS, lower).
fn cased(w: &[u8], caps: bool, pcase: u8) -> Buf<16> {
    let mut b = Buf::<16>::from(w);
    let mut t = [0u8; 16];
    for (i, (o, &c)) in t.iter_mut().zip(b.as_bytes()).enumerate() {
        *o = if caps || pcase == 1 || (pcase == 0 && i == 0) { c.to_ascii_uppercase() } else { c };
    }
    let n = b.len();
    b.set(&t[..n]);
    b
}

/// What the word in progress shows as: the picked candidate, or the keys as digits when nothing matches; and
/// how many bytes of `head` it replaces (a phrase's short form).
fn pending(keys: &[u8], head: &[u8], s: Compose) -> (Buf<16>, bool, usize) {
    match candidate(keys, head, s.pick as usize) {
        Some((w, caps, drop)) => (cased(w.as_bytes(), caps, s.pcase), true, drop),
        None => (Buf::from(keys), false, 0),
    }
}

/// After a word or a mark: the next word's case. Capital starts a message and follows . ? !; CAPS stays.
fn next_case(t: &[u8], pcase: u8) -> u8 {
    let end = t.iter().rev().find(|&&c| c != b' ');
    match (pcase, end) {
        (1, _) => 1,
        (_, None | Some(b'.' | b'?' | b'!')) => 0,
        _ => 2,
    }
}

/// The 67-character limit (TEXT-5), or the comment's 40 (APRS-50): a short beep, and why in a toast.
/// 拼音上屏：选中一个字放进 `cur`（装得下才放，整字，不截半个）；两个页面的选择规则都在 pinyin::pick。
fn commit_pick(app: &mut App, s: &mut Compose, cur: &mut Buf<67>, max: usize) {
    let sel = if s.sel == super::text::SEL_SYL { 0 } else { s.sel };
    if let Some((ch, _)) = super::text::pick_t9(&s.pin, s.np, s.syl, sel) {
        let (b, len) = crate::pinyin::utf8(ch);
        if cur.len() + len <= max {
            cur.push(&b[..len]);
        } else {
            refuse_full(app, *s);
        }
    }
    s.np = 0;
    (s.sel, s.syl) = (0, 0);
}

fn refuse_full(app: &mut App, s: Compose) {
    app.beep_refused();
    if s.comment_on() {
        app.show_toast("40 characters".as_bytes(), "the comment limit".as_bytes(), false);
    } else if s.reply_on() {
        app.show_toast("45 characters".as_bytes(), "the reply limit".as_bytes(), false);
    } else {
        app.show_toast("67 characters".as_bytes(), "the APRS limit".as_bytes(), false);
    }
}

/// Room before the cursor: the 67 bytes (the comment's 40) less the bytes after it, so an insertion never
/// pushes the suffix (or half a Chinese character) off the end.
fn room(s: Compose, after: usize) -> usize {
    s.max().saturating_sub(after)
}

/// 看不见后缀时用的上限：按最坏情况给后缀留 3 字节/字（汉字就是 3 字节），宁可早一点喊满，
/// 也不会让 push 在末尾截掉半条后缀。
fn room_w(s: Compose) -> usize {
    room(s, 3 * s.tail as usize)
}

/// The word in progress goes into the text (no space); false when it can't (no word, or no room).
fn accept(app: &mut App, s: &mut Compose, t: &mut Buf<67>) -> bool {
    if app.text.is_empty() {
        return true;
    }
    let keys = app.text;
    let (w, ok, drop) = pending(keys.as_bytes(), t.as_bytes(), *s);
    if !ok {
        app.show_toast(b"No word", "# to spell it".as_bytes(), false); // TEXT-3
        return false;
    }
    if t.len() - drop + w.len() > room_w(*s) {
        refuse_full(app, *s);
        return false;
    }
    let head = *t;
    t.set(&head.as_bytes()[..head.len() - drop]);
    t.push(w.as_bytes());
    app.text.clear();
    s.pick = 0;
    s.pcase = next_case(t.as_bytes(), if s.pcase == 0 { 2 } else { s.pcase });
    true
}

impl Compose {
    /// Predictive keys on the message text (TEXT-2 to TEXT-6). True when the key was taken.
    fn pred_key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) -> bool {
        use Press::*;
        let mut s = self;
        let mut t = text_of(app, store, s);
        let keys = app.text;
        let quick_list = t.is_empty() && s.tail == 0 && keys.is_empty() && !s.quick_edit_on() && s.list & WRITE == 0;
        match (e.key, e.press) {
            (Key::Digit(d @ 2..=9), Short) => {
                if t.len() + keys.len() + 1 > room_w(s) || keys.len() >= crate::words::WORD_MAX {
                    refuse_full(app, s);
                    return true;
                }
                app.text.push(&[b'0' + d]);
                s.pick = 0;
                s.punct = 0;
            }
            // hold a digit: the digit itself (73, 146.52)
            (Key::Digit(d), Long) => {
                if !accept(app, &mut s, &mut t) {
                    return true;
                }
                if t.len() + 1 > room_w(s) {
                    refuse_full(app, s);
                    return true;
                }
                t.push(&[b'0' + d]);
                s.punct = 0;
            }
            // 1: punctuation after a word, again for the next mark
            (Key::Digit(1), Short) => {
                if s.punct > 0 && keys.is_empty() {
                    let i = s.punct as usize % PUNCT.len();
                    pop(&mut t);
                    t.push(&PUNCT[i..i + 1]);
                    s.punct = i as u8 + 1;
                } else {
                    if !accept(app, &mut s, &mut t) {
                        return true;
                    }
                    if t.len() + 1 > room_w(s) {
                        refuse_full(app, s);
                        return true;
                    }
                    t.push(&PUNCT[..1]);
                    s.punct = 1;
                }
                s.pcase = next_case(t.as_bytes(), s.pcase);
            }
            // * (marked _, and 0): the word, then a space (KEY-12)
            // TEXT-6.1: * on the quick list puts it away for an empty editor
            (Key::Star, Short) if quick_list => {}
            (Key::Star | Key::Digit(0), Short) => {
                if !accept(app, &mut s, &mut t) {
                    return true;
                }
                if !t.is_empty() && t.len() < room_w(s) {
                    t.push(b" ");
                }
                s.punct = 0;
                s.pcase = next_case(t.as_bytes(), s.pcase);
            }
            // TEXT-10: # (marked ^) goes on to multi-tap's abc, the word in progress taken first; T9's case stays
            // automatic (a capital starts a message and follows . ? !, Q-codes in capitals)
            (Key::Hash, Short) => {
                // keys that spell nothing go (TEXT-3: # to spell it), as does a word with no room
                let spelt = !keys.is_empty();
                if pending(keys.as_bytes(), t.as_bytes(), s).1 && !accept(app, &mut s, &mut t) {
                    app.text.clear();
                }
                app.text.clear();
                app.set.predictive = false;
                // 问卷 9（【天际线】）：打字档不再吃掉这一下——正文里第一次按 # 直接进拼音，和信道名编辑
                // 器一个手感。真在拼词时（有待定的 T9 词）仍是原来的「改按字母」。
                let py = s.field != 0 && crate::pinyin::present() && s.list & SVC == 0;
                (s.case, s.key, s.pick, s.punct) = (if py && !spelt { PINYIN_CASE } else { 0 }, 0, 0, 0);
            }
            (Key::Up | Key::Down, Short | Repeat) if !keys.is_empty() || quick_list => {
                let d = if e.key == Key::Up { -1 } else { 1 };
                return self.pred_knob(app, d, store);
            }
            (Key::Exit, Short) if !keys.is_empty() => {
                let mut k = keys;
                pop(&mut k);
                app.text = k;
                s.pick = 0;
            }
            (Key::Menu, Short) if quick_list => {
                // TEXT-6: the quick message goes in; OK again sends
                t = quick_text(store, s.quick as usize);
                s.pcase = next_case(t.as_bytes(), 2);
            }
            (Key::Menu, Short) if !keys.is_empty() => {
                if !accept(app, &mut s, &mut t) {
                    return true;
                }
                put_text(app, store, s, t);
                app.screen = Screen::Compose(s);
                return false; // OK goes on to send (or keep the quick message)
            }
            _ => return false,
        }
        // TEXT-6.1: whatever typed (or * on the list) puts the quick list away until the knob brings it back
        s.list |= WRITE;
        put_text(app, store, s, t);
        app.screen = Screen::Compose(s);
        true
    }

    /// The knob or ▲▼ in predictive entry: through the candidates, or the quick list (TEXT-2, TEXT-6).
    fn pred_knob(self, app: &mut App, d: i32, store: &impl ChannelStore) -> bool {
        let keys = app.text;
        if !keys.is_empty() {
            let n = candidates(keys.as_bytes(), text_of(app, store, self).as_bytes()).max(1) as i32;
            let pick = (self.pick as i32 + d).rem_euclid(n) as u8;
            app.screen = Screen::Compose(Compose { pick, ..self });
            return true;
        }
        if full_of(app, store, self).is_empty() && !self.quick_edit_on() {
            if self.list & WRITE != 0 {
                // TEXT-6.1: the quick list back on an empty message
                app.screen = Screen::Compose(Compose { list: self.list & !WRITE, tail: 0, ..self });
                return true;
            }
            let quick = (self.quick as i32 + d).rem_euclid(crate::words::QUICK as i32) as u8;
            app.screen = Screen::Compose(Compose { quick, ..self });
            return true;
        }
        false
    }
}

/// OK on the text, or PTT in compose (APRS-18): the message goes to the APRS task's queue, a word being
/// predicted taken as it stands.
pub(crate) fn send(app: &mut App, store: &impl ChannelStore) {
    let Screen::Compose(c) = app.screen else { return };
    if app.remote_tx_refused() {
        return; // LINK-19: a message is a transmission
    }
    if let Some(why) = app.kiss_holds_aprs() {
        return app.show_toast(b"Not sent", why.as_bytes(), false); // KISS-10
    }
    let mut s = c.resolved(store);
    if s.field == 1 && s.pred(app) && !app.text.is_empty() {
        let mut t = text_of(app, store, s);
        if !accept(app, &mut s, &mut t) {
            return; // it said why
        }
        put_text(app, store, s, t);
        app.screen = Screen::Compose(Compose { key: 0, pick: 0, punct: 0, ..s });
    }
    let data = store.data();
    let d = data.draft();
    // APRS-8: nothing sends without a callsign.
    if data.callsign().is_none() {
        return app.show_toast("No callsign".as_bytes(), "MENU 0 8 6 1".as_bytes(), false);
    }
    if !data.callsign().is_some_and(|c| crate::data::ax25_call_ok(c.as_bytes())) {
        return app.show_toast("Callsign over 6".as_bytes(), "no APRS".as_bytes(), false); // SETUP-13.1
    }
    let text = full_of(app, store, s);
    if d.to.is_empty() || text.is_empty() {
        return app.show_toast("Nothing to send".as_bytes(), if d.to.is_empty() { "add a recipient".as_bytes() } else { "write a message".as_bytes() }, false);
    }
    if !data.send_room() {
        // APRS-13.3: four being tried already; the draft stays for later
        return app.show_toast("未发送".as_bytes(), "还有 4 条在发".as_bytes(), false);
    }
    if data.request(Op::Send) {
        app.back();
        app.show_toast("Message queued".as_bytes(), d.to.as_bytes(), false);
    } else {
        app.show_toast("Not sent".as_bytes(), "try again".as_bytes(), false);
    }
}

impl View for Compose {
    fn name(self) -> &'static str {
        if self.comment_on() {
            "注释"
        } else if self.reply_on() {
            "自动回复文本"
        } else if self.quick_edit_on() {
            "快捷短信"
        } else {
            "写短信"
        }
    }

    /// APRS-60: hold OK on the message opens the QSY list itself — the slots and the saved channels — not a menu
    /// whose one row is that list (it had a second, the full menu, that had no business here).
    fn options(self, app: &mut App) -> bool {
        if self.field == 0 || self.quick_edit_on() {
            return false;
        }
        let sl = app.slots[app.active as usize];
        app.qsy_offer = crate::qsy::Qsy { freq: sl.vfo, tone: sl.cfg.tx_tone, offset: sl.cfg.offset };
        app.screen = Screen::Compose(Compose { qsy: 0, qtop: 0, key: 0, ..self });
        true
    }

    /// ◀▶ move the cursor in the message (TEXT-12); ▲▼ and the knob stay on the words.
    fn own_arrows(self) -> bool {
        true
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(if self.comment_on() {
            "注释".as_bytes()
        } else if self.reply_on() {
            "回复".as_bytes()
        } else if self.quick_edit_on() {
            "快捷".as_bytes()
        } else {
            "写短信".as_bytes()
        });
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let mut s = self.resolved(store);
        // APRS-60: the QSY list is up: ▲▼ pick, OK puts that QSY in the message, BACK closes it.
        if s.qsy != QSY_OFF {
            let n = qsy_count(store);
            match (e.key, e.press) {
                (Key::Up, Short | Repeat) => s.qsy = if s.qsy == 0 { n - 1 } else { s.qsy - 1 },
                (Key::Down, Short | Repeat) => s.qsy = (s.qsy + 1) % n,
                (Key::Left, Short | Repeat) if s.qsy + 3 >= n => adjust_custom(app, s.qsy + 3 - n, false),
                (Key::Right, Short | Repeat) if s.qsy + 3 >= n => adjust_custom(app, s.qsy + 3 - n, true),
                (Key::Menu, Short | Long) => return qsy_put(app, store, s.qsy),
                (Key::Exit, Long) => { app.screen = Screen::Compose(Compose { qsy: QSY_OFF, ..s }); return; }
                (Key::Exit, Short) => {
                    app.screen = Screen::Compose(Compose { qsy: QSY_OFF, ..s });
                    return;
                }
                _ => return, // the keys stay with the list while it is up
            }
            let vis = LIST_VIS as u16;
            s.qtop = if s.qsy < s.qtop {
                s.qsy
            } else if s.qsy >= s.qtop + vis {
                s.qsy + 1 - vis
            } else {
                s.qtop
            };
            app.screen = Screen::Compose(s);
            return;
        }
        // APRS-38: the address book on an empty recipient.
        if s.book_up(store) {
            let d = store.data();
            let b = super::contacts::Book::new(d);
            let n = b.len();
            let at = (s.quick as u16).min(n - 1);
            let book = match (e.key, e.press) {
                (Key::Up | Key::Down, Short | Repeat) => Some((at as i32 + if e.key == Key::Up { -1 } else { 1 }).rem_euclid(n as i32) as u16),
                (Key::Left | Key::Right, Short | Repeat) => Some(b.jump(at, if e.key == Key::Left { -1 } else { 1 })),
                (Key::Menu, Short) => {
                    if let Some((_, call, _)) = b.row(d, at) {
                        let mut to = Buf::<9>::new();
                        to.set(call.as_bytes());
                        d.request(Op::Draft(Draft { to, ..d.draft() }));
                        app.screen = Screen::Compose(Compose { field: 1, case: 0, key: 0, tail: 0, quick: 0, ..s });
                    }
                    return;
                }
                _ => None,
            };
            if let Some(k) = book {
                app.screen = Screen::Compose(Compose { quick: k as u8, ..s });
                return;
            }
        }
        // TEXT-12: ◀▶ move the cursor in the message; a word being predicted goes in first.
        // 拼音: while a candidate list is up, ◀▶ pick from it instead (text.rs does the same).
        if s.field == 1 && s.case == PINYIN_CASE && s.np > 0 {
            match e.key {
                Key::Left | Key::Right | Key::Menu | Key::Exit if matches!(e.press, Short | Repeat) => {}
                _ => {}
            }
        } else if s.field == 1 && matches!((e.key, e.press), (Key::Left | Key::Right, Short | Repeat)) {
            let mut t = text_of(app, store, s);
            if s.pred(app) && !accept(app, &mut s, &mut t) {
                return;
            }
            put_text(app, store, s, t);
            let n = crate::input::count(full_of(app, store, s).as_bytes()) as u8;
            // 一个字一个字挪（汉字 3 字节，按字节会落进字中间）
            s.tail = if e.key == Key::Left { (s.tail + 1).min(n) } else { s.tail.saturating_sub(1) };
            app.screen = Screen::Compose(Compose { key: 0, pick: 0, punct: 0, ..s });
            return;
        }
        if s.field == 1 && s.pred(app) && s.pred_key(app, e, store) {
            return;
        }
        if let Screen::Compose(c) = app.screen {
            s = c.resolved(store); // pred_key may have stored the accepted word
        }
        let data = store.data();
        let mut d = data.draft();
        let now = (app.now / 64) as u16;
        let to = s.field == 0;
        // the field being typed in, as one buffer
        let mut cur: Buf<67> = if to { Buf::from(d.to.as_bytes()) } else { text_of(app, store, s) };
        let max = if to { TO_MAX } else { room(s, after_len(app, store, s, &cur)) };
        s.punct = 0; // 1 starts a new mark after anything else (a BACK, too)
        // 拼音 (same table and keys as the channel-name editor): digits spell, ◀▶ pick, OK puts it in, BACK drops
        // a letter, # leaves for abc.
        if !to && s.case == PINYIN_CASE && matches!(e.press, Short | Repeat) {
            let mut done = true;
            match e.key {
                // 0 不是音节码：有候选就上屏（老手机的习惯），没候选当空格
                Key::Digit(0) if s.np > 0 => {
                    commit_pick(app, &mut s, &mut cur, max);
                }
                Key::Digit(0) if cur.len() < max => {
                    cur.push(b" ");
                }
                // 和信道名一样的多点触：一个键连按走它的一组字母（5: j→k→l→j）
                Key::Digit(k @ 2..=9) if matches!(e.press, Short) => {
                    if super::text::pinyin_step(&mut s.pin, &mut s.np, k) {
                        (s.sel, s.syl) = (0, 0);
                    }
                }
                // T9（beta23）：和信道名编辑器同一套方向键（▲▼ 上下换行、◀▶ 行内左右，音节行在最上面）。
                Key::Left | Key::Right | Key::Up | Key::Down if s.np > 0 => {
                    super::text::t9_move(&s.pin, s.np, &mut s.syl, &mut s.sel, e.key);
                    s.tail = 0;
                }
                Key::Menu if s.np > 0 && matches!(e.press, Short) => {
                    commit_pick(app, &mut s, &mut cur, max);
                }
                // * 带候选：先上屏再空格；没候选才是空格
                Key::Star if s.np > 0 && cur.len() + 4 <= max => {
                    commit_pick(app, &mut s, &mut cur, max);
                    cur.push(b" ");
                }
                Key::Star if s.np == 0 => {
                    if cur.len() < max {
                        cur.push(b" ");
                    }
                }
                Key::Exit if s.np > 0 => {
                    s.np -= 1;
                    (s.sel, s.syl) = (0, 0);
                }
                Key::Hash if s.np == 0 => {
                    s.case = 0;
                    s.key = 0;
                }
                _ => done = false,
            }
            if done {
                put_text(app, store, s, cur);
                app.screen = Screen::Compose(s);
                return;
            }
        }
        match (e.key, e.press) {
            (Key::Digit(k), Short) => {
                let set = TAPS[k as usize];
                let ch = |taps: u8| {
                    let c = if s.case == 2 { b'0' + k } else { set[taps as usize % set.len()] };
                    if s.case == 1 || to { c.to_ascii_uppercase() } else { c }
                };
                // the recipient takes capitals, digits and "-" only
                let ok = |c: u8| !to || c.is_ascii_alphanumeric() || c == b'-';
                let again = s.key == k + 1 && now.wrapping_sub(s.at) < (TAP_MS / 64) as u16 && s.case != 2 && !cur.is_empty();
                s.taps = if again { s.taps.wrapping_add(1) } else { 0 };
                while !ok(ch(s.taps)) {
                    s.taps = s.taps.wrapping_add(1);
                }
                if again {
                    pop(&mut cur);
                    cur.push(&[ch(s.taps)]);
                } else if cur.len() < max {
                    cur.push(&[ch(s.taps)]);
                } else if !to {
                    refuse_full(app, s);
                }
                s.key = k + 1;
                s.at = now;
            }
            // APRS-17.8: V/M sends a beacon; the draft stays as it is
            (Key::VfoMem, Short) => return super::opts::beacon_now(app, store),
            // APRS-60: V/M held puts the slot's frequency in the message as a QSY (or moves the one there)
            (Key::VfoMem, Long) if !to => {
                let f = app.slots[app.active as usize].vfo;
                let full = full_of(app, store, s);
                let c = &app.slots[app.active as usize].cfg;
                let q = crate::qsy::Qsy { freq: f, tone: c.tx_tone, offset: c.offset };
                let Some(t) = with_qsy(full.as_bytes(), q, s.max()) else {
                    return refuse_full(app, s);
                };
                cur = t;
                s.tail = 0;
                let mut tag = Buf::<24>::new();
                crate::qsy::short(&q, &mut tag);
                app.show_toast(b"QSY", tag.as_bytes(), false);
            }
            // TEXT-10: # goes round abc, ABC, 123, then T9 on the message (never to a service, APRS-39: back to abc)
            (Key::Hash, Short) if !to && s.case == 2 && s.list & SVC == 0 && !crate::pinyin::present() => {
                put_text(app, store, s, cur);
                app.set.predictive = true;
                app.text.clear();
                let t = text_of(app, store, s);
                app.screen = Screen::Compose(Compose { case: 0, key: 0, pick: 0, punct: 0, pcase: next_case(t.as_bytes(), 2), ..s });
                return;
            }
            (Key::Hash, Short) => {
                let py = !to && crate::pinyin::present() && s.list & SVC == 0;
                s.case = if py {
                    // 和信道名编辑器同一顺序：abc → 拼音 → ABC → 123 → abc
                    match s.case {
                        0 => PINYIN_CASE,
                        PINYIN_CASE => 1,
                        1 => 2,
                        _ => 0,
                    }
                } else {
                    (s.case + 1) % 3
                };
                (s.np, s.sel, s.key) = (0, 0, 0);
            }
            (Key::Star, Short) if !to && cur.len() < max => {
                cur.push(b" ");
                s.key = 0;
            }
            (Key::Exit, Short) => {
                if !cur.is_empty() {
                    pop(&mut cur);
                } else if !to && s.tail > 0 {
                    // at the start with text after the cursor: nothing before it to delete
                } else if to || s.quick_edit_on() {
                    return app.back(); // the draft stays with the APRS task
                } else {
                    s.field = 0;
                    s.case = 1;
                }
                s.key = 0;
            }
            (Key::Down | Key::Up, Short) if !s.quick_edit_on() && s.np == 0 => {
                s.field ^= 1;
                (s.key, s.tail) = (0, 0);
                s.case = if s.field == 0 { 1 } else { 0 };
            }
            (Key::Menu, Short) if to => {
                s.field = 1;
                (s.key, s.tail) = (0, 0);
                s.case = 0;
            }
            // APRS-50: the comment as typed is kept; an empty one is none
            (Key::Menu, Short) if s.comment_on() => {
                app.back();
                let gone = app.aprs_cfg().comment_text().is_empty();
                return app.show_toast("Comment".as_bytes(), if gone { b"cleared" } else { b"kept" }, false);
            }
            // APRS-57: the reply as typed; an empty one sends none
            (Key::Menu, Short) if s.reply_on() => {
                app.back();
                let gone = app.aprs_cfg().reply_text().is_empty();
                return app.show_toast("Auto reply".as_bytes(), if gone { b"cleared" } else { b"kept" }, false);
            }
            (Key::Menu, Short) if s.quick_edit_on() => {
                app.back();
                return app.show_toast("快捷短信".as_bytes(), "已保留".as_bytes(), false);
            }
            (Key::Menu, Short) => return send(app, store),
            _ => return,
        }
        if to {
            d.to.set(cur.as_bytes());
            data.request(Op::Draft(d));
        } else {
            put_text(app, store, s, cur);
        }
        app.screen = Screen::Compose(s);
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let s = self.resolved(store);
        if s.book_up(store) {
            let n = super::contacts::Book::new(store.data()).len() as i32;
            app.screen = Screen::Compose(Compose { quick: (s.quick as i32 + d).rem_euclid(n) as u8, ..s });
        } else if s.field == 1 && s.case == PINYIN_CASE && s.np > 0 {
            // Orjux (Dec 12 2026): the knob runs through the candidates too (◀▶ step one; a long list goes faster).
            let nx = super::text::t9_syl(&s.pin, s.np, s.syl).map_or(1, |(_, n)| n) as i32;
            let syl = (s.syl as i32 + d).rem_euclid(nx) as u8;
            app.screen = Screen::Compose(Compose { syl, sel: 0, ..s });
        } else if s.field == 1 && s.pred(app) {
            s.pred_knob(app, d, store);
        }
    }

    fn tick(self, app: &mut App, _: &LiveAll) {
        // The pending letter is kept once the tap time has passed: its underline goes.
        if self.key != 0 && ((app.now / 64) as u16).wrapping_sub(self.at) >= (TAP_MS / 64) as u16 {
            app.screen = Screen::Compose(Compose { key: 0, ..self });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let d = cx.store.data().draft();
        let me = self.resolved(cx.store);
        if me != self {
            app.screen = Screen::Compose(me);
            return me.render(app, lcd, cx);
        }
        app.page(lcd, 0u8);
        if self.qsy != QSY_OFF {
            qsy_list(app, lcd, cx.store, self.qsy, self.qtop);
            return;
        }
        let pred = self.pred(app);
        let keys = app.text;
        let head = text_of(app, cx.store, self);
        let full = full_of(app, cx.store, self);
        let (word, matched, drop) = if pred && !keys.is_empty() { pending(keys.as_bytes(), head.as_bytes(), self) } else { (Buf::new(), true, 0) };
        // a phrase's short form shows in place of the words it replaces (TEXT-4)
        let text = Buf::<67>::from(&head.as_bytes()[..head.len() - drop]);
        let quick_list = pred && self.field == 1 && full.is_empty() && keys.is_empty() && !self.quick_edit_on() && self.list & WRITE == 0;
        let listed = quick_list || self.book_up(cx.store);
        if listed != (self.list & LISTED != 0) {
            app.screen = Screen::Compose(Compose { list: self.list & (SVC | WRITE) | listed as u8, ..self });
        }
        let pending_tap = self.key != 0;
        // the recipient, or which quick message this is
        if app.dirty(R_TOP, Mix::new().h(&d.to).h(&self.field).h(&(pending_tap && self.field == 0)).h(&self.edit).get()) {
            if self.quick_edit_on() {
                ferrite_ui::canvas::banded(lcd, 0, 24, 240, 60, BG, |lcd| {
                    let mut b = Buf::<40>::new();
                    if self.comment_on() {
                        b.push(b"Beacon comment"); // APRS-50
                    } else if self.reply_on() {
                        b.push(b"Auto reply"); // APRS-57
                    } else {
                        let _ = uwrite!(b, "快捷短信 {}", self.edit + 1);
                    }
                    lcd.text4(8, 36, b.as_bytes(), &UI_12B, TEXT, BG);
                    let sub = if self.comment_on() {
                        "每条位置报告之后"
                    } else if self.reply_on() {
                        "发给给你发短信的人"
                    } else {
                        "# 列表：恢复出厂"
                    };
                    lcd.text4(8, 56, sub.as_bytes(), &UI_12, SUB, BG);
                });
            } else {
                field_box(lcd, 24, 34, "收件人".as_bytes(), d.to.as_bytes(), self.field == 0, pending_tap && self.field == 0, "呼号-SSID".as_bytes());
            }
        }
        // Orjux: the pinyin candidate grid (one syllable row + three rows of characters) is 116 px tall:
        // with the list up the text box gives back room (h = 70), so the strip starts at y+24+70 = 180
        // and the grid ends at 296, above the hint bar (y = 300).
        let py_up = self.case == PINYIN_CASE && self.np > 0 && self.field == 1;
        let (y, h) = (86, if py_up { 70 } else { 120 });
        let ver = cx.store.data().version();
        if self.book_up(cx.store) {
            // APRS-38, DISP-28: the book is built only when the pick or the data changed, and only the rows that
            // changed repaint (it was rebuilt from flash and its whole box repainted on every pass and step).
            if app.dirty(R_LIST_GATE, Mix::new().h(&1u8).h(&self.quick).h(&ver).get()) {
                let b = super::contacts::Book::new(cx.store.data());
                book_rows(app, lcd, cx.store.data(), &b, self.quick as u16, y, h, ver);
            }
        } else {
            app.forget(R_LIST_GATE, 1); // the book draws whole when it comes back
            let focus = self.field == 1;
            let bg = if focus { focus_fill() } else { SURFACE };
            let key = Mix::new().h(&full).h(&self.tail).h(&word).h(&self.field).h(&(pending_tap && self.field == 1)).h(&quick_list).h(&py_up).h(&self.np).any(&self.pin).get();
            // DISP-28: the quick list's box once; its rows below, each when it changes.
            let boxed = app.dirty(R_LIST_BOX, if quick_list { Mix::new().h(&2u8).h(&self.field).get() } else { Mix::new().h(&9u8).h(&key).get() });
            let full_box = boxed || !quick_list;
            if app.dirty(R_ROW, key) || boxed {
                ferrite_ui::canvas::banded(lcd, 0, y, 240, if full_box { h + 24 } else { 18 }, BG, |lcd| {
                    let label = if quick_list {
                        "快捷短信".as_bytes()
                    } else if self.comment_on() {
                        "注释".as_bytes()
                    } else {
                        "短信".as_bytes()
                    };
                    lcd.text4(8, y + 12, label, &UI_12, SUB, BG);
                    let mut c = Buf::<12>::new();
                    // 计数器跟输入走：有汉字就算字数（67 字节的短信是 22 个汉字），纯 ASCII 还算字节
                    let used_b = full.len().saturating_sub(drop) + word.len();
                    let used = crate::input::count(full.as_bytes()).saturating_sub(drop) + crate::input::count(word.as_bytes());
                    let cap = if used != used_b { self.max() / 3 } else { self.max() };
                    let _ = uwrite!(c, "{}/{}", used, cap); // TEXT-5, APRS-50
                    let cw = text4_width(c.as_bytes(), &UI_12);
                    lcd.text4(232 - cw, y + 12, c.as_bytes(), &UI_12, SUB, BG);
                    if !full_box {
                        return;
                    }
                    lcd.fill_r(8, y + 18, 224, h, 2, bg);
                    lcd.frame_r(8, y + 18, 224, h, 2, if focus { BLUE } else { LINE });
                    if !quick_list {
                        let mut all = Buf::<84>::from(text.as_bytes());
                        // 拼音没上屏时，已打的字母排在正文里（JU），上屏或删除才消失
                        if self.case == PINYIN_CASE && self.np > 0 {
                            let mut py = [0u8; 8];
                            let n = super::text::pin_text(&self.pin, self.np, self.syl, &mut py);
                            all.push(&py[..n]);
                        }
                        all.push(word.as_bytes());
                        let at = all.len();
                        all.push(&full.as_bytes()[head.len().min(full.len())..]);
                        wrap_in(lcd, 14, y + 22, 212, y + 18 + h - 4, all.as_bytes(), bg);
                        if focus {
                            let under = if !word.is_empty() { text4_width(word.as_bytes(), &UI_12) } else if pending_tap { 7 } else { 0 };
                            caret(lcd, all.as_bytes(), at, 14, y + 22, 212, under, if matched { BLUE } else { AMBER });
                        }
                    }
                });
            }
            if full_box {
                app.forget(R_LIST_ROW, LIST_VIS);
            }
            if quick_list {
                quick_rows(app, cx.store, lcd, y + 20, self.quick as usize, bg, ver);
            }
        }
        let callsign = cx.store.data().callsign();
        let marks = pred && self.field == 1 && keys.is_empty() && self.punct > 0;
        let strip = (pred, self.field, keys, self.pick, self.pcase, self.case, callsign, quick_list, head, self.list & SVC,
            (marks, self.punct, full.is_empty()));
        // 拼音的候选状态在这份 Compose 里（不在 app.text）：不加进来，打数字时这块永远不重画
        let strip = Mix::new().any(&strip).h(&self.np).h(&self.sel).h(&self.syl).any(&self.pin).get();
        if app.dirty(R_NOTE, strip) {
            // The strip's band starts where the text box ends: the box is taller while the list is up.
            let sy = y + 24 + h;
            let y = 230;
            ferrite_ui::canvas::banded(lcd, 0, sy, 240, 296 - sy, BG, |lcd| {
                // 拼音：音节、页码、候选一行，选中的反色（两行，正文框占去让出来的那一行）
                if self.case == PINYIN_CASE && self.np > 0 {
                    pinyin_strip(lcd, sy, self.np, &self.pin, self.syl, self.sel);
                    return;
                }
                if pred && self.field == 1 && !keys.is_empty() {
                    candidate_strip(lcd, y + 8, keys.as_bytes(), head.as_bytes(), self);
                } else if marks {
                    mark_strip(lcd, y + 8, self.punct);
                } else {
                    let mut b = Buf::<40>::new();
                    if let (Some(k), 1) = (super::contacts::service(d.to.as_bytes()), self.field) {
                        // APRS-39: the service's format
                        let _ = uwrite!(b, "Format: {}", super::contacts::SERVICES[k].2);
                        lcd.text4(8, y + 19, b.as_bytes(), &UI_12, AMBER, BG);
                        b.clear();
                    } else if pred && self.field == 1 {
                        b.push("输入：T9".as_bytes()); // TEXT-10
                    } else if self.case == PINYIN_CASE {
                        b.push("输入：拼音".as_bytes());
                    } else {
                        let _ = uwrite!(b, "输入：{}", ["abc", "ABC", "123"][self.case as usize % 3]);
                    }
                    if !b.is_empty() {
                        lcd.text4(8, y + 19, b.as_bytes(), &UI_12, SUB, BG);
                    }
                }
                match callsign {
                    Some(c) if !self.quick_edit_on() => {
                        let mut f = Buf::<40>::new();
                        let _ = uwrite!(f, "来自 {}", Txt(c.as_bytes()));
                        lcd.text4(8, y + 43, f.as_bytes(), &UI_12, SUB, BG);
                    }
                    None if !self.quick_edit_on() => {
                        lcd.text4(8, y + 43, "没有呼号：设置后才能发".as_bytes(), &UI_12, AMBER, BG);
                    }
                    _ => {}
                }
                // TEXT-11.1: how to write your own, and the keys the hint bar has no room for
                let help: &[u8] = if quick_list {
                    "* 或字母：自己写".as_bytes()
                } else if pred && self.field == 1 && full.is_empty() && !self.quick_edit_on() {
                    "旋钮：翻快捷短信".as_bytes()
                } else if pred && self.field == 1 && !keys.is_empty() {
                    "1 标点　按住数字：数字".as_bytes()
                } else if pred && self.field == 1 {
                    "* 空格　按住数字：数字".as_bytes()
                } else {
                    "1 标点　* 空格".as_bytes()
                };
                lcd.text4(8, y + 61, help, &UI_12, DIM, BG);
            });
        }
    }

    fn hints(self, app: &App) -> Hints {
        let pred = self.pred(app) && self.field == 1;
        if self.qsy != QSY_OFF {
            Hints::new(&[(ARROWS_UD, "选择"), ("OK", "插入"), ("BACK", "取消")])
        } else if self.field == 0 && self.list & LISTED != 0 {
            Hints::new(&[("旋钮", "选择"), ("OK", "使用"), (ARROWS_LR, "分组")]) // APRS-38
        } else if self.field == 0 {
            Hints::new(&[("OK", "下一个"), ("#", "Case"), ("BACK", "删除")])
        } else if self.case == PINYIN_CASE && self.np > 0 {
            Hints::new(&[(ARROWS_LR, "选字"), ("OK", "上屏"), ("BACK", "删")]) // 拼音
        } else if self.case == PINYIN_CASE {
            Hints::new(&[("2-9", "拼音"), ("*", "空格"), ("#", "abc")])
        } else if pred && !app.text.is_empty() {
            Hints::new(&[("旋钮", "选词"), ("*", "空格"), ("#", "abc")]) // TEXT-11
        } else if pred && self.list & LISTED != 0 {
            Hints::new(&[("旋钮", "选择"), ("OK", "插入"), ("*", "自写")]) // TEXT-6.1
        } else {
            // TEXT-10: # names the mode it goes to: abc, ABC, 123, T9 (a service's message: back to abc)
            let next = match (pred, self.case) {
                (true, _) => "abc",
                (false, 0) => "ABC",
                (false, 1) => "123",
                (false, 2) if crate::pinyin::present() && self.list & SVC == 0 => "拼音",
                (false, _) if self.list & SVC != 0 => "abc",
                (false, _) => "T9",
            };
            let ok = if self.quick_edit_on() { ("OK", "保留") } else { ("OK", "发送") };
            // the QSY list is one hold away: say so where the keys are named, not only in the manual
            Hints::new(&[ok, ("长按OK", "插QSY"), ("#", next)])
        }
    }
}

/// 拼音条（APRS 短信/留言/自动回复），两行：上行音节字母和页码，下行候选，选中的那个反色；按键说明在
/// 底部提示栏（Orjux，12-12：这里原来还有第三行说明，占地方）。
/// 旧版只把候选拼成一行，看不出 ◀▶ 停在哪个字上，也没有页码。
fn pinyin_strip(lcd: &mut impl Panel, y: i32, np: u8, pin: &[u8; 6], syl: u8, sel: u8) {
    // 0.9.14-beta9: 三行候选（一行 8 个），和正文输入框同一个 cand_grid。
    if !super::shared::cand_grid(lcd, y, np, pin, syl, sel) {
        lcd.text4(8, y + 15, "读不出，BACK 删。".as_bytes(), &UI_12, AMBER, BG);
    }
}

/// DISP-28: compose's lists repaint by row, as the channel list does: the header, the box, and each of the
/// [`LIST_VIS`] rows in its own region.
const R_LIST_BOX: usize = R_ROW + 1;
const R_LIST_ROW: usize = R_ROW + 2;
const R_LIST_GATE: usize = R_ROW + 2 + LIST_VIS;
const LIST_VIS: usize = 6;

/// The address book on an empty recipient (APRS-38), in the message box's place: which group and where in it,
/// then six rows (group, callsign, and a name, age or what a service does), the highlighted one in blue.
#[allow(clippy::too_many_arguments)]
fn book_rows(app: &mut App, lcd: &mut impl Panel, d: &dyn crate::data::Data, b: &super::contacts::Book, sel: u16, y: i32, h: i32, ver: u32) {
    let n = b.len();
    let sel = sel.min(n - 1);
    let (g, from, len) = b.group(sel);
    if app.dirty(R_ROW, Mix::new().h(&3u8).h(&sel).h(&from).h(&len).h(&g).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y, 240, 18, BG, |lcd| {
            lcd.text4(8, y + 12, "通讯录".as_bytes(), &UI_12, SUB, BG);
            let mut c = Buf::<20>::new();
            let _ = uwrite!(c, "{}/{} {}", sel - from + 1, len, super::contacts::GROUPS[g]);
            let cw = text4_width(c.as_bytes(), &UI_12);
            lcd.text4(232 - cw, y + 12, c.as_bytes(), &UI_12, SUB, BG);
        });
    }
    if app.dirty(R_LIST_BOX, Mix::new().h(&3u8).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y + 18, 240, h + 6, BG, |lcd| {
            lcd.fill_r(8, y + 18, 224, h, 2, focus_fill());
            lcd.frame_r(8, y + 18, 224, h, 2, BLUE);
        });
        app.forget(R_LIST_ROW, LIST_VIS);
    }
    let vis = LIST_VIS as u16;
    let top = sel.saturating_sub(vis - 1).min(n.saturating_sub(vis));
    for k in 0..LIST_VIS {
        let i = top + k as u16;
        let on = i == sel;
        if !app.dirty(R_LIST_ROW + k, Mix::new().h(&i).h(&on).h(&ver).h(&(i < n)).get()) {
            continue;
        }
        let ry = y + 22 + k as i32 * 19;
        let (fg, dim, rb) = if on { (BLUE_FG, BLUE_FG, BLUE) } else { (TEXT, SUB, focus_fill()) };
        ferrite_ui::canvas::banded(lcd, 10, ry, 220, 19, focus_fill(), |lcd| {
            let Some((g, call, sub)) = (i < n).then(|| b.row(d, i)).flatten() else { return };
            if on {
                lcd.fill_r(10, ry, 220, 19, 1, BLUE);
            }
            lcd.text4(14, ry + 14, ["已保存", "最近", "听到的", "服务"][g].as_bytes(), &UI_12, dim, rb);
            lcd.text4(64, ry + 14, call.as_bytes(), &UI_12B, fg, rb);
            let cx = text4_width(call.as_bytes(), &UI_12B);
            let sw = text4_width(sub.as_bytes(), &UI_12);
            if 64 + cx + 8 + sw <= 226 {
                lcd.text4(226 - sw, ry + 14, sub.as_bytes(), &UI_12, dim, rb);
            }
        });
    }
}

/// The quick messages on an empty message (TEXT-6): the highlighted one in blue, scrolled to keep it in view; each
/// row repaints only when it changes (DISP-28).
#[allow(clippy::too_many_arguments)]
fn quick_rows(app: &mut App, store: &impl ChannelStore, lcd: &mut impl Panel, y: i32, sel: usize, bg: u16, ver: u32) {
    let top = sel.saturating_sub(LIST_VIS - 1).min(crate::words::QUICK - LIST_VIS);
    for k in 0..LIST_VIS {
        let i = top + k;
        let on = i == sel;
        if !app.dirty(R_LIST_ROW + k, Mix::new().h(&i).h(&on).h(&ver).h(&bg).get()) {
            continue;
        }
        let ry = y + 2 + k as i32 * 19;
        let (fg, rb) = if on { (BLUE_FG, BLUE) } else { (TEXT, bg) };
        ferrite_ui::canvas::banded(lcd, 10, ry, 220, 19, bg, |lcd| {
            if on {
                lcd.fill_r(10, ry, 220, 19, 1, BLUE);
            }
            let mut n = Buf::<4>::new();
            let _ = uwrite!(n, "{}", i + 1);
            lcd.text4(16, ry + 14, n.as_bytes(), &UI_12, if on { BLUE_FG } else { SUB }, rb);
            lcd.text4(32, ry + 14, w::fit(quick_text(store, i).as_bytes(), &UI_12, 192), &UI_12, fg, rb);
        });
    }
}

/// The candidate strip (TEXT-11): three at a time, the picked one selected, and where it is in the list; or
/// "no word" (TEXT-3).
fn candidate_strip(lcd: &mut impl Panel, y: i32, keys: &[u8], head: &[u8], s: Compose) {
    let n = candidates(keys, head);
    if n == 0 {
        lcd.text4(8, y + 11, "No word: # to spell it".as_bytes(), &UI_12, AMBER, BG);
        return;
    }
    let from = s.pick as usize / 3 * 3;
    let mut words = [Buf::<16>::new(); 3];
    let mut k = 0;
    for (i, w) in words.iter_mut().enumerate() {
        if let Some((c, caps, _)) = candidate(keys, head, from + i) {
            *w = cased(c.as_bytes(), caps, s.pcase);
            k += 1;
        }
    }
    let items: [&[u8]; 3] = [words[0].as_bytes(), words[1].as_bytes(), words[2].as_bytes()];
    w::chips_sel(lcd, 8, y, 184, &items[..k], Some(s.pick as usize - from), BG);
    let mut c = Buf::<12>::new();
    let _ = uwrite!(c, "{}/{}", s.pick as usize + 1, n);
    let cw = text4_width(c.as_bytes(), &UI_12);
    lcd.text4(232 - cw, y + 13, c.as_bytes(), &UI_12, SUB, BG);
}

#[cfg(test)]
pub(crate) fn marks() -> &'static [u8] {
    PUNCT
}

#[cfg(test)]
pub(crate) fn taps() -> [&'static [u8]; 10] {
    TAPS
}

/// While 1 cycles the marks (TEXT-2.1): every mark, the one in the text highlighted.
fn mark_strip(lcd: &mut impl Panel, y: i32, punct: u8) {
    let mut items: [&[u8]; PUNCT.len()] = [b""; PUNCT.len()];
    for (i, it) in items.iter_mut().enumerate() {
        *it = &PUNCT[i..i + 1];
    }
    w::chips_sel(lcd, 8, y, 224, &items, Some(punct as usize - 1), BG);
}

/// The focused field's and list's fill (DISP-18.2): FOCUS, but none in night red, where FOCUS is solid red and
/// the selected row's red bar was lost in it (a Discord report, ferrite#119): red text on black, the selection the
/// one red bar.
fn focus_fill() -> u16 {
    if ferrite_ui::theme::get() == ferrite_ui::theme::NIGHT_RED { BG } else { FOCUS }
}

fn pop<const N: usize>(b: &mut Buf<N>) {
    // 删一个字（汉字 3 字节），不是删一个字节
    let t = *b;
    b.set(&t.as_bytes()[..crate::input::last(t.as_bytes())]);
}

/// A one-line field: label, a box with the value, a hint when empty.
fn field_box(lcd: &mut impl Panel, y: i32, h: i32, label: &[u8], v: &[u8], focus: bool, pending: bool, empty: &[u8]) {
    ferrite_ui::canvas::banded(lcd, 0, y, 240, h + 26, BG, |lcd| {
        lcd.text4(8, y + 12, label, &UI_12, SUB, BG);
        let bg = if focus { focus_fill() } else { SURFACE };
        lcd.fill_r(8, y + 18, 224, h, 2, bg);
        lcd.frame_r(8, y + 18, 224, h, 2, if focus { BLUE } else { LINE });
        let base = y + 18 + h / 2 + 6;
        if v.is_empty() {
            lcd.text4(16, base, empty, &UI_12, DIM, bg);
            if focus {
                lcd.fill(16, base - 13, 1, 16, BLUE);
            }
        } else {
            let wv = lcd.text4(16, base - 1, v, &UI_15B, TEXT, bg);
            if focus {
                if pending {
                    let lw = text4_width(&v[v.len() - 1..], &UI_15B);
                    lcd.fill(16 + wv - lw, base + 2, lw, 2, BLUE);
                } else {
                    lcd.fill(16 + wv + 1, base - 15, 1, 18, BLUE);
                }
            }
        }
    });
}

/// Wrapped text on a box's colour; returns the lines used.
fn wrap_in(lcd: &mut impl Panel, x: i32, y: i32, w_: i32, y_end: i32, text: &[u8], bg: u16) -> i32 {
    let mut rest = text;
    let mut line = 0;
    while !rest.is_empty() && y + (line + 1) * 17 <= y_end {
        let cut = cut_line(rest, w_);
        lcd.text4(x, y + 13 + line * 17, &rest[..cut], &UI_12, TEXT, bg);
        rest = &rest[cut..];
        line += 1;
    }
    line
}

/// Where a wrapped line ends: after the last space that fits, or where it no longer fits.
fn cut_line(s: &[u8], w_: i32) -> usize {
    if text4_width(s, &UI_12) <= w_ {
        return s.len();
    }
    let fit = w::fit(s, &UI_12, w_).len().max(1);
    match s[..fit].iter().rposition(|&c| c == b' ') {
        Some(p) if p > 0 => p + 1,
        _ => fit,
    }
}

/// The caret at `at` in the wrapped text (TEXT-12; the end when nothing is after the cursor): an underline under
/// the `under` pixels before it (a letter still being tapped, or the predicted word in progress), else a bar.
fn caret(lcd: &mut impl Panel, text: &[u8], at: usize, x: i32, y: i32, w_: i32, under: i32, c: u16) {
    // the line the cursor is on, and its text up to the cursor
    let (mut rest, mut start, mut line) = (text, 0, 0);
    let mut last: &[u8] = b"";
    while !rest.is_empty() {
        let cut = cut_line(rest, w_);
        last = &text[start..at.clamp(start, start + cut)];
        if at < start + cut || rest.len() == cut {
            break;
        }
        (rest, start, line) = (&rest[cut..], start + cut, line + 1);
    }
    let lw = text4_width(last, &UI_12);
    let base = y + 13 + line * 17;
    if under > 0 && !last.is_empty() {
        lcd.fill(x + lw - under.min(lw), base + 2, under.min(lw), 2, c);
    } else {
        lcd.fill(x + lw + 1, base - 12, 1, 15, BLUE);
    }
}

// ---- quick messages (TEXT-7) ----

/// The nine quick messages, from the Messages screen's options: OK edits one, # puts the factory text back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QuickMsgs {
    pub cur: Cursor,
}

impl View for QuickMsgs {
    fn name(self) -> &'static str {
        "Quick messages"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(b"Quick");
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let i = self.cur.sel as usize;
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Menu, Short) => {
                app.text.clear();
                app.open_screen(Screen::Compose(Compose::quick_edit(i as u8)));
            }
            (Key::Hash, Short) => {
                store.data().request(Op::Quick(i as u8, None));
                app.show_toast("Factory text".as_bytes(), crate::words::quick(i), false);
            }
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let cur = self.cur.step(d, crate::words::QUICK as u16, ROWS2, &ALL);
        app.screen = Screen::QuickMsgs(QuickMsgs { cur });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, 0u8);
        if !app.gate((self, cx.store.data().version())) {
            return;
        }
        app.list_head(lcd, "空短信时显示".as_bytes(), b"");
        let rows = self.cur.rows(crate::words::QUICK as u16, ROWS2, &ALL, |r, i| {
            let mut n = Buf::<4>::new();
            let _ = uwrite!(n, "{}", i + 1);
            let own = cx.store.data().quick(i as usize).is_some();
            let q = quick_text(cx.store, i as usize);
            let r2 = Row2 {
                tag: n.as_bytes(),
                title: q.as_bytes(),
                sub: if own { b"yours" } else { b"factory" },
                selected: i == self.cur.sel,
                ..Row2::default()
            };
            app.row2(lcd, r, &r2);
        });
        app.rows_end(lcd, rows, ROWS2, ROW2_H);
        app.list_cue(lcd, self.cur, crate::words::QUICK as u16, ROWS2, ROW2_H, rows, &ALL);
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[("OK", "编辑"), ("#", "出厂"), ("BACK", "返回")])
    }
}
