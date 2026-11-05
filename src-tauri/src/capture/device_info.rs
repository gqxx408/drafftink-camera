//! 设备信息与型号识别（无 gst 依赖；从 camera.rs 迁出，gst 部分已退役）。

/// 设备信息（list_cameras IPC 返回；serde camelCase 与前端 CameraInfo 对齐）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraInfo {
    /// 设备标识。v0.3 起为 identity_key（`vp:uvc:<name>`），与台账一致
    pub id: String,
    /// 展示名（摄像头型号）
    pub name: String,
    /// 后端标识（去 gst 后恒为 "mf"：cameras crate / Media Foundation）
    pub backend: String,
    /// USB VID（cameras crate M0 未暴露，null；M4 平台枚举恢复）
    pub vid: Option<u16>,
    /// USB PID（同上）
    pub pid: Option<u16>,
    /// 能力矩阵命中的希沃型号（如 "SC13"；未命中/非希沃为 null）
    pub model: Option<String>,
}

/// VID/PID 命中能力矩阵 -> 希沃型号名（fallback 视为未命中）。
pub fn detect_model(vid: u16, pid: u16) -> Option<String> {
    let matrix = crate::capability::CapabilityMatrix::embedded();
    let (name, _) = matrix.model_for(vid, pid);
    if name == "fallback" {
        None
    } else {
        Some(name.to_string())
    }
}
