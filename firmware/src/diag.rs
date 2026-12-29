//! Orjux：外置 SPI Flash 上的近 10 分钟超详细诊断日志。
//!
//! 位置：layout 3 的 `FREE` 区（0x0CE000-0x0E0000，72 KB，18 个 4 KB 扇区），16 字节定长记录、按扇区擦除、
//! 环形覆盖；4608 条容量。1 秒心跳 + 状态/按键/TX/APRS/DSP/存储/时钟事件，正常使用能保留 20 分钟以上。
//!
//! 记录（小端）：[seq u32][uptime_ms u32][kind u8][flags u8][a u16][b u16][crc16 u16]。
//! CRC-16/CCITT（多项式 0x1021，初值 0xFFFF）覆盖前 14 字节。写记录由 Storage 任务串行完成，其他任务/中断只把
//! 记录放进 RAM 环形队列；即使复位时最后一两条来不及落盘，之前已写入的日志仍在 Flash 里。开机扫描所有槽位，
//! 找最大 seq 继续写，所以 POR/欠压/看门狗/异常复位后都能接着读。
//!
//! 为给启动栈留空间（stackcheck 的 23 KB 底线），这里不用嵌套 async：Storage 任务每次循环调用同步的
//! `service()`，Flash 忙时由 Storage 的 select 等 1 ms 再查；Writer 只占 8 字节，队列只占 28 字节。

use crate::store::Store;
use core::cell::RefCell;
use core::sync::atomic::Ordering::Relaxed;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
use embassy_sync::blocking_mutex::Mutex;
use embassy_time::Instant;
use ferrite_core::layout::FREE;
use ferrite_store::Nor;

pub const BASE: u32 = FREE.start;
pub const BYTES: u32 = FREE.end - FREE.start;
pub const SECTOR: u32 = 4096;
pub const REC: usize = 16;
pub const PER_SECTOR: usize = (SECTOR as usize) / REC;
pub const SECTORS: usize = (BYTES as usize) / (SECTOR as usize);
pub const SLOTS: usize = SECTORS * PER_SECTOR;

/// 事件类型（Console `radiodiag.ts` 同步解码；只追加，不改变已有编号）。
pub mod kind {
    pub const BOOT: u8 = 1; // a=原始 reset flags(6位), b=标志: bit0 hang, bit1 fault, bit2 por, bit3 pin, bit4 sw, bit5 wdt; 高字节 in_a_row
    pub const BOOT_PC: u8 = 2; // a=pc 低16, b=pc 高16
    pub const BOOT_MARKS: u8 = 3; // a=marks 低16, b=marks 高16
    pub const HEARTBEAT: u8 = 4; // a=电池 mV, b=电量% | low<<7 | cutoff<<8 | tx_keyed<<9 | charging<<10 | lpm<<11
    pub const SCREEN: u8 = 5; // a,b=屏幕名 4 个 ASCII 字符（小端打包）
    pub const TX_KEY: u8 = 6; // a=频率 MHz, b=slot | data<<4 | sound<<5 | am<<6 | pa<<8
    pub const TX_UNKEY: u8 = 7; // a=原因码 0 正常, 1 时序器, 2 拒绝, 3 cut, b=补充
    pub const APRS_TX: u8 = 8; // a=状态 | what_id<<8, b=值(长度/耗时/原因)
    pub const DSP_TX: u8 = 9; // a=0 开始(AFSK), 1 完成(AFSK), 2 开始(SSTV等), 3 完成(SSTV等), b=长度/事件
    pub const STORE_JOB: u8 = 10; // a=0 开始, 1 成功, 2 失败, b=job 类型 | len<<8(低8位)
    pub const INPUT: u8 = 11; // a=按键码, b=0 按下 / 1 松开 / 2 旋钮(差值在 a 的补码)
    pub const SYSTEM: u8 = 12; // a=stack_free 字节, b=cpu_pct | mhz<<8
    pub const BATTERY: u8 = 13; // a=电池 mV, b=电量% | low<<7 | cutoff<<8 | charging<<10
    pub const RADIO_LOG: u8 = 14; // a=4 字节 tag, b=数值低16
    pub const CLOCK: u8 = 15; // a=事件 0 开始/1 完成/2 失败/3 卡住, b=MHz 或步骤
    pub const TX_REFUSED: u8 = 16; // a=Refusal as u16, b=slot
    pub const TX_SEQ_UNKEY: u8 = 17; // a=txseq::Event as u16, b=0
    pub const RADIO_ERR: u8 = 18; // a=错误码, b=寄存器/额外信息
    pub const DIAG_DROP: u8 = 19; // a=本段丢弃条数, b=队列剩余
    pub const GPS: u8 = 20; // a=定位模式 0 无/2 2D/3 3D, b=参与定位卫星数
    pub const LINK: u8 = 21; // a=事件, b=命令
    pub const TX_UI: u8 = 22; // a=频率 MHz, b=slot | mic_src<<4 | keyed<<8 | refused<<9
    pub const APRS_RX: u8 = 23; // a=帧长(0=失败/未解), b=0 普通帧 / 1 FX.25 / 2 失败 / 峰值
}

