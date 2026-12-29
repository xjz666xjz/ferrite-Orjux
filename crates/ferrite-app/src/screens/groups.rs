//! A settings group (MENU 0 n) and a third-level list (MENU 0 n m): one list widget for both (manual chapter
//! 11, MENU-3 to MENU-24; MenuGroup mock-up). The lists are data: [`GROUP_ITEMS`] and [`SUBS`] hold every item
//! of the manual's Appendix A with its value and help line. [`SETTINGS`] has each wired setting once: its path,
//! its field, how it shows and steps, and what the Radio task is told; [`wired`] (the live value), [`change`] (the
//! knob) and [`reset`] (#) work from it, with a short match for the settings that need more. The rest show their
//! default, read only, until their feature lands.
//!
//! Keys: ▲▼ move, the knob or ◀▶ change the highlighted value (MENU-16), OK opens a screen or list, a digit
//! picks its row and opens it (MENU-5: a path typed straight through lands where it would typed slowly), #
//! resets (MENU-18), BACK goes up keeping the place (MENU-24).

use super::nav::{self, Dest};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::settings::*;
use crate::slot::Item;
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_core::msg::{CalState, Device, RadioCmd};
use ferrite_core::VERSION;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::Row;
use ufmt::uwrite;

/// One item: name, value shown until it is wired (a list shows a summary) and help line, in one string as
/// "name|value|help". One string per item, not three: 8 bytes of table per item instead of 24 (about 3 KB). The
/// help line is in the text pack (UPD-22): the string holds its number (`txtc!`, two characters).
#[derive(Clone, Copy)]
pub struct Entry(&'static str);

impl Entry {
    fn parts(self) -> (&'static str, &'static str, &'static str) {
        let (name, rest) = self.0.split_once('|').unwrap_or((self.0, ""));
        let (value, help) = rest.split_once('|').unwrap_or((rest, ""));
        (name, value, help)
    }

    pub fn name(self) -> &'static str {
        self.parts().0
    }

    /// The value shown until the setting is wired (a list shows a summary).
    pub fn value(self) -> &'static str {
        self.parts().1
    }

    /// The help line's text in the pack (MENU-15; UPD-22).
    pub fn help(self) -> Option<crate::text::Txt> {
        crate::text::code(self.parts().2)
    }
}

/// What a menu's help box says: the item's note, from the text pack (MENU-15, UPD-22: none without the pack), or
/// why the item is greyed (MENU-14).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Help {
    Note(Option<crate::text::Txt>),
    Why(&'static str),
}

impl Help {
    /// Its words (a note read from the pack: when drawn or sent, never per frame).
    pub(crate) fn load(self) -> crate::text::Text {
        match self {
            Help::Note(t) => t.map_or(crate::text::Text::EMPTY, crate::text::load),
            Help::Why(w) => crate::text::Text::from_bytes(w.as_bytes()),
        }
    }
}

/// SND-3: the beep volume (0 7 5 2), three DAC levels (decision 100).
const BEEP_VOLS: [&str; 4] = ["Low", "Mid", "High", "Max"]; // SND-3.1: Max
const G1: [Entry; 7] = [
    Entry(concat!("监视|A+B|", txtc!("Which slots are heard besides the active one."))),
    Entry(concat!("恢复|5 s|", txtc!("When a stopped scan moves on."))),
    Entry(concat!("优先检查|Every 2 s|", txtc!("Look at the priority channels."))),
    Entry(concat!("范围预设|4 presets|", txtc!("Named ranges to scan."))),
    Entry(concat!("跳过表|Empty|", txtc!("Frequencies * skipped in this scan."))),
    Entry(concat!("信道扫描||", txtc!("Pick a zone and scan its saved channels, not frequencies."))),
    Entry(concat!("高级||", txtc!("Pause time, direction, scan inputs, return to."))),
];
const G2: [Entry; 6] = [
    Entry(concat!("浏览||", txtc!("Zones, all channels, nearby, recent."))),
    Entry(concat!("添加中继||", txtc!("Frequency, shift, tone, name."))),
    Entry(concat!("区域||", txtc!("Name, scan options, priority channels."))),
    Entry(concat!("信道显示|Name|", txtc!("Name, number or frequency on home."))),
    Entry(concat!("本地区域|50 km|", txtc!("A zone of the channels within this range of you, nearest first. Needs a GPS fix or the fixed position (0 6 9)."))),
    Entry(concat!("FM 广播||", txtc!("Step, AGC, radio monitor, sleep timer."))),
];
const G3: [Entry; 10] = [
    Entry(concat!("频谱|60 bars|", txtc!("Bars, step, speed, trigger, waterfall."))),
    Entry(concat!("频率计||", txtc!("Find a nearby transmitter's frequency and sub-tone."))),
    Entry(concat!("收音机|HF · FM|", txtc!("HF mode, or the FM broadcast receiver."))),
    Entry(concat!("跨段中继||", txtc!("Repeat one slot's band on another's."))),
    Entry(concat!("亚音搜索||", txtc!("Find the CTCSS or DCS in use."))),
    Entry(concat!("卫星||", txtc!("Passes, pointing and Doppler for FM satellites."))),
    Entry(concat!("SSTV||", txtc!("Receive and send pictures."))),
    Entry(concat!("ACARS||", txtc!("Aircraft data messages (on trial)."))),
    // 一级菜单九格：解码与警报（MENU 0 4）并进工具的第九行，这一行是进那一组的门；第九格是 FT8。
    Entry(concat!("解码与警报|事件·寻呼|", txtc!("Every decode and alert."))),
    // 工具第 10 行：监测解码。铁路、海事、航空三个频段的入口，BB 机实验移到「解码与警报」第 7 行。
    Entry(concat!("监测解码|铁路·海事·航空|", txtc!("Rail, marine and air monitoring: start, channel groups, records."))),
];
const G4: [Entry; 9] = [
    Entry(concat!("事件记录||", txtc!("Every decode and alert."))),
    Entry(concat!("POCSAG|439.9875|", txtc!("Pager frequency and capcode filter."))),
    Entry(concat!("DTMF 解码|On|", txtc!("DTMF digits heard, on the slot's card."))),
    Entry(concat!("弹窗|On|", txtc!("A 3 s toast for each decode."))),
    Entry(concat!("天气警报|On|", txtc!("SAME and your location codes."))),
    Entry(concat!("CW 解码|关|", txtc!("A repeater's Morse ID, on the slot's card. Uses more battery."))),
    Entry(concat!("FT8||", txtc!("FT8 monitor (PoC)."))),
    // 工具页原来的 BB 机实验，挪进解码组第 7 行（工具第 10 行让给监测解码）。
    Entry(concat!("BB 机实验|收发|", txtc!("POCSAG: frequency, speed, capcode and pages heard."))),
    Entry("寻狐测向|RSSI|"),
];
const G5: [Entry; 10] = [
    Entry(concat!("听到的||", txtc!("Stations heard, newest first."))),
    Entry(concat!("短信||", txtc!("Messages sent to you and by you."))),
    Entry(concat!("APRS 模式|Off|", txtc!("Off, Tracker (beacons only), On, KISS or Pager."))),
    Entry(concat!("频率|144.390|", txtc!("OK types it; # the region's."))),
    Entry(concat!("本台|SSID 9|", txtc!("SSID, symbol, comment, position."))),
    Entry(concat!("信标|Off|", txtc!("When to beacon: manual, timed, smart."))),
    Entry(concat!("数字中继|Off|", txtc!("Relay others' packets."))),
    // The KISS TNC (the mailbox beside it waits until it is built, decision 245).
    Entry(concat!("KISS 端口|Bluetooth|", txtc!("Where 0 5 3's KISS goes: cable or Bluetooth."))),
    Entry(concat!("高级||", txtc!("Path, TX delay and level, FX.25."))),
    // Orjux 0.9.14-beta9：收到 QSY 怎么提醒（原来是直接弹确认页，一按 OK 就跳频）。
    Entry(concat!("QSY 提醒|询问|", txtc!("How a QSY offer arrives: ask, hint only, or off."))),
];
const G6: [Entry; 10] = [
    Entry(concat!("GPS|Auto|", txtc!("Off, Auto (when needed) or On."))),
    Entry(concat!("位置||", txtc!("Fix, satellites, position, grid."))),
    Entry(concat!("坐标|DDM|", txtc!("Decimal, DDM, DMS or grid square."))),
    Entry(concat!("单位|Metric|", txtc!("Distance, altitude and speed units."))),
    Entry(concat!("时区|UTC|", txtc!("The clock's offset from UTC."))),
    Entry(concat!("时钟|24 h|", txtc!("12 or 24 h, from GPS; OK sets it by hand."))),
    Entry(concat!("航点||", txtc!("Marked places; go to one."))),
    Entry(concat!("GPS 关闭时机|Never|", txtc!("Turn the GPS off while receiving, transmitting or both."))),
    Entry(concat!("固定位置|None|", txtc!("Used when there is no fix."))),
    Entry(concat!("地图||", txtc!("离线地图与走过的轨迹；写频器「地图」页下载区域。"))),
];
const G7: [Entry; 10] = [

    Entry(concat!("主题|Dark|", txtc!("深色、日光、夜间红、赛博朋克或彩色。"))),
    Entry(concat!("布局|Watch|", txtc!("What home shows."))),
    Entry(concat!("显示|Bars|", txtc!("S-meter, power-on message, boot screen."))),
    Entry(concat!("背光|15 s|", txtc!("Timeout, brightness, wake."))),
    Entry(concat!("声音|Beep on|", txtc!("Key beep, volume, alert tones."))),
    Entry(concat!("指示灯|RX, TX, heartbeat|", txtc!("And a flash while the screen is dark."))),
    Entry(concat!("省电|Level 1|", txtc!("Battery Save, Low Power Mode."))),
    Entry(concat!("自动关机|Off|", txtc!("Off after a time without key or signal."))),
    Entry(concat!("菜单超时|30 s|", txtc!("An idle menu returns home."))),
    // Orjux（12-14）：闹钟，旋钮每格 10 分钟；开着手台才响（关机后板上没有 RTC）。
    Entry(concat!("闹钟|关|")),];

const G8: [Entry; 10] = [
    Entry(concat!("超时|120 s|", txtc!("Transmit stops after this; a beep says so."))),
    Entry(concat!("VOX|Off|", txtc!("Voice-operated transmit."))),
    Entry(concat!("麦克风增益|8|", txtc!("Higher is louder on air: 1-12. 10-12 are for quiet mics."))),
    Entry(concat!("结束音|Off|", txtc!("A short tone as you let go of PTT."))),
    Entry(concat!("DTMF|100 ms|", txtc!("Dialer, memories, timing."))),

    Entry(concat!("呼号与标识|Empty|", txtc!("Your callsign, and CW ID."))),
    Entry(concat!("新信道防占线|Off|", txtc!("For new channels and the VFO."))),
    // Orjux（12-12）：尾音消除与 MDC1200 挪到这一级，高级只留 10 行，第 11、12 行不再被帮助框盖住。
    Entry(concat!("尾音消除|关|", txtc!("Receive, transmit or both."))),
    Entry(concat!("MDC1200|关|", txtc!("Motorola PTT-ID: off, before, after or both sides of a voice transmission."))),
    Entry(concat!("高级||", txtc!("Subtone level, phases, Extend TX, Dry TX, MDC ID, audio filters."))),

];
const G9: [Entry; 9] = [

    Entry(concat!("按键与锁定|手动锁|", txtc!("Auto lock, key test, shortcuts."))),
    Entry(concat!("连接|BT off|", txtc!("Bluetooth, link status, cable port."))),
    Entry(concat!("PIN 与锁|Off|", txtc!("PIN lock, channel-only mode, PIN."))),
    Entry(concat!("区域|Not set|", txtc!("Your amateur bands and defaults."))),
    Entry(concat!("静噪|Chip|", txtc!("Decided by the chip as stock, or in software."))),
    Entry(concat!("SSB 补丁||", txtc!("USB, LSB and CW in HF mode."))),
    Entry(concat!("设置与重置||", txtc!("Run setup again, reset settings."))),
    Entry(concat!("关于||", txtc!("Version, identity, checks, battery."))),
    Entry(concat!("高级||", txtc!("Squelch, calibration, terminal colour, MCU clock."))),

];
/// The nine groups' items (MENU 0 1 to MENU 0 9).
pub(crate) const GROUP_ITEMS: [&[Entry]; 9] = [&G1, &G2, &G3, &G4, &G5, &G6, &G7, &G8, &G9];
/// Short names for the status bar (up to 10 characters).
const SHORT: [&str; 9] = ["扫描", "信道", "工具", "解码", "APRS", "GPS", "显示", "发射", "系统"];

/// 一级菜单的格号：内部组号 4 是「解码与警报」（已并进工具第 9 行，没有格子），排到 9；
/// 其余 5…9 依次前移一位，正好对上格 4…8；格 9 是 FT8。只用于界面上的快捷指引，数据与存盘仍按组号。
pub(crate) fn ui_no(g: u8) -> u8 {
    match g {
        4 => 9,
        5..=9 => g - 1,
        _ => g,
    }
}

