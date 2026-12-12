//! VideoEngine 门面（设计文档 §8.3）+ 线程模型（§13）。
//!
//! v0.3 线程模型：
//! - 采集线程：`next_frame` → `FrameBus::publish`；连续超时 ×3 → Reconnecting；
//!   断开 → 指数退避调 `reopen` 闭包重开（走 factory：重新入册 + 档案重读；
//!   耗尽 → NoDevice，等待手动/热插拔重启）
//! - 发送线程：generation 判重 → 节流（profile.fps）→ JPEG 编码 → `Channel::send`
//!
//! M2/M3 增量：discovery/tcp_control/rtsp_media/ftp_push/wifi 五通道
//! 与 `set_rtsp_state` 心跳联动（§13 关键联动）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tauri::ipc::{Channel, InvokeResponseBody};

use crate::capture::frame::RgbFrame;
use crate::capture::geometry::{CaptureTransform, apply_for_capture_full};

use super::VideoSource;
use super::bus::FrameBus;
use super::state::{Backoff, EngineState};
use super::types::{
    BackendType, CaptureInfo, EngineStatus, Frame, FramePayload, StreamProfile, VideoError,
};

/// 采集线程连续超时多少次判 Reconnecting（§14：FrameTimeout ×3）
const FRAME_TIMEOUT_STRIKES: u32 = 3;
/// 断开后自动重开次数耗尽 → NoDevice（等待手动重试 / 热插拔）
const REOPEN_MAX_ATTEMPTS: u32 = 5;

/// 断线重连闭包：重新走 factory（入册刷新 + 档案覆盖参数重读）。
pub(crate) type SourceReopen =
    Arc<dyn Fn() -> Result<Box<dyn VideoSource>, VideoError> + Send + Sync>;

pub struct VideoEngine {
    bus: Arc<FrameBus>,
    state: Arc<Mutex<EngineState>>,
    source_id: Mutex<Option<String>>,
    profile: Mutex<StreamProfile>,
    /// 当前实际生效的流规格（协商后真正打开的分辨率/帧率/格式）；未开流为 None。
    actual_profile: Arc<Mutex<Option<StreamProfile>>>,
    sender: Arc<Mutex<Option<Channel<InvokeResponseBody>>>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    stop: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    seq: Arc<AtomicU64>,
}

impl Default for VideoEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoEngine {
    pub fn new() -> Self {
        Self {
            bus: Arc::new(FrameBus::new()),
            state: Arc::new(Mutex::new(EngineState::Idle)),
            source_id: Mutex::new(None),
            profile: Mutex::new(StreamProfile::default()),
            actual_profile: Arc::new(Mutex::new(None)),
            sender: Arc::new(Mutex::new(None)),
            workers: Mutex::new(Vec::new()),
            stop: Arc::new(AtomicBool::new(false)),
            frames: Arc::new(AtomicU64::new(0)),
            seq: Arc::new(AtomicU64::new(0)),
        }
    }

    /// 注册前端帧通道（§8.4 `video_open_channel`）。
    pub fn set_sender(&self, channel: Channel<InvokeResponseBody>) {
        *self.sender.lock().unwrap() = Some(channel);
    }

    /// 启动引擎（v0.3）：source 由 `DeviceFactory` 构建后注入，
    /// `reopen` 供断线退避重连（重新走 factory：入册刷新 + 档案覆盖参数重读）。
    /// 重复调用 = 先停后启（切换设备语义，§4.9）。
    pub fn start_with(
        &self,
        source: Box<dyn VideoSource>,
        reopen: Arc<dyn Fn() -> Result<Box<dyn VideoSource>, VideoError> + Send + Sync>,
    ) -> Result<EngineStatus, VideoError> {
        self.stop_inner();

        *self.source_id.lock().unwrap() = Some(source.source_id().to_string());
        *self.state.lock().unwrap() = EngineState::Running;
        self.stop.store(false, Ordering::SeqCst);
        self.frames.store(0, Ordering::SeqCst);

        // 开流前从 source 取真实协商规格（source 随即被移入采集线程，之后无法再查询）
        *self.actual_profile.lock().unwrap() = Some(source.active_profile());

        self.spawn_capture_thread(source, reopen, self.actual_profile.clone());
        self.spawn_sender_thread();

        Ok(self.status())
    }

    pub fn stop(&self) {
        self.stop_inner();
    }

