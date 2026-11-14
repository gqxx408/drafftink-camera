//! Tauri IPC 命令层：前端唯一能触碰硬件与预览管线的入口。
//!
//! 锁顺序约定：先 `preview` 后 `camera`，全代码库只允许这一个方向，避免死锁。

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::capture::device_info::CameraInfo;
use crate::capture::engine::{encode_png, FrameEvent, FrameFeed, FrameSink, PreviewParams};
use crate::capture::frame::{FrameGenerator, FrameSource, RgbFrame};
use crate::capture::geometry::apply_for_capture_full;
use crate::capture::stream::StreamServer;
use crate::capture::VideoSource;
use crate::error::HardwareError;
use crate::hw::{CameraStatus, FocusMode};
use crate::state::AppState;

/// 预览帧事件名（后端 -> 前端单帧推送）
pub const PREVIEW_EVENT: &str = "preview:frame";

/// 命令执行计时守卫。
///
/// 进入时打「开始」，退出（Drop）时打「结束 + 耗时」。
/// **用途**：同步命令跑在主线程上；一旦某个命令把主线程卡住，
/// 日志会停在它的「开始」那一行而没有「结束」——直接指出阻塞点，
/// 不再靠猜。
pub struct CmdTimer {
    name: &'static str,
    t0: std::time::Instant,
}

impl CmdTimer {
    pub fn new(name: &'static str) -> Self {
        log::info!("[cmd] {name} 开始");
        Self {
            name,
            t0: std::time::Instant::now(),
        }
    }
}

impl Drop for CmdTimer {
    fn drop(&mut self) {
        log::info!(
            "[cmd] {} 结束，耗时 {}ms",
            self.name,
            self.t0.elapsed().as_millis()
        );
    }
}

/// `probe_camera` 返回：前端启动时调用，决定徽标与按钮提示
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeInfo {
    pub backend: String,
    /// 已知型号列表（能力矩阵里的 keys）
    pub known_models: Vec<String>,
    /// 当前是否为真实硬件（seewo 后端 = 真机 HID 已连接）
    pub hardware_present: bool,
}

#[tauri::command]
pub fn probe_camera(state: State<'_, AppState>) -> ProbeInfo {
    let _t = CmdTimer::new("probe_camera");
    ProbeInfo {
        backend: state.backend_name.clone(),
        known_models: state
            .capabilities
            .model_names()
            .iter()
            .map(|s| s.to_string())
            .collect(),
        // seewo 后端 = 真机 HID 已连接；null/mock 均为无真机
        hardware_present: state.backend_name == "seewo",
    }
}

#[tauri::command]
pub fn camera_status(state: State<'_, AppState>) -> CameraStatus {
    state.camera.lock().unwrap().status()
}

/// 前端步骤追踪（诊断用）。
///
/// 前端在关键节点调用，写进与后端同一个日志文件（`[fe]` 前缀）。
/// Rust 侧一旦阻塞，最后一条 `[fe]` 就是断点所在 —— 用来区分
/// "前端 await 某个命令没回来" 与 "后端命令本身卡住"。
#[tauri::command]
pub fn app_trace(step: String) {
    let _t = CmdTimer::new("app_trace");
    log::info!("[fe] {step}");
}