#[derive(Clone, Copy)]
struct Pending {
    /// 记下时的 uptime 低 16 位；写入时按最近时间还原（队列只延迟几毫秒，跨 65.5 s 回绕也正确）。
    up: u16,
    kind: u8,
    a: u16,
    b: u16,
}

const QN: usize = 8;

struct Queue {
    up: [u16; QN],
    kind: [u8; QN],
    a: [u16; QN],
    b: [u16; QN],
    head: u8,
    tail: u8,
    len: u8,
    dropped: u16,
}

impl Queue {
    const fn new() -> Self {
        Queue { up: [0; QN], kind: [0; QN], a: [0; QN], b: [0; QN], head: 0, tail: 0, len: 0, dropped: 0 }
    }
    fn push(&mut self, p: Pending) {
        if self.len as usize >= QN {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        let i = self.tail as usize;
        self.up[i] = p.up;
        self.kind[i] = p.kind;
        self.a[i] = p.a;
        self.b[i] = p.b;
        self.tail = ((self.tail as usize + 1) & (QN - 1)) as u8;
        self.len += 1;
    }
    fn pop(&mut self) -> Option<Pending> {
        if self.len == 0 {
            return None;
        }
        let i = self.head as usize;
        let p = Pending { up: self.up[i], kind: self.kind[i], a: self.a[i], b: self.b[i] };
        self.head = ((self.head as usize + 1) & (QN - 1)) as u8;
        self.len -= 1;
        Some(p)
    }
    fn take(&mut self) -> Option<Pending> {
        if let Some(p) = self.pop() {
            return Some(p);
        }
        let d = self.dropped;
        self.dropped = 0;
        (d > 0).then_some(Pending { up: uptime_ms() as u16, kind: kind::DIAG_DROP, a: d, b: 0 })
    }
}

static PENDING: Mutex<M, RefCell<Queue>> = Mutex::new(RefCell::new(Queue::new()));

fn uptime_ms() -> u32 {
    Instant::now().as_millis() as u32
}

/// 一条固定 16 字节记录里的 4 个 ASCII 字符（例如屏幕名、radio log 前缀）。
pub fn fourcc(s: &[u8]) -> (u16, u16) {
    let g = |i: usize| -> u16 { s.get(i).copied().unwrap_or(b' ') as u16 };
    (g(0) | (g(1) << 8), g(2) | (g(3) << 8))
}

/// 线程/中断都安全的日志入口：只入 RAM 队列，由 Storage 任务真正写 Flash。
#[inline]
pub fn log(k: u8, a: u16, b: u16) {
    let up = uptime_ms() as u16;
    PENDING.lock(|q| q.borrow_mut().push(Pending { up, kind: k, a, b }));
    crate::store::WAKE.signal(());
}

/// 开机第一条记录：reset flags + 上一次重启原因/连续次数 + 故障 PC + hang marks。
pub fn boot(reset_raw: u32, restarted: u32, in_a_row: u32, marks: u32) {
    let mut fl = 0u16;
    if restarted == crate::restart::HANG {
        fl |= 1 << 0;
    } else if restarted != 0 {
        fl |= 1 << 1;
    }
    if reset_raw & crate::hal::sys::RESET_POR != 0 {
        fl |= 1 << 2;
    }
    if reset_raw & crate::hal::sys::RESET_PIN != 0 {
        fl |= 1 << 3;
    }
    if reset_raw & crate::hal::sys::RESET_SW != 0 {
        fl |= 1 << 4;
    }
    if reset_raw & crate::hal::sys::RESET_WDT != 0 {
        fl |= 1 << 5;
    }
    fl |= (in_a_row.min(255) as u16) << 8;
    log(kind::BOOT, reset_raw as u16, fl);
    log(kind::BOOT_PC, (restarted & 0xFFFF) as u16, (restarted >> 16) as u16);
    log(kind::BOOT_MARKS, (marks & 0xFFFF) as u16, (marks >> 16) as u16);
}

fn crc16(d: &[u8]) -> u16 {
    let mut c: u16 = 0xFFFF;
    for &b in d {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
        }
    }
    c
}

fn encode(seq: u32, p: Pending) -> [u8; REC] {
    // 用当前 uptime 的高位配合记录时的低 16 位，还原完整的 uptime（延迟远小于 32.7 s）。
    let now = uptime_ms();
    let delta = p.up.wrapping_sub(now as u16) as i16 as i32 as u32;
    let up = now.wrapping_add(delta);
    let mut r = [0u8; REC];
    r[0..4].copy_from_slice(&seq.to_le_bytes());
    r[4..8].copy_from_slice(&up.to_le_bytes());
    r[8] = p.kind;
    r[9] = 0;
    r[10..12].copy_from_slice(&p.a.to_le_bytes());
    r[12..14].copy_from_slice(&p.b.to_le_bytes());
    let c = crc16(&r[..14]);
    r[14..16].copy_from_slice(&c.to_le_bytes());
    r
}