    fn stop_inner(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let workers: Vec<_> = self.workers.lock().unwrap().drain(..).collect();
        for w in workers {
            let _ = w.join(); // 线程内无 panic 路径（§14：不允许 panic）
        }
        self.bus.clear();
        *self.source_id.lock().unwrap() = None;
        *self.state.lock().unwrap() = EngineState::Idle;
        *self.actual_profile.lock().unwrap() = None;
    }

    /// 拍照（§11 SnapshotService）：最新帧 →（按 `transform` 应用几何/透视）→ JPEG 落盘。
    ///
    /// 与前端 WebGL 预览共用 `AppState.geometry`（旋转/镜像/H⁻¹），保证「预览 = 照片」。
    /// **无任何变换时保持原行为**：MJPEG 帧直接透传（无损、不重编码），
    /// RGBA 帧才编码为质量 92 的 JPEG。
    pub fn capture(
        &self,
        base_dir: &Path,
        transform: &CaptureTransform,
    ) -> Result<CaptureInfo, VideoError> {
        let (_, frame) = self.bus.latest().ok_or(VideoError::NotRunning)?;

        let (jpeg, width, height) = if transform.has_effect() {
            // 有变换：必须解码成 RGB888 → 统一变换 → 重编码。
            // 拍照是低频操作，1280×720 的双线性采样在 release 下约几十毫秒，可接受。
            let rgb = frame_to_rgb(&frame)?;
            let out = apply_for_capture_full(
                &rgb,
                transform.mirror,
                transform.rotate_deg,
                transform.perspective_inv.as_ref(),
                transform.denoise_strength,
            )
            .map_err(|e| VideoError::Io(format!("拍照几何变换失败: {e}")))?;
            let jpeg = encode_rgb_jpeg(&out, 92)?;
            (jpeg, out.width, out.height)
        } else {
            match &frame.payload {
                FramePayload::Jpeg(data) => (data.clone(), frame.width, frame.height),
                FramePayload::Rgba(rgba) => (
                    encode_jpeg(rgba, frame.width, frame.height, 92)?,
                    frame.width,
                    frame.height,
                ),
            }
        };

        // ~/app-data/video/YYYY-MM-DD/<hhmmss>-<source_id>.jpg
        let now = chrono_like_timestamp();
        let dir = base_dir.join(&now.date);
        std::fs::create_dir_all(&dir).map_err(|e| VideoError::Io(e.to_string()))?;
        let safe_source: String = frame
            .source_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let path: PathBuf = dir.join(format!("{}-{}.jpg", now.time, safe_source));
        std::fs::write(&path, &jpeg).map_err(|e| VideoError::Io(e.to_string()))?;

        log::info!(
            "[video] 拍照落盘 {} ({}x{}, {}B)",
            path.display(),
            width,
            height,
            jpeg.len()
        );
        Ok(CaptureInfo {
            path: path.to_string_lossy().into_owned(),
            width,
            height,
            bytes: jpeg.len(),
            seq: frame.seq,
            jpeg,
        })
    }

    pub fn set_profile(&self, profile: StreamProfile) -> Result<(), VideoError> {
        *self.profile.lock().unwrap() = profile;
        // 运行中热切换：M1 记录新 profile，下次 start/断线重开时生效。
        // 运行中无缝重开管线留 M2（与重连逻辑合流）。
        Ok(())
    }

    pub fn status(&self) -> EngineStatus {
        // ⚠️ 绝对不要在同一个结构体字面量里对同一把锁 lock() 两次。
        //
        // Rust 的临时值生命周期规则：结构体字面量各字段产生的临时值（如 MutexGuard）
        // 会存活到**整条语句结束**，而不是各字段表达式结束。
        // 于是第二个 `self.source_id.lock()` 执行时，第一个守卫还活着，
        // 而 `std::sync::Mutex` **不可重入** → 同线程重复加锁 → **自死锁**。
        //
        // 症状（本 bug 实际表现）：`video_status` 命令有"开始"没有"结束"，
        // 主线程永久卡死 → 整窗无响应、前端所有 IPC 停在 await。
        // 正确写法：每把锁各占一条语句，守卫随语句结束立即释放。
        let state = *self.state.lock().unwrap();
        let source_id = self.source_id.lock().unwrap().clone();
        let profile = *self.profile.lock().unwrap();
        let actual = self.actual_profile.lock().unwrap().clone();
        let frames = self.frames.load(Ordering::SeqCst);
        let backend = source_id.as_ref().map(|_| BackendType::Usb);
        EngineStatus {
            state,
            backend,
            source_id,
            profile,
            actual,
            frames,
        }
    }

