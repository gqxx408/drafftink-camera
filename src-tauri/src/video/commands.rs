//! Tauri commands：video_* （设计文档 §8.4）。
//!
//! 文档布局建议 `src/commands/video.rs`；以 `video/commands.rs` 落在
//! video 模块内（契约等价）。台账 CRUD 见 `device_commands.rs`（§8.5）。

use std::sync::Arc;

use tauri::{
    ipc::{Channel, InvokeResponseBody},
    AppHandle, Manager, State,
};

use super::config::{DevicePreference, VideoConfig};
use super::engine::SourceReopen;
use super::factory::DeviceFactory;
use super::registry::{DeviceProfile, DeviceRegistry};
use super::types::{
    CaptureInfo, EngineStatus, ProbeResult, StreamProfile, VideoError,
};
use crate::state::AppState;

/// 注册前端帧通道（MJPEG 节流推送；§10 Channel 决策）。
///
/// 注意：必须用 `Channel<InvokeResponseBody>` + `InvokeResponseBody::Raw` 发送，
/// 才能让 Tauri 以**原始二进制（ArrayBuffer）**交付。若用 `Channel<Vec<u8>>`，
/// Tauri 会把 `Vec<u8>` 当普通 JSON 序列化成数字数组 `[255,216,...]` 传过去，
/// 前端 `new Blob([数组])` 会把它当成文本 → createImageBitmap 报"解不出"。
#[tauri::command]
pub fn video_open_channel(state: State<'_, AppState>, channel: Channel<InvokeResponseBody>) {
    state.video.set_sender(channel);
}

/// 启动引擎（v0.3）：选设备 → factory 入册/构建 → 启动。
/// 选择顺序：`preference.source_id`（identity_key）→ 主相机（§4.9）→ 第一台 UVC。
/// **async + spawn_blocking**：factory 内部走 cameras/MF 枚举，可能阻塞数秒，
/// 绝不能跑在主线程（实测同步版导致整窗"未响应"）。
#[tauri::command]
pub async fn video_start(
    state: State<'_, AppState>,
    preference: Option<DevicePreference>,
) -> Result<EngineStatus, VideoError> {
    let pref = preference.unwrap_or_default();
    let cfg = state.video_config.lock().unwrap().clone();
    let registry = state.registry.clone();
    let adapters = state.adapters.clone();

    let built = tauri::async_runtime::spawn_blocking(
        move || -> Result<(Box<dyn crate::video::VideoSource>, super::engine::SourceReopen), VideoError> {
            let factory = DeviceFactory::new(&registry, &adapters);
            let probe = choose_probe(&registry, &pref, &cfg)?;
            let source = factory.onboard_and_build(&probe, &cfg)?;
            let reopen = make_reopen(registry, adapters, probe, cfg);
            Ok((source, reopen))
        },
    )
    .await
    .map_err(|e| VideoError::Io(format!("设备构建任务失败: {e}")))??;

    let (source, reopen) = built;
    state.video.start_with(source, reopen)
}

/// 断线重连闭包：重新走 factory（同时刷新台账在线态，§4.5）。
fn make_reopen(
    registry: std::sync::Arc<DeviceRegistry>,
    adapters: std::sync::Arc<super::adapters::AdapterRegistry>,
    probe: ProbeResult,
    cfg: VideoConfig,
) -> super::engine::SourceReopen {
    std::sync::Arc::new(move || {
        DeviceFactory::new(&registry, &adapters).onboard_and_build(&probe, &cfg)
    })
}

/// 选目标设备（§4.9 主相机策略；绝不「谁先应答谁上」）。
fn choose_probe(
    registry: &DeviceRegistry,
    pref: &DevicePreference,
    cfg: &VideoConfig,
) -> Result<ProbeResult, VideoError> {
    // 1) 显式指定（切换设备 = 工具栏一键，§4.9）
    if let Some(key) = &pref.source_id {
        let rec = registry.get(key).ok_or(VideoError::NoDevice)?;
        return Ok(profile_to_probe(&rec.profile));
    }
    // 2) 主相机（last_used / priority / manual 的落点；离线时由 factory 重建链路兜底）
    if let Some(key) = registry.primary_key()
        && let Some(rec) = registry.get(&key)
        && rec.profile.enabled
    {
        return Ok(profile_to_probe(&rec.profile));
    }
    // 3) 兜底：第一台非内置 UVC（exclude_builtin 由配置决定，§15）
    let devices = super::usb_backend::list_usb_devices(cfg.exclude_builtin_camera)?;
    let d = devices
        .iter()
        .find(|d| !d.is_builtin)
        .or_else(|| devices.first())
        .ok_or(VideoError::NoDevice)?;
    Ok(ProbeResult::from_uvc(&d.name))
}

/// 台账档案 → 探测结果（供 factory 复用同一构建链路）。
fn profile_to_probe(p: &DeviceProfile) -> ProbeResult {
    ProbeResult {
        sn: p.identity.sn.clone(),
        local_mac: p.identity.local_mac.clone(),
        vid_pid: p.identity.vid_pid.clone(),
        name: p.display_name.clone(),
        rtsp_url: p.overrides.rtsp_url.clone(),
        ..Default::default()
    }
}

#[tauri::command]
pub fn video_stop(state: State<'_, AppState>) {
    state.video.stop();
}

/// 流规格（文本 10fps / 流畅 20fps 档位切换，§15）。
#[tauri::command]
pub fn video_set_profile(
    state: State<'_, AppState>,
    profile: StreamProfile,
) -> Result<(), VideoError> {
    state.video.set_profile(profile)
}

/// 拍照：最新帧 →（按需应用几何/透视变换）→ JPEG(92) → `app_data/video/YYYY-MM-DD/` 落盘。
///
/// 变换参数从 `AppState.geometry` 读取，与前端 GPU 预览同源 ⇒ 预览 = 照片。
/// 无任何变换时 VideoEngine 仍走 JPEG 无损透传，不重编码。
#[tauri::command]
pub fn video_capture(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<CaptureInfo, VideoError> {
    let base = app
        .path()
        .app_data_dir()
        .map(|d| d.join("video"))
        .map_err(|e| VideoError::Io(format!("无法定位应用数据目录: {e}")))?;
    let transform = crate::capture::geometry::CaptureTransform {
        mirror: state.geometry.mirror(),
        rotate_deg: state.geometry.rotate_deg(),
        perspective_inv: state.geometry.perspective_inv(),
        denoise_strength: state.geometry.denoise_strength(),
    };
    state.video.capture(&base, &transform)
}

#[tauri::command]
pub fn video_status(state: State<'_, AppState>) -> EngineStatus {
    let _t = crate::commands::CmdTimer::new("video_status");
    state.video.status()
}