/// 枚举 UVC 相机（v0.3：cameras crate / Media Foundation，identity_key 作 id）。
/// **async + spawn_blocking**：MF 枚举可能阻塞数秒，绝不能跑在主线程
/// （实测同步版导致整窗"未响应"）。
#[tauri::command]
pub async fn list_cameras() -> Vec<CameraInfo> {
    tauri::async_runtime::spawn_blocking(|| {
        match crate::video::usb_backend::list_usb_devices(false) {
            Ok(devices) => devices
                .into_iter()
                .map(|d| CameraInfo {
                    id: d.source_id,
                    name: d.name,
                    backend: "mf".into(),
                    // cameras crate M0 未暴露裸 VID/PID；M4 平台枚举恢复型号识别
                    vid: None,
                    pid: None,
                    model: None,
                })
                .collect(),
            Err(e) => {
                // 不静默：MF 超时/失败要能看见，否则前端只显示"空列表"无从排查
                log::warn!("[cameras] list_cameras 失败：{e}");
                Vec::new()
            }
        }
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub fn set_light(state: State<'_, AppState>, on: bool) -> Result<String, HardwareError> {
    state.camera.lock().unwrap().set_light(on)?;
    Ok(if on { "light_on" } else { "light_off" }.to_string())
}

// ---- 软件几何（文档 §7）：镜像/旋转是纯软件变换，不进相机状态机 ----
// 无硬件也能生效（预览是彩条/图片照样翻转旋转）；
// 未来无线展台的硬件 RotateCmd 在 Phase 3 由真实 backend 承接。

#[tauri::command]
pub fn set_mirror(state: State<'_, AppState>, flip: bool) -> Result<bool, HardwareError> {
    state.geometry.set_mirror(flip);
    log::info!("[geometry] mirror -> {flip}");
    Ok(flip)
}

#[tauri::command]
pub fn rotate(state: State<'_, AppState>, deg: u16) -> Result<u16, HardwareError> {
    state.geometry.set_rotate_deg(deg)?;
    log::info!("[geometry] rotate -> {deg}°");
    Ok(deg)
}

/// 下发透视校正逆映射矩阵（行主序 3×3，前端由四角求得 H⁻¹ 后转置而来）。
///
/// 前端 GPU shader 与落盘 CPU 采样**共用这一份矩阵**，保证「预览 = 照片」。
/// `null` 表示关闭透视校正。拖拽时会高频调用，故本命令只做校验 + 写锁，
/// 不触发任何编解码。
#[tauri::command]
pub fn set_perspective_matrix(
    state: State<'_, AppState>,
    matrix: Option<[f64; 9]>,
) -> Result<(), HardwareError> {
    if let Some(m) = &matrix {
        if m.iter().any(|v| !v.is_finite()) {
            return Err(HardwareError::BadArgument(
                "透视矩阵含 NaN/Inf，已拒绝".into(),
            ));
        }
        // 第三行全零会让 w≈0，采样时整幅画面变成填充色；直接拒绝。
        if m[6].abs() + m[7].abs() + m[8].abs() < 1e-9 {
            return Err(HardwareError::BadArgument(
                "透视矩阵退化（齐次行近零），已拒绝".into(),
            ));
        }
    }
    state.geometry.set_perspective_inv(matrix);
    Ok(())
}

/// 下发降噪强度（0..1），与 GPU 预览共用同一档位 ⇒ 降噪后「预览 = 照片」。
/// 命令层做钳制/校验，落盘侧不做二次解释。
#[tauri::command]
pub fn set_denoise_strength(
    state: State<'_, AppState>,
    strength: f64,
) -> Result<f64, HardwareError> {
    if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
        return Err(HardwareError::BadArgument(format!(
            "降噪强度必须在 0..1，收到 {strength}"
        )));
    }
    state.geometry.set_denoise_strength(strength);
    Ok(strength)
}

fn decode_lesson_note_b64(payload: &str) -> Result<Vec<u8>, HardwareError> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(payload.as_bytes())
        .map_err(|e| HardwareError::BadArgument(format!("笔记包数据解码失败: {e}")))
}

/// 保存「课堂留痕」离线笔记包（单个 zip）。
///
/// 数据用 base64 传：`Vec<u8>` 走 JSON 数组会把 10 MB 的包膨胀成约 40 MB 文本，
/// 本地 IPC 也会明显卡顿。base64 只有 4/3 膨胀，且项目已有 base64 crate。
/// 参数名用单单词 `path`/`payload`，避开 Tauri camelCase ↔ snake_case 映射歧义。
#[tauri::command]
pub fn save_lesson_note(path: String, payload: String) -> Result<usize, HardwareError> {
    let bytes = decode_lesson_note_b64(&payload)?;
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| HardwareError::Io(format!("无法创建导出目录: {e}")))?;
    }
    std::fs::write(&path, &bytes)
        .map_err(|e| HardwareError::Io(format!("笔记包写入失败: {e}")))?;
    log::info!("[lesson-note] 已导出 {} 字节", bytes.len());
    Ok(bytes.len())
}

