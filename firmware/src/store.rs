//! The SPI-flash store (ferrite-store) on the radio's W25Q: the channels, zones and range presets the UI reads,
//! and the settings and slots it saves (roadmap 1d).
//!
//! Who does what:
//! - The UI task makes the store, mounts it before the boot screen (the callsign and owner card are in the
//!   settings) and reads records on demand, straight from the chip (short reads, about 0.1 ms each).
//! - Every write goes to the store's queue; the Storage task carries it out. Programs and erases are started
//!   and then waited for on a timer, so the UI runs meanwhile and never waits for an erase.
//! - A UI read while the chip is busy suspends the program or erase (W25Q Erase/Program Suspend, 0x75), reads,
//!   and resumes it (0x7A), on a Winbond or Zbit chip only (SAFE-1.3: makers put the suspend flag in different
//!   places, and stock never suspends); on any other chip the read waits for the program or erase to end, as stock does. The
//!   store keeps reads away from the bytes being changed ([`ferrite_store::io`]).
//!
//! The driver here writes only inside ferrite_core::layout::WRITABLE, so calibration, stock's data and the
//! bootloader's update area are refused below everything else. The chip is set up and identified by uradio's
//! `w25q` driver, then driven directly for the suspend, which that driver doesn't have.

use crate::bus::{BusyDelay, Flash};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::once_lock::OnceLock;
use embassy_sync::signal::Signal;
use core::sync::atomic::AtomicBool;
use embassy_time::Timer;
use ferrite_app::radio_data::RadioData;
#[cfg(not(feature = "bringup"))]
use ferrite_core::layout::WRITABLE;
use ferrite_store::{FlashStore, Nor, NorError};
use uradio_bus::{Delay, Spi};
use w25q::W25q;

const READ: u8 = 0x03;
const PAGE_PROGRAM: u8 = 0x02;
const SECTOR_ERASE: u8 = 0x20;
const WRITE_ENABLE: u8 = 0x06;
const READ_STATUS1: u8 = 0x05;
const READ_STATUS2: u8 = 0x35;
const SUSPEND: u8 = 0x75;
const RESUME: u8 = 0x7A;
/// tSUS: the longest a suspend takes (Winbond and Zbit alike).
const T_SUS_US: u32 = 20;

/// SAFE-1.3: how a maker's chip shows a suspend, and how long after a resume the next suspend may come.
#[derive(Clone, Copy)]
pub(crate) struct Sus {
    /// Status 2's suspend bits.
    mask: u8,
    /// tRS: the least time from a resume to the next suspend.
    t_rs_us: u32,
}

/// SAFE-1.3: the chips whose suspend we know, by JEDEC maker byte. Winbond keeps one SUS bit, status 2's bit 7, for
/// both; Zbit has two, SUS1 (bit 7) for an erase and SUS2 (bit 2) for a program, and wants 200 us from a resume to
/// the next suspend (ZB25VQ32D sections 6.2.8 and 8.5; Winbond's is 20 us). Zbit is every one of Alex's radios.
pub(crate) fn sus_of(maker: u8) -> Option<Sus> {
    match maker {
        0xEF => Some(Sus { mask: 0x80, t_rs_us: 20 }),
        0x5E => Some(Sus { mask: 0x84, t_rs_us: 200 }),
        _ => None,
    }
}
/// The longest a read waits for a program or erase it can't suspend (several times a slow sector erase).
/// Orjux (0.9.12-beta15, Dec 12 2026): 300 ms, was 2 s. This wait runs inside the UI task, and twice over it is
/// longer than the watchdog allows: a read that finds the chip still busy gives up instead (the link asks again).
const WAIT_READ_US: u32 = 300_000;

/// Where writes may go: ferrite_core::layout::WRITABLE, or nowhere in the bring-up build.
#[cfg(not(feature = "bringup"))]
pub(crate) const WRITE_OK: &[core::ops::Range<u32>] = &WRITABLE;
#[cfg(feature = "bringup")]
pub(crate) const WRITE_OK: &[core::ops::Range<u32>] = &[];

/// The W25Q (None when it didn't answer at power on: nothing is stored this power-on).
pub struct Chip {
    spi: Option<Flash>,
    size: u32,
    /// A program or erase was started and hasn't been seen to finish.
    active: bool,
    /// SAFE-1.3: a Winbond or Zbit chip, whose program or erase a read may suspend.
    sus: Option<Sus>,
}

impl Chip {
    /// The chip's size in bytes (0 when it didn't answer).
    pub fn size(&self) -> u32 {
        self.size
    }

    fn command(spi: &mut Flash, op: u8) {
        spi.select(true);
        spi.transfer(op);
        spi.select(false);
    }

    fn command_addr(spi: &mut Flash, op: u8, addr: u32) {
        spi.write(&[op, (addr >> 16) as u8, (addr >> 8) as u8, addr as u8]);
    }

