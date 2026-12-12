//! `SeewoUsbCamera`：希沃展台 HID 控制通道的真实实现（Phase 5a，文档 §3/§6.1）。
//!
//! 职责边界（文档 §2.1 分层原则）：
//! - **控制通道**：hidapi（hidraw）直写 `AA BB CC` 帧实现补光灯等私有控制；
//!   全部写入必须经过 [`super::seewo_hid::verified_frame`] 闸门——
//!   `verified: false` 的命令只打日志不真发（文档 §4 红线）
//! - **视频通道**：不碰。UVC 视频流由 capture/gst 管线走标准 v4l2，互不干扰
//! - **几何**：镜像/旋转是软件层（capture/geometry），此处 no-op
//! - **拍照**：预览帧管线承接（commands::snapshot），硬件 still pin 未接线
//!
//! 真机验证点（详见 docs/real-machine-checklist.md）：
//! 1. hidapi write 的 report id 前缀约定（当前按"无编号 report 前置 0x00"实现）
//! 2. `verified: false -> true` 置位必须逐条在真机上确认字节序列
//!
//! `hid` feature 关闭时核心实现不编译，detect_camera() 恒 None，控制通道回落 Null/Mock。

use super::seewo_hid::{HidCommandDef, verified_frame};
use crate::error::HardwareError;
// no-hid 编译路径：detect_camera 的返回签名仍引用 DocCamera
#[cfg(not(feature = "hid"))]
use crate::hw::doc_camera::DocCamera;

/// 从能力矩阵命令表解析目标命令字节（纯函数，闸门语义的单测挂点）。
/// - 命令不存在 -> `Unsupported`
/// - `verified: false` -> `UnverifiedCommand`（**不返回字节**，调用方拿不到帧就写不了 USB）
fn resolve_command_bytes(commands: &[HidCommandDef], name: &str) -> Result<Vec<u8>, HardwareError> {
    let cmd = commands
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| HardwareError::Unsupported(format!("HID 命令 {name} 未定义")))?;
    verified_frame(cmd)
}

#[cfg(feature = "hid")]
mod imp {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use super::resolve_command_bytes;
    use crate::capability::CapabilityMatrix;
    use crate::capture::VideoSource;
    use crate::error::HardwareError;
    use crate::hw::doc_camera::{
        CameraStatus, DocCamera, FocusMode, StreamHandle, validate_rotate_deg,
    };
    use crate::hw::seewo_hid::{HidCommandDef, SEEWO_VID};

    /// 一台真机希沃展台。
    pub struct SeewoUsbCamera {
        handle: Mutex<hidapi::HidDevice>,
        model: String,
        hid_commands: Vec<HidCommandDef>,
        light_on: AtomicBool,
        write_count: AtomicU64,
    }

