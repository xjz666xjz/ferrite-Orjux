//! Help, inside About (MENU 0 9 8; manual chapter 36, HELP-1 to HELP-6): the manual's QR code, the key card and the LEDs as
//! pages, reached with ◀▶ like the self-test. Read only, rarely opened: the text lives in slow flash.

use super::shared::*;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::qr::{MANUAL_URL, QR_SIZE};
use ferrite_ui::widgets as w;

/// A key and what it does; a row with an empty key is a section heading.
pub(crate) type Row = (&'static str, &'static str);

/// Where the action column starts; keys are drawn in bold from x = 8, as in the hint bar.
pub(crate) const ACTION_X: i32 = 80;
/// The action column's width (to an 8 px right margin).
pub(crate) const ACTION_W: i32 = 240 - 8 - ACTION_X;
const ROW_H: i32 = 18;

/// HELP-3: home's keys (Appendix B, the key card), one line each.
pub(crate) const HOME_KEYS: [Row; 15] = [
    ("Knob \x18\x19", "调谐或换信道"),
    ("\x1b\x1a", "波段或区域"),
    ("0-9", "输入频率或信道"),
    ("*", "静音槽位；小数点"),
    ("ABC", "切到下一槽位 A-B-C"), // the SLOT key, named as it is marked
    ("长按ABC", "编辑本槽位"),
    ("V/M", "VFO 或信道"),
    ("Hold V/M", "区域"),
    ("MENU", "快捷设置"),
    ("Hold MENU", "更多设置"),
    ("MENU 0", "按编号进菜单"),
    ("#", "帮助；暂停监视"), // HOME-10 (decision 376): Status is MENU 0 0
    ("Hold #", "锁键"),
    ("Hold *", "快捷菜单"),
    ("Hold BACK", "任意处回主页"),
];

/// One side-key cell's action: its mapped name, or the factory default when the cell is 0.
fn side_action(app: &App, slot: usize, default: &'static str) -> &'static str {
    let id = app.set.keymap.get(slot).copied().unwrap_or(0);
    if id == 0 || crate::keymap::entry(id).is_none() {
        default
    } else if crate::keymap::is_ptt(id) {
        "发射（按住）"
    } else {
        crate::keymap::name(id)
    }
}

/// HELP-3: the side-key page as it is configured now, not a fixed card.
/// `keymap[10]`/`[11]` are S1/S2 short, `[12]`/`[13]` their long presses. A side key mapped to PTT has no
/// short/long split: one held row, as the key behaves.
pub(crate) fn side_rows(app: &App) -> ([Row; 13], usize) {
    fn put(rows: &mut [Row; 13], n: &mut usize, key: &'static str, action: &'static str) {
        rows[*n] = (key, action);
        *n += 1;
    }
    let mut rows: [Row; 13] = [("", ""); 13];
    let mut n = 0usize;
    put(&mut rows, &mut n, "", "侧键一 (PF1)");
    let s1_ptt = crate::keymap::is_ptt(app.set.keymap.get(10).copied().unwrap_or(0))
        || crate::keymap::is_ptt(app.set.keymap.get(12).copied().unwrap_or(0));
    if s1_ptt {
        put(&mut rows, &mut n, "按住", "发射（PTT）");
    } else {
        put(&mut rows, &mut n, "短按", side_action(app, 10, "监听开或关"));
        put(&mut rows, &mut n, "长按", side_action(app, 12, "按住时监听"));
    }
    put(&mut rows, &mut n, "+ 旋钮", "静噪");
    put(&mut rows, &mut n, "+ 上下", "微调");
    put(&mut rows, &mut n, "", "侧键二 (PF2)");
    put(&mut rows, &mut n, "短按", side_action(app, 11, "开始/停止扫描"));
    put(&mut rows, &mut n, "长按", side_action(app, 13, "频率计"));
    put(&mut rows, &mut n, "+ 旋钮", "1 MHz 或 10 个信道");
    put(&mut rows, &mut n, "", "PTT");
    put(&mut rows, &mut n, "PTT A", "在 A 槽位发射");
    put(&mut rows, &mut n, "PTT B", "在 B 槽位发射");
    put(&mut rows, &mut n, "PTT+2", "音频突发");
    (rows, n)
}

/// HELP-5: the menu numbers most often wanted (MENU, then the digits).
pub(crate) const MENU_NOS: [Row; 14] = [
    ("0 0", "状态页"),
    ("0 2 1", "信道"),
    ("0 2 3", "区域"),
    ("0 2 6", "FM 广播"),
    ("0 3 1 6", "频谱"),
    ("0 3 2", "频率计"),
    ("0 3 3", "HF 模式"),
    ("0 3 5", "亚音搜索"),
    ("0 9 1", "事件记录"),
    ("0 4 1", "APRS 听到的"),
    ("0 4 2", "APRS 短信"),
    ("0 6 2", "主页布局"),
    ("0 8 2 1", "蓝牙"),
    ("0 8 7 1", "重新运行设置"),
];

/// HELP-6: what the LEDs say (DISP-17, DISP-21, DISP-30, SAFE-8.1), the colour or pattern in the key column.
pub(crate) const LEDS: [Row; 12] = [
    ("", "常亮"),
    ("红", "正在发射"),
    ("绿", "正在接收"),
    ("红，空闲", "故障：先灭后亮"),
    ("", "闪烁"),
    ("绿", "快闪：Console 已连接"),
    ("红绿红", "未读，每 2 秒"),
    ("", "息屏：电量，每 5 秒"),
    ("绿", "高于 80%"),
    ("黄", "31% 至 80%"),
    ("红", "30% 及以下"),
    ("", "菜单 0 7 6 设置"),
];

/// One key | action line at baseline `b`, or a section heading when the key is empty.
fn row(lcd: &mut impl Panel, b: i32, (key, action): Row) {
    if key.is_empty() {
        w::field(lcd, 8, 224, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&UI_12B, BLUE, BG, Align::Left) });
        return;
    }
    w::key_label(lcd, 8, b, key, "", BG, true);
    w::field(lcd, ACTION_X, ACTION_W, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
}