/// The third-level lists, by group and item.
pub(crate) const SUBS: [((u8, u8), &[Entry]); 24] = [
    ((1, 6), &[
        Entry(concat!("停留时间|1 min|", txtc!("# on home pauses watch this long."))),
        Entry(concat!("方向|Up|", txtc!("Scan up or down."))),
        Entry(concat!("扫输入|Off|", txtc!("Also a channel's TX frequency."))),
        Entry(concat!("返回到|Last hit|", txtc!("Where a stopped scan returns."))),
        Entry(concat!("发射后停留|关|", txtc!("After a transmission, watch waits this long with the active slot quiet; Off never waits."))),
    ]),
    ((3, 3), &[
        Entry(concat!("HF模式||", txtc!("Below 64 MHz. Everything else pauses."))),
        Entry(concat!("FM||", txtc!("The FM broadcast receiver."))),
    ]),
    ((2, 6), &[
        Entry(concat!("步进|100 kHz|", txtc!("Tuning step."))),
        Entry(concat!("AGC|Auto|", txtc!("Auto, or a fixed gain: 1 the most, 10 the least."))),
        Entry(concat!("电台监听|On|", txtc!("A slot opening interrupts the broadcast."))),
        Entry(concat!("休眠定时|Off|", txtc!("End the broadcast after a time."))),
    ]),
    ((3, 1), &[
        Entry(concat!("格数|60|", txtc!("Bars across; span is bars x step."))),
        Entry(concat!("步进|25 kHz|", txtc!("Distance between bars."))),
        Entry(concat!("扫速|10 ms|", txtc!("Time on each point."))),
        Entry(concat!("触发|Off|", txtc!("Over the line: monitor or log."))),
        Entry(concat!("瀑布行|Off|", txtc!("History under the scope."))),
        Entry(concat!("打开频谱||", txtc!("Sweep around the active slot. Home: hold 1."))),
    ]),
    ((4, 2), &[
        Entry(concat!("寻呼页||", txtc!("Pages heard, newest first."))),
        Entry(concat!("解码|Off|", txtc!("Pager mode: takes slot C from APRS."))),
        Entry(concat!("频率|439.9875|", txtc!("The pager channel, any baud; OK types it."))),
        Entry(concat!("地址码过滤|None|", txtc!("Only this capcode: OK types it, # clears it."))),
        Entry(concat!("速度|1200|", txtc!("The channel's baud: ham paging is 1200."))),
        Entry(concat!("只收有名地址|Off|", txtc!("Only pages from capcodes with a name."))),    ]),
    ((4, 5), &[
        Entry(concat!("SAME|On|", txtc!("Decode weather alerts."))),
        Entry(concat!("区域码|None|", txtc!("Up to 8 FIPS or CLC codes."))),
    ]),
    ((5, 5), &[
        Entry(concat!("SSID|7 Handheld|", txtc!("0-15 after your callsign."))),
        Entry(concat!("符号|Person|", txtc!("Your map symbol."))),
        Entry(concat!("备注|Empty|", txtc!("Up to 40 characters."))),
        Entry(concat!("位置来源|GPS|", txtc!("GPS, or always the fixed position."))),
        Entry(concat!("固定位置|None|", txtc!("Used without GPS."))),
        Entry(concat!("频率|None|", txtc!("Voice frequency in the comment; OK types it, # clears it."))),
        Entry(concat!("频差|None|", txtc!("Repeater offset with the frequency."))),
        Entry(concat!("亚音|None|", txtc!("CTCSS tone with the frequency."))),
    ]),
    ((5, 6), &[

        Entry(concat!("模式|Off|", txtc!("Manual, timed or smart."))),
        Entry(concat!("话音之后|Off|", txtc!("Beacon after you talk."))),
        Entry(concat!("功率|Low|", txtc!("Beacon and message power."))),
        Entry(concat!("遥测|Off|", txtc!("Battery, temperature, power in the comment."))),
        Entry(concat!("文字频率|All|", txtc!("How often timed beacons carry your beacon text."))),
        Entry(concat!("模糊度|Exact|", txtc!("Digits dropped from your position."))),
        Entry(concat!("Mic-E|Off|", txtc!("Short beacons with a status."))),

    ]),
    ((5, 7), &[
        Entry(concat!("数字中继|Off|", txtc!("Relay others' packets."))),
        Entry(concat!("别名|WIDE1-1|", txtc!("WIDE1-1, and your call if chosen."))),
        Entry(concat!("等待|0 s|", txtc!("Delay before relaying, 0-5 s."))),
    ]),
    ((5, 9), &[
        Entry(concat!("路径|WIDE1-1,WIDE2-1|", txtc!("The digipeater path; most use WIDE1-1,WIDE2-1."))),
        Entry(concat!("自定义路径|None|", txtc!("Your own path, like WIDE2-2: OK types it."))),
        Entry(concat!("发射延迟|300 ms|", txtc!("Carrier before data."))),
        Entry(concat!("频偏|Mid|", txtc!("报文摆幅大小；功率在 0 5 6 3。"))),
        Entry(concat!("发射 FX.25|16 bytes|", txtc!("Error correction on what you send."))),
        Entry(concat!("扬声器静音|On|", txtc!("Mute packets on the speaker."))),
        Entry(concat!("共用 VHF|APRS first|", txtc!("When A or B shares C's VHF chip: APRS first gives C long turns and A and B short looks; A·B first gives A and B their usual turns, and C misses more packets."))),
        Entry(concat!("解码记录|Off|", txtc!("Packets heard but not decoded (bad checksum) go to the event log, with the sender's best guess. For finding missed packets."))),
        Entry(concat!("自动回复|Off|", txtc!("Answer messages while you're away: who, after how long, and what. OK opens it."))),
    ]),
    // DISP-18.2: the Colour theme's colour beside the theme
    ((7, 1), &[
        Entry(concat!("主题|Dark|", txtc!("深色、日光、夜间红、赛博朋克或彩色。"))),
        Entry(concat!("颜色|磷光|", txtc!("彩色主题：磷光、琥珀、极光、冰蓝、等离子、霓虹、氙光、钠黄、镭绿。"))),
        Entry(concat!("电池图标|横条|", txtc!("状态栏电池的形状：横条、圆环、竖柱或橘子。"))),
        Entry(concat!("电池百分比|开|", txtc!("在电池图形旁显示 0-100 的数字；关掉只留图形。"))),
        Entry(concat!("电池校准|自动|", txtc!("充满电后自动学习满电点；OK 清除学习值并重新学习。"))),
    ]),
    ((7, 3), &[
        Entry(concat!("信号表|Bars|", txtc!("Bars or dBm."))),
        Entry(concat!("开机文字|Callsign|", txtc!("Off, callsign or text."))),
        Entry(concat!("启动画面|Logo|", txtc!("Logo, or the owner card."))),
        Entry(concat!("副信道监听|开|", txtc!("单槽 + 频谱：副信道也接收（频谱会让出芯片）。关掉则副信道只能发射。"))),
    ]),
    ((7, 4), &[

        Entry(concat!("超时|1 min|", txtc!("Backlight off after this."))),
        Entry(concat!("亮度|7|", txtc!("1-10; night red keeps its own."))),
        Entry(concat!("发射时息屏|关|", txtc!("Blank the screen while transmitting, to save battery; off keeps it lit for the whole transmission (the default)."))),
        Entry(concat!("唤醒方式|Keys and RX|", txtc!("What lights the screen: keys, receive, transmit."))),
        Entry(concat!("键盘灯|With screen|", txtc!("Off, with the screen, on key press, always."))),
        // Orjux（12-12）：调光两行 0 7 4 6 / 0 7 4 7 的设置行随上游功能进来了，菜单里却没有这两项，终端 dump 和
        // 写频器读设置时按路径取名字越界（写频器报 unreachable）。这里补上。
        Entry(concat!("调光|关|", txtc!("背光到时后先变暗，不直接熄灭。"))),
        Entry(concat!("调光延时|永不|", txtc!("变暗后过多久完全熄灭。"))),
    ]),
    ((7, 5), &[

        Entry(concat!("按键音|On|", txtc!("Beep on key presses."))),
        Entry(concat!("提示音量|3|", txtc!("低、中、高或最大。"))),
        Entry(concat!("警报音|On|", txtc!("Tones for alerts."))),
        Entry(concat!("到达提示音|On|", txtc!("A tone on reaching a waypoint."))),
        Entry(concat!("短信提示音|Packet|", txtc!("Sound for a message to you."))),
        Entry(concat!("短信音量|Max|", txtc!("How loud the message sound is."))),
        Entry(concat!("接收电平|原机|", txtc!("VHF/UHF and HF/broadcast loudness at the same knob: Original matches stock 0.30, Larger is a step down, Standard is the cleanest (decoders never clip)."))),    ]),

    ((7, 7), &[
        Entry(concat!("省电模式|Level 1|", txtc!("Receiver sleep: longer life, slower."))),
        Entry(concat!("低功耗模式|Off|", txtc!("One VFO, everything else off. SIDE1+SIDE2 hold: leave."))),
        Entry(concat!("自动低于|20 %|", txtc!("Auto turns it on below this battery."))),
    ]),
    ((8, 2), &[
        Entry(concat!("VOX|Off|", txtc!("Transmit when you talk."))),
        Entry(concat!("级别|5|", txtc!("Higher needs a louder voice: 1 keys easiest."))),
        Entry(concat!("尾音|2 s|", txtc!("Hang time after speech."))),
    ]),
    ((8, 5), &[
        Entry(concat!("拨号器||", txtc!("Type and send DTMF."))),
        Entry(concat!("记忆||", txtc!("16 stored sequences."))),
        Entry(concat!("速度|100 ms|", txtc!("Each tone and each gap."))),
        Entry(concat!("侧音|On|", txtc!("Hear the digits you send."))),
        Entry(concat!("起始延迟|300 ms|", txtc!("Wait after key-up so a repeater opens."))),
        Entry(concat!("DTMF ID|关|", txtc!("DTMF PTT-ID: off, before, after or both sides of a voice transmission."))),
        Entry(concat!("ID 码|无|", txtc!("DTMF digits sent as the PTT-ID: 0-9, A-D, * and #."))),
    ]),
    ((8, 6), &[
        Entry(concat!("呼号|Empty|", txtc!("For APRS, CW ID, power-on message."))),
        Entry(concat!("CW 标识|Off|", txtc!("Send your callsign in CW."))),
    ]),
    ((8, 10), &[

        Entry(concat!("亚音电平|Normal|", txtc!("CTCSS/DCS strength: raise for a deaf repeater."))),
        Entry(concat!("相位|55 Hz|", txtc!("55 Hz or a phase shift."))),
        Entry(concat!("扩展发射|Off|", txtc!("可以无视软件限制，达到硬件发射所有频率。"))),
        Entry(concat!("空发|Off|", txtc!("Key with no RF out: bench tests."))),
        Entry(concat!("MDC ID|0001|", txtc!("四位 16 进制。OK 直接打数字和 A-F，旋钮一位一位 ±1。"))),
        Entry(concat!("最近 MDC|无|", txtc!("The last MDC1200 PTT-ID heard on this channel, and how many since power-on."))),
        // Orjux（12-12）：话音滤波四项（SND-15）排在 MDC 三行之后，路径 0 8 10 7 到 0 8 10 10。
        Entry(concat!("发射高通|开|", txtc!("切掉话音里的低频闷声。"))),
        Entry(concat!("预加重|开|", txtc!("发射预加重：高音更清楚。"))),
        Entry(concat!("接收高通|开|", txtc!("切掉接收里的低频噪声。"))),
        Entry(concat!("去加重|开|", txtc!("接收去加重：话音还原自然。"))),
    ]),
    ((9, 1), &[

        Entry(concat!("自动锁键|Off|", txtc!("Lock the keys after a time."))),
        Entry(concat!("按键测试||", txtc!("Each key's code, name and press."))),
        Entry(concat!("快捷||", txtc!("What holding each digit on home does."))),
        Entry(concat!("快捷键|14 项|")),
        // Orjux（12-12）：0 9 1 4 是快捷键页，上游的 PTT B 设置挪到第 5 行。
        Entry(concat!("PTT B|发射 B|", txtc!("PTT B 键：发射 B 信道，或打开快捷菜单。"))),
    ]),
    ((9, 2), &[
        Entry(concat!("蓝牙|Off|", txtc!("The Bluetooth link to Ferrite Console."))),
        Entry(concat!("连接状态||", txtc!("Cable and Bluetooth now."))),
        Entry(concat!("串口|Auto|", txtc!("Auto, link or terminal; KISS is 0 5 8."))),
    ]),
    ((9, 3), &[
        Entry(concat!("PIN 锁|Off|", txtc!("Ask for the PIN at power on, or unlock too."))),
        Entry(concat!("仅信道模式|Off|", txtc!("Hide VFO and editing."))),
        Entry(concat!("修改 PIN|None|", txtc!("Type a new PIN; the old one first."))),
    ]),
    ((9, 7), &[
        Entry(concat!("重跑初始设置||", txtc!("The first-boot questions."))),
        Entry(concat!("重置||", txtc!("Everything but calibration."))),
        Entry(concat!("语言|中文|", txtc!("中文或 English，重启后生效。"))),
    ]),
    ((9, 9), &[
        Entry(concat!("高级静噪||", txtc!("Thresholds per band."))),
        Entry(concat!("校准||", txtc!("The factory calibration, read only."))),
        Entry(concat!("终端配色|Off|", txtc!("ANSI colour on the cable terminal."))),
        Entry(concat!("芯片主频|Dynamic|", txtc!("Fast only while needed, or always."))),
        // TERM-28: the cable log is in bench builds only; last, so the items above keep their numbers.
        #[cfg(feature = "bench")]
        Entry(concat!("串口日志|Off|", txtc!("Plain log on the cable at power on."))),
    ]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Group {
    /// MENU 0 g, and m for a third-level list (0: the group itself).
    pub g: u8,
    pub sub: u8,
    pub row: u8,
}

impl Group {
    pub fn items(self) -> &'static [Entry] {
        items(self.g, self.sub)
    }

    /// The highlighted item's path after MENU 0: g, m and (in a list) the item.
    pub(crate) fn path(self, row: u8) -> ([u8; 3], usize) {
        if self.sub == 0 { ([self.g, row + 1, 0], 2) } else { ([self.g, self.sub, row + 1], 3) }
    }

    fn set_row(self, app: &mut App, row: u8) {
        app.screen = Screen::Group(Group { row, ..self });
        if let Some(i) = memo(self.g, self.sub) {
            let b = &mut app.group_rows[i / 2];
            *b = if i % 2 == 0 { *b & 0xF0 | row & 0x0F } else { *b & 0x0F | row << 4 }; // MENU-24
        }
    }

    /// MENU-24: a group (or third-level list) opens on its last item.
    pub(crate) fn reopen(app: &App, g: u8, sub: u8) -> Self {
        let row = memo(g, sub).map_or(0, |i| app.group_rows[i / 2] >> (i % 2 * 4) & 0x0F);
        let n = items(g, sub).len() as u8;
        Group { g, sub, row: if row < n { row } else { 0 } }
    }
}

/// MENU-24: a group (or third-level list) just opened by plain menu navigation (MENU 0's digit or OK, a group's
/// row) goes to its remembered row; one opened to a setting (the Status page, a shortcut) keeps that setting.
pub(crate) fn restore_row(app: &mut App) {
    if let Screen::Group(g) = app.screen {
        app.screen = Screen::Group(Group::reopen(app, g.g, g.sub));
    }
}

/// The nine groups and the third-level lists: where each keeps its last item (MENU-24).
pub(crate) const MEMO_BYTES: usize = (9 + SUBS.len()).div_ceil(2);

/// A group's (g 1-9, sub 0) or third-level list's place in [`App`]'s `group_rows`, in nibbles.
pub(crate) fn memo(g: u8, sub: u8) -> Option<usize> {
    match sub {
        0 => (1..=9).contains(&g).then(|| g as usize - 1),
        _ => SUBS.iter().position(|(p, _)| *p == (g, sub)).map(|i| 9 + i),
    }
}

/// The menu item at path `p` (MENU 0 g i, or MENU 0 g s i): its name, its shown value and its help line.
pub(crate) fn entry_of(p: &[u8]) -> Option<Entry> {
    match *p {
        [g, i] => items(g, 0).get((i as usize).checked_sub(1)?).copied(),
        [g, s, i] => items(g, s).get((i as usize).checked_sub(1)?).copied(),
        _ => None,
    }
}

pub(crate) fn items(g: u8, sub: u8) -> &'static [Entry] {
    if sub == 0 {
        return GROUP_ITEMS[(g as usize).clamp(1, 9) - 1];
    }
    SUBS.iter().find(|(p, _)| *p == (g, sub)).map_or(&[], |(_, l)| l)
}

