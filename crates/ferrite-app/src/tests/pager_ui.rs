//! 解码与警报组第 7 行的 BB 机实验入口、页面本身、OK 开关与三档速率。

use super::*;
use crate::screens::Screen;

#[test]
fn tools_tenth_row_opens_bb_pager() {
    let mut t = T::new();
    let items = crate::screens::groups::GROUP_ITEMS[3];
    assert_eq!(items.len(), 7, "解码与警报组是 7 行");
    assert_eq!(items[6].name(), "BB 机实验");
    crate::screens::groups::open_path(&mut t.app, &[4, 7], "BB 机实验", true);
    assert!(matches!(t.app.screen, Screen::Pager(_)), "第 7 行打开 BB 机实验");
    assert!(t.app.set.pocsag_on, "进页即开 POCSAG，不用再按 OK");
    let mut fb = FrameBuffer::new();
    t.render(&mut fb); // 不 panic，页面能画
    t.tap(Key::Menu);
    assert!(!t.app.set.pocsag_on, "OK 可停止 POCSAG 解码");
    t.tap(Key::Menu);
    assert!(t.app.set.pocsag_on, "再按 OK 又开");
    t.tap(Key::Digit(2));
    assert_eq!(t.app.set.pocsag_fast, 1, "2 切到 2400");
    t.tap(Key::Digit(2));
    assert_eq!(t.app.set.pocsag_fast, 2, "再按 2 切到 512");
    t.tap(Key::Digit(2));
    assert_eq!(t.app.set.pocsag_fast, 0, "第三次回到 1200");
}
