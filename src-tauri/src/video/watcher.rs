//! 设备热插拔监听（cameras crate 版，替代 gst DeviceMonitor，§19 迁移）。
//!
//! 对外契约与旧 `CameraWatcher` 完全一致：`start(on_change) -> Option<Self>`
//! + `shutdown()`，前端 `cameras:changed` 事件名不变 —— UI 零改动。
//!
//! ⚠️ 历史教训（连续三轮误判的记录，务必读）：
//!
//! 本模块先后被怀疑过三个"元凶"，前两个都被日志证伪：
//! 1. "cameras::monitor() 内部线程绕过 mf_lock 导致 MF 互锁" → 证伪：改自轮询后照样卡死；
//! 2. "周期性 MFStartup/MFShutdown 拖垮 WebView2" → 证伪：关掉轮询后照样卡死，
//!    且日志显示枚举单轮仅 3~4ms、完全正常；
//! 3. **真凶 = `VideoEngine::status()` 的锁自死锁**（在同一个结构体字面量里对
//!    同一把 `Mutex` lock 了两次，临时守卫活到整条语句结束 → 同线程重复加锁）。
//!
//! 本模块保留的三条设计约束（都是有效的防御，与上面的误判无关）：
//! - 所有 MF 枚举走同一把**可超时**锁（`usb_backend::mf_lock`）：
//!   MF 调用万一挂死，等待方超时返回 `VIDEO_ENUM_TIMEOUT`，不拖死应用；
//! - **启动宽限**：把 MF 第 1 次枚举让给前端首屏，避免启动期争抢；
//! - **低频 + 自愈**：单次枚举超时/过慢即停止轮询，不再反复冲击已不健康的 MF。

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::video::usb_backend::{list_usb_devices_locked, mf_lock};

/// 轮询间隔：热插拔对延迟不敏感（插上设备后等几秒即可），
/// 但每次枚举都会让 cameras crate 走一遍 MFStartup/MFShutdown，频率高会徒增开销。
const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// 启动宽限：让前端首屏的 `list_cameras()` 先拿到 MF 第 1 次枚举。
const STARTUP_GRACE: Duration = Duration::from_secs(3);

/// watcher 取锁上限：拿不到就跳过本轮，绝不阻塞应用。
const LOCK_WAIT: Duration = Duration::from_secs(3);

/// 单次枚举超过该耗时即判定 MF 不健康 → 停止轮询。
const SLOW_ENUM: Duration = Duration::from_secs(2);

/// 设备增删监听：任何 Video/Source 设备事件都触发回调（前端重拉列表）。
#[derive(Debug)]
pub struct DeviceWatcher {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DeviceWatcher {
    /// 启动监听线程；monitor 不可用返回 None（调用方忽略即可）。
    ///
    /// `exclude_builtin` 与台账扫描一致：内置摄像头增删是否触发刷新。
    pub fn start(
        on_change: impl Fn() + Send + Sync + 'static,
        exclude_builtin: bool,
    ) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("video-watcher".into())
            .spawn(move || {
                log::info!(
                    "[watcher] 热插拔监听已启动（{}s 轮询 / mf_lock 串行 / 启动宽限 {}s）",
                    POLL_INTERVAL.as_secs(),
                    STARTUP_GRACE.as_secs()
                );
                // 启动宽限：把 MF 第 1 次枚举让给前端首屏扫描
                if !sleep_until_stop(&stop_flag, STARTUP_GRACE) {
                    return;
                }

                // 首轮只建立基线，不触发 on_change（避免启动误报刷新）
                let Some(mut known) = poll_once(exclude_builtin) else {
                    log::warn!("[watcher] 首轮枚举未完成，热插拔监听保持静默");
                    return;
                };

                while !stop_flag.load(Ordering::Relaxed) {
                    if !sleep_until_stop(&stop_flag, POLL_INTERVAL) {
                        break;
                    }
                    let Some(current) = poll_once(exclude_builtin) else {
                        log::warn!(
                            "[watcher] 枚举未完成（超时或 MF 不健康），热插拔监听已停用；\
                             设备变化请在台账里手动点「扫描」"
                        );
                        return;
                    };
                    if current != known {
                        log::info!(
                            "[watcher] 检测到设备集合变化（{} → {}），触发 cameras:changed",
                            known.len(),
                            current.len()
                        );
                        known = current;
                        on_change();
                    }
                }
                log::info!("[watcher] 热插拔监听退出");
            })
            .ok();
        Some(Self { stop, thread })
    }

    /// 停止监听线程（幂等）。
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for DeviceWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 可被停止标志打断的睡眠。返回 false = 期间收到停止信号（应退出循环）。
fn sleep_until_stop(stop: &AtomicBool, total: Duration) -> bool {
    let deadline = Instant::now() + total;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    !stop.load(Ordering::Relaxed)
}

/// 轮询一次设备集合。
///
/// - `Some(ids)`：本轮成功
/// - `None`：本轮未完成（拿不到锁 / 枚举失败 / 枚举过慢）→ 调用方应停止轮询
fn poll_once(exclude_builtin: bool) -> Option<HashSet<String>> {
    // 拿不到锁就跳过本轮（应用正在忙），绝不排队阻塞
    let _g = mf_lock(LOCK_WAIT)?;
    let t0 = Instant::now();
    let devices = match list_usb_devices_locked(exclude_builtin) {
        Ok(d) => d,
        Err(e) => {
            log::warn!("[watcher] 枚举失败（{e}），停止轮询");
            return None;
        }
    };
    let elapsed = t0.elapsed();
    if elapsed > SLOW_ENUM {
        log::warn!(
            "[watcher] 枚举耗时 {}ms（> {}ms），判定 MF 不健康，停止轮询",
            elapsed.as_millis(),
            SLOW_ENUM.as_millis()
        );
        return None;
    }
    Some(devices.into_iter().map(|d| d.source_id).collect())
}