#[tauri::command]
pub fn focus_once(state: State<'_, AppState>, mode: FocusMode) -> Result<(), HardwareError> {
    // 文档 §1.3/§6.2：UVC 标准对焦（v4l2 ctrl）优先；SC07F 坐标 hack 不复刻
    #[cfg(target_os = "linux")]
    {
        let device = state.preview.lock().unwrap().video_device.clone();
        if let Some(dev) = device {
            let ctrl = crate::capture::v4l2_ctrl::UvcCtrl::open(&dev)?;
            return match mode {
                FocusMode::Auto => ctrl.set_focus_auto(true),
                FocusMode::Lock => ctrl.lock_focus(),
                FocusMode::Manual(v) => ctrl.set_focus_manual(i32::from(v)),
            };
        }
    }
    // 无 UVC 源：回退控制通道（日志；未来 HID 对焦型号在此承接）
    state.camera.lock().unwrap().focus_once(mode)
}

// ---- 预览管线 ----

fn frame_sink(app: &AppHandle) -> FrameSink {
    let handle = app.clone();
    Arc::new(move |ev: FrameEvent| {
        if let Err(e) = handle.emit(PREVIEW_EVENT, &ev) {
            log::warn!("[preview] 事件发送失败: {e}");
        }
    })
}

/// `preview_status` 返回：预览参数 + 软件几何 + 拍照计数 + 探测型号 + 流端口
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewStatus {
    pub running: bool,
    pub source: VideoSource,
    pub mode: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub mirror: bool,
    pub rotate_deg: u16,
    pub snapshot_count: u64,
    /// 本地 MJPEG 流端口（null = 流服务未运行，前端走事件路径）
    pub stream_port: Option<u16>,
    /// 真机探测命中的希沃型号（seewo_detected()，null = 未检测到）
    pub detected_model: Option<String>,
}

fn preview_view(state: &AppState) -> PreviewStatus {
    let p = state.preview.lock().unwrap();
    PreviewStatus {
        running: p.engine.is_running(),
        source: p.source.clone(),
        mode: p.mode.clone(),
        width: p.params.width,
        height: p.params.height,
        fps: p.params.fps,
        mirror: state.geometry.mirror(),
        rotate_deg: state.geometry.rotate_deg(),
        snapshot_count: p.snapshot_count,
        stream_port: p.stream.port(),
        detected_model: state.detected_model.lock().unwrap().clone(),
    }
}

/// 依请求源构建帧供给。v0.3：UVC 真机采集已移交 video-engine（UsbBackend/MF），
/// 旧预览链路 UVC 源统一降级彩条并提示走新台账链路（§19 迁移）。
fn build_feed(
    source: &VideoSource,
    params: &PreviewParams,
) -> (VideoSource, FrameFeed, Option<String>) {
    match source {
        VideoSource::Uvc { device } => {
            log::info!(
                "UVC 源（{device}）已迁移至 video-engine：请在设置 → 设备台账中启动预览；旧预览降级彩条"
            );
            let (src, feed) = degrade_to_pattern(params.width, params.height);
            (src, feed, None)
        }
        vs => {
            let fs = FrameSource::from_video_source(vs);
            match FrameGenerator::new(fs, params.width, params.height) {
                Ok(g) => (vs.clone(), FrameFeed::Generator(g), None),
                Err(e) => {
                    log::warn!("源 {vs:?} 构建失败，预览降级为彩条：{e}");
                    let (src, feed) = degrade_to_pattern(params.width, params.height);
                    (src, feed, None)
                }
            }
        }
    }
}

fn degrade_to_pattern(width: u32, height: u32) -> (VideoSource, FrameFeed) {
    let generator = FrameGenerator::new(FrameSource::TestPattern, width, height)
        .expect("TestPattern 生成器构建不应失败");
    (VideoSource::TestPattern, FrameFeed::Generator(generator))
}

fn start_preview(
    state: &AppState,
    app: &AppHandle,
    source: Option<VideoSource>,
) -> Result<(), HardwareError> {
    let mut p = state.preview.lock().unwrap();
    let requested = source.unwrap_or_else(|| p.source.clone());
    let (effective, feed, detected) = build_feed(&requested, &p.params);
    p.source = effective.clone();
    // 记录 UVC 设备路径（v4l2 ctrl 联动用）
    p.video_device = match &effective {
        VideoSource::Uvc { device } => Some(device.clone()),
        _ => None,
    };
    *state.detected_model.lock().unwrap() = detected;
    // 换源后清掉上一源的残帧，避免拍照拍到旧内容
    if let Ok(mut slot) = p.latest.lock() {
        slot.take();
    }
    let params = p.params.clone();
    let latest = p.latest.clone();
    p.engine.start(feed, params, frame_sink(app), latest)?;
    // 本地 MJPEG 流服务：失败不阻断预览（事件路径兜底）
    p.stream.shutdown();
    match StreamServer::start(p.latest.clone(), p.params.fps) {
        Ok(s) => p.stream = s,
        Err(e) => log::warn!("[stream] 流服务启动失败，仅用事件路径：{e}"),
    }
    Ok(())
}