    fn status(spi: &mut Flash, op: u8) -> u8 {
        spi.select(true);
        spi.transfer(op);
        let s = spi.transfer(0);
        spi.select(false);
        s
    }

    /// SAFE-1.3: until the chip's program or erase ends (busy-polled, as stock does), or [`WAIT_READ_US`].
    fn wait_idle(spi: &mut Flash) -> ferrite_store::Result {
        let mut t = 0;
        while Self::status(spi, READ_STATUS1) & 1 != 0 {
            if t >= WAIT_READ_US {
                return Err(NorError);
            }
            BusyDelay.delay_us(20);
            t += 20;
        }
        ferrite_core::flashstats::add(&ferrite_core::flashstats::WAIT_US, t);
        Ok(())
    }

    fn start(&mut self, op: u8, addr: u32, data: &[u8]) -> ferrite_store::Result {
        // The bring-up build never programs or erases, whatever asks (the store isn't even mounted there).
        if cfg!(feature = "bringup") {
            return Err(NorError);
        }
        let spi = self.spi.as_mut().ok_or(NorError)?;
        {
            use ferrite_core::flashstats::*;
            add(if op == SECTOR_ERASE { &ERASES } else { &PROGRAMS }, 1);
        }
        Self::command(spi, WRITE_ENABLE);
        spi.select(true);
        Self::command_addr(spi, op, addr);
        spi.write(data);
        spi.select(false);
        self.active = true;
        Ok(())
    }
    /// Orjux：`wait_busy=false` 时芯片忙就立刻失败，绝不空等（界面绘制读字库/文本分区走这条，避免
    /// beta6 地图写入时每个字等待 10 ms 造成整屏卡顿/看门狗，或把 0 字节字模送进 nib 触发重启）。
    fn read_inner(&mut self, addr: u32, buf: &mut [u8], wait_busy: bool) -> ferrite_store::Result {
        if addr.checked_add(buf.len() as u32).is_none_or(|e| e > self.size) {
            return Err(NorError);
        }
        let spi = self.spi.as_mut().ok_or(NorError)?;
        // Orjux (0.9.12-beta16, Dec 12 2026): a chip that is writing isn't read. This used to wait it out
        // (two seconds, blocking the UI task: the watchdog ended it) or suspend its erase and resume it (a
        // suspend beside the Storage task's own wait left the part's state machine out of step: the SSTV
        // screen opened again and again restarted the radio). The caller gets an error instead: the link asks
        // again (busy), the store's own reads of the bytes being written come from RAM (pending, redirect).
        if self.active && Self::status(spi, READ_STATUS1) & 1 != 0 {
            if !wait_busy {
                return Err(NorError);
            }
            // A few milliseconds at most (a page program is under three): long enough that a row write doesn't fail
            // a channel read, short enough that sixteen of them can't come near the watchdog.
            let mut t = 0;
            while Self::status(spi, READ_STATUS1) & 1 != 0 {
                if t >= 10 {
                    return Err(NorError);
                }
                BusyDelay.delay_us(1_000);
                t += 1;
            }
        }
        self.active = false;
        spi.select(true);
        Self::command_addr(spi, READ, addr);
        spi.read(buf);
        spi.select(false);
        {
            use ferrite_core::flashstats::*;
            add(&READS, 1);
            add(&READ_BYTES, buf.len() as u32);
        }
        Ok(())
    }
}

impl Nor for Chip {
    fn size(&self) -> u32 {
        self.size
    }

    fn read(&mut self, addr: u32, buf: &mut [u8]) -> ferrite_store::Result {
        self.read_inner(addr, buf, true)
    }

    fn read_now(&mut self, addr: u32, buf: &mut [u8]) -> ferrite_store::Result {
        self.read_inner(addr, buf, false)
    }

    fn start_program(&mut self, addr: u32, data: &[u8]) -> ferrite_store::Result {
        // SAFE-1, SAFE-2: the guard (`ferrite_radio::flash`, host-tested). Console's `CALIB` door is the only way
        // into the factory calibration block; it still has to be a single page inside 0x00F000-0x00FFFF.
        if !ferrite_radio::flash::program_ok(WRITE_OK, addr, data.len() as u32)
            && !ferrite_radio::flash::calibration_program_ok(addr, data.len() as u32)
        {
            return Err(NorError);
        }
        // Orjux：4 MB 的单芯片上，地图区（0x400000 起）不存在；按芯片容量拒掉，别让 24 位地址回卷写坏开头。
        if addr.checked_add(data.len() as u32).is_none_or(|e| e > self.size) {
            return Err(NorError);
        }
        self.start(PAGE_PROGRAM, addr, data)
    }

