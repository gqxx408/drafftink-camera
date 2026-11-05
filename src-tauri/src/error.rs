//! 统一错误类型。
//!
//! 约束（spec §5 精神）：错误信息面向教师用户，稳定、可读、不含密钥等敏感信息。

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum HardwareError {
    /// 无硬件设备（Null backend 场景：UI 照常显示按钮，点了弹 toast，不崩）
    #[error("未连接展台设备")]
    NotConnected,

    /// 当前型号能力矩阵不支持此操作（真机阶段型号差异化时启用）
    #[allow(dead_code)]
    #[error("当前设备不支持此功能：{0}")]
    Unsupported(String),

    /// 命令未经验证（verified: false），闸门拦截：只记日志，绝不写硬件
    #[error("命令尚未在真机验证，已安全拦截：{0}")]
    UnverifiedCommand(String),

    /// 参数非法（如旋转角度不是 90° 的倍数）
    #[error("参数不合法：{0}")]
    BadArgument(String),

    /// 配置/协议数据损坏（JSON 坏、hex 坏等）
    #[error("配置数据错误：{0}")]
    Config(String),

    /// 底层 IO / USB / 协议错误（Phase 2 起广泛使用：PNG 编码、文件读写等）
    #[error("硬件通信失败：{0}")]
    Io(String),

    /// 预览引擎未运行（拍照时无帧可用）
    #[error("预览未运行，无帧可拍")]
    PreviewNotRunning,
}

impl HardwareError {
    /// 机器可读的错误码（spec §5：稳定错误码）
    pub fn code(&self) -> &'static str {
        match self {
            HardwareError::NotConnected => "HW_NOT_CONNECTED",
            HardwareError::Unsupported(_) => "HW_UNSUPPORTED",
            HardwareError::UnverifiedCommand(_) => "HW_UNVERIFIED_COMMAND",
            HardwareError::BadArgument(_) => "HW_BAD_ARGUMENT",
            HardwareError::Config(_) => "HW_CONFIG",
            HardwareError::Io(_) => "HW_IO",
            HardwareError::PreviewNotRunning => "HW_PREVIEW_NOT_RUNNING",
        }
    }
}

// Tauri IPC 要求错误可序列化：结构化返回 code + message，前端可按 code 分支
impl Serialize for HardwareError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("HardwareError", 2)?;
        s.serialize_field("code", self.code())?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(HardwareError::NotConnected.code(), "HW_NOT_CONNECTED");
        assert_eq!(
            HardwareError::UnverifiedCommand("light_on".into()).code(),
            "HW_UNVERIFIED_COMMAND"
        );
        assert_eq!(
            HardwareError::PreviewNotRunning.code(),
            "HW_PREVIEW_NOT_RUNNING"
        );
    }
}