fn decode(r: &[u8]) -> Option<(u32, u8)> {
    if r.len() < REC || r[8] == 0 || r[8] == 0xFF {
        return None;
    }
    let seq = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
    if seq == 0xFFFF_FFFF || seq == 0 {
        return None;
    }
    let c = u16::from_le_bytes([r[14], r[15]]);
    if c != crc16(&r[..14]) {
        return None;
    }
    Some((seq, r[8]))
}

/// Flash 日志写入器：只在 Storage 任务里使用（串行化所有 Flash 写）。
pub struct Writer {
    seq: u32,
    slot: u16,
    /// 0 准备写（扇区边界先擦），1 正在编程，2 正在擦除，3 当前扇区已擦好。
    phase: u8,
}

fn busy(store: &Store) -> bool {
    let mut n = store.nor();
    n.busy().unwrap_or(false)
}

fn advance(w: &mut Writer) {
    w.seq = w.seq.wrapping_add(1).max(1);
    w.slot = ((w.slot as usize + 1) % SLOTS) as u16;
}

fn bump_drop() {
    PENDING.lock(|q| {
        let mut q = q.borrow_mut();
        q.dropped = q.dropped.saturating_add(1);
    });
}

impl Writer {
    /// 扫描 Flash 里的旧记录，找最大 seq，接着它的下一个槽写；全空/全坏则从槽 0、seq 1 开始。
    /// 同步扫描（启动时约几毫秒），缓冲只在栈上，不占 Storage 任务 future 的静态空间。
    #[inline(never)]
    pub fn open(store: &'static Store) -> Self {
        let mut max: Option<(u32, usize)> = None;
        let mut buf = [0u8; 256];
        let mut slot = 0usize;
        while slot < SLOTS {
            let addr = BASE + (slot * REC) as u32;
            let n = (SLOTS - slot).min(buf.len() / REC) * REC;
            if store.part_read(addr, &mut buf[..n]) {
                for j in 0..n / REC {
                    if let Some((seq, _)) = decode(&buf[j * REC..(j + 1) * REC]) {
                        if max.is_none_or(|(m, _)| seq > m) {
                            max = Some((seq, slot + j));
                        }
                    }
                }
            }
            slot += n / REC;
        }
        let (slot, seq) = match max {
            Some((s, i)) => (((i + 1) % SLOTS) as u16, s.wrapping_add(1).max(1)),
            None => (0, 1),
        };
        Writer { seq, slot, phase: 0 }
    }

    /// Storage 任务每轮循环调用（同步）：推进 Flash 操作、取队列中的下一条并启动编程/擦除。
    /// 返回 true 表示仍在忙或还有记录待写，Storage 需要 1 ms 后再来轮询。
    #[inline(never)]
    pub fn service(&mut self, store: &'static Store) -> bool {
        // Orjux：发射时先不写 Flash（PA 大电流 + Flash 编程电流会让电池瞬间下沉，这是 APRS 连发后重启的
        // 头号嫌疑）。队列攒着，松 PTT/发射结束立刻补写；真的掉电复位，之前的记录也都在。
        if crate::chan::RF_STATE.load(core::sync::atomic::Ordering::Relaxed) & crate::chan::RF_BUSY_KEYED != 0 {
            return true;
        }
        match self.phase {
            1 => {
                if busy(store) {
                    return true;
                }
                let addr = BASE + (self.slot as usize * REC) as u32;
                let mut chk = [0u8; REC];
                let ok = store.part_read(addr, &mut chk) && decode(&chk).is_some_and(|(seq, _)| seq == self.seq);
                if !ok {
                    bump_drop();
                }
                advance(self);
                self.phase = 0;
            }
            2 => {
                if busy(store) {
                    return true;
                }
                self.phase = 3;
            }
            _ => {}
        }
        loop {
            if self.phase == 0 && (self.slot as usize) % PER_SECTOR == 0 {
                let addr = BASE + (self.slot as usize * REC) as u32;
                let ok = {
                    let mut n = store.nor();
                    n.start_erase(addr).is_ok()
                };
                if ok {
                    self.phase = 2;
                    return true;
                }
                return false;
            }
            let p = PENDING.lock(|q| q.borrow_mut().take());
            let Some(p) = p else { return false };
            let rec = encode(self.seq, p);
            let addr = BASE + (self.slot as usize * REC) as u32;
            let ok = {
                let mut n = store.nor();
                n.start_program(addr, &rec).is_ok()
            };
            if ok {
                self.phase = 1;
                return true;
            }
            advance(self);
            bump_drop();
        }
    }
}