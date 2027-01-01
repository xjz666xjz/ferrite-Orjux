//! 按键功能（移植自原厂“可自定义按键”的做法，见 docs）：一张“键 → 功能”的映射表，存在
//! [`Settings::keymap`](crate::settings::Settings) 里。0 是出厂默认（各键现在的行为），其余是
//! 本表的编号 1..=23。
//!
//! 键位：`keymap[0..10]` 是长按数字 `1..0`（现在的十项快捷），`keymap[10]`/`keymap[11]` 是 SIDE1/SIDE2 的
//! **短按**。数字键的短按不能映射（它要输频率），侧键的长按也不能（SIDE1 长按是按住监听、SIDE2 长按是频率计）。
//!
//! 例外：`发射`（PTT）是“按住即发射”的瞬时动作，映射到侧键后由按键按下/松开直接驱动，不再有长按——
//! 按住多久都在发射（[`crate::App::key_down`]）。

use crate::chan::ChannelStore;
use crate::screens::nav::{self, Dest};
use crate::slot::Item;
use crate::App;

/// 动作：打开一个屏、切换一个设置、或一个 App 动作。
#[derive(Clone, Copy)]
pub enum Act {
    Dest(Dest),
    /// 像旋钮那样切到下一档（带提示条，和长按数字现在的做法一致）。
    Item(Item),
    /// 顺着“互抄”（长的第 9 项：VFO ⇄ 信道）那条路。
    Copy,
    /// 按住发射：只有侧键能选。
    Ptt,
    Home,
    /// 锁键 / 解锁。
    Lock,
}

pub struct Entry {
    /// 最多 2 个汉字：右列放得下（240 px 一行的值区）。
    pub name: &'static str,
    pub act: Act,
}

/// 29 个功能（0 是默认，不在这里）。顺序就是存盘的编号，改顺序会改已存映射的含义。
/// 23 号是 HF 模式（短波 0.15-18 MHz）；24 号是独立的 FM 广播；25 号是 FT8；29 号补回「收音机」子菜单入口。
pub const ACTIONS: [Entry; 29] = [
    Entry { name: "频谱", act: Act::Dest(Dest::BandScope) },
    Entry { name: "扫描", act: Act::Dest(Dest::Scan) },
    Entry { name: "亚音", act: Act::Dest(Dest::Tones) },
    Entry { name: "静噪", act: Act::Item(Item::Squelch) },
    Entry { name: "功率", act: Act::Item(Item::Power) },
    Entry { name: "监视", act: Act::Item(Item::Watch) },
    Entry { name: "步进", act: Act::Item(Item::Step) },
    Entry { name: "偏移", act: Act::Item(Item::Offset) },
    Entry { name: "反转", act: Act::Item(Item::Reverse) },
    Entry { name: "互抄", act: Act::Copy },
    Entry { name: "短信", act: Act::Dest(Dest::AprsMessages) },
    Entry { name: "定位", act: Act::Dest(Dest::GpsPosition) },
    Entry { name: "区域", act: Act::Dest(Dest::Zones) },
    Entry { name: "信道", act: Act::Dest(Dest::Browse) },
    Entry { name: "搜索", act: Act::Dest(Dest::ToneSearch) },
    Entry { name: "省电", act: Act::Item(Item::BatterySave) },
    Entry { name: "发射", act: Act::Ptt },
    Entry { name: "主屏", act: Act::Home },
    Entry { name: "锁键", act: Act::Lock },
    Entry { name: "菜单", act: Act::Dest(Dest::Hub) },
    Entry { name: "记录", act: Act::Dest(Dest::EventLog) },
    Entry { name: "航空", act: Act::Dest(Dest::Acars) },
    Entry { name: "HF模式", act: Act::Dest(Dest::HfMode) },
    Entry { name: "FM模式", act: Act::Dest(Dest::Fm) },
    Entry { name: "FT8", act: Act::Dest(Dest::Ft8) },
    // 反馈 4：APRS 一键调出（持有数字键的快捷动作，和 FT8 一样直接进组）。
    Entry { name: "APRS", act: Act::Dest(Dest::Group(5)) },
    // 原监测解码的 26 号槽位改为 FT4（同一 FT8 页面，主界面长按 0 或「设置→功能→模式」切换），保留 27/29 号已有映射不挪位。
    Entry { name: "FT4", act: Act::Dest(Dest::Ft8) },
    // 0.9.14-beta9：DTMF 拨号一键调出（27 号）——通用信令得够得着，别藏在 0 8 5 1 里。
    Entry { name: "DTMF", act: Act::Dest(Dest::DtmfDialer) },
    // 0.9.15-beta9：反馈「快捷键里没有了收音机选项」——29 号是收音机子菜单（HF 模式 / FM 广播）。
    // 追加在末尾，不改已存编号。
    Entry { name: "收音机", act: Act::Dest(Dest::Sub(3, 3)) },
];

/// 编号 → 条目（0 或越界：无）。
pub fn entry(id: u8) -> Option<&'static Entry> {
    id.checked_sub(1).and_then(|i| ACTIONS.get(i as usize))
}

/// 编号的名字；0 是「默认」。
pub fn name(id: u8) -> &'static str {
    match entry(id) {
        Some(e) => e.name,
        None => "默认",
    }
}

/// 这个编号是瞬时发射（PTT）。
pub fn is_ptt(id: u8) -> bool {
    matches!(entry(id).map(|e| e.act), Some(Act::Ptt))
}

/// 跑一个编号（0 什么也不做）。
pub fn run(app: &mut App, id: u8, store: &impl ChannelStore) {
    let Some(e) = entry(id) else { return };
    match e.act {
        Act::Dest(d) => app.open(d),
        Act::Item(i) => nav::cycle(app, i),
        Act::Copy => nav::shortcut(app, 9, store),
        Act::Ptt => app.show_toast("发射".as_bytes(), "只能给侧键".as_bytes(), false),
        Act::Home => app.go_home(),
        Act::Lock if app.locked() => app.unlock(),
        Act::Lock => {
            app.lock_keys(false);
            app.lock_toast();
        }
    }
}
