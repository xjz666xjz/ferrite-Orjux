//! 问卷 9（【天际线】）：APRS 短信里的拼音输入要能用。
//!
//! 编辑器里 `#` 循环 abc → ABC → 123 → 拼音；拼音档位下数字拼音节、◀▶ 选、OK 上屏。

use super::*;
use crate::data::Data;
use crate::screens::Screen;

struct A {
    app: App,
    s: crate::sample::Sample,
    t: u32,
}

impl A {
    fn new() -> Self {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        while app.pop_cmd().is_some() {}
        let mut a = A { app, s: crate::sample::Sample::new(), t: 1000 };
        a.wait(100);
        a
    }

    fn tick(&mut self) {
        self.app.tick(self.t, &LiveAll::default(), &self.s);
    }

    fn press(&mut self, k: Key, hold: u32) {
        self.app.key_down(k, self.t, &self.s);
        let end = self.t + hold;
        while self.t < end {
            self.t += 10;
            self.tick();
        }
        self.app.key_up(k, self.t, &self.s);
        self.t += 50;
        self.tick();
    }

    fn tap(&mut self, k: Key) {
        self.press(k, 100);
    }

    fn wait(&mut self, ms: u32) {
        let end = self.t + ms;
        while self.t < end {
            self.t += 100;
            self.tick();
        }
    }
}

/// 三下 # 进拼音档，敲 6、4（ni），OK 上屏一个汉字，落进草稿正文。
#[test]
fn pinyin_types_a_chinese_character_into_an_aprs_message() {
    let mut a = A::new();
    a.app.open(crate::screens::nav::Dest::Compose);
    a.tick();
    assert!(matches!(a.app.screen(), Screen::Compose(_)), "compose opened");

    a.tap(Key::Menu); // 收件人 -> 正文
    a.tap(Key::Hash); // 第一次就进拼音
    assert!(
        matches!(a.app.screen(), Screen::Compose(c) if c.case == 3),
        "the third # reaches pinyin: {:?}",
        a.app.screen()
    );

    a.tap(Key::Digit(6));
    a.tap(Key::Digit(4));
    a.tap(Key::Menu);

    let d = a.s.draft();
    let bytes = d.text.as_bytes();
    assert!(!bytes.is_empty(), "a character went in");
    assert!(
        bytes.iter().any(|&b| b >= 0xE0),
        "it is UTF-8 Chinese, not a digit: {:?}",
        bytes
    );
}
