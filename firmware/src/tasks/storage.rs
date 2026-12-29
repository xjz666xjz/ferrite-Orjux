//! Storage: every write to the SPI flash. The UI queues channel, zone and preset changes and the settings
//! save in the store (crate::store); this task carries them out one by one, waiting for each program and
//! erase on a timer, so the UI never waits for the flash. The event log comes here too (milestone 6).
//! Orjux: the diagnostic log ring (crate::diag) is written here as well, serialized with every other flash write.

use crate::chan::STORAGE;
use crate::diag;
use crate::store::{Store, STORE, WAKE};
use embassy_futures::select::{select, Either};
use embassy_time::Timer;
use ferrite_core::msg::StorageCmd;
use ferrite_store::store::Job;
use ferrite_store::Nor;

/// Orjux：让 UI 先画一帧。等当前擦写（诊断日志或上一个作业）真正结束（芯片 BUSY 清零）后置 DRAW_SAFE，
/// 停在这里直到 UI 清掉绘制请求；之后 Storage 才继续启动下一个作业。UI 等不及就跳过本帧，不会阻塞输入。
async fn pause_for_ui(store: &'static Store) {
    if !crate::store::draw_wanted() {
        return;
    }
    loop {
        let busy = {
            let mut n = store.nor();
            n.busy().unwrap_or(false)
        };
        if !busy {
            break;
        }
        Timer::after_millis(1).await;
    }
    crate::store::set_draw_safe(true);
    while crate::store::draw_wanted() {
        Timer::after_millis(1).await;
    }
    crate::store::set_draw_safe(false);
}

/// 按值取出 job 的类型号再原样交回；不先借 `&Job`，避免编译器把整个 Job 复制进 Storage 的 future（多占 152 B）。
#[inline(always)]
fn tagged(job: Job) -> (Job, u16) {
    match job {
        j @ Job::Write(_) => (j, 1),
        j @ Job::Op(_) => (j, 2),
        j @ Job::Save { .. } => (j, 0x0300),
        j @ Job::Log(_) => (j, 4),
        j @ Job::Msg { .. } => (j, 5),
        j @ Job::MsgState { .. } => (j, 6),
        j @ Job::Heard(_) => (j, 7),
        j @ Job::Read { .. } => (j, 8),
        j @ Job::MsgDelete { .. } => (j, 9),
        j @ Job::Waypoint(_) => (j, 10),
        j @ Job::DeleteWaypoint(_) => (j, 10),
        j @ Job::SetWaypoint(..) => (j, 10),
        j @ Job::Contact(_) => (j, 11),
        j @ Job::DeleteContact(_) => (j, 11),
        j @ Job::AprsSave => (j, 12),
        j @ Job::Counts => (j, 13),
        j @ Job::Data(_) => (j, 0x4000),
        j @ Job::DataBegin(_) => (j, 15),
        j @ Job::Pic(_) => (j, 0x5000),
        j @ Job::PicRow { .. } => (j, 17),
        j @ Job::PicErase(_) => (j, 18),
        j @ Job::Ssb(_) => (j, 0x6000),
    }
}

#[embassy_executor::task]
pub async fn task() {
    use core::sync::atomic::Ordering::Relaxed;
    let store: &'static Store = STORE.get().await.0;
    let mut dw: Option<diag::Writer> = None;
    let mut tried = false;
    loop {
        pause_for_ui(store).await;
        crate::store::set_draw_safe(false);
        // 等 UI 挂载完（或挂载失败）再碰 Flash：STORE 在 make() 里就就绪了，挂载还在异步进行。
        if dw.is_none() && !tried && crate::store::MOUNT_DONE.load(Relaxed) {
            tried = true;
            if matches!(store.mounted(), ferrite_store::store::Mounted::Ok | ferrite_store::store::Mounted::FirstBoot) {
                dw = Some(diag::Writer::open(store));
            }
        }
        let mut busy = if store.raw() || store.ssb_writing() {
            false
        } else {
            match &mut dw {
                Some(w) => w.service(store),
                None => false,
            }
        };
        loop {
            pause_for_ui(store).await;
            // Orjux 0.9.16-beta18：自定义尾音正从 Flash 读着（Radio 任务播 tail.bin），先不取作业、不动芯片，等它播完。
            if crate::store::tail_playing() {
                Timer::after_millis(1).await;
                continue;
            }
            let Some(job) = store.next_job() else { break };
            // Orjux: Console's raw part writes, and a link SSB import (erase -> programs -> seal check), own the
            // chip until they finish. The diagnostic writer must not start a program/erase between these jobs:
            // its op is still busy when the next program/read is issued, so the chunk is dropped / the read fails
            // and the part or SSB patch fails its check.
            let raw = store.raw() || store.ssb_writing() || matches!(job, Job::Data(_) | Job::DataBegin(_) | Job::Ssb(_));
            let (job, tag) = tagged(job);
            if !raw {
                diag::log(diag::kind::STORE_JOB, 0, tag);
            }
            let ok = store.run(job).await;
            if !raw {
                diag::log(diag::kind::STORE_JOB, if ok { 1 } else { 2 }, tag);
                if !store.raw() {
                    pause_for_ui(store).await;
                    if let Some(w) = &mut dw {
                        busy |= w.service(store);
                    }
                }
            }
        }
        if store.raw() || store.ssb_writing() {
            busy = false;
        } else if let Some(w) = &mut dw {
            pause_for_ui(store).await;
            busy |= w.service(store);
        }
        let wait = if busy { Timer::after_millis(1) } else { Timer::after_secs(3600) };
        // 没有作业且诊断写也不忙时，Storage 就在这个 select 上睡：此时可安全绘制。
        crate::store::set_draw_safe(!busy);
        match select(WAKE.wait(), select(STORAGE.receive(), wait)).await {
            Either::First(()) => {}
            Either::Second(Either::First(StorageCmd::SaveSettings)) => {}
            Either::Second(Either::Second(())) => {}
        }
    }
}