    // ── 线程 ──────────────────────────────────────────────────────────

    fn spawn_capture_thread(
        &self,
        mut source: Box<dyn VideoSource>,
        reopen: SourceReopen,
        actual_profile: Arc<Mutex<Option<StreamProfile>>>,
    ) {
        let bus = self.bus.clone();
        let state = self.state.clone();
        let stop = self.stop.clone();
        let frames = self.frames.clone();
        let seq = self.seq.clone();

        let handle = std::thread::Builder::new()
            .name("video-capture".into())
            .spawn(move || {
                let mut consecutive_timeouts = 0u32;
                let mut backoff = Backoff::new();

                loop {
                    if stop.load(Ordering::SeqCst) {
                        let _ = source.stop();
                        return;
                    }

                    match source.next_frame(Duration::from_millis(500)) {
                        Ok(mut frame) => {
                            consecutive_timeouts = 0;
                            backoff.reset();
                            frame.seq = seq.fetch_add(1, Ordering::SeqCst);
                            bus.publish(frame);
                            frames.fetch_add(1, Ordering::SeqCst);
                            set_state(&state, EngineState::Running);
                        }
                        Err(VideoError::FrameTimeout) => {
                            consecutive_timeouts += 1;
                            if consecutive_timeouts >= FRAME_TIMEOUT_STRIKES {
                                set_state(&state, EngineState::Reconnecting);
                            }
                        }
                        Err(VideoError::Disconnected) => {
                            // 设备拔出：stop → 退避调 reopen（重新入册 + 重建）
                            log::warn!("[video] 设备断开，进入指数退避重开");
                            set_state(&state, EngineState::Reconnecting);
                            let _ = source.stop();
                            let mut recovered: Option<Box<dyn VideoSource>> = None;
                            for _ in 0..REOPEN_MAX_ATTEMPTS {
                                if stop.load(Ordering::SeqCst) {
                                    return;
                                }
                                std::thread::sleep(Duration::from_millis(backoff.next_delay()));
                                match reopen() {
                                    Ok(s) => {
                                        recovered = Some(s);
                                        break;
                                    }
                                    Err(e) => {
                                        log::warn!("[video] 重开失败（{e}），继续退避");
                                    }
                                }
                            }
                            match recovered {
                                Some(s) => {
                                    source = s;
                                    *actual_profile.lock().unwrap() = Some(source.active_profile());
                                    consecutive_timeouts = 0;
                                    set_state(&state, EngineState::Running);
                                    log::info!("[video] 重开成功，恢复出帧");
                                }
                                None => {
                                    log::error!(
                                        "[video] 重开 {REOPEN_MAX_ATTEMPTS} 次耗尽，转 NoDevice"
                                    );
                                    set_state(&state, EngineState::NoDevice);
                                    return;
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("[video] 采集错误: {e}，1s 后继续");
                            std::thread::sleep(Duration::from_secs(1));
                        }
                    }
                }
            })
            .expect("video-capture 线程创建失败");
        self.workers.lock().unwrap().push(handle);
    }

    fn spawn_sender_thread(&self) {
        let bus = self.bus.clone();
        let stop = self.stop.clone();
        let sender = self.sender.clone();
        let profile = *self.profile.lock().unwrap();

        let handle = std::thread::Builder::new()
            .name("video-sender".into())
            .spawn(move || {
                let frame_interval =
                    Duration::from_millis((1000 / profile.fps.max(1)).max(30) as u64);
                let mut last_gen = bus.generation(); // 从当前开始，不重放历史帧

                loop {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let Some((generation, frame)) = bus.latest() else {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    };
                    if generation == last_gen {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }

                    let jpeg = match &frame.payload {
                        FramePayload::Rgba(data) => {
                            encode_jpeg(data, frame.width, frame.height, 80)
                        }
                        FramePayload::Jpeg(data) => Ok(data.clone()),
                    };
                    // let-chains（edition 2024）：编码成功且有通道才发
                    if let Ok(jpeg) = jpeg
                        && let Some(ch) = sender.lock().unwrap().as_ref()
                    {
                        // 服务端防线：JPEG 必须以 SOI(FF D8) 开头、EOI(FF D9) 结尾，
                        // 否则说明编码异常（尺寸/格式不符），发出去前端也解不出。
                        if !(jpeg.len() >= 2
                            && jpeg[0] == 0xFF
                            && jpeg[1] == 0xD8
                            && *jpeg.last().unwrap() == 0xD9
                            && *jpeg.iter().rev().nth(1).unwrap() == 0xFF)
                        {
                            log::warn!(
                                "[video] 帧非合法 JPEG（疑似损坏/截断）：{}x{}，{}B，头 {:02x}{:02x}，尾 {:02x}{:02x}；跳过发送",
                                frame.width, frame.height, jpeg.len(),
                                jpeg.first().copied().unwrap_or(0),
                                jpeg.get(1).copied().unwrap_or(0),
                                jpeg.last().copied().unwrap_or(0),
                                jpeg.iter().rev().nth(1).copied().unwrap_or(0),
                            );
                            last_gen = generation;
                            std::thread::sleep(frame_interval);
                            continue;
                        }
                        // Channel 背压策略（§21 R7）：覆盖式单帧，
                        // 前端解码慢由其丢弃，此处只管按节流频率发。
                        // 用 InvokeResponseBody::Raw 发送原始字节（ArrayBuffer 交付），
                        // 不能用 Vec<u8>（会被 Tauri 序列化成数字数组 → 前端解不出）。
                        let _ = ch.send(InvokeResponseBody::Raw(jpeg));
                    }
                    last_gen = generation;
                    std::thread::sleep(frame_interval);
                }
            })
            .expect("video-sender 线程创建失败");
        self.workers.lock().unwrap().push(handle);
    }
}

fn set_state(state: &Mutex<EngineState>, s: EngineState) {
    let mut g = state.lock().unwrap();
    if *g != s {
        *g = s;
    }
}

/// 把拍照帧统一解码/转换成 RGB888（变换前的原料）。
/// MJPEG 透传的帧是相机压缩 JPEG，只有需要几何变换时才解码。
fn frame_to_rgb(frame: &Frame) -> Result<RgbFrame, VideoError> {
    match &frame.payload {
        FramePayload::Jpeg(jpeg) => {
            let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
                .map_err(|e| VideoError::Io(format!("拍照帧 JPEG 解码失败: {e}")))?
                .to_rgb8();
            // 用解码后的真实尺寸，不盲信帧元数据（避免长度校验误报）
            let (w, h) = img.dimensions();
            RgbFrame::new(w, h, img.into_raw(), frame.seq, 0)
                .map_err(|e| VideoError::Io(format!("拍照帧转换失败: {e}")))
        }
        FramePayload::Rgba(rgba) => {
            // 与 encode_jpeg 同写法（显式步长），避免处理非整 4 长度的尾部
            let mut data = Vec::with_capacity(rgba.len() / 4 * 3);
            let mut i = 0;
            while i + 4 <= rgba.len() {
                data.extend_from_slice(&rgba[i..i + 3]);
                i += 4;
            }
            RgbFrame::new(frame.width, frame.height, data, frame.seq, 0)
                .map_err(|e| VideoError::Io(format!("拍照帧转换失败: {e}")))
        }
    }
}

/// RGB888 → JPEG（变换后重编码用），与 `capture/stream.rs::encode_jpeg` 同参数。
fn encode_rgb_jpeg(frame: &RgbFrame, quality: u8) -> Result<Vec<u8>, VideoError> {
    use image::codecs::jpeg::JpegEncoder;
    use image::{ExtendedColorType, ImageEncoder};
    let mut out = Vec::with_capacity(64 * 1024);
    JpegEncoder::new_with_quality(&mut out, quality)
        .write_image(
            &frame.data,
            frame.width,
            frame.height,
            ExtendedColorType::Rgb8,
        )
        .map_err(|e| VideoError::Io(format!("拍照 JPEG 编码失败: {e}")))?;
    Ok(out)
}

/// RGBA8 → JPEG。JPEG 无 alpha：先 RGBA→RGB（丢 alpha），再 Rgb8 编码。
/// （image 0.25 JpegEncoder 不支持 Rgba8，实测报 "does not support the color type Rgba8"）
pub(crate) fn encode_jpeg(
    rgba: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, VideoError> {
    use image::codecs::jpeg::JpegEncoder;
    use image::{ColorType, ImageEncoder};
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    let mut i = 0;
    while i + 4 <= rgba.len() {
        rgb.extend_from_slice(&rgba[i..i + 3]);
        i += 4;
    }
    let mut out = Vec::with_capacity(64 * 1024);
    let enc = JpegEncoder::new_with_quality(&mut out, quality);
    enc.write_image(&rgb, width, height, ColorType::Rgb8.into())
        .map_err(|e| VideoError::Io(format!("JPEG 编码失败: {e}")))?;
    Ok(out)
}

struct Timestamp {
    date: String,
    time: String,
}

/// 无 chrono 依赖的本地时间戳（`%Y-%m-%d` / `%H%M%S`）。
fn chrono_like_timestamp() -> Timestamp {
    // std 无本地时区；用 Unix 秒 + 常规 +8 折算会让代码变丑。
    // M1 用 UTC 日期落目录（拍照排序不受影响），M3 接入 time crate 本地化。
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = secs / 86_400;
    let tod = secs % 86_400;
    let (y, m, d) = civil_from_days(days as i64);
    Timestamp {
        date: format!("{y:04}-{m:02}-{d:02}"),
        time: format!("{:02}{:02}{:02}", tod / 3600, (tod % 3600) / 60, tod % 60),
    }
}

/// Howard Hinnant 算法：Unix 天数 → (年, 月, 日)。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归护栏：`status()` 曾在**同一个结构体字面量**里对 `source_id` 这把锁
    /// `lock()` 了两次。结构体字面量中字段的临时守卫会活到整条语句结束，
    /// 第二次加锁与第一个守卫自死锁（`std::sync::Mutex` 不可重入）。
    ///
    /// 实际后果：`video_status` 命令有"开始"没有"结束" → 主线程永久卡死 →
    /// 整窗无响应、前端所有 IPC 停在 await（本 bug 连续三轮排查的最终真因）。
    ///
    /// 用带超时的通道来判定：一旦自死锁，3 秒收不到结果 → 测试**失败**而不是挂死。
    #[test]
    fn status_does_not_self_deadlock() {
        let engine = VideoEngine::new();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let s = engine.status();
            let _ = tx.send(s);
        });
        let status = rx.recv_timeout(Duration::from_secs(3)).expect(
            "status() 自死锁：同一语句内重复 lock 同一把 Mutex（std::sync::Mutex 不可重入）",
        );
        assert!(status.source_id.is_none(), "空引擎不应有 source_id");
        assert!(status.backend.is_none(), "空引擎不应有 backend");
        assert_eq!(status.frames, 0);
    }

