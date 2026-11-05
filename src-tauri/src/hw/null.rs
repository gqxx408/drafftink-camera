//! `NullDocCamera`：无设备兜底实现（文档 §3）。
//!
//! 行为契约（验收 §15.2）：
//! - UI 照常显示按钮；
//! - 点了打 `[null backend]` 日志；
//! - 返回 `NotConnected` 让前端弹 toast，**绝不崩**。

use super::doc_camera::{CameraStatus, DocCamera, FocusMode, StreamHandle, validate_rotate_deg};
use crate::error::HardwareError;

#[derive(Debug, Default)]
pub struct NullDocCamera;

impl NullDocCamera {
    pub fn new() -> Self {
        Self
    }
}

impl DocCamera for NullDocCamera {
    fn open(&self) -> Result<(), HardwareError> {
        log::info!("[null backend] open（无硬件，no-op）");
        Ok(())
    }

    fn set_light(&self, on: bool) -> Result<(), HardwareError> {
        log::info!("[null backend] set_light({on}) -> 未连接展台设备");
        Err(HardwareError::NotConnected)
    }

    fn set_mirror(&self, flip: bool) -> Result<(), HardwareError> {
        log::info!("[null backend] set_mirror({flip}) -> 未连接展台设备");
        Err(HardwareError::NotConnected)
    }

    fn rotate(&self, deg: u16) -> Result<(), HardwareError> {
        validate_rotate_deg(deg)?;
        log::info!("[null backend] rotate({deg}) -> 未连接展台设备");
        Err(HardwareError::NotConnected)
    }

    fn focus_once(&self, mode: FocusMode) -> Result<(), HardwareError> {
        log::info!("[null backend] focus_once({mode:?}) -> 未连接展台设备");
        Err(HardwareError::NotConnected)
    }

    fn snapshot(&self) -> Result<Vec<u8>, HardwareError> {
        log::info!("[null backend] snapshot() -> 未连接展台设备");
        Err(HardwareError::NotConnected)
    }

    fn video_stream(&self) -> Result<StreamHandle, HardwareError> {
        log::info!("[null backend] video_stream() -> 未连接展台设备");
        Err(HardwareError::NotConnected)
    }

    fn status(&self) -> CameraStatus {
        CameraStatus {
            backend: "null".into(),
            ..Default::default()
        }
    }

    fn backend_name(&self) -> &'static str {
        "null"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_backend_is_noop_open_and_never_panics() {
        let cam = NullDocCamera::new();
        assert!(cam.open().is_ok());
        // 控制类操作返回 NotConnected，但绝不 panic
        assert_eq!(cam.set_light(true).unwrap_err().code(), "HW_NOT_CONNECTED");
        assert_eq!(cam.rotate(90).unwrap_err().code(), "HW_NOT_CONNECTED");
        assert_eq!(cam.snapshot().unwrap_err().code(), "HW_NOT_CONNECTED");
        assert_eq!(cam.video_stream().unwrap_err().code(), "HW_NOT_CONNECTED");
    }

    #[test]
    fn null_backend_still_validates_arguments() {
        let cam = NullDocCamera::new();
        // 非法角度先于"无设备"检查报参数错
        assert_eq!(
            cam.rotate(33).unwrap_err().code(),
            "HW_BAD_ARGUMENT"
        );
    }
}