#[tauri::command]
pub fn preview_start(
    app: AppHandle,
    state: State<'_, AppState>,
    source: Option<VideoSource>,
) -> Result<PreviewStatus, HardwareError> {
    start_preview(&state, &app, source)?;
    Ok(preview_view(&state))
}

#[tauri::command]
pub fn preview_stop(state: State<'_, AppState>) -> PreviewStatus {
    let mut p = state.preview.lock().unwrap();
    p.engine.stop();
    p.stream.shutdown();
    drop(p);
    preview_view(&state)
}

#[tauri::command]
pub fn preview_status(state: State<'_, AppState>) -> PreviewStatus {
    preview_view(&state)
}

/// 模式联动（文档 §8）：切模式 = 分辨率/帧率按能力矩阵重启预览 + 补光联动。
#[tauri::command]
pub fn set_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<PreviewStatus, HardwareError> {
    let profile = state
        .capabilities
        .resolution_profile(&mode)
        .ok_or_else(|| {
            HardwareError::BadArgument(format!("未知模式 {mode}，可用：text / fluency / photo"))
        })?
        .clone();
    {
        let mut p = state.preview.lock().unwrap();
        p.mode = mode;
        p.params = PreviewParams {
            width: profile.w,
            height: profile.h,
            fps: profile.fps,
        };
    }
    // 文档 §8 灯列：text=关、fluency=自动开、photo=关；无硬件 best-effort 只打日志不崩
    if let Err(e) = state.camera.lock().unwrap().set_light(profile.auto_light) {
        log::info!("[mode] 补光联动未生效（无硬件属预期）：{e}");
    } else {
        log::info!(
            "[mode] 补光联动 -> {}",
            if profile.auto_light { "开" } else { "关" }
        );
    }
    // 亮度/对比度联动（文档 §8）：text 固定 20/76；fluency/photo 恢复出厂默认（§1.3）
    #[cfg(target_os = "linux")]
    {
        let video_device = state.preview.lock().unwrap().video_device.clone();
        crate::capture::v4l2_ctrl::apply_mode_profile(
            video_device.as_deref(),
            profile.brightness,
            profile.contrast,
        );
    }
    #[cfg(not(target_os = "linux"))]
    log::info!(
        "[mode] 亮度/对比度联动待 MF 实现（非 Linux，profile: brightness={:?} contrast={:?}）",
        profile.brightness,
        profile.contrast
    );
    start_preview(&state, &app, None)?;
    Ok(preview_view(&state))
}

// ---- 拍照（预览帧 + 统一几何变换 -> PNG 落盘，文档 §7"预览=照片"） ----

/// 拍照结果
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotInfo {
    /// 落盘绝对路径
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    /// 拍到的源帧号
    pub seq: u64,
    /// 240px 宽缩略图（PNG base64），面板最近快照展示用
    pub thumbnail: String,
}

/// 240px 宽等比缩略图 -> PNG -> base64。
fn make_thumbnail(frame: &RgbFrame) -> Result<String, HardwareError> {
    use base64::Engine as _;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageBuffer, ImageEncoder};
    let img: ImageBuffer<image::Rgb<u8>, &[u8]> =
        ImageBuffer::from_raw(frame.width, frame.height, &frame.data[..])
            .ok_or_else(|| HardwareError::Io("帧尺寸与数据不符".into()))?;
    let target_h = (frame.height * 240 / frame.width.max(1)).max(1);
    let thumb = image::imageops::resize(
        &img,
        240,
        target_h,
        image::imageops::FilterType::Triangle,
    );
    let mut png = Vec::new();
    PngEncoder::new(std::io::Cursor::new(&mut png))
        .write_image(thumb.as_raw(), 240, target_h, ExtendedColorType::Rgb8)
        .map_err(|e| HardwareError::Io(format!("缩略图编码失败: {e}")))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(&png))
}