    impl std::fmt::Debug for SeewoUsbCamera {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("SeewoUsbCamera")
                .field("model", &self.model)
                .field("light_on", &self.light_on.load(Ordering::SeqCst))
                .field("write_count", &self.write_count.load(Ordering::SeqCst))
                .finish_non_exhaustive()
        }
    }

    impl SeewoUsbCamera {
        /// 探测真机：hidapi 枚举 VID=0x1FF7 设备，PID 命中能力矩阵才收录
        /// （未收录的 PID 保守跳过，绝不向未知固件发字节）。
        pub fn detect() -> Option<Self> {
            let api = match hidapi::HidApi::new() {
                Ok(a) => a,
                Err(e) => {
                    log::warn!("[seewo] hidapi 初始化失败: {e}");
                    return None;
                }
            };
            let Some(info) = api
                .device_list()
                .find(|d| d.vendor_id() == SEEWO_VID)
                .map(|d| d.clone())
            else {
                return None;
            };
            let pid = info.product_id();
            let matrix = CapabilityMatrix::embedded();
            let (model, cap) = matrix.model_for(SEEWO_VID, pid);
            if model == "fallback" {
                log::warn!(
                    "[seewo] 发现 VID {SEEWO_VID:04X} PID {pid:04X} 但能力矩阵未收录，跳过（绝不向未知固件发命令）"
                );
                return None;
            }
            let hid_commands = cap.hid_commands.clone();
            let handle = match api.open_path(info.path()) {
                Ok(h) => h,
                Err(e) => {
                    log::warn!("[seewo] 打开 HID 设备 {model} 失败: {e}");
                    return None;
                }
            };
            log::info!(
                "[seewo] 已连接希沃展台 {model}（VID {SEEWO_VID:04X} PID {pid:04X}，{} 条 HID 命令，其中 verified {} 条）",
                hid_commands.len(),
                hid_commands.iter().filter(|c| c.verified).count()
            );
            Some(Self {
                handle: Mutex::new(handle),
                model: model.to_string(),
                hid_commands,
                light_on: AtomicBool::new(false),
                write_count: AtomicU64::new(0),
            })
        }

        pub fn model(&self) -> &str {
            &self.model
        }

        pub fn write_count(&self) -> u64 {
            self.write_count.load(Ordering::SeqCst)
        }

        /// 闸门 -> 真写。唯一的 USB 写入路径。
        fn write_cmd(&self, name: &str) -> Result<(), HardwareError> {
            let frame = resolve_command_bytes(&self.hid_commands, name)?;
            let mut buf = Vec::with_capacity(frame.len() + 1);
            // hidapi write 约定：首字节为 report id；希沃帧无编号 report，前置 0x00。
            // 【真机验证点 1】若真机吞掉首字节/需要别的 report id，在此调整。
            buf.push(0x00);
            buf.extend_from_slice(&frame);
            let n = self
                .handle
                .lock()
                .map_err(|_| HardwareError::Io("HID 句柄锁中毒".into()))?
                .write(&buf)
                .map_err(|e| HardwareError::Io(format!("HID 写入失败: {e}")))?;
            self.write_count.fetch_add(1, Ordering::SeqCst);
            log::info!(
                "[seewo] write {name}: {n} 字节已写入（帧 {}B + report id 1B）",
                frame.len()
            );
            Ok(())
        }
    }

    impl DocCamera for SeewoUsbCamera {
        fn open(&self) -> Result<(), HardwareError> {
            log::info!("[seewo:{}] open（HID 已在 detect 时打开）", self.model);
            Ok(())
        }

        fn set_light(&self, on: bool) -> Result<(), HardwareError> {
            let name = if on { "light_on" } else { "light_off" };
            self.write_cmd(name)?;
            self.light_on.store(on, Ordering::SeqCst);
            Ok(())
        }

        fn set_mirror(&self, flip: bool) -> Result<(), HardwareError> {
            // 文档 §7：镜像为纯软件变换（capture/geometry 承接），硬件不参与
            log::info!(
                "[seewo:{}] set_mirror({flip}) -> 软件层已承接，no-op",
                self.model
            );
            Ok(())
        }

        fn rotate(&self, deg: u16) -> Result<(), HardwareError> {
            validate_rotate_deg(deg)?;
            // 有线型号软件旋转；无线展台硬件 RotateCmd 属 TCP 通道（文档 §1.4，未接线）
            log::info!(
                "[seewo:{}] rotate({deg}) -> 软件层已承接；无线硬件旋转待 TCP 通道接线",
                self.model
            );
            Ok(())
        }

        fn focus_once(&self, mode: FocusMode) -> Result<(), HardwareError> {
            // UVC 手动对焦走 v4l2 ctrl（文档 §6.2），Phase 5b 接线
            log::info!(
                "[seewo:{}] focus_once({mode:?}) -> 待 v4l2 ctrl 接线（Phase 5b）",
                self.model
            );
            Ok(())
        }

        fn snapshot(&self) -> Result<Vec<u8>, HardwareError> {
            Err(HardwareError::Unsupported(
                "快照走预览帧管线（commands::snapshot），硬件 still pin 未接线".into(),
            ))
        }

        fn video_stream(&self) -> Result<StreamHandle, HardwareError> {
            // 视频流走标准 UVC（gst 管线），此处仅返回句柄元信息
            Ok(StreamHandle {
                source: VideoSource::Uvc {
                    device: String::new(),
                },
                backend: format!("seewo-{}", self.model),
            })
        }

        fn status(&self) -> CameraStatus {
            CameraStatus {
                backend: "seewo".into(),
                light_on: Some(self.light_on.load(Ordering::SeqCst)),
                mirror: None,     // 软件层（geometry）状态，见 preview_status
                rotate_deg: None, // 同上
                snapshot_count: None,
            }
        }

        fn backend_name(&self) -> &'static str {
            "seewo"
        }
    }

    /// 探测到真机 -> Box<dyn DocCamera>。
    pub fn detect_camera() -> Option<Box<dyn DocCamera>> {
        SeewoUsbCamera::detect().map(|c| Box::new(c) as Box<dyn DocCamera>)
    }
}

// detect_camera 是外部唯一入口；SeewoUsbCamera 类型本身无需 re-export
#[cfg(feature = "hid")]
pub use imp::detect_camera;

#[cfg(not(feature = "hid"))]
pub fn detect_camera() -> Option<Box<dyn DocCamera>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::CapabilityMatrix;

    fn commands(verified: bool) -> Vec<HidCommandDef> {
        vec![
            HidCommandDef {
                name: "light_on".into(),
                bytes_hex: "AA BB CC 02 02 02 00 01".into(),
                verified,
            },
            HidCommandDef {
                name: "light_off".into(),
                bytes_hex: "AA BB CC 02 02 02 00 00".into(),
                verified,
            },
        ]
    }

    #[test]
    fn unverified_light_is_blocked_before_usb() {
        // capability.json 里 SC13 当前 verified:false —— 闸门必须拦在写 USB 之前
        let err = resolve_command_bytes(&commands(false), "light_on").unwrap_err();
        assert_eq!(err.code(), "HW_UNVERIFIED_COMMAND");
    }

    #[test]
    fn verified_light_resolves_to_frame() {
        let frame = resolve_command_bytes(&commands(true), "light_on").unwrap();
        assert_eq!(frame, vec![0xAA, 0xBB, 0xCC, 0x02, 0x02, 0x02, 0x00, 0x01]);
        let off = resolve_command_bytes(&commands(true), "light_off").unwrap();
        assert_eq!(off, vec![0xAA, 0xBB, 0xCC, 0x02, 0x02, 0x02, 0x00, 0x00]);
    }

    #[test]
    fn undefined_command_is_unsupported() {
        let err = resolve_command_bytes(&commands(true), "heartbeat").unwrap_err();
        assert_eq!(err.code(), "HW_UNSUPPORTED");
    }

    #[test]
    fn embedded_sc13_commands_still_unverified() {
        // 红线回归：嵌入矩阵的 SC13 补光命令在真机验证前必须保持 verified:false
        let matrix = CapabilityMatrix::embedded();
        let (_, cap) = matrix.model_for(0x1FF7, 0x00A1);
        let err = resolve_command_bytes(&cap.hid_commands, "light_on").unwrap_err();
        assert_eq!(err.code(), "HW_UNVERIFIED_COMMAND");
    }

    #[test]
    fn detect_without_real_device_is_none_or_ok() {
        // WSL/无真机环境：探测应安全返回 None（绝不 panic、绝不误报）
        if let Some(cam) = detect_camera() {
            // 有真机时也不崩：backend 正确
            assert_eq!(cam.backend_name(), "seewo");
        }
    }
}