/// Why an item can't be used here, if it can't (MENU-14).
pub(crate) fn greyed(app: &App, p: &[u8]) -> Option<&'static str> {
    match p {
        [5, 6, 1] if app.set.kiss_on() => app.kiss_holds_aprs(), // KISS-10 (0 5 3 stays open: it turns KISS off)
        [8, 10, 4] if !app.radio.tx_built => Some("not in this build"), // TX-48
        [8, 10, 4] if app.remote_in => Some("on the radio only"), // TX-48: never the link's (LINK-19)
        // SND-15.1: nothing transmits here (shorter than 0 8 10 4's words: the reason is the row's value, MENU-14,
        // and these names are longer)
        [8, 10, 7..=10] if !app.radio.tx_built => Some("receive only"),
        [7, 4, 7] if !app.set.dim => Some("Dim is off"), // DISP-15.9
        _ => None,
    }
}

/// [`greyed`], plus what is greyed on the radio's menu only (DISP-18.3: 0 7 1 2, the Colour theme's colour, unless
/// the theme is Colour). The terminal, its dumps and Console still set and save it, so a dump made in another
/// theme keeps the colour picked.
pub(crate) fn greyed_on_menu(app: &App, p: &[u8]) -> Option<&'static str> {
    match p {
        [7, 1, 2] if app.set.theme != ferrite_ui::theme::COLOR => Some("仅彩色主题"),
        _ => greyed(app, p),
    }
}

/// What the Radio task is told after a setting changes (the knob, #, the terminal).
#[derive(Clone, Copy)]
enum Tell {
    Nothing,
    ScanTx,
    BeepVol,
    Vox,
    MicGain,
    /// 0 8 8 6（Orjux）：接收电平换了档。
    RxLevel,
    TxTimeout,
    TxTones,
    SlotTones,
    BusyDefault,
    MsgVol,
    /// 副信道监听开关（报告 19）：改了立刻把新的监听集合告诉 Radio 任务。
    SubRx,
    AprsMute,
    /// BCR-32, HF-35: the SI4732's receive settings.
    SiOpts,

    /// TONE-21: the talk permit's sequence (all 0 ms while it is off).
    Permit,
    /// SND-15: the BK4829's voice filters.
    AudioFilters,

}

/// How a setting in [`SETTINGS`] shows, steps and resets.
#[derive(Clone, Copy)]
enum Kind {
    /// Two values (Off/On, or the two names given): any knob step flips it.
    Flip(&'static [&'static str; 2]),
    /// One of a list's values, round and round.
    Pick(&'static [&'static str]),
    /// 0 to n - 1, round and round, shown by the function.
    Round(u8, fn(u8, &mut Buf<24>)),
    /// lo to hi in steps, stopping at the ends, shown by the function.
    Level(u8, u8, u8, fn(u8, &mut Buf<24>)),
    /// Shown, stepped and reset by name in [`wired`], [`change`] and [`reset`] (more than one field, a typed
    /// value, a store of its own, or a step of its own).
    Special,
}

/// One setting: its menu path (a 0 ends a two-number path), whether the terminal's `set` and `dump` take it
/// (TERM-12, TERM-13), how it behaves, the `Settings` field it reads and writes as a number (a bool is 0 or 1),
/// and what the Radio task is told after a change. Its default is the field's value in `Settings::DEFAULT`.
#[derive(Clone, Copy)]
pub(crate) struct Setting {
    path: [u8; 3],
    term: bool,
    kind: Kind,
    get: fn(&Settings) -> u8,
    set: fn(&mut Settings, u8),
    tell: Tell,
}

impl Setting {
    fn path(&self) -> &[u8] {
        &self.path[..if self.path[2] == 0 { 2 } else { 3 }]
    }
}

/// A `Setting` for a field: `field!(scan_tx: bool, ...)` or `field!(theme: u8, ...)`.
macro_rules! field {
    ($path:expr, $f:ident: bool, $kind:expr, $tell:ident) => {
        Setting { path: $path, term: true, kind: $kind, get: |s| s.$f as u8, set: |s, v| s.$f = v != 0, tell: Tell::$tell }
    };
    ($path:expr, $f:ident: u8, $kind:expr, $tell:ident) => {
        Setting { path: $path, term: true, kind: $kind, get: |s| s.$f, set: |s, v| s.$f = v, tell: Tell::$tell }
    };
    ($path:expr, special) => {
        Setting { path: $path, term: true, kind: Kind::Special, get: |_| 0, set: |_, _| {}, tell: Tell::Nothing }
    };
}

/// Every value each setting can show, with its menu path (tests: the menus' widths).
#[cfg(test)]
pub(crate) fn all_values() -> std::vec::Vec<([u8; 3], std::vec::Vec<std::string::String>)> {
    let text = |b: &Buf<24>| std::string::String::from_utf8_lossy(b.as_bytes()).into_owned();
    SETTINGS
        .iter()
        .map(|st| {
            let v: std::vec::Vec<std::string::String> = match st.kind {
                Kind::Flip(l) => l.iter().map(|x| std::string::String::from(*x)).collect(),
                Kind::Pick(l) => l.iter().map(|x| std::string::String::from(*x)).collect(),
                Kind::Round(n, f) => (0..n).map(|i| { let mut b = Buf::new(); f(i, &mut b); text(&b) }).collect(),
                Kind::Level(lo, hi, step, f) => (lo..=hi).step_by(step.max(1) as usize).map(|i| { let mut b = Buf::new(); f(i, &mut b); text(&b) }).collect(),
                _ => std::vec::Vec::new(),
            };
            (st.path, v)
        })
        .collect()
}

/// Every setting the menu changes, in menu order: what the terminal's `set` takes and `dump` writes (less those
/// that change only on the radio: PIN, region, Extend TX), and for most of them all the menu needs. A new
/// setting is one row here (and its field, default and place in `persist.rs`).
#[cfg_attr(target_os = "none", link_section = ".slow_rodata")]

