//! 核心抽象：`DocCamera` trait（文档 §3）。
//!
//! 关键设计：**碰不到硬件也能开发**。白板 UI 只跟 trait 说话，
//! 由 Null / Mock / 未来 SeewoUsbCamera 三套实现承接。

use serde::{Deserialize, Serialize};

use crate::capture::VideoSource;
use crate::error::HardwareError;

// 旋转角度校验的权威实现在 capture::geometry（文档 §7 几何层），
// 此处 re-export 维持 mock/null 等既有导入路径不变。
pub(crate) use crate::capture::geometry::validate_rotate_deg;

/// 对焦模式（对应希沃行为：锁定 = 读当前值以 Manual 写回冻结）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusMode {
    /// 自动对焦（Flag 置 Auto）
    Auto,
    /// 锁定当前对焦
    Lock,
    /// 手动指定对焦值
    Manual(u16),
}

/// 视频流句柄（占位：真实取流管线在 Phase 3 GStreamer/MF 后端接入）
#[allow(dead_code)] // Phase 3 接线 video_stream 后移除
#[derive(Debug, Clone, Serialize)]
pub struct StreamHandle {
    pub source: VideoSource,
    pub backend: String,
}

/// 相机当前状态快照（`None` = 该 backend 无此概念/不支持）。
/// camelCase 序列化与前端 ipc.ts 类型一一对应。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraStatus {
    pub backend: String,
    pub light_on: Option<bool>,
    pub mirror: Option<bool>,
    pub rotate_deg: Option<u16>,
    pub snapshot_count: Option<u64>,
}

/// 展台相机抽象。
///
/// 全部方法 `&self`：实现内部用内部可变性管理状态，
/// 以便 `Box<dyn DocCamera + Send>` 放进全局状态。
pub trait DocCamera: Send + Sync {
    /// 打开设备。Null backend 应返回 Ok（no-op），保证无硬件可启动。
    fn open(&self) -> Result<(), HardwareError>;

    /// 补光灯开关（SC13 三档 PWM / SC05 UVC 模拟的统一入口，档位由能力矩阵决定）
    fn set_light(&self, on: bool) -> Result<(), HardwareError>;

    /// 预览镜像（水平翻转）——Phase 2 起由软件几何承接 UI；真机型号如需硬件镜像同步，
    /// Phase 3 由 SeewoUsbCamera 实现。
    #[allow(dead_code)]
    fn set_mirror(&self, flip: bool) -> Result<(), HardwareError>;

    /// 旋转，90° 步进（0/90/180/270）。非 90° 倍数应返回 BadArgument。
    /// Phase 2 起软件旋转在 geometry 层；无线展台"硬件真转"在 Phase 3 接线。
    #[allow(dead_code)]
    fn rotate(&self, deg: u16) -> Result<(), HardwareError>;

    /// 单次对焦
    fn focus_once(&self, mode: FocusMode) -> Result<(), HardwareError>;

    /// 拍照，返回图像字节（Phase 2 拍照走预览帧管线；Still Pin 硬件语义 Phase 3 接线）
    #[allow(dead_code)]
    fn snapshot(&self) -> Result<Vec<u8>, HardwareError>;

    /// 打开视频流（Phase 1 未接线 IPC，Phase 2 接 GStreamer/MF 管线）
    #[allow(dead_code)]
    fn video_stream(&self) -> Result<StreamHandle, HardwareError>;

    /// 当前状态快照（供前端受控 UI 与 dev 面板）
    fn status(&self) -> CameraStatus;

    /// backend 标识（"null" / "mock" / "seewo"），用于前端徽标与日志
    #[allow(dead_code)] // commands 层当前直接用 backend_name 字段；Phase 3 探测后统一走此方法
    fn backend_name(&self) -> &'static str;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_validation_re_exported() {
        // 校验实现已迁至 capture::geometry，这里确认路径可用
        assert!(validate_rotate_deg(180).is_ok());
        assert_eq!(
            validate_rotate_deg(45).unwrap_err().code(),
            "HW_BAD_ARGUMENT"
        );
    }
}
