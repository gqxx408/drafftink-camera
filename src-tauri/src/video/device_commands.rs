//! 台账 Tauri commands（设计文档 v0.3 §8.5 / §4.10）。
//!
//! 信息老师的全部现场操作都走这里：扫描入册、命名、禁用/删除、
//! 主相机切换、导出导入——**任何一项都不需要改代码或重新发版**（NFR-1/3/5）。

use tauri::State;

use super::registry::{DeviceProfile, DeviceSummary};
use super::types::{ProbeResult, VideoError};
use crate::state::AppState;

/// 触发一轮扫描：UVC 重枚举 + 热加载检查（M2 追加 UDP 7877 发现，§9.2）。
/// 未知设备 → 草稿档案 → 前端弹「发现新展台」（§4.8 向导）。
/// **async + spawn_blocking**：内部走 cameras/MF 枚举，不能阻塞主线程。
#[tauri::command]
pub async fn video_rescan(state: State<'_, AppState>) -> Result<Vec<DeviceSummary>, VideoError> {
    let registry = state.registry.clone();
    let exclude_builtin = state.video_config.lock().unwrap().exclude_builtin_camera;

    tauri::async_runtime::spawn_blocking(move || {
        // 档案目录若有手工改动，先吃进来（NFR-4）
        registry.poll_changes();
        for d in &super::usb_backend::list_usb_devices(exclude_builtin)? {
            let probe = ProbeResult::from_uvc(&d.name);
            // UVC 枚举天然走 UvcAdapter；M2 在此合并发现应答（A 类打分）
            registry.on_probe(&probe, super::registry::AdapterKind::Uvc);
        }
        Ok(registry.list())
    })
    .await
    .map_err(|e| VideoError::Io(format!("扫描任务失败: {e}")))?
}

/// 实时台账（§8.5：替代旧「合并枚举」语义；含在线/草稿/禁用/主相机标记）。
#[tauri::command]
pub fn video_list_devices(state: State<'_, AppState>) -> Vec<DeviceSummary> {
    let _t = crate::commands::CmdTimer::new("video_list_devices");
    state.registry.list()
}

/// 新增 / 更新档案（界面编辑保存，热生效 ≤5s）。
#[tauri::command]
pub fn video_upsert_profile(
    state: State<'_, AppState>,
    profile: DeviceProfile,
) -> Result<String, VideoError> {
    state.registry.upsert(profile)
}

/// 删除 / 退役（一键清理，不产生重连噪声，NFR-3）。
#[tauri::command]
pub fn video_remove_device(state: State<'_, AppState>, key: String) -> Result<(), VideoError> {
    state.registry.remove(&key)
}

/// 手动切换主相机（工具栏一键，§4.9 manual 策略）。
#[tauri::command]
pub fn video_set_primary(state: State<'_, AppState>, key: String) -> Result<(), VideoError> {
    state.registry.set_primary(&key)
}

/// 读取单份档案（台账编辑界面回填表单）。
#[tauri::command]
pub fn video_get_profile(
    state: State<'_, AppState>,
    key: String,
) -> Result<DeviceProfile, VideoError> {
    state
        .registry
        .get(&key)
        .map(|r| r.profile)
        .ok_or_else(|| VideoError::Io(format!("设备不在台账中: {key}")))
}

/// 启用 / 禁用（报废、送修一键停用，NFR-3；禁用后扫描静默跳过）。
#[tauri::command]
pub fn video_set_device_enabled(
    state: State<'_, AppState>,
    key: String,
    on: bool,
) -> Result<(), VideoError> {
    state.registry.set_enabled(&key, on)
}

/// 导出台账（U 盘 / 学校共享盘 / Gitee Release 三选一分发，R17）。
#[tauri::command]
pub fn video_export_profiles(
    state: State<'_, AppState>,
    path: String,
) -> Result<usize, VideoError> {
    state.registry.export(std::path::Path::new(&path))
}

/// 导入台账（字段级合并进 devices.d，NFR-5）。
#[tauri::command]
pub fn video_import_profiles(
    state: State<'_, AppState>,
    path: String,
) -> Result<usize, VideoError> {
    state.registry.import(std::path::Path::new(&path))
}