static SETTINGS: [Setting; 123 + cfg!(feature = "bench") as usize] = [    field!([1, 1, 0], special),

    field!([1, 2, 0], special),
    field!([1, 3, 0], scan_prio: u8, Kind::Round(SCAN_PRIOS, prio_text), Nothing),
    field!([1, 6, 1], pause_time: u8, Kind::Pick(&crate::settings::PAUSE_TIME_NAMES), Nothing),
    field!([1, 6, 5], tx_pause_time: u8, Kind::Pick(&crate::settings::TX_PAUSE_TIME_NAMES), Nothing),
    field!([1, 6, 2], scan_down: bool, Kind::Flip(&["Up", "Down"]), Nothing),
    field!([1, 6, 3], scan_tx: bool, Kind::Flip(&ON_OFF), ScanTx),
    field!([1, 6, 4], scan_return_hit: bool, Kind::Flip(&["Start", "Last hit"]), Nothing),
    field!([2, 4, 0], ch_display: u8, Kind::Pick(&crate::settings::CHANNEL_DISPLAY), Nothing),
    field!([2, 5, 0], local: u8, Kind::Pick(&crate::local::RANGES), Nothing), // CHAN-34
    field!([2, 6, 1], fm_step: u8, Kind::Round(FM_STEPS.len() as u8, fm_step_text), SiOpts),
    field!([2, 6, 2], fm_agc: u8, Kind::Round(crate::settings::AGC_MAX + 1, agc_text), SiOpts),
    field!([2, 6, 3], fm_monitor: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([2, 6, 4], fm_sleep: u8, Kind::Round(SLEEP_TIMES.len() as u8, sleep_text), Nothing),
    field!([3, 1, 1], scope_bars: u8, Kind::Round(SCOPE_BAR_COUNTS.len() as u8, bars_text), Nothing),
    field!([3, 1, 2], scope_step: u8, Kind::Round(crate::slot::STEPS.len() as u8, scope_step_text), Nothing),
    field!([3, 1, 3], special),
    field!([3, 1, 4], scope_trig: u8, Kind::Pick(&SCOPE_TRIGGERS), Nothing),
    field!([3, 1, 5], scope_wf: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([4, 2, 2], special), // DEC-20: Decode is Pager mode
    field!([4, 2, 3], special),
    field!([4, 2, 4], special),
    field!([4, 2, 5], pocsag_fast: u8, Kind::Pick(&crate::settings::PAGER_SPEEDS), Nothing), // DEC-23
    field!([4, 2, 6], pocsag_named: bool, Kind::Flip(&ON_OFF), Nothing), // DEC-24.2
    field!([4, 3, 0], dtmf_rx: bool, Kind::Flip(&ON_OFF), Nothing), // DEC-6
    field!([4, 4, 0], popups: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([4, 5, 1], same: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([4, 5, 2], special),
    field!([4, 6, 0], cw_rx: bool, Kind::Flip(&ON_OFF), Nothing), // DEC-25
    field!([9, 3, 1], special),
    field!([9, 3, 3], special),
    field!([9, 4, 0], special),
    field!([5, 3, 0], special),
    field!([5, 4, 0], special), // MENU-31: typed as a frequency
    field!([5, 5, 1], special), // APRS-30
    field!([5, 5, 2], special), // APRS-47: the symbol
    field!([5, 5, 3], special), // APRS-50: the comment
    field!([5, 5, 4], special), // APRS-31
    field!([5, 5, 6], special), // APRS-63: the announced voice frequency
    field!([5, 5, 7], special), // APRS-63: its offset
    field!([5, 5, 8], special), // APRS-63: its tone
    field!([5, 6, 1], special),
    field!([5, 6, 2], special),
    field!([5, 6, 3], special),
    field!([5, 6, 4], special), // APRS-54: telemetry
    field!([5, 6, 5], special), // APRS-50.1: the beacon text's rate
    field!([5, 7, 1], special),
    field!([5, 7, 2], special),
    field!([5, 7, 3], special),
    field!([5, 8, 0], special), // KISS-6.1: the port; KISS itself is 0 5 3's
    field!([5, 9, 1], special),
    field!([5, 9, 2], special),
    field!([5, 9, 3], special), // APRS-48: TX delay
    field!([5, 9, 4], special), // APRS-49: Deviation
    field!([5, 9, 5], special), // APRS-45
    field!([5, 9, 6], aprs_mute: bool, Kind::Flip(&ON_OFF), AprsMute), // APRS-2
    field!([5, 9, 7], aprs_share: u8, Kind::Pick(&crate::settings::APRS_SHARE), Nothing), // WATCH-17.3
    field!([5, 9, 8], decode_log: bool, Kind::Flip(&ON_OFF), Nothing), // APRS-56
    field!([5, 9, 9], special), // APRS-57: auto reply's page
    // GPS-1: Off, Auto, On in menu order (stored 0, 2, 1: the old on/off byte reads as it was, GPS-1.4)
    Setting {
        path: [6, 1, 0],
        term: true,
        kind: Kind::Pick(&crate::settings::GPS_MODES),
        get: |s| crate::settings::GPS_ORDER.iter().position(|&m| m == s.gps).unwrap_or(1) as u8,
        set: |s, v| s.gps = crate::settings::GPS_ORDER[v as usize % 3],
        tell: Tell::Nothing,
    },
    field!([6, 3, 0], coord_fmt: u8, Kind::Pick(&COORD_FORMATS), Nothing),
    field!([6, 4, 0], units: u8, Kind::Pick(&UNITS), Nothing),
    field!([6, 5, 0], tz: u8, Kind::Round(TIME_ZONES.len() as u8, zone_text), Nothing),
    field!([6, 6, 0], special),
    field!([6, 8, 0], gps_rxtx: u8, Kind::Pick(&GPS_RXTX), Nothing),
    field!([7, 1, 1], theme: u8, Kind::Pick(&THEMES), Nothing),
    field!([7, 1, 2], theme_color: u8, Kind::Pick(&COLORS), Nothing), // DISP-18.2
    field!([7, 1, 3], battery_shape: u8, Kind::Pick(&crate::settings::BATTERY_SHAPES), Nothing), // SBAR-27
    field!([7, 1, 4], battery_show_percent: bool, Kind::Flip(&ON_OFF), Nothing), // SBAR-27.1
    field!([7, 2, 0], layout: u8, Kind::Pick(&LAYOUTS), Nothing),
    field!([7, 3, 1], smeter_dbm: bool, Kind::Flip(&["Bars", "dBm"]), Nothing),
    field!([7, 3, 2], pon: u8, Kind::Pick(&POWER_ON), Nothing),
    field!([7, 3, 3], boot_card: u8, Kind::Pick(&BOOT_SCREENS), Nothing),
    field!([7, 3, 4], sub_rx: bool, Kind::Flip(&ON_OFF), SubRx), // report 19: 副信道在单槽+频谱里是否接收
    field!([7, 4, 1], backlight: u8, Kind::Round(BACKLIGHT_TIMES.len() as u8, backlight_text), Nothing),
    field!([7, 4, 2], special),
    // DISP-26, Orjux (Dec 8, 2026): asked for as "发射时息屏, default off". The stored bit stays the upstream
    // `tx_light` (true: lit through a transmission), so a record keeps its meaning; the menu shows the inverse.
    Setting {
        path: [7, 4, 3],
        term: true,
        kind: Kind::Flip(&ON_OFF),
        get: |s| !s.tx_light as u8,
        set: |s, v| s.tx_light = v == 0,
        tell: Tell::Nothing,
    },
    field!([7, 4, 4], wake_on: u8, Kind::Pick(&WAKE_ON), Nothing),
    field!([7, 4, 5], keypad_light: u8, Kind::Pick(&KEYPAD_LIGHTS), Nothing),
    field!([7, 4, 6], dim: bool, Kind::Flip(&ON_OFF), Nothing), // DISP-15.8
    field!([7, 4, 7], dim_off: u8, Kind::Round(DIM_OFF_TIMES.len() as u8, dim_off_text), Nothing), // DISP-15.9
    field!([7, 5, 1], key_beep: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([7, 5, 2], beep_vol: u8, Kind::Level(1, 4, 1, beep_vol_text), BeepVol),
    field!([7, 5, 3], alert_tones: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([7, 5, 4], arrival_tone: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([7, 5, 5], special), // APRS-6.1
    field!([7, 5, 6], msg_vol: u8, Kind::Pick(&ferrite_core::tonegen::CHIME_VOLUMES), MsgVol),

    // 0 8 8 6（Orjux）：接收电平，存在 spare_temp 的第 1-2 位（最低位是界面语言）
    Setting {
        path: [7, 5, 7],
        term: true,
        kind: Kind::Pick(&crate::settings::RX_LEVEL_NAMES),
        get: |s| s.rx_level(),
        set: |s, v| s.set_rx_level(v),
        tell: Tell::RxLevel,
    },

    field!([7, 6, 0], leds: u8, Kind::Pick(&LED_MODES), Nothing),
    field!([7, 7, 1], special),
    field!([7, 7, 2], special), // PWR-24: it acts (in or out) as it changes
    field!([7, 7, 3], lpm_below: u8, Kind::Level(10, 40, 10, pct_text), Nothing),
    field!([7, 8, 0], auto_off: u8, Kind::Round(AUTO_OFF_TIMES.len() as u8, auto_off_text), Nothing),
    field!([7, 9, 0], menu_timeout: u8, Kind::Pick(&crate::settings::MENU_TIMEOUT_NAMES), Nothing),
    // Orjux（12-14）：闹钟 0 7 10。0 关，1-144 是 00:00 起每 10 分钟一格（旋钮），存进 `spare_tokens` 的尾部。
    Setting {
        path: [7, 10, 0],
        term: false,
        kind: Kind::Round(145, alarm_text),
        get: |s| s.alarm_min().map_or(0, |m| (m / 10 + 1) as u8),
        set: |s, v| s.set_alarm_min((v as u16).saturating_sub(1) * 10),
        tell: Tell::Nothing,
    },
    field!([8, 1, 0], tx_timeout: u8, Kind::Level(1, 20, 1, tx_timeout_text), TxTimeout),
    field!([8, 2, 1], vox: bool, Kind::Flip(&ON_OFF), Vox),
    field!([8, 2, 2], vox_level: u8, Kind::Level(1, 9, 1, vox_level_text), Vox),
    field!([8, 2, 3], vox_tail: u8, Kind::Round(VOX_TAILS.len() as u8, vox_tail_text), Vox),
    field!([8, 3, 0], mic_gain: u8, Kind::Level(1, ferrite_core::vox::MIC_MAX, 1, mic_gain_text), MicGain),
    field!([8, 4, 0], end_tone: u8, Kind::Pick(&END_TONE_NAMES), SlotTones),
    // 50-200 ms in 10 ms steps (DTMF-3)
    field!([8, 5, 3], dtmf_ms: u8, Kind::Level(50, 200, 10, dtmf_ms_text), TxTones),
    field!([8, 5, 4], dtmf_sidetone: bool, Kind::Flip(&ON_OFF), TxTones),
    // 0-1000 ms in 50 ms steps (DTMF-3)
    field!([8, 5, 5], dtmf_delay: u8, Kind::Level(0, 100, 5, dtmf_delay_text), TxTones),
    field!([8, 5, 6], dtmf_id_mode: u8, Kind::Pick(&DTMF_ID_MODES), TxTones),
    field!([8, 6, 2], cw_id: u8, Kind::Pick(&CW_ID_MODES), TxTones),
    field!([8, 7, 0], busy_default: bool, Kind::Flip(&ON_OFF), BusyDefault),
    field!([8, 8, 0], tail_mode: u8, Kind::Pick(&TAIL_MODES), SlotTones), // Orjux（12-12）：从高级挪到发射组
    field!([8, 9, 0], mdc_mode: u8, Kind::Pick(&MDC_MODES), Nothing),     // Orjux（12-12）：MDC1200 挪到发射组
    field!([8, 10, 1], special),
    field!([8, 10, 2], tail_phase: u8, Kind::Pick(&TAIL_PHASES), TxTones),

    field!([8, 10, 7], tx_hpf: bool, Kind::Flip(&ON_OFF), AudioFilters), // SND-15（Orjux：排在 MDC 两行之后）
    field!([8, 10, 8], preemph: bool, Kind::Flip(&ON_OFF), AudioFilters),
    field!([8, 10, 9], rx_hpf: bool, Kind::Flip(&ON_OFF), AudioFilters),
    field!([8, 10, 10], deemph: bool, Kind::Flip(&ON_OFF), AudioFilters),

    field!([9, 1, 1], auto_lock: u8, Kind::Round(AUTO_LOCK_TIMES.len() as u8, auto_lock_text), Nothing), // KEY-20
    field!([9, 1, 5], ptt_b: u8, Kind::Pick(&PTT_B_MODES), Nothing), // KEY-7.1（Orjux：0 9 1 4 是快捷键页）
    field!([9, 2, 1], bt: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([9, 2, 3], cable_port: u8, Kind::Pick(&CABLE_PORTS), Nothing),
    field!([9, 5, 0], sq_soft: bool, Kind::Flip(&["芯片", "软件"]), Nothing), // SQL-18.3, SQL-18.7: Chip first, the default
    // 界面语言：spare_temp 的最低位，重启后生效（0 中文，1 English）
    Setting {
        path: [9, 7, 3],
        term: true,
        kind: Kind::Pick(&["中文", "English"]),
        get: |s| s.spare_temp & 1,
        set: |s, v| s.spare_temp = (s.spare_temp & !1) | (v & 1),
        tell: Tell::Nothing,
    },
    field!([9, 9, 3], term_colour: bool, Kind::Flip(&ON_OFF), Nothing),
    field!([9, 9, 4], mcu_fixed: bool, Kind::Flip(&["Dynamic", "Fixed"]), Nothing), // PWR-26.5
    #[cfg(feature = "bench")]
    field!([9, 9, 5], cable_log: bool, Kind::Flip(&ON_OFF), Nothing), // TERM-28: bench builds only
];

fn row(p: &[u8]) -> Option<&'static Setting> {
    SETTINGS.iter().find(|r| r.path() == p)
}

/// The settings the terminal's `set` takes and `dump` writes, in menu order (TERM-12, TERM-13).
pub(crate) fn settable() -> impl Iterator<Item = &'static [u8]> + Clone {
    SETTINGS.iter().filter(|r| r.term).map(|r| r.path())
}

/// VOX-10: what the knob shows (and the terminal and link say) when CW ID is turned on with no callsign.
pub(crate) const CW_ID_NO_CALL: &str = "set a callsign first";

/// Why the knob won't step this setting now, in the radio's own words (its toast), when it says so; the terminal's
/// `set` (and so the link's `CMD`) gives the same reason instead of a bare "one of".
pub(crate) fn refusal(app: &App, p: &[u8]) -> Option<&'static str> {
    match p {
        [8, 6, 2] if app.set.callsign.as_bytes().is_empty() => Some(CW_ID_NO_CALL), // VOX-10
        _ => None,
    }
}

/// Whether the terminal's `set` takes this path.
pub(crate) fn is_settable(p: &[u8]) -> bool {
    row(p).is_some_and(|r| r.term)
}

fn tell(app: &mut App, t: Tell) {
    match t {
        Tell::Nothing => {}
        Tell::ScanTx => app.out.push(RadioCmd::ScanTx(app.set.scan_tx)),
        Tell::BeepVol => app.out.push(RadioCmd::BeepVol(app.set.beep_vol)),
        Tell::Vox => app.send_vox(),
        Tell::MicGain => app.out.push(app.set.mic_gains()),
        Tell::RxLevel => app.out.push(RadioCmd::RxLevel(app.set.rx_level())),
        Tell::TxTimeout => app.out.push(RadioCmd::TxTimeout(app.set.tx_timeout_s() as u16)),
        Tell::TxTones => app.send_tx_tones(),
        Tell::SlotTones => app.send_slot_tones(),
        Tell::BusyDefault => app.set_busy_default(),
        // APRS-6.2: the sound at its new volume, to hear it
        Tell::AprsMute => app.aprs_mute_sync(),
        Tell::SiOpts => app.send_si_opts(),

        Tell::Permit => app.send_permit(),
        Tell::AudioFilters => app.out.push(RadioCmd::AudioFilters(app.set.audio_filters())),

        Tell::MsgVol => app.out.push(RadioCmd::Chime { sound: app.aprs_cfg().sound.max(1), level: app.set.msg_level() }),
        Tell::SubRx => app.out.push(RadioCmd::Watch(app.watch_mask())),
    }
}

// The texts of the Round and Level settings.
fn prio_text(v: u8, b: &mut Buf<24>) {
    if v == 0 {
        b.set(b"Off");
    } else {
        let _ = uwrite!(b, "每 {} 秒", v);
    }
}

fn fm_step_text(v: u8, b: &mut Buf<24>) {
    b.set(FM_STEPS[v as usize % 3].1.as_bytes());
}

fn sleep_text(v: u8, b: &mut Buf<24>) {
    match SLEEP_TIMES[v as usize % SLEEP_TIMES.len()] {
        0 => b.set(b"Off"),
        m => {
            let _ = uwrite!(b, "{} 分", m);
        }
    }
}

fn bars_text(v: u8, b: &mut Buf<24>) {
    let _ = uwrite!(b, "{}", SCOPE_BAR_COUNTS[v as usize % 4]);
}

fn scope_step_text(v: u8, b: &mut Buf<24>) {
    b.set(crate::slot::STEPS[v as usize % crate::slot::STEPS.len()].1.as_bytes());
}

fn zone_text(v: u8, b: &mut Buf<24>) {
    let mut t = Buf::<16>::new();
    tz_text(TIME_ZONES[v as usize % TIME_ZONES.len()], &mut t);
    b.set(t.as_bytes());
}

fn pct_text(v: u8, b: &mut Buf<24>) {
    let _ = uwrite!(b, "{} %", v);
}

fn backlight_text(v: u8, b: &mut Buf<24>) {
    secs(b, BACKLIGHT_TIMES[v as usize % BACKLIGHT_TIMES.len()] as u32, "Never");
}

fn dim_off_text(v: u8, b: &mut Buf<24>) {
    secs(b, DIM_OFF_TIMES[v as usize % DIM_OFF_TIMES.len()] as u32 * 60, "永不");
}

/// 0 7 10：0 是关，其余是当天的分钟数。
fn alarm_text(v: u8, b: &mut Buf<24>) {
    if v == 0 {
        return b.set("关".as_bytes());
    }
    hhmm((v as u16 - 1) * 10, b);
}

/// 分钟数写成 HH:MM（uwrite 没有补零的格式，自己拼）。
pub(crate) fn hhmm(m: u16, b: &mut Buf<24>) {
    let (h, mi) = (m / 60, m % 60);
    let _ = uwrite!(b, "{}{}:{}{}", h / 10, h % 10, mi / 10, mi % 10);
}

fn auto_off_text(v: u8, b: &mut Buf<24>) {
    secs(b, AUTO_OFF_TIMES[v as usize % AUTO_OFF_TIMES.len()] as u32 * 60, "关");
}

fn auto_lock_text(v: u8, b: &mut Buf<24>) {
    secs(b, AUTO_LOCK_TIMES[v as usize % AUTO_LOCK_TIMES.len()] as u32, "关");
}

fn vox_tail_text(v: u8, b: &mut Buf<24>) {
    let t = VOX_TAILS[v as usize % VOX_TAILS.len()];
    if t.is_multiple_of(10) {
        let _ = uwrite!(b, "{} s", t / 10);
    } else {
        let _ = uwrite!(b, "{}.{} s", t / 10, t % 10);
    }
}

fn beep_vol_text(v: u8, b: &mut Buf<24>) {
    b.set(BEEP_VOLS[(v.clamp(1, 4) - 1) as usize % BEEP_VOLS.len()].as_bytes());
}

fn vox_level_text(v: u8, b: &mut Buf<24>) {
    let _ = uwrite!(b, "{}", v.clamp(1, 9));
}

/// VOX-15.3: Mic gain 1 to 12 (10 to 12 the pre-emphasis gain; the help line says they're for quiet mics).
fn mic_gain_text(v: u8, b: &mut Buf<24>) {
    let _ = uwrite!(b, "{}", v.clamp(1, ferrite_core::vox::MIC_MAX));
}

fn tx_timeout_text(v: u8, b: &mut Buf<24>) {
    let _ = uwrite!(b, "{} s", v.clamp(1, 20) as u16 * 30);
}

fn dtmf_ms_text(v: u8, b: &mut Buf<24>) {
    let _ = uwrite!(b, "{} ms", v.clamp(50, 200));
}

fn dtmf_delay_text(v: u8, b: &mut Buf<24>) {
    let _ = uwrite!(b, "{} ms", v.min(100) as u32 * 10);
}

/// The live value of a wired setting, and whether it differs from its default (MENU-12): the special cases by
/// name, the rest from [`SETTINGS`].
pub(crate) fn wired(app: &App, dev: &Device, p: &[u8], b: &mut Buf<24>) -> Option<bool> {
    let s = &app.set;
    let pick = |b: &mut Buf<24>, l: &[&str], i: u8| b.set(l[i as usize % l.len()].as_bytes());
    let d = match p {
        [1, 1] => {
            pick(b, &WATCH_TEXT, app.watch);
            app.watch != 1
        }
        [1, 2] => {
            resume_text(b, s.scan_resume);
            s.scan_resume != Settings::DEFAULT.scan_resume
        }
        // APRS-31: the beacon's position source; 0 5 5 5 is 0 6 9's fixed position
        [5, 5, 4] => {
            b.set(if s.aprs_fixed { b"Fixed" } else { b"GPS" });
            s.aprs_fixed
        }
        // 0 5 10 (Orjux 0.9.14-beta9): 收到 QSY 怎么提醒
        [5, 10] => {
            pick(b, &QSY_MODES, s.qsy_mode());
            s.qsy_mode() != 0
        }
        [6, 9] | [5, 5, 5] => {
            if s.fixed_on {
                b.set(&super::lists::grid(s.fixed));
            } else {
                b.set(b"None");
            }
            s.fixed_on
        }
        [4, 5, 2] => {
            let n = s.same_codes.iter().filter(|&&c| c != 0).count();
            if n == 0 {
                b.set(b"None");
            } else {
                let _ = ufmt::uwrite!(b, "{} code{}", n, if n == 1 { "" } else { "s" });
            }
            n != 0
        }
        [6, 6] => {
            pick(b, &CLOCKS, s.clock);
            if s.clock_gps {
                b.push(b", GPS");
            }
            s.clock != 0 || !s.clock_gps
        }
        [7, 3, 2] => {
            pick(b, &POWER_ON, s.pon);
            if s.pon == 2 && !s.pon_text.is_empty() {
                b.set(s.pon_text.as_bytes());
            }
            s.pon != 1
        }
        [7, 7] | [7, 7, 1] => {
            let mut t = Buf::<16>::new();
            app.item_text(Item::BatterySave, true, &mut t);
            b.set(t.as_bytes());
            app.bsave != 1
        }
        [7, 7, 2] => {
            pick(b, &LPM_MODES, s.lpm);
            if s.lpm == 2 && app.low_power() {
                b.push(b": on");
            }
            s.lpm != crate::settings::Settings::DEFAULT.lpm // Auto (2) since Oct 21, 2026: it showed as changed
        }
        [8, 6] | [8, 6, 1] => {
            b.set(if s.callsign.is_empty() { b"Empty".as_slice() } else { s.callsign.as_bytes() });
            !s.callsign.is_empty()
        }
        [8, 9] => {
            pick(b, &crate::settings::MDC_MODES, s.mdc_mode);
            s.mdc_mode != 0
        }
        [8, 10, 5] => {
            // Orjux（12-18）：四位十六进制，跟对面机器显示的一样（A-F 也打得出来）。
            let _ = uwrite!(b, "{:04X}", s.mdc_id);
            s.mdc_id != Settings::DEFAULT.mdc_id
        }
        // MDC-3 (Orjux, Dec 8 2026): what the radio heard last, the unit ID and the side it came on.
        [8, 10, 6] => {
            match app.mdc_last {
                Some(p) => {
                    // Orjux (Dec 13 2026): the unit ID as the sending radio shows it (hex); 0800, not 800 decimal.
                    let _ = uwrite!(b, "{:04X} {}", p.id, if p.op == ferrite_core::mdc::OP_PTT_POST { "后" } else { "前" });
                }
                None => b.set("无".as_bytes()),
            }
            app.mdc_heard > 0
        }
        [8, 10, 3] => {
            pick(b, &ON_OFF, s.extend_tx as u8);
            s.extend_tx
        }
        [8, 10, 4] => {
            pick(b, &ON_OFF, app.dry_tx() as u8);
            app.dry_tx()
        }
        [9, 4] => {
            b.set(s.region_name().as_bytes());
            false
        }
        [9, 6] => {
            b.set(if dev.selftest.ssb_patch { "已安装".as_bytes() } else { "未安装".as_bytes() });
            false
        }
        [9, 8] => {
            b.set(VERSION.as_bytes());
            false
        }
        [3, 1, 3] => {
            let d = s.scope_dwell.clamp(1, 100);
            let _ = uwrite!(b, "{}.{} ms", d / 10, d % 10);
            s.scope_dwell != 100
        }
        [5, 3] => {
            // APRS-29.2: Off, Tracker, On or KISS
            pick(b, &crate::settings::APRS_MODES, s.aprs_select());
            s.aprs_select() != 0
        }
        [5, 8] => {
            // KISS-6.1: the port 0 5 3's KISS uses
            pick(b, &crate::settings::KISS_VIA, s.kiss_port_kept() - 1);
            s.kiss_port_kept() != Settings::DEFAULT.kiss_via
        }
        // APRS-24.1: the Beacon row of the APRS menu shows the mode too, as Digipeat's shows its own (it said "Off"
        // whatever the mode was: ferrite#101, a radio held by timed beacons with every row reading Off)
        [5, 6] | [5, 6, 1] => {
            app.beacon_mode_text(b);
            app.aprs_cfg().beacon != 0
        }
        [5, 5, 1] => {
            // APRS-30: the number and its conventional name
            let n = app.aprs_cfg().ssid;
            let _ = uwrite!(b, "{} ", n);
            b.push(crate::aprs::SSID_NAMES[n as usize % 16].as_bytes());
            n != crate::aprs::SSID_DEFAULT
        }
        [5, 6, 3] => {
            pick(b, &crate::aprs::POWERS, app.aprs_cfg().power);
            app.aprs_cfg().power != 0
        }
        [5, 6, 2] => {
            pick(b, &ON_OFF, app.aprs_cfg().after_voice as u8);
            app.aprs_cfg().after_voice
        }
        [5, 6, 4] => {
            pick(b, &ON_OFF, app.aprs_cfg().telemetry as u8);
            app.aprs_cfg().telemetry
        }
        [5, 6, 5] => {
            pick(b, &crate::aprs::TEXT_EVERY, app.aprs_cfg().text_every);
            app.aprs_cfg().text_every != 0
        }
        // Orjux（12-18，群友反馈「模糊度改不动」）：0 5 6 6 / 0 5 6 7 两行只有 Entry，没有这边和 change/reset
        // 的分支，旋钮一拧就弹 "setting comes next"。补上：模糊度 0-4 位，Mic-E 八档。
        [5, 6, 6] => {
            pick(b, &crate::aprs::AMBIGUITY_NAMES, app.aprs_cfg().ambiguity);
            app.aprs_cfg().ambiguity != 0
        }
        [5, 6, 7] => {
            pick(b, &crate::aprs::MIC_E_NAMES, app.aprs_cfg().mic_e);
            app.aprs_cfg().mic_e != 0
        }
        // The group rows show their setting too (APRS-26).
        [5, 9, 1] => {
            b.set(app.aprs_cfg().path_name());
            app.aprs_cfg().path != crate::aprs::PATH_DEFAULT
        }
        [5, 9, 2] => {
            let c = app.aprs_cfg();
            b.set(if c.custom_text().is_empty() { b"None".as_slice() } else { c.custom_text() });
            !c.custom_text().is_empty()
        }
        // APRS-57: on or off; its settings are on its page
        [5, 9, 9] => {
            let on = app.aprs_cfg().reply_on();
            b.set(if on { b"On" } else { b"Off" });
            on
        }
        [5, 7] | [5, 7, 1] => {
            pick(b, &ON_OFF, app.aprs_cfg().digi_on() as u8);
            app.aprs_cfg().digi_on()
        }
        [5, 7, 2] => {
            pick(b, &crate::aprs::DIGI_ALIASES, app.aprs_cfg().digi_mycall() as u8);
            app.aprs_cfg().digi_mycall()
        }
        [5, 7, 3] => {
            let _ = uwrite!(b, "{} s", app.aprs_cfg().digi_wait_s());
            app.aprs_cfg().digi_wait_s() != 0
        }
        [5, 4] => {
            b.set(crate::slot::mhz3(app.aprs_freq()).as_bytes());
            app.aprs_cfg().f5k != 0
        }
        [7, 5, 5] => {
            pick(b, &ferrite_core::tonegen::CHIME_NAMES, app.aprs_cfg().sound);
            app.aprs_cfg().sound != ferrite_core::tonegen::CHIME_DEFAULT
        }
        [5, 5, 2] => {
            pick(b, &crate::aprs::SYMBOLS.map(|s| s.0), app.aprs_cfg().symbol);
            app.aprs_cfg().symbol != 0
        }
        // APRS-50: the comment, its start when long
        [5, 5, 3] => {
            let c = app.aprs_cfg();
            let t = c.comment_text();
            match t.len() {
                0 => b.set(b"Empty"),
                1..=18 => b.set(t),
                _ => {
                    b.set(&t[..15]);
                    b.push(b"...");
                }
            }
            !t.is_empty()
        }
        [5, 5, 6] => {
            let c = app.aprs_cfg();
            if c.freq_hz == 0 {
                b.set(b"None");
            } else {
                let (mhz, khz) = (c.freq_hz / 1_000_000, c.freq_hz / 1000 % 1000);
                let _ = uwrite!(b, "{}", mhz);
                b.push(b".");
                if khz < 100 {
                    b.push(b"0");
                }
                if khz < 10 {
                    b.push(b"0");
                }
                let _ = uwrite!(b, "{}", khz);
            }
            c.freq_hz != 0
        }
        [5, 5, 7] => {
            let o = app.aprs_cfg().offset_10k;
            if o == 0 {
                b.set(b"None");
            } else {
                b.push(if o < 0 { b"-" } else { b"+" });
                let _ = uwrite!(b, "{}", o.unsigned_abs() as u32 / 100);
                b.push(b".");
                let f = o.unsigned_abs() as u32 % 100;
                if f < 10 {
                    b.push(b"0");
                }
                let _ = uwrite!(b, "{}M", f);
            }
            o != 0
        }
        [5, 5, 8] => {
            let t = app.aprs_cfg().tone_dhz();
            if t == 0 {
                b.set(b"None");
            } else {
                let _ = uwrite!(b, "{}.{}", t / 10, t % 10);
            }
            t != 0
        }
        [5, 9, 3] => {
            let _ = uwrite!(b, "{} ms", app.aprs_cfg().txdelay_10ms() as u16 * 10);
            app.aprs_cfg().txdelay_10ms() != crate::aprs::TXDELAY_DEFAULT
        }
        [5, 9, 4] => {
            pick(b, &crate::aprs::TX_LEVELS, app.aprs_cfg().tx_level);
            app.aprs_cfg().tx_level != 1
        }
        [5, 9, 5] => {
            pick(b, &crate::aprs::FX25_NAMES, app.aprs_cfg().fx25_index());
            app.aprs_cfg().fx25 != crate::aprs::FX25_DEFAULT
        }
        // A group's row shows its list's first setting.
        [7, 4] => return wired(app, dev, &[7, 4, 1], b),
        [8, 2] => return wired(app, dev, &[8, 2, 1], b),
        // MENU-12.1 (ferrite#135): these showed the table's text whatever the setting
        [3, 1] => return wired(app, dev, &[3, 1, 1], b),
        [4, 5] => return wired(app, dev, &[4, 5, 1], b),
        [7, 1] => return wired(app, dev, &[7, 1, 1], b), // DISP-18.2: the row shows the theme
        [7, 3] => return wired(app, dev, &[7, 3, 1], b),
        [7, 5] => return wired(app, dev, &[7, 5, 1], b),
        [8, 5] => return wired(app, dev, &[8, 5, 3], b), // Dialer and Memories have no value: the speed
        [8, 5, 7] => {
            if s.dtmf_id.len == 0 {
                b.set("无".as_bytes());
            } else {
                let mut t = Buf::<16>::new();
                s.dtmf_id.text(&mut t);
                b.set(t.as_bytes());
            }
            s.dtmf_id.len != 0
        }
        // TONE-21: the talk permit's row opens its editor and shows On or Off (switched there with #)
        [7, 5, 7] => {
            b.set(ON_OFF[app.set.permit_on as usize].as_bytes());
            app.set.permit_on
        }
        [7, 4, 2] => {
            let _ = uwrite!(b, "{}", s.brightness());
            let mut d = Settings::DEFAULT;
            d.theme = s.theme;
            s.brightness() != d.brightness()
        }
        [9, 1] => {
            let t = AUTO_LOCK_TIMES[s.auto_lock as usize % AUTO_LOCK_TIMES.len()] as u32;
            if t == 0 {
                b.set("手动锁".as_bytes());
            } else {
                secs(b, t, "Off");
            }
            s.auto_lock != 0
        }
        // 0 4 2 (DEC-4, DEC-18): the row in the group shows the frequency while decoding, else Off.
        [4, 2] => {
            if s.pocsag_on {
                b.set(crate::slot::mhz3(s.pocsag_freq).as_bytes());
            } else {
                b.set(b"Off");
            }
            s.pocsag_on
        }
        [4, 2, 1] => {
            // DEC-22: the unread pages
            if app.pages_unread > 0 {
                let _ = uwrite!(b, "{} new", app.pages_unread);
            }
            false
        }
        [4, 2, 2] => {
            pick(b, &ON_OFF, s.pocsag_on as u8);
            s.pocsag_on
        }
        [4, 2, 3] => {
            b.set(crate::slot::mhz3(s.pocsag_freq).as_bytes());
            s.pocsag_freq != Settings::DEFAULT.pocsag_freq
        }
        [4, 2, 4] => {
            if s.pocsag_cap == 0 {
                b.set(b"None");
            } else {
                let _ = uwrite!(b, "{}", s.pocsag_cap);
            }
            s.pocsag_cap != 0
        }
        [9, 2] => {
            b.set(if dev.bt { "蓝牙已连".as_bytes() } else if s.bt { "蓝牙开".as_bytes() } else { "蓝牙关".as_bytes() });
            s.bt
        }
        [9, 9, 2] => {
            b.set(cal_text(dev.selftest.cal).as_bytes());
            false
        }
        // PWR-22.4（Orjux）：自动电量校准；0 还没学到满电点，走厂曲线。
        [7, 1, 5] => {
            b.set(if s.battery_cal_full == 0 { "自动".as_bytes() } else { "已校准".as_bytes() });
            s.battery_cal_full != 0
        }
        // APRS-30: the address beacons send, callsign and 0 5 5 1's SSID (it said "-9" whatever the SSID)
        [5, 5] if !s.callsign.is_empty() => {
            b.set(app.aprs_call().as_bytes());
            false
        }
        [8, 10, 1] => {
            pick(b, &crate::settings::TONE_LEVELS, s.tone_level);
            s.tone_level != 1
        }
        [9, 3, 2] => {
            pick(b, &ON_OFF, s.chan_only as u8);
            s.chan_only
        }
        [9, 3] | [9, 3, 1] => {
            pick(b, &PIN_MODES, s.pin_mode);
            s.pin_mode != 0
        }
        [9, 3, 3] => {
            b.set(if s.pin_len > 0 { b"Set" } else { b"None" });
            s.pin_len > 0
        }
        _ => {
            let r = row(p)?;
            let v = (r.get)(s);
            match r.kind {
                Kind::Flip(l) => pick(b, l, v),
                Kind::Pick(l) => pick(b, l, v),
                Kind::Round(_, text) | Kind::Level(_, _, _, text) => text(v, b),
                Kind::Special => return None,
            }
            v != (r.get)(&Settings::DEFAULT)
        }
    };
    Some(d)
}

/// The knob or ◀▶ on a wired setting (MENU-16); false if it isn't changeable here. The special cases by name,
/// the rest from [`SETTINGS`].
pub(crate) fn change(app: &mut App, p: &[u8], d: i32) -> bool {
    let s = &mut app.set;
    if p == [9, 7, 3] {
        let v = cycle((s.spare_temp & 1) as u8, d, 2);
        s.spare_temp = (s.spare_temp & !1) | v;
        app.show_toast(b"Language", b"restart to apply", false);
        return true;
    }
    match p {
        // 0 5 10: 询问 → 只提示 → 关
        [5, 10] => s.set_qsy_mode(cycle(s.qsy_mode(), d, QSY_MODES.len())),
        [1, 1] => app.change(Item::Watch, d),
        // 1-10 s, carrier drop, stop on hit (SCAN-5); the next scan takes it
        [1, 2] => s.scan_resume = 1 + cycle(s.scan_resume.clamp(1, 12) - 1, d, 12),
        [8, 10, 1] => {
            s.tone_level = (s.tone_level as i32 + d).clamp(0, 2) as u8;
            app.out.push(RadioCmd::ToneLevel(app.set.tone_level));
        }
        [7, 7] | [7, 7, 1] => app.change(Item::BatterySave, d),
        [7, 7, 2] => {
            // PWR-24.1: Off, Auto, On in turn (stored 0, 2, 1), so turning to Auto never passes On, which enters
            // the mode at once and leaves the menu.
            const ORDER: [u8; 3] = [0, 2, 1];
            let i = ORDER.iter().position(|&m| m == s.lpm).unwrap_or(0) as u8;
            app.set_lpm_mode(ORDER[cycle(i, d, LPM_MODES.len()) as usize]);
        }
        [6, 6] => {
            // 24 h + GPS, 24 h, 12 h + GPS, 12 h
            let v = cycle(s.clock.min(1) * 2 + !s.clock_gps as u8, d, 4);
            (s.clock, s.clock_gps) = (v / 2, v.is_multiple_of(2));
        }
        [7, 1] | [7, 1, 1] => {
            if s.theme != crate::settings::NIGHT_RED {
                app.day_theme = s.theme; // HOME-17: the quick menu's PTT B comes back to it from night red
            }
            s.theme = cycle(s.theme, d, THEMES.len());
            app.day_theme &= !super::qmenu::DAY_STEP; // a theme picked here is the one in use, not PTT B's step
        }
        [9, 4] => {
            // In the lists' order (Canada first, then by name): the stored values stay as they were.
            s.region = if s.region == 0 {
                crate::settings::region_at(if d > 0 { 0 } else { REGION_LIST.len() as u8 - 1 })
            } else {
                crate::settings::region_at(cycle(crate::settings::region_row(s.region), d, REGION_LIST.len()))
            };
            app.region_start(); // VFO-25: off the US factory frequencies
            app.region_steps(); // VFO-18
        }
        // 0.1 ms steps up to 1 ms, then 1 ms steps to 10 ms (stock's dwell, the default).
        [3, 1, 3] => {
            let v = s.scope_dwell.clamp(1, 100) as i32;
            let step = if v + d > 10 && v >= 10 { 10 } else { 1 };
            s.scope_dwell = (v + d * step).clamp(1, 100) as u8;
        }
        [5, 3] => {
            let v = cycle(app.set.aprs_select(), d, crate::settings::APRS_MODES.len());
            app.set_aprs_select(v); // APRS-29.2
        }
        [5, 8] => {
            // KISS-6.1: the other port; KISS on moves to it
            let via = if app.set.kiss_port_kept() == 1 { 2 } else { 1 };
            app.set.kiss_via = via;
            if app.set.kiss_port != 0 {
                app.set.kiss_port = via;
            }
            // Orjux (Dec 11 2026, the Ovital report): KISS on Bluetooth is `kiss_on_bt() && bt` (KISS-6), so
            // choosing Bluetooth with the module off left KISS silently not there. Choosing it powers it on.
            if via == 2 {
                app.set.bt = true;
            }
        }
        [5, 6, 1] => app.step_beacon(d),
        [5, 5, 1] => app.edit_aprs(d, |c, d| c.ssid = cycle(c.ssid, d, 16)),
        [5, 5, 4] => s.aprs_fixed = !s.aprs_fixed,
        [5, 6, 3] => app.edit_aprs(d, |c, d| c.power = cycle(c.power, d, 3)),
        [5, 6, 2] => app.edit_aprs(d, |c, _| c.after_voice = !c.after_voice),
        [5, 6, 4] => app.edit_aprs(d, |c, _| c.telemetry = !c.telemetry),
        [5, 6, 5] => app.edit_aprs(d, |c, d| c.text_every = cycle(c.text_every, d, 4)),
        // Orjux（12-18）：0 5 6 6 模糊度（Exact → 1..4 位，到顶停住），0 5 6 7 Mic-E（Off duty..Priority）。
        [5, 6, 6] => app.edit_aprs(d, |c, d| c.ambiguity = cycle(c.ambiguity, d, crate::aprs::AMBIGUITY_NAMES.len())),
        [5, 6, 7] => app.edit_aprs(d, |c, d| c.mic_e = cycle(c.mic_e, d, crate::aprs::MIC_E_NAMES.len())),
        [5, 9, 1] => app.edit_aprs(d, |c, d| c.path = c.path_step(d)),
        [5, 7, 1] => app.edit_aprs(d, |c, _| c.digi ^= crate::aprs::DIGI_ON),
        [5, 7, 2] => app.edit_aprs(d, |c, _| c.digi ^= crate::aprs::DIGI_MYCALL),
        [5, 7, 3] => app.edit_aprs(d, |c, d| {
            let w = cycle(c.digi_wait_s(), d, crate::aprs::DIGI_WAIT_MAX as usize + 1);
            c.digi = c.digi & 0x0F | w << 4;
        }),
        [5, 4] => app.step_aprs_freq(d),
        [7, 5, 5] => {
            // APRS-6.1: each choice plays as it is picked
            app.edit_aprs(d, |c, d| c.sound = cycle(c.sound, d, ferrite_core::tonegen::CHIMES.len()));
            app.out.push(ferrite_core::msg::RadioCmd::Chime { sound: app.aprs.sound, level: app.set.msg_level() });
        }
        [5, 5, 2] => app.edit_aprs(d, |c, d| c.symbol = cycle(c.symbol, d, crate::aprs::SYMBOLS.len())),
        // APRS-63: the frequency is typed (0 5 5 6); # clears it. Offset and tone step through their lists.
        [5, 5, 7] => app.edit_aprs(d, |c, d| {
            let i = crate::aprs::OFFSETS.iter().position(|&(v, _)| v == c.offset_10k).unwrap_or(0);
            c.offset_10k = crate::aprs::OFFSETS[cycle(i as u8, d, crate::aprs::OFFSETS.len()) as usize].0;
        }),
        [5, 5, 8] => app.edit_aprs(d, |c, d| {
            let i = crate::aprs::TONES.iter().position(|&v| v == c.tone_dhz).unwrap_or(0);
            c.tone_dhz = crate::aprs::TONES[cycle(i as u8, d, crate::aprs::TONES.len()) as usize];
        }),
        [5, 9, 3] => app.edit_aprs(d, |c, d| {
            c.txdelay = (c.txdelay_10ms() as i32 + d * 5).clamp(crate::aprs::TXDELAY_MIN as i32, crate::aprs::TXDELAY_MAX as i32) as u8;
        }),
        [5, 9, 4] => app.edit_aprs(d, |c, d| c.tx_level = (c.tx_level as i32 + d).clamp(0, 2) as u8),
        [5, 9, 5] => app.edit_aprs(d, |c, d| c.fx25 = crate::aprs::FX25_CHECKS[cycle(c.fx25_index(), d, crate::aprs::FX25_CHECKS.len()) as usize]),
        // APRS-57: the knob turns auto reply on and off; OK opens its page
        [5, 9, 9] => app.edit_aprs(d, |c, _| c.reply ^= 1),
        // 6.25 kHz steps across the VHF and UHF pager bands.
        [4, 2, 2] => app.set_pager(!app.set.pocsag_on), // DEC-20
        [4, 2, 3] => {
            s.pocsag_freq = (s.pocsag_freq as i64 + d as i64 * 625).clamp(13_600_000, 52_000_000) as ferrite_core::freq::Freq10;
            app.pager_retune();
        }
        [7, 4, 2] => *s.brightness_mut() = (s.brightness() as i32 + d).clamp(1, 10) as u8, // DISP-16, DISP-23
        [8, 2] => return change(app, &[8, 2, 1], d),
        // VOX-10: CW ID needs a callsign
        [8, 6, 2] if s.callsign.as_bytes().is_empty() => app.show_toast(b"CW ID", CW_ID_NO_CALL.as_bytes(), false),
        [8, 9] => {
            s.mdc_mode = cycle(s.mdc_mode, d, crate::settings::MDC_MODES.len());
            app.out.push(RadioCmd::Mdc { mode: s.mdc_mode, id: s.mdc_id });
        }
        [8, 10, 5] => {
            // Orjux（12-18）：旋钮还是 ±1（连加太慢，OK 进直接输入页），值就是发出去的四位十六进制。
            s.mdc_id = (s.mdc_id as i32 + d).clamp(0, 0xFFFF) as u16;
            app.out.push(RadioCmd::Mdc { mode: s.mdc_mode, id: s.mdc_id });
        }
        [8, 10, 3] => set_extend(app, !app.set.extend_tx),
        // TX-48: the radio's own keys only, never the link's remote keys (also greyed for them).
        [8, 10, 4] if !app.remote_in => app.set_dry_tx(!app.dry_tx()),
        [8, 10, 4] => return false,
        [9, 3, 2] if !s.chan_only => app.set_chan_only(), // PIN-5: leaving is hold #
        [9, 3] | [9, 3, 1] => {
            let m = cycle(s.pin_mode, d, PIN_MODES.len());
            if m != 0 && s.pin_len == 0 {
                app.open(Dest::Pin); // a PIN first (PIN-1): the PIN screen sets it, then the lock
                app.screen = Screen::Pin(super::pin::Pin::set(m));
            } else if m == 0 && s.pin_mode != 0 {
                app.open(Dest::Pin); // turning the lock off: the PIN first (PIN-10)
                app.screen = Screen::Pin(super::pin::Pin::off());
            } else {
                s.pin_mode = m;
            }
        }
        // 0 7 6（Orjux）：选到"自定义灯串"就进编辑页，1 红、2 绿、3 灭，一位一秒。
        [7, 6, 0] => {
            let v = cycle(s.leds, d, crate::settings::LED_MODES.len());
            s.leds = v;
            if v == 9 {
                app.open(Dest::Text(super::text::TextFor::LedPattern));
                app.screen = Screen::Text(super::text::Text::new(super::text::TextFor::LedPattern));
            }
        }
        _ => {
            let Some(r) = row(p) else { return false };
            let v = (r.get)(s);
            let v = match r.kind {
                Kind::Flip(_) => (v == 0) as u8,
                Kind::Pick(l) => cycle(v, d, l.len()),
                Kind::Round(n, _) => cycle(v, d, n as usize),
                Kind::Level(lo, hi, step, _) => (v.clamp(lo, hi) as i32 + d * step as i32).clamp(lo as i32, hi as i32) as u8,
                Kind::Special => return false,
            };
            (r.set)(s, v);
            tell(app, r.tell);
        }
    }
    true
}

/// # on a wired setting: its default (MENU-18). The special cases by name, the rest from [`SETTINGS`].
pub(crate) fn reset(app: &mut App, p: &[u8]) {
    if p == [5, 10] {
        app.set.set_qsy_mode(0);
        return;
    }
    let d = Settings::DEFAULT;
    let s = &mut app.set;
    match p {
        [1, 1] => app.change(Item::Watch, 1 - app.watch as i32),
        [7, 7] | [7, 7, 1] => app.change(Item::BatterySave, 1 - app.bsave as i32),
        [7, 7, 2] => app.set_lpm_mode(d.lpm),
        [1, 2] => s.scan_resume = d.scan_resume,
        [8, 10, 1] => {
            s.tone_level = d.tone_level;
            app.out.push(RadioCmd::ToneLevel(d.tone_level));
        }
        [6, 9] | [5, 5, 5] => s.fixed_on = false,
        [5, 5, 4] => s.aprs_fixed = false,
        [6, 6] => (s.clock, s.clock_gps) = (d.clock, d.clock_gps),
        [8, 10, 3] => s.extend_tx = false,
        [8, 10, 4] if !app.remote_in => app.set_dry_tx(false), // TX-48: # by the radio's own keys only
        [8, 10, 4] => {}
        [3, 1, 3] => s.scope_dwell = d.scope_dwell,
        [5, 3] if s.aprs_select() != 0 => app.set_aprs_select(0),
        [5, 8] => {
            app.set.kiss_via = d.kiss_via;
            if app.set.kiss_port != 0 {
                app.set.kiss_port = d.kiss_via;
            }
        }
        [5, 6, 1] => app.edit_aprs(0, |c, _| c.beacon = 0),
        [5, 5, 1] => app.edit_aprs(0, |c, _| c.ssid = crate::aprs::SSID_DEFAULT),
        [5, 6, 3] => app.edit_aprs(0, |c, _| c.power = 0),
        [5, 6, 2] => app.edit_aprs(0, |c, _| c.after_voice = false),
        [5, 6, 4] => app.edit_aprs(0, |c, _| c.telemetry = false),
        [5, 6, 5] => app.edit_aprs(0, |c, _| c.text_every = 0),
        [5, 6, 6] => app.edit_aprs(0, |c, _| c.ambiguity = 0), // Orjux（12-18）：# 回到精确
        [5, 6, 7] => app.edit_aprs(0, |c, _| c.mic_e = 0),
        [5, 9, 1] => app.edit_aprs(0, |c, _| c.path = crate::aprs::PATH_DEFAULT),
        [5, 7, 1] => app.edit_aprs(0, |c, _| c.digi &= !crate::aprs::DIGI_ON),
        [5, 7, 2] => app.edit_aprs(0, |c, _| c.digi &= !crate::aprs::DIGI_MYCALL),
        [5, 7, 3] => app.edit_aprs(0, |c, _| c.digi &= 0x0F),
        [5, 4] => app.edit_aprs(0, |c, _| c.f5k = 0),
        [7, 5, 5] => app.edit_aprs(0, |c, _| c.sound = ferrite_core::tonegen::CHIME_DEFAULT),
        [5, 5, 2] => app.edit_aprs(0, |c, _| c.symbol = 0),
        [5, 5, 3] => app.set_aprs_comment(b""),
        [5, 5, 6] => app.edit_aprs(0, |c, _| c.freq_hz = 0), // APRS-63
        [5, 9, 3] => app.edit_aprs(0, |c, _| c.txdelay = crate::aprs::TXDELAY_DEFAULT),
        [5, 9, 4] => app.edit_aprs(0, |c, _| c.tx_level = 1),
        [5, 9, 5] => app.edit_aprs(0, |c, _| c.fx25 = crate::aprs::FX25_DEFAULT),
        [5, 9, 9] => app.edit_aprs(0, |c, _| c.reply &= !1), // APRS-57: off, the rest kept
        [4, 2, 2] => app.set_pager(false),
        [4, 2, 3] => {
            s.pocsag_freq = d.pocsag_freq;
            app.pager_retune();
        }
        [4, 2, 4] => s.pocsag_cap = d.pocsag_cap,
        // # forgets the custom path; a path set to it goes back to the default (APRS-26)
        [5, 9, 2] => app.edit_aprs(0, |c, _| {
            if c.path == crate::aprs::PATH_CUSTOM {
                c.path = crate::aprs::PATH_DEFAULT;
            }
            c.custom = [0; crate::aprs::CUSTOM_LEN];
        }),
        [7, 4, 2] => {
            let night = s.theme == NIGHT_RED;
            *s.brightness_mut() = if night { d.brightness_night } else { d.brightness };
        }
        [8, 2] => reset(app, &[8, 2, 1]),
        [7, 1] => reset(app, &[7, 1, 1]), // DISP-18.2
        _ => {
            if let Some(r) = row(p).filter(|r| !matches!(r.kind, Kind::Special)) {
                (r.set)(s, (r.get)(&d));
                tell(app, r.tell);
            }
        }
    }
}

/// "Auto", "12 dB".
pub(crate) fn agc_text(v: u8, b: &mut Buf<24>) {
    if v == 0 {
        b.set(b"Auto");
    } else {
        b.clear();
        // BCR-32, HF-35: a fixed gain index scaled to the chip's (FM 0-26, AM 0-37): 1 the most gain
        let _ = uwrite!(b, "Fixed {}", v.min(crate::settings::AGC_MAX));
    }
}

/// CAL-20.4: the check that locked transmit, and where for a curve check ("Power order: VHF 5, Mid").
pub(crate) fn cal_fault_text(f: ferrite_core::msg::CalFault, at: [u8; 3], b: &mut Buf<40>) {
    use ferrite_core::msg::CalFault::*;
    let row = ["UHF", "VHF", "200 MHz", "HF"][at[0] as usize % 4];
    let lvl = ["低", "中", "高"][at[2] as usize % 3];
    b.clear();
    let _ = match f {
        None => uwrite!(b, "通过"),
        PaCurve => uwrite!(b, "功率字节：{} {} {}", row, at[1], lvl),
        LevelOrder => uwrite!(b, "功率顺序：{} {}", row, at[1]), // CAL-6.1: Low not below High
        Windows => uwrite!(b, "发射窗口"),
        Trim => uwrite!(b, "晶振微调"),
        ToneGain => uwrite!(b, "亚音增益"),
        Unchecked => uwrite!(b, "存储未就绪"),
    };
}

/// CAL-6.1: the band row a curve fault locks (the sector valid, that band only), if any.
pub(crate) fn band_locked(t: &ferrite_core::msg::SelfTest) -> Option<u8> {
    use ferrite_core::msg::CalFault::{LevelOrder, PaCurve};
    (t.cal == CalState::Ok && matches!(t.cal_fault, PaCurve | LevelOrder)).then_some(t.cal_at[0])
}

/// [`cal_text`], with CAL-20.4's "couldn't check" apart from a sector that changed.
pub(crate) fn cal_label(t: &ferrite_core::msg::SelfTest) -> &'static str {
    if t.cal == CalState::CrcMismatch && t.cal_fault == ferrite_core::msg::CalFault::Unchecked {
        return "Not checked: locked";
    }
    if let Some(row) = band_locked(t) {
        return ["UHF TX locked", "VHF TX locked", "200 MHz TX locked", "HF TX locked"][row as usize % 4]; // CAL-6.1
    }
    cal_text(t.cal)
}

pub(crate) fn cal_text(c: CalState) -> &'static str {
    match c {
        CalState::Unknown => "Not checked",
        CalState::Ok => "正常",
        CalState::Blank => "Blank: TX locked",
        CalState::Invalid => "Invalid: TX locked",
        CalState::CrcMismatch => "Changed: TX locked",
    }
}

/// "15 s", "2 min", "1 h", or `zero` for 0.
fn secs(b: &mut Buf<24>, t: u32, zero: &str) {
    match t {
        0 => b.set(zero.as_bytes()),
        1..=59 => {
            let _ = uwrite!(b, "{} s", t);
        }
        60..=3599 => {
            let _ = uwrite!(b, "{} 分", t / 60);
        }
        _ => {
            let _ = uwrite!(b, "{} 时", t / 3600);
        }
    }
}

/// A resume rule's text (SCAN-5): "5 s", "Carrier drop", "Stop on hit".
pub(crate) fn resume_text(b: &mut Buf<24>, code: u8) {
    match code {
        11 => b.set(b"Carrier drop"),
        12 => b.set(b"Stop on hit"),
        c => {
            let _ = uwrite!(b, "{} s", c.clamp(1, 10));
        }
    }
}

fn cycle(v: u8, d: i32, n: usize) -> u8 {
    (v as i32 + d).rem_euclid(n as i32) as u8
}

/// Extend TX: turning it on shows the warning first, once (SETUP-8, TX-2).
pub(crate) fn set_extend(app: &mut App, on: bool) {
    if on {
        // SETUP-8/TX-2: every attempt to turn it on shows the seven warnings, even if it was on before.
        app.open(Dest::ExtendTx);
    } else {
        // Turning it off never asks anything.
        app.set.extend_tx = false;
    }
}

impl View for Group {
    fn name(self) -> &'static str {
        "Settings group"
    }

    fn mockup(self) -> Option<&'static str> {
        (self.sub == 0).then_some("MenuGroup.png")
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        if self.sub == 0 {
            b.set(SHORT[(self.g as usize).clamp(1, 9) - 1].as_bytes());
        } else {
            // The list's own name, whole words that fit.
            let n = items(self.g, 0).get(self.sub as usize - 1).map_or("", |e| e.name()).as_bytes();
            // 16 字节、且切在多字节字符的边界上（汉字 3 字节，切在中间会变成 ?）
            let cut = if n.len() <= 16 { n.len() } else { (0..=16).rev().find(|&i| n.get(i).is_none_or(|&c| c & 0xC0 != 0x80)).unwrap_or(16) };
            b.set(&n[..cut]);
        }
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        let n = self.items().len() as u8;
        let (p, pl) = self.path(self.row);
        match (e.key, e.press) {
            (Key::Up, Short | Repeat) => self.set_row(app, (self.row + n - 1) % n),
            (Key::Down, Short | Repeat) => self.set_row(app, (self.row + 1) % n),
            (Key::Digit(d), Short) if d >= 1 && d <= n => {
                self.set_row(app, d - 1);
                let g = Group { row: d - 1, ..self };
                g.open(app, false);
            }
            (Key::Digit(_), Short) => app.show_toast(b"No item", b"with that number", false),
            (Key::Menu, Short) => self.open(app, true),
            (Key::Hash, Short) => reset(app, &p[..pl]),
            (Key::Star, Short) => app.do_undo(),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        self.turn(app, d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        self.draw(app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        if app.set_undo.is_some() || app.undo.is_some() {
            Hints::new(&[("旋钮", "修改"), ("*", "撤销"), ("BACK", "返回")]) // MENU-22
        } else {
            Hints::new(&[("旋钮", "修改"), ("OK", "打开"), ("BACK", "返回")])
        }
    }
}

/// The value a setting shows, as a hash (MENU-22's undo compares it).
fn shown(app: &App, p: &[u8]) -> u32 {
    let mut b = Buf::<24>::new();
    let _ = wired(app, &Device::default(), p, &mut b);
    Mix::new().h(&b.as_bytes()).get()
}

/// MENU-22: steps the setting back the other way until it shows what it did before the run of changes (a
/// toggle flips back, a list walks back); bounded, so a value that can't come back stops trying.
pub(crate) fn undo_setting(app: &mut App, u: &crate::SetUndo) {
    let p = &u.path[..u.len as usize];
    for _ in 0..64 {
        if shown(app, p) == u.was || !change(app, p, -(u.dir as i32)) {
            break;
        }
    }
}

impl Group {
    /// The knob or ◀▶: change the highlighted value, or say why it can't.
    fn turn(self, app: &mut App, d: i32) {
        let (p, pl) = self.path(self.row);
        turn_path(app, &p[..pl], self.items()[self.row as usize].name(), d);
    }

    /// Row `i` as drawn: its name, the value it shows, the changed-from-default dot and whether it is greyed
    /// (MENU-14: a greyed row not selected shows why instead of its value). The UI readback reads it too (LINK-19).
    pub(crate) fn row(self, app: &App, dev: &Device, store: &impl ChannelStore, i: u8) -> (&'static str, Buf<24>, bool, bool) {
        let e = self.items()[i as usize];
        let (p, pl) = self.path(i);
        let mut v = Buf::<24>::new();
        let dot = match wired(app, dev, &p[..pl], &mut v) {
            Some(d) => d,
            None => {
                match &p[..pl] {
                    [2, 1] => {
                        let _ = uwrite!(v, "{} 个信道", store.count());
                    }
                    // SCAN-27 (ferrite#83): the presets there are; the table's "4 presets" was a placeholder
                    [1, 4] => match store.data().presets() {
                        0 => v.set(b"None"),
                        1 => v.set(b"1 preset"),
                        n => {
                            let _ = uwrite!(v, "{} 个预设", n);
                        }
                    },
                    // MENU-12.1 (ferrite#135): the scan's skips, not the table's "Empty"
                    [1, 5] => match store.data().skips() {
                        0 => v.set(b"Empty"),
                        n => {
                            let _ = uwrite!(v, "{} 个跳过", n);
                        }
                    },
                    [4, 1] if app.log_unread > 0 => {
                        let _ = uwrite!(v, "{} new", app.log_unread);
                    }
                    [5, 5] => v.set(b"no callsign"),
                    _ => v.set(e.value().as_bytes()),
                }
                false
            }
        };
        let grey = greyed_on_menu(app, &p[..pl]);
        if let (Some(why), true) = (grey, i != self.row) {
            v.set(why.as_bytes()); // MENU-14: greyed items say why
        }
        (e.name(), v, dot, grey.is_some())
    }

    /// The help box: the highlighted item's path ("MENU 0 7 1") and help line (or why it is greyed).
    pub(crate) fn help(self, app: &App) -> (Buf<20>, Help) {
        let (p, pl) = self.path(self.row);
        let mut path = Buf::<20>::new();
        path.push(b"MENU 0");
        // 快捷指引按一级菜单的格号显示（组 1…8 对应格 1…8；格 9 是 FT8），内部组号只留在数据和存盘里。
        // 组 4 没有自己的格子，它挂在工具第 9 行下，路径写 0 3 9。
        let mut shown = p;
        shown[0] = ui_no(p[0]);
        if p[0] == 4 {
            path.push(b" 3 9");
            for x in &shown[1..pl] {
                let _ = uwrite!(path, " {}", x);
            }
        } else {
            for x in &shown[..pl] {
                let _ = uwrite!(path, " {}", x);
            }
        }
        let h = match greyed_on_menu(app, &p[..pl]) {
            Some(why) => Help::Why(why),
            None => Help::Note(self.items().get(self.row as usize).and_then(|e| e.help())),
        };
        (path, h)
    }

    fn draw(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, Mix::new().h(&self.g).h(&self.sub).get());
        // 工具组现在 10 行（BB 机实验）：一行 21 px，给帮助框留出位置；其余组仍是 9 行 25 px。
        let n = self.items().len();
        let (y0, rh, help_y, help_h) = if n > 9 { (24, 21, 240, 42) } else { (23, 25, 252, 44) };
        for i in 0..n {
            let (name, v, dot, grey) = self.row(app, cx.dev, cx.store, i as u8);
            let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot, selected: i as u8 == self.row, grey };
            app.menu_row(lcd, i, y0 + rh * i as i32, rh, &r);
        }
        let (path, help) = self.help(app);
        app.help_note(lcd, help_y, help_h, help, path.as_bytes());
    }

    /// OK (or its digit) on the highlighted row: its screen, its list, or (OK only) a toggle.
    /// 合并页用：打开（或长按进入编辑）第 `row` 行。
    pub(crate) fn open_item(self, app: &mut App, row: u8, ok: bool) {
        let (p, pl) = self.path(row);
        open_path(app, &p[..pl], self.items()[row as usize].name(), ok);
    }

    fn open(self, app: &mut App, ok: bool) {
        let (p, pl) = self.path(self.row);
        open_path(app, &p[..pl], self.items()[self.row as usize].name(), ok);
    }
}

/// The knob or ◀▶ on setting `p` (named `name` in a toast): change it, or say why it can't. A menu row and a quick
/// page's cell (MENU-34) both turn this way.
pub(crate) fn turn_path(app: &mut App, p: &[u8], name: &str, d: i32) {
    if let Some(why) = greyed_on_menu(app, p) {
        app.show_toast(name.as_bytes(), why.as_bytes(), false);
    } else {
        // MENU-22: a radio-wide setting changed here offers "* Undo" (the slot's own items keep theirs).
        let was = shown(app, p);
        // Dry TX (TX-48) isn't a setting: no undo either.
        if change(app, p, d) && !matches!(p, [1, 1] | [7, 7] | [7, 7, 1] | [7, 7, 2] | [8, 10, 4]) && shown(app, p) != was {
            app.keep_set_undo(p, d, was);
        }
    }
}

/// OK (or its digit) on setting `p`: its screen, its list, or (OK only) a toggle. A menu row and a quick page's
/// cell (MENU-34) both open this way.
pub(crate) fn open_path(app: &mut App, p: &[u8], name: &str, ok: bool) {
    // 0 3 9「解码与警报」：八格一级菜单把 0 4 那组收进来的门，打开它自己的组屏。
    if p == [3, 9] {
        return app.open(crate::screens::nav::Dest::Group(4));
    }
    // 解码与警报第 8 行：寻狐测向。
    if p == [4, 8] {
        return app.open(crate::screens::nav::Dest::Fox);
    }
    // 工具第 10 行：监测解码的入口。
    if p == [3, 10] {
        return app.open(crate::screens::nav::Dest::Monitor);
    }
    // 解码与警报第 7 行：BB 机实验页。
    if p == [4, 7] {
        return app.open(crate::screens::nav::Dest::Pager);
    }
    // Orjux（12-18）：MDC ID 的 OK 打开四位十六进制的直接输入页（一个个 ± 太慢）。
    if p == [8, 10, 5] && ok {
        app.open(crate::screens::nav::Dest::MdcId);
        app.screen = crate::Screen::MdcId(super::mdcid::MdcId::new());
        return;
    }
    // Orjux：DTMF ID 码的 OK 打开直接输入页（最多 16 位）。
    if p == [8, 5, 7] && ok {
        app.open(crate::screens::nav::Dest::DtmfId);
        return;
    }
    if let Some(why) = greyed_on_menu(app, p) {        return app.show_toast(name.as_bytes(), why.as_bytes(), false);
    }
    match p {
        [8, 6, 1] => super::text::open_callsign(app),
        // The region on its own page, as setup asks it, Extend TX at the bottom (owner, Dec 5, 2026).
        [9, 4] => {
            super::setup::region(app);
        }
        // OK on Text edits it (16 characters); the knob still picks off, callsign or text.
        [7, 3, 2] if ok && app.set.pon == 2 => {
            app.text = Buf::from(app.set.pon_text.as_bytes());
            app.open(Dest::Text(super::text::TextFor::PowerOn));
        }
        // OK types the capcode (DEC-4), the clock (GPS-23) or the custom path (APRS-26); the knob still
        // changes 0 6 6's format.
        [4, 2, 4] => {
            app.text = Buf::new();
            if app.set.pocsag_cap != 0 {
                let _ = uwrite!(app.text, "{}", app.set.pocsag_cap);
            }
            app.open(Dest::Text(super::text::TextFor::Capcode));
        }
        [6, 6] if ok => {
            app.text = Buf::new();
            app.open(Dest::Text(super::text::TextFor::Clock));
        }
        [5, 9, 2] => {
            app.text = Buf::from(app.aprs_custom_path());
            app.open(Dest::Text(super::text::TextFor::AprsPath));
        }
        // APRS-50: the comment in the message editor (40 characters, multi-tap or predictive)
        [5, 5, 3] => {
            app.text.clear();
            app.open_screen(crate::Screen::Compose(super::msgs::Compose::comment_edit()));
        }
        // MENU-31: a frequency setting opens the frequency entry box; the knob still steps it.
        [5, 4] => super::entry::open_setting(app, super::entry::FreqSet::Aprs),
        [5, 5, 6] => super::entry::open_setting(app, super::entry::FreqSet::AprsVoice),
        [4, 2, 3] => super::entry::open_setting(app, super::entry::FreqSet::Pager),
        _ => {
            if let Some(d) = nav::menu0(p) {
                app.open(d);
                restore_row(app); // MENU-24: a third-level list on its last item
            } else if ok && !change(app, p, 1) {
                let mut b = Buf::<20>::new();
                b.push(b"MENU 0");
                let mut shown = [0u8; 3];
                shown[..p.len()].copy_from_slice(p);
                shown[0] = ui_no(p[0]);
                for x in &shown[..p.len()] {
                    let _ = uwrite!(b, " {}", x);
                }
                app.show_toast(b.as_bytes(), b"setting comes next", false);
            }
        }
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    /// MENU-32: a group's Advanced row is its last, and opens a list (no deeper levels below it).
    #[test]
    fn advanced_is_the_last_row() {
        for (g, rows) in GROUP_ITEMS.iter().enumerate() {
            let g = g as u8 + 1;
            for (i, e) in rows.iter().enumerate() {
                if e.name() == "Advanced" {
                    assert_eq!(i + 1, rows.len(), "group {g}: Advanced is the last row");
                    assert!(!items(g, i as u8 + 1).is_empty(), "group {g}: Advanced opens a list");
                }
            }
        }
        for g in [1u8, 5, 8, 9] {
            assert_eq!(GROUP_ITEMS[g as usize - 1].last().unwrap().name(), "Advanced", "group {g}");
        }
    }

    /// MENU-3: at most 9 items per list, every list on one screen, and a group's third level is the deepest
    /// (MENU 0 g s i): sub-lists hang only off a group's own rows and have no sub-lists of their own.
    #[test]
    fn menu_shape() {
        for (g, items) in GROUP_ITEMS.iter().enumerate() {
            assert!(!items.is_empty() && items.len() <= 9, "group {} has {} items", g + 1, items.len());
        }
        for ((g, s), items) in SUBS {
            assert!((1..=9).contains(&g) && (1..=9).contains(&s), "sub-list ({g}, {s})");
            assert!(s as usize <= GROUP_ITEMS[g as usize - 1].len(), "({g}, {s}) hangs off a row its group has");
            assert!(!items.is_empty() && items.len() <= 9, "({g}, {s}) has {} items", items.len());
        }
        // SETTINGS: every path is a menu item, once.
        for (i, r) in SETTINGS.iter().enumerate() {
            let p = r.path();
            let list = items(p[0], if p.len() == 3 { p[1] } else { 0 });
            assert!(p.last().is_some_and(|&x| x >= 1 && x as usize <= list.len()), "{p:?} is not a menu item");
            assert!(SETTINGS[..i].iter().all(|q| q.path() != p), "{p:?} twice");
        }
        // Each item is "name|value|help": three parts, a name always.
        for e in GROUP_ITEMS.iter().copied().chain(SUBS.iter().map(|x| x.1)).flatten() {
            assert!(e.0.matches('|').count() == 2 && !e.name().is_empty(), "item {:?}", e.0);
        }
    }
}
