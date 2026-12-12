//! UVC 标准控制通道（Phase 5b，文档 §1.3/§6.2）：v4l2 ioctl 直连。
//!
//! - 亮度/对比度：模式联动（§8）——text 固定 20/76，fluency/photo 恢复默认
//!   （§1.3 精神："自动亮度 = 恢复出厂默认值"，不是 Auto 标志）
//! - 对焦：`focus_once` 三态（auto / lock / manual）
//!   —— lock = 关 Auto 后把当前 FOCUS_ABSOLUTE 读出来写回（冻结）
//!
//! 纯 libc ioctl，零重依赖；cfg linux（Windows 侧由 MF 承接，Phase 6）。
//!
//! 【真机验证点】多数 UVC 驱动允许第二个 fd 打开同一设备写 ctrl（预览占用中），
//! 个别驱动独占 —— 若 set_ctrl 报 EBUSY，改由 gst 管线内的 v4l2src 元素间接设置。

use crate::error::HardwareError;

// ---- Linux UAPI 常量（linux/v4l2-controls.h + ioctl 编码）----
// v4l2_control 8B: VIDIOC_G_CTRL = _IOWR('V', 27, 8) = 0xC008561B
//                  VIDIOC_S_CTRL = _IOWR('V', 28, 8) = 0xC008561C
// v4l2_queryctrl 60B: VIDIOC_QUERYCTRL = _IOWR('V', 36, 60) = 0xC03C5624
//                     （0xC0605635 是别的命令——回归测试曾抓出这个手抄错）
const VIDIOC_G_CTRL: libc::c_ulong = 0xC008561B;
const VIDIOC_S_CTRL: libc::c_ulong = 0xC008561C;
const VIDIOC_QUERYCTRL: libc::c_ulong = 0xC03C5624;

const V4L2_CID_BASE: u32 = 0x0098_0900;
pub const V4L2_CID_BRIGHTNESS: u32 = V4L2_CID_BASE;
pub const V4L2_CID_CONTRAST: u32 = V4L2_CID_BASE + 1;

const V4L2_CID_CAMERA_CLASS_BASE: u32 = 0x009A_0900;
pub const V4L2_CID_FOCUS_ABSOLUTE: u32 = V4L2_CID_CAMERA_CLASS_BASE;
pub const V4L2_CID_FOCUS_AUTO: u32 = V4L2_CID_CAMERA_CLASS_BASE + 3;

/// 一个已打开的 UVC 视频设备的控制句柄。
#[derive(Debug)]
pub struct UvcCtrl {
    fd: i32,
}

#[repr(C)]
struct V4l2CtrlRaw {
    id: u32,
    value: i32,
}

#[repr(C)]
struct V4l2QueryctrlRaw {
    id: u32,
    ctrl_type: u32,
    name: [u8; 32],
    minimum: i32,
    maximum: i32,
    step: i32,
    default_value: i32,
    flags: u32,
}

