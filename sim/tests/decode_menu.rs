//! 解码与警报的 9 行菜单：第 7/8/9 行分别是 FT8、BB 机实验、寻狐测向；数字键和 OK 不能错位到下一行。

mod common;

use common::Radio;

#[test]
fn decode_menu_rows_open_their_own_screens() {
    let mut r = Radio::new();
    // Home → OK（12 宫格）→ 4 工具 → 9 解码与警报。
    // 首屏亮起前的一次按键只唤醒屏幕，先按一下 BACK 回到主屏。
    r.run("press BACK; press OK; press 4; press 9; expect screen \"Settings group\"");

    // 第 6 行 CW 解码仍留在列表里（OK 才是开关），不能被抢去开 FT8。
    r.run("press 6; press OK; expect screen \"Settings group\"");

    // 数字键直接选行：7 FT8、8 BB 机实验、9 寻狐测向。
    r.run("press 7; expect screen \"FT8\"; press BACK; expect screen \"Settings group\"");
    r.run("press 8; expect screen \"BB 机实验\"; press BACK; expect screen \"Settings group\"");
    r.run("press 9; expect screen \"Fox hunt\"; press BACK; expect screen \"Settings group\"");

    // BACK 回来停在第 9 行：▲ 到第 8 行，OK 打开 BB 机实验；BACK 再 ▼ 到第 9 行，OK 打开寻狐测向。
    r.run("press UP; press OK; expect screen \"BB 机实验\"");
    r.run("press BACK; press DOWN; press OK; expect screen \"Fox hunt\"");
}