    #[test]
    fn jpeg_encode_roundtrip() {
        // 16x16 红色帧（JPEG MCU 对齐的最小尺寸）
        const W: u32 = 16;
        const H: u32 = 16;
        let mut rgba = vec![0u8; (W * H * 4) as usize];
        for px in rgba.chunks_mut(4) {
            px[0] = 255;
            px[3] = 255;
        }
        let jpeg = encode_jpeg(&rgba, W, H, 92).unwrap();
        assert!(jpeg.len() > 100, "编码产物过小: {}B", jpeg.len());
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "必须是 JPEG SOI");
    }

    /// 真实摄像头尺寸编码稳健性：HP 5MP(2592x1944)、1080p、720p 都应产出
    /// 以 SOI(FF D8) 开头、EOI(FF D9) 结尾的合法基线 JPEG（不依赖前端复现即可验证编码路径）。
    #[test]
    fn jpeg_encode_real_sizes_are_valid() {
        for (w, h) in [(640, 480), (1280, 720), (1920, 1080), (2592, 1944)] {
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for (i, px) in rgba.chunks_mut(4).enumerate() {
                px[0] = (i % 256) as u8;
                px[1] = ((i / 256) % 256) as u8;
                px[2] = ((i / 65536) % 256) as u8;
                px[3] = 255;
            }
            let jpeg = encode_jpeg(&rgba, w, h, 80).expect("编码应成功");
            assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "{w}x{h} 缺少 SOI");
            assert_eq!(
                jpeg[jpeg.len() - 2..],
                [0xFF, 0xD9],
                "{w}x{h} 缺少 EOI（编码产物不完整）"
            );
        }
    }

    #[test]
    fn civil_date_known_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1)); // 2024-01-01
    }
}