impl UvcCtrl {
    /// 打开设备控制通道（多开合法：ctrl 是驱动级共享状态）。
    pub fn open(device: &str) -> Result<Self, HardwareError> {
        let cpath = std::ffi::CString::new(device)
            .map_err(|_| HardwareError::BadArgument(format!("非法设备路径 {device}")))?;
        // O_RDWR：S_CTRL 需要写权限；O_NONBLOCK 不用（ctrl 调用是同步短操作）
        let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_RDWR) };
        if fd < 0 {
            return Err(HardwareError::Io(format!(
                "无法打开视频设备 {device}（errno {}）",
                std::io::Error::last_os_error()
            )));
        }
        Ok(Self { fd })
    }

    fn ioctl(&self, req: libc::c_ulong, arg: *mut core::ffi::c_void) -> Result<(), HardwareError> {
        let ret = unsafe { libc::ioctl(self.fd, req, arg) };
        if ret < 0 {
            return Err(HardwareError::Io(format!(
                "v4l2 ioctl 失败（errno {}）",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    /// 读当前值。
    pub fn get_ctrl(&self, id: u32) -> Result<i32, HardwareError> {
        let mut raw = V4l2CtrlRaw { id, value: 0 };
        self.ioctl(VIDIOC_G_CTRL, &mut raw as *mut _ as *mut _)?;
        Ok(raw.value)
    }

    /// 写值。
    pub fn set_ctrl(&self, id: u32, value: i32) -> Result<(), HardwareError> {
        let mut raw = V4l2CtrlRaw { id, value };
        self.ioctl(VIDIOC_S_CTRL, &mut raw as *mut _ as *mut _)?;
        Ok(())
    }

    /// 查询出厂默认值（§1.3"自动亮度=恢复默认"的依据）。
    pub fn query_default(&self, id: u32) -> Result<i32, HardwareError> {
        let mut raw = V4l2QueryctrlRaw {
            id,
            ctrl_type: 0,
            name: [0; 32],
            minimum: 0,
            maximum: 0,
            step: 0,
            default_value: 0,
            flags: 0,
        };
        self.ioctl(VIDIOC_QUERYCTRL, &mut raw as *mut _ as *mut _)?;
        Ok(raw.default_value)
    }

    /// 自动对焦开关。
    pub fn set_focus_auto(&self, on: bool) -> Result<(), HardwareError> {
        self.set_ctrl(V4L2_CID_FOCUS_AUTO, i32::from(on))
    }

    /// 锁定对焦（§6.2）：关 Auto + 把当前绝对值读出来写回（冻结）。
    pub fn lock_focus(&self) -> Result<(), HardwareError> {
        let current = self.get_ctrl(V4L2_CID_FOCUS_ABSOLUTE)?;
        self.set_ctrl(V4L2_CID_FOCUS_AUTO, 0)?;
        self.set_ctrl(V4L2_CID_FOCUS_ABSOLUTE, current)?;
        Ok(())
    }

    /// 手动对焦：关 Auto + 写绝对值。
    pub fn set_focus_manual(&self, value: i32) -> Result<(), HardwareError> {
        self.set_ctrl(V4L2_CID_FOCUS_AUTO, 0)?;
        self.set_ctrl(V4L2_CID_FOCUS_ABSOLUTE, value)?;
        Ok(())
    }

    /// 模式联动（§8）：Some(x) 写固定值；None 恢复出厂默认。
    pub fn apply_profile(
        &self,
        brightness: Option<i32>,
        contrast: Option<i32>,
    ) -> Result<(), HardwareError> {
        if let Some(b) = brightness {
            self.set_ctrl(V4L2_CID_BRIGHTNESS, b)?;
        } else {
            let d = self.query_default(V4L2_CID_BRIGHTNESS)?;
            self.set_ctrl(V4L2_CID_BRIGHTNESS, d)?;
        }
        if let Some(c) = contrast {
            self.set_ctrl(V4L2_CID_CONTRAST, c)?;
        } else {
            let d = self.query_default(V4L2_CID_CONTRAST)?;
            self.set_ctrl(V4L2_CID_CONTRAST, d)?;
        }
        Ok(())
    }
}

impl Drop for UvcCtrl {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.fd);
        }
    }
}

/// 模式联动的便捷入口：无视频设备时只打日志（无硬件属预期，不报错）。
pub fn apply_mode_profile(
    video_device: Option<&str>,
    brightness: Option<i32>,
    contrast: Option<i32>,
) {
    let Some(device) = video_device else {
        log::info!("[v4l2] 无 UVC 设备，亮度/对比度联动跳过");
        return;
    };
    match UvcCtrl::open(device).and_then(|c| c.apply_profile(brightness, contrast)) {
        Ok(()) => log::info!(
            "[v4l2] 亮度/对比度联动完成（brightness={brightness:?}, contrast={contrast:?}；None=恢复默认）"
        ),
        Err(e) => log::warn!("[v4l2] 亮度/对比度联动失败（不阻断）：{e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_nonexistent_device_is_io_error() {
        let err = UvcCtrl::open("/dev/drafftink-not-exist").unwrap_err();
        assert_eq!(err.code(), "HW_IO");
    }

    #[test]
    fn invalid_path_is_bad_argument() {
        // 内含 NUL 的路径无法转 CString
        let err = UvcCtrl::open("/dev/vid\0eo").unwrap_err();
        assert_eq!(err.code(), "HW_BAD_ARGUMENT");
    }

    #[test]
    fn ioctl_constants_match_uapi_layout() {
        // _IOWR(dir=3, size, 'V'=0x56, nr)：回归保护，防手抄错位
        // v4l2_control: 3<<30 | 8<<16 | 0x56<<8 | nr
        assert_eq!(VIDIOC_G_CTRL, (3u64 << 30) | (8 << 16) | (0x56 << 8) | 27);
        assert_eq!(VIDIOC_S_CTRL, (3u64 << 30) | (8 << 16) | (0x56 << 8) | 28);
        // v4l2_queryctrl: 4+4+32+4+4+4+4+4 = 60B
        assert_eq!(
            VIDIOC_QUERYCTRL,
            (3u64 << 30) | (60 << 16) | (0x56 << 8) | 36
        );
    }

    #[test]
    fn cid_values_match_uapi() {
        assert_eq!(V4L2_CID_BRIGHTNESS, 0x0098_0900);
        assert_eq!(V4L2_CID_CONTRAST, 0x0098_0901);
        assert_eq!(V4L2_CID_FOCUS_ABSOLUTE, 0x009A_0900);
        assert_eq!(V4L2_CID_FOCUS_AUTO, 0x009A_0903);
    }
}