    fn start_erase(&mut self, addr: u32) -> ferrite_store::Result {
        if !ferrite_radio::flash::erase_ok(WRITE_OK, addr)
            && !ferrite_radio::flash::calibration_erase_ok(addr)
        {
            return Err(NorError);
        }
        if addr.checked_add(ferrite_store::SECTOR).is_none_or(|e| e > self.size) {
            return Err(NorError);
        }
        self.start(SECTOR_ERASE, addr, &[])
    }

    fn busy(&mut self) -> ferrite_store::Result<bool> {
        let spi = self.spi.as_mut().ok_or(NorError)?;
        let busy = Self::status(spi, READ_STATUS1) & 1 != 0;
        self.active &= busy;
        Ok(busy)
    }

    async fn pause() {
        Timer::after_millis(1).await;
    }
}

/// The records the store doesn't hold itself come from `extra` (`ferrite_app::radio_data`): the APRS task's
/// heard list and messages, the callsign, and the GPS.
pub type Store = FlashStore<Chip, RadioData>;

/// The store for the UI and Storage tasks.
pub struct Shared(pub &'static Store);
// SAFETY: the store is touched only by the UI and Storage tasks, which both run on the thread-mode executor:
// one at a time, switching only at an await, and the store holds no borrow across an await.
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

/// Allocated in `main` before the stack is painted or tasks run, before the chip is probed.
static STORE_MEM: OnceLock<Shared> = OnceLock::new();
/// Set once the UI task has probed the chip and made the store ready; the Storage task waits for it.
pub static STORE: OnceLock<Shared> = OnceLock::new();
/// Writes are queued: the Storage task has work.
pub static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// UI 任务完成（或尝试完）挂载 Flash 后置位：Storage 任务等这个再扫描/写诊断日志，避免和挂载抢 Flash。
pub static MOUNT_DONE: AtomicBool = AtomicBool::new(false);

/// Orjux：UI 绘制与 Storage 擦写的互斥门。UI 画一帧前先请求；Storage 只在作业边界、芯片空闲时把
/// `DRAW_SAFE` 置真并停住，UI 画完清除请求后 Storage 1 ms 内继续。这样绘制读字库/文本分区时
/// 外挂 Flash 一定空闲，不需要 BUSY 空等，也不会把 0 字节字模送进绘制路径。
static DRAW_WANT: AtomicBool = AtomicBool::new(false);
static DRAW_SAFE: AtomicBool = AtomicBool::new(true);
/// UI：请求进入绘制；返回 true 表示 Storage 已停在作业边界（或本来就空闲），可以立即同步绘制。
pub fn begin_draw() -> bool {
    DRAW_WANT.store(true, core::sync::atomic::Ordering::Release);
    DRAW_SAFE.load(core::sync::atomic::Ordering::Acquire)
}
/// UI：这一帧画完了。
pub fn end_draw() {
    DRAW_WANT.store(false, core::sync::atomic::Ordering::Release);
}
/// UI：这一帧不画了（例如屏幕熄灭/无需重绘），撤销未完成的绘制请求，别让 Storage 一直停着。
pub fn cancel_draw() {
    DRAW_WANT.store(false, core::sync::atomic::Ordering::Release);
}
/// Storage：UI 是否正在等绘制。
pub fn draw_wanted() -> bool {
    DRAW_WANT.load(core::sync::atomic::Ordering::Acquire)
}
/// Storage：设置是否可以安全绘制（Storage 已停手且芯片空闲）。
pub fn set_draw_safe(v: bool) {
    DRAW_SAFE.store(v, core::sync::atomic::Ordering::Release);
}

/// Builds the store in RAM early in `main` (interrupts masked, empty main stack) so its ~14 KB
/// construction frame never sits on top of the UI task's frame (ferrite#73). Touches no hardware.
#[inline(never)]
pub fn alloc() {
    let empty = Chip { spi: None, size: 0, active: false, sus: None };
    let store: &'static Store = cortex_m::singleton!(: Store = FlashStore::new(empty, RadioData::new())).unwrap();
    let _ = STORE_MEM.init(Shared(store));
}

/// Starts the flash and attaches it to the pre-allocated store (not mounted yet: the caller awaits `mount_async`);
/// the chip's JEDEC ID and size, or None when it didn't answer (the self-test's SPI flash check).
#[inline(never)]
pub fn make() -> (Option<(u32, u32)>, &'static Store) {
    // SAFE-1.5: a restart (a fault, a hang, the updater) doesn't reset the chip: a program or erase started before it
    // may still be running, and a busy chip ignores the ID read. Woken, then waited for (busy-polled, as stock waits)
    // before it is identified or read.
    let mut flash = Flash::new();
    Chip::command(&mut flash, 0xAB);
    BusyDelay.delay_us(50);
    let _ = Chip::wait_idle(&mut flash);
    let (spi, id) = match W25q::new(flash, &mut BusyDelay, WRITE_OK) {
        Ok(mut f) => {
            let id = (f.jedec_id(), f.size());
            let mut spi = f.release();
            // SAFE-1.5: nor does it end a suspend: a restart between a suspend and its resume leaves the program or
            // erase held, and every later write to it refused. Resumed here, then waited for.
            if let Some(k) = sus_of((id.0 >> 16) as u8) {
                if Chip::status(&mut spi, READ_STATUS2) & k.mask != 0 {
                    Chip::command(&mut spi, RESUME);
                    BusyDelay.delay_us(k.t_rs_us);
                    let _ = Chip::wait_idle(&mut spi);
                }
            }
            (Some(spi), Some(id))
        }
        Err(_) => (None, None),
    };
    let size = id.map_or(0, |i| i.1);
    // Orjux 0.9.14-beta3: the map pack is in the extra chip's tail on a 16 MB part, and in MAP4 (the SSTV fourth slot's
    // bytes) on the stock 4 MB one; a part smaller than that has no map at all.
    ferrite_core::map::set_base(if size >= ferrite_core::layout::CHIP_16M {
        ferrite_core::layout::MAP.start
    } else if size >= ferrite_core::layout::MAP4.end {
        ferrite_core::layout::MAP4.start
    } else {
        0
    });
    let sus = id.and_then(|i| sus_of((i.0 >> 16) as u8)); // SAFE-1.3
    let store = STORE_MEM.try_get().expect("store::alloc").0;
    *store.nor() = Chip { spi, size, active: false, sus };
    store.set_deferred(true);
    let _ = STORE.init(Shared(store));
    (id, store)
}

/// The SPI parts' reader (decision 335, `ferrite_core::part`): straight from the chip through the store, a program
/// or erase suspended meanwhile; false before the store is made or while the chip is in use.
pub fn part_read(addr: u32, buf: &mut [u8]) -> bool {
    // Orjux 0.9.16-beta21: 读取期间关中断——高优先级 DSP 尾音播放（DAC 半块 2.7 ms）不会在 SPI 事务中途抢占，
    // `try_read` 不会借不到芯片；一次字库/部件读只有几十字节（15 MHz SPI，几十 µs），不会饿死尾音。
    // beta20 曾在尾音播放时直接拒绝所有普通读取，导致 PTT 松手播尾音时界面字库读失败而花屏，这里改回放行。
    critical_section::with(|_| STORE.try_get().is_some_and(|s| s.0.part_read(addr, buf)))
}

/// 自定义尾音读取（DSP 任务/尾音就绪检查用，绕过普通读取路径）。
pub fn part_read_tail(addr: u32, buf: &mut [u8]) -> bool {
    STORE.try_get().is_some_and(|s| s.0.part_read(addr, buf))
}

/// Orjux 0.9.16-beta18：自定义尾音播放期间为 true——Storage 不启动新的擦写（读 `tail.bin` 走 `try_read`，
/// 芯片一忙就读不到，播放中不能有擦写插进来）。
static TAIL_PLAYING: AtomicBool = AtomicBool::new(false);

/// Radio 任务播 `tail.bin` 前后置位/清零。
pub fn set_tail_playing(on: bool) {
    TAIL_PLAYING.store(on, core::sync::atomic::Ordering::Relaxed);
}

/// Storage 任务取下一个作业前看它：自定义尾音正从 Flash 读着，等播完再动芯片。
pub fn tail_playing() -> bool {
    TAIL_PLAYING.load(core::sync::atomic::Ordering::Relaxed)
}

/// 自定义尾音可以开播：store 已就绪，且芯片此刻不忙（试着读 4 字节尾音槽的头；上一条擦写还没完就 false）。
pub fn tail_ready() -> bool {
    let mut b = [0u8; 4];
    part_read_tail(ferrite_core::layout::TAIL_TONE.start, &mut b)
}

/// Tells the Storage task about queued writes.
pub fn wake(store: &Store) {
    if store.has_jobs() {
        WAKE.signal(());
    }
}

/// The radio-wide settings the UI borrows for good (`App::new`): the defaults, then what the store holds
/// ([`ferrite_store::FlashStore::load_settings`]). Once only.
pub fn settings() -> &'static mut ferrite_app::settings::Settings {
    cortex_m::singleton!(: ferrite_app::settings::Settings = ferrite_app::settings::Settings::DEFAULT).unwrap()
}

/// The last alert, for the alert screen (WX-5): the App's too, kept outside it. Once only.
pub fn last_alert() -> &'static mut ferrite_app::screens::alert::AlertInfo {
    cortex_m::singleton!(: ferrite_app::screens::alert::AlertInfo = ferrite_app::screens::alert::AlertInfo::NONE).unwrap()
}