/// 快照文件序号：同毫秒多拍也不重名
static SNAPSHOT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn save_snapshot_file(dir: &std::path::Path, png: &[u8]) -> Result<(String, usize), HardwareError> {
    use std::sync::atomic::Ordering;
    std::fs::create_dir_all(dir).map_err(|e| HardwareError::Io(format!("创建快照目录失败: {e}")))?;
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let n = SNAPSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("snap-{ts_ms}-{n}.png"));
    std::fs::write(&path, png).map_err(|e| HardwareError::Io(format!("写入快照失败: {e}")))?;
    Ok((path.display().to_string(), png.len()))
}

fn snapshot_dir(app: &AppHandle) -> Result<PathBuf, HardwareError> {
    app.path()
        .app_data_dir()
        .map(|d| d.join("snapshots"))
        .map_err(|e| HardwareError::Io(format!("无法定位应用数据目录: {e}")))
}

#[tauri::command]
pub fn snapshot(app: AppHandle, state: State<'_, AppState>) -> Result<SnapshotInfo, HardwareError> {
    let latest = state.preview.lock().unwrap().latest.clone();
    let frame = latest
        .lock()
        .unwrap()
        .clone()
        .ok_or(HardwareError::PreviewNotRunning)?;
    let transformed = apply_for_capture_full(
        &frame,
        state.geometry.mirror(),
        state.geometry.rotate_deg(),
        state.geometry.perspective_inv().as_ref(),
        state.geometry.denoise_strength(),
    )?;
    let png = encode_png(&transformed)?;
    let dir = snapshot_dir(&app)?;
    let (path, bytes) = save_snapshot_file(&dir, &png)?;
    let thumbnail = make_thumbnail(&transformed)?;
    state.preview.lock().unwrap().snapshot_count += 1;
    log::info!(
        "[snapshot] {path} ({}x{}, {bytes}B)",
        transformed.width,
        transformed.height
    );
    Ok(SnapshotInfo {
        path,
        width: transformed.width,
        height: transformed.height,
        bytes,
        seq: frame.seq,
        thumbnail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_is_png_b64_240px_wide() {
        use base64::Engine as _;
        let frame =
            RgbFrame::new(640, 480, vec![90; (640 * 480 * 3) as usize], 1, 2).unwrap();
        let b64 = make_thumbnail(&frame).unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(&b64)
            .unwrap();
        assert!(raw.starts_with(&[0x89, b'P', b'N', b'G']));
        // 240x180 PNG（等比），尺寸断言从 IHDR 里读
        let w = u32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let h = u32::from_be_bytes([raw[20], raw[21], raw[22], raw[23]]);
        assert_eq!((w, h), (240, 180));
    }

    #[test]
    fn thumbnail_rejects_size_mismatch() {
        // data 长度与声明的 w/h 不符 -> ImageBuffer::from_raw 返回 None -> Io 错误
        let frame = RgbFrame {
            width: 10,
            height: 10,
            data: vec![0; 5],
            seq: 0,
            ts_ms: 0,
        };
        assert_eq!(make_thumbnail(&frame).unwrap_err().code(), "HW_IO");
    }

    /// 快照落盘：目录自动创建 + 文件可写 + 返回字节数正确（临时目录自清理）。
    #[test]
    fn snapshot_file_saves() {
        let dir = std::env::temp_dir().join(format!("drafftink-snap-test-{}", std::process::id()));
        let png = b"fake-png-bytes";
        let (path, bytes) = save_snapshot_file(&dir, png).unwrap();
        assert_eq!(bytes, png.len());
        assert!(path.contains("snap-"));
        let read_back = std::fs::read(&path).unwrap();
        assert_eq!(read_back, png);
        // 再拍一张：文件名带毫秒时间戳，不互相覆盖
        let (path2, _) = save_snapshot_file(&dir, png).unwrap();
        assert_ne!(path, path2);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 课堂留痕 IPC：base64 载荷往返 + 非法输入必须被闸门拒绝。
    #[test]
    fn lesson_note_payload_roundtrip() {
        use base64::Engine;
        let zip = b"PK\x03\x04-zip-content-\x05\x06";
        let b64 = base64::engine::general_purpose::STANDARD.encode(zip);
        assert_eq!(decode_lesson_note_b64(&b64).unwrap(), zip);
    }

    #[test]
    fn lesson_note_payload_rejects_garbage() {
        assert_eq!(
            decode_lesson_note_b64("!!!not-base64!!!").unwrap_err().code(),
            "HW_BAD_ARGUMENT"
        );
    }
}