/// A page of rows from the top of the content area, `h` px apart, with an optional heading line.
fn rows(lcd: &mut impl Panel, head: &[u8], rows: impl Iterator<Item = Row>, h: i32) {
    let mut b = 37;
    if !head.is_empty() {
        w::field(lcd, 8, 224, 22, 40, 36, head, const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        lcd.fill(0, 41, 240, 1, LINE);
        b = 58;
    }
    for r in rows {
        row(lcd, b, r);
        b += h;
    }
}

/// HELP-4: the holds page's rows: closer than the others' so its 17 lines fit above the hint bar.
const HOLD_ROW_H: i32 = 16;

/// HELP-4: the ten hold digits, from the table the shortcut list (MENU 0 9 1 3) runs.
/// 长按数字的丝印顺序是 1..9、0；这里存的是**显示顺序**，不是 `keymap` 下标。
/// 运行时 `hold_digit(app, d)` 的 `d` 就是键值：长按 1 传 1，长按 0 传 0。帮助页必须按同一个键值查，
/// 不能把行下标 0 当成“长按 1”，否则整张表会错一位（长按 1 显示主页信道，实际是频谱）。
const DIGITS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];

/// The ten hold rows (label, action) in the order the key card lists them: 1..9, 0.
/// `i` is the display position; the digit value is `i + 1` for the first nine and 0 for the last.
pub(crate) fn digit_rows(app: &App) -> [Row; 10] {
    let mut rows: [Row; 10] = [("", ""); 10];
    for (i, row) in rows.iter_mut().enumerate() {
        let digit = if i == 9 { 0 } else { i as u8 + 1 };
        *row = (DIGITS[i], super::shortcut::name(app, digit));
    }
    rows
}

/// HELP-4: the holds that aren't digit shortcuts, before the ten (EDIT-1, KEY-26, MENU-2, KEY-5, HOME-17,
/// KEY-13; decision 376: the key holds first, as # opens this page first).
pub(crate) const HOLD_KEYS: [Row; 6] = [
    ("ABC", "编辑本槽位"),
    ("V/M", "区域"),
    ("MENU", "更多设置"),
    ("BACK", "任意处回主页"),
    ("*", "快捷菜单"),
    ("#", "锁键"),
];

/// HELP-2: the QR code, centred, and the address under it.
fn manual(lcd: &mut impl Panel) {
    const SCALE: i32 = 5;
    let side = (QR_SIZE + 8) * SCALE;
    let y = 30;
    w::manual_qr(lcd, (240 - side) / 2, y, SCALE);
    let t = y + side + 8;
    w::field(lcd, 8, 224, t, t + 17, t + 13, "在线手册".as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Center) });
    // 地址两行：43 个字符一行放不下（一行只有 224 px）
    let (l1, l2) = MANUAL_URL.split_at(MANUAL_URL.find("github.com/").map_or(MANUAL_URL.len(), |i| i + 11));
    w::field(lcd, 8, 224, t + 18, t + 35, t + 31, l1.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
    w::field(lcd, 8, 224, t + 36, t + 53, t + 49, l2.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
}

/// Which help page, drawn once per visit (the page is static).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Help {
    Manual,
    HomeKeys,
    SideKeys,
    Digits,
    MenuNos,
    Leds,
}

pub(crate) fn render(app: &mut App, lcd: &mut impl Panel, h: Help) {
    // 映射表也是这一页的内容：改完快捷键再进来要重画，不能只看页码。
    let keymap = app.set.keymap.iter().fold(0u32, |a, &k| a.rotate_left(5) ^ u32::from(k));
    if !app.dirty(R_TOP, Mix::new().any(&h).h(&keymap).get()) {
        return;
    }
    lcd.fill(0, 21, 240, 279, BG);
    match h {
        Help::Manual => manual(lcd),
        Help::HomeKeys => rows(lcd, b"", HOME_KEYS.iter().copied(), ROW_H),
        Help::SideKeys => {
            let (side, n) = side_rows(app);
            rows(lcd, b"", side[..n].iter().copied(), ROW_H)
        }
        Help::Digits => {
            // a plain array: core's iterator adapters (a zip) would land in fast flash; the heading a row of its own
            const N: usize = 1 + HOLD_KEYS.len() + 10;
            let mut all: [Row; N] = [("", ""); N];
            let digits = digit_rows(app);
            for (i, r) in all.iter_mut().enumerate() {
                *r = match i {
                    0 => ("", "快捷键 · 长按（按住）"),
                    i if i <= HOLD_KEYS.len() => HOLD_KEYS[i - 1],
                    // 现读映射表，并按真实键值查（长按 1 是 1，长按 0 是 0）。
                    i => digits[i - 1 - HOLD_KEYS.len()],
                };
            }
            rows(lcd, b"", all.iter().copied(), HOLD_ROW_H)
        }
        Help::MenuNos => rows(lcd, "先按 MENU，再按编号".as_bytes(), MENU_NOS.iter().copied(), ROW_H),
        Help::Leds => rows(lcd, b"", LEDS.iter().copied(), ROW_H),
    }
}
