//! APRS 聊天卡片（beta43）：按台站归并短信，每个台站一张卡（最新一条、条数、未读数）；
//! OK 打开最新报文详情，OK/# 回复，和原短信列表并存、共用同一份报文存储。

use super::lists::*;
use super::shared::*;
use super::opts::Of;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Data, MsgState, Op};
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_ui::text::Buf;
use ferrite_ui::panel::Panel;
use ufmt::uwrite;

const MAX_CONV: usize = 32;
const ALL: fn(u16) -> bool = |_| true;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chat {
    pub cur: Cursor,
}

impl Chat {
    pub fn new() -> Self {
        Chat { cur: Cursor::default() }
    }
}

#[derive(Clone, Copy)]
struct Convo {
    peer: [u8; 10],
    plen: u8,
    latest: u16,
    count: u16,
    unread: u16,
}

impl Convo {
    fn peer(&self) -> &[u8] {
        &self.peer[..self.plen as usize]
    }
}

fn same_peer(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// 按台站归并（报文本身已按最新在前），每个台站只留最新一条作卡片头，并统计条数与未读数。
fn convos(d: &dyn Data, out: &mut [Convo; MAX_CONV]) -> usize {
    let mut n = 0usize;
    for k in 0..d.messages() {
        let Some(m) = d.message(k) else { continue };
        let p = m.peer.as_bytes();
        if p.is_empty() {
            continue;
        }
        if let Some(i) = out[..n].iter().position(|c| same_peer(c.peer(), p)) {
            out[i].count = out[i].count.saturating_add(1);
            if m.inbound && m.state == MsgState::Unread {
                out[i].unread = out[i].unread.saturating_add(1);
            }
        } else if n < MAX_CONV {
            let l = p.len().min(10);
            let mut c = Convo { peer: [0; 10], plen: l as u8, latest: k, count: 1, unread: 0 };
            c.peer[..l].copy_from_slice(&p[..l]);
            if m.inbound && m.state == MsgState::Unread {
                c.unread = 1;
            }
            out[n] = c;
            n += 1;
        }
    }
    n
}

impl View for Chat {
    fn name(self) -> &'static str {
        "APRS 聊天"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("APRS 聊天".as_bytes());
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let d = store.data();
        let mut cs = [Convo { peer: [0; 10], plen: 0, latest: 0, count: 0, unread: 0 }; MAX_CONV];
        let n = convos(d, &mut cs);
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Menu, Short) if (self.cur.sel as usize) < n => {
                let c = cs[self.cur.sel as usize];
                let Some(m) = d.message(c.latest) else { return };
                let Some(row) = super::msgs::row_of_msg(c.latest, d) else { return };
                let unread = m.inbound && m.state == MsgState::Unread;
                if unread && d.request(Op::MessageRead(c.latest)) {
                    app.inbox = app.inbox.saturating_sub(1);
                    app.log_unread = app.log_unread.saturating_sub(1);
                }
                app.screen = Screen::Msgs(super::msgs::Msgs { cur: Cursor { sel: row, top: row.saturating_sub(2) }, open: true, qsy: false });
            }
            (Key::Hash, Short) if (self.cur.sel as usize) < n => {
                let mut b = Buf::<10>::new();
                b.push(cs[self.cur.sel as usize].peer());
                super::msgs::compose(app, store, b.as_bytes());
            }
            (Key::Hash, Short) => super::msgs::compose(app, store, b""),
            (Key::Menu, Long) => app.open_screen(Of::Messages.screen()),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let data = store.data();
        let mut cs = [Convo { peer: [0; 10], plen: 0, latest: 0, count: 0, unread: 0 }; MAX_CONV];
        let total = convos(data, &mut cs) as u16;
        let cur = self.cur.step(d, total, ROWS2, &ALL);
        app.screen = Screen::Chat(Chat { cur });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let d = cx.store.data();
        app.page(lcd, 0);
        if !app.gate((self, d.version(), cx.dev.clock_min)) {
            return;
        }
        let tries = app.aprs_cfg().tries();
        let mut cs = [Convo { peer: [0; 10], plen: 0, latest: 0, count: 0, unread: 0 }; MAX_CONV];
        let n = convos(d, &mut cs) as u16;
        let new: u16 = cs.iter().take(n as usize).map(|c| c.unread).sum();
        let mut l = Buf::<28>::new();
        let _ = uwrite!(l, "{} 个台站", n);
        if new > 0 {
            let _ = uwrite!(l, " \u{b7} {} 新", new);
        }
        app.list_head(lcd, l.as_bytes(), b"");
        let rows = self.cur.rows(n, ROWS2, &ALL, |r, i| {
            let c = cs[i as usize];
            let Some(m) = d.message(c.latest) else { return; };
            let (mut time, mut count, mut st) = (Buf::<12>::new(), Buf::<12>::new(), Buf::<16>::new());
            clock_text(cx.dev.clock_min, m.ago_s, &mut time);
            let _ = uwrite!(count, "{} 条", c.count);
            let sc = if m.inbound { 0 } else { super::msgs::state_text(&m, tries, &mut st) };
            let r2 = Row2 {
                tag: "聊天".as_bytes(),
                title: c.peer(),
                big: true,
                right: time.as_bytes(),
                sub: m.text.as_bytes(),
                sub_right: if m.inbound { count.as_bytes() } else { st.as_bytes() },
                sub_c: if m.inbound { 0 } else { sc },
                dot: c.unread > 0,
                selected: i == self.cur.sel,
                ..Row2::default()
            };
            app.row2(lcd, r, &r2);
        });
        app.rows_end(lcd, rows, ROWS2, ROW2_H);
        app.list_cue(lcd, self.cur, n, ROWS2, ROW2_H, rows, &ALL);
        if n == 0 {
            app.empty(lcd, "还没有聊天".as_bytes(), "# 写一条".as_bytes());
        }
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[("OK", "打开"), ("#", "回复"), ("Hold MENU", "更多")])
    }
}
