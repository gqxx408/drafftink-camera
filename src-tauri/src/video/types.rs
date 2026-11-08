//! 核心数据契约（设计文档 v0.2 §7）。
//!
//! 上层（WebGL 背景层、批注层、拍照、录像）只见 `Frame`，
//! 见不到 IP、COM 口、RTSP 路径、MF/DirectShow（§1.3 原则 1）。

use std::time::Instant;

use serde::{Deserialize, Serialize};

/// 一帧视频（§7.1 帧契约，沿用 v0.1）。
#[derive(Debug, Clone)]
pub struct Frame {
    pub seq: u64,
    pub captured_at: Instant,
    pub width: u32,
    pub height: u32,
    pub payload: FramePayload,
    /// 私有协议系用 MAC；UVC 用 `uvc:<设备名>`（M1）
    pub source_id: String,
}

#[derive(Debug, Clone)]
pub enum FramePayload {
    /// 全分辨率原帧（RGBA8，`len() == width * height * 4`），
    /// 仅拍照/合成路径使用，**不进 IPC**（§10.2 带宽核算）
    Rgba(Vec<u8>),
    /// 预览帧：单帧 JPEG 字节，直接送前端 `createImageBitmap`
    Jpeg(Vec<u8>),
}

impl FramePayload {
    pub fn kind(&self) -> &'static str {
        match self {
            FramePayload::Rgba(_) => "rgba",
            FramePayload::Jpeg(_) => "jpeg",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendType {
    PrivateProtocol,
    Usb,
    GenericNetwork,
}

/// 设备能力（按能力渲染 UI，不允许"点了没反应"，§8.2）。
#[derive(Debug, Clone, Default, Serialize)]
pub struct Capabilities {
    pub resolutions: Vec<(u32, u32)>,
    pub framerates: Vec<u32>,
    pub formats: Vec<String>,
    pub supports_control: bool,
}

/// 流规格（§8.1）。默认：1280×720 @30fps。本地 USB 预览以 30fps 保证流畅；
/// MJPEG 透传零重编码可保原生分辨率；BGRA8 兜底由协商器压到低分辨率以保帧率。
/// （早期默认 10fps 会令相机被指令低帧率出流 + 发送端节流，预览明显卡顿。）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamProfile {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub prefer_mjpeg: bool,
}

impl Default for StreamProfile {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: 30,
            prefer_mjpeg: true,
        }
    }
}

/// 设备信息（§8.4 `video_list_devices`：发现应答字段 + UVC 枚举合并）。
/// A 类字段（ip/mac/rtsp_protocol）M2 由 Discovery 填充；M1 全为 None。
#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub backend: BackendType,
    pub source_id: String,
    pub name: String,
    pub ip: Option<String>,
    pub mac: Option<String>,
    pub rtsp_protocol: Option<u8>,
    /// 内置摄像头（笔记本人脸头），绝不误开（§18 #10）
    pub is_builtin: bool,
}

/// 引擎状态（§8.3 `status()`）。
#[derive(Debug, Clone, Serialize)]
pub struct EngineStatus {
    pub state: EngineState,
    pub backend: Option<BackendType>,
    pub source_id: Option<String>,
    pub profile: StreamProfile,
    /// 当前实际生效的流规格（协商后真正打开的分辨率/帧率/格式），未开流为 None。
    /// 与 `profile`（请求档位）不同：相机不支持请求档位时会回落到更接近的能力，
    /// 徽标/诊断应以此为准。
    pub actual: Option<StreamProfile>,
    /// 已发布帧数（诊断用）
    pub frames: u64,
}

use super::state::EngineState;

/// 拍照结果（`video_capture` 返回）。
#[derive(Debug, Clone, Serialize)]
pub struct CaptureInfo {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub seq: u64,
    /// 拍照得到的 JPEG 字节（M1.5 融合主干：前端直接消费，免去读盘）。
    /// MJPEG 透传时即为相机原始 JPEG；RGBA 帧则已编码为质量 92 的 JPEG。
    pub jpeg: Vec<u8>,
}

/// 错误类型（§7.4 全量定义；M1 只用到子集，其余 M2/M3 接入）。
#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("未发现可用展台设备")]
    NoDevice,
    /// 设备枚举超时：MF 在等待窗口内未返回。
    /// 典型场景是上一次 MF 调用已挂死（cameras crate 的
    /// CoInitializeEx(STA)→MFStartup→枚举→MFShutdown 循环在 STA 线程不泵消息时可能永久阻塞），
    /// 锁被占死后所有后续枚举都会超时。**这是可恢复错误，不是崩溃**。
    #[error("设备枚举超时（{0} 秒内未完成）：Media Foundation 无响应，请重试或重启应用")]
    EnumerationTimeout(u64),
    #[error("设备被占用或打开失败: {0}")]
    OpenFailed(String),
    #[error("不支持请求的格式: {0}")]
    FormatUnsupported(String),
    #[error("帧超时")]
    FrameTimeout,
    #[error("设备已断开")]
    Disconnected,
    #[error("网络流不可达: {0}")]
    StreamUnreachable(String),
    #[error("FFmpeg 进程异常退出: {0}")]
    FfmpegExited(String),
    #[error("控制指令不被设备支持")]
    ControlUnsupported,
    // ── v0.2 新增 ──
    #[error("发现广播失败: {0}")]
    DiscoveryFailed(String),
    #[error("控制通道未连接")]
    ControlDisconnected,
    #[error("CRC 校验失败")]
    CrcMismatch,
    #[error("热点连接失败: {0}")]
    WifiFailed(String),
    #[error("FTP 上传未全部完成")]
    FtpIncomplete,
    // ── 引擎内部 ──
    #[error("引擎未运行")]
    NotRunning,
    #[error("IO 错误: {0}")]
    Io(String),
}

impl VideoError {
    /// 机器可读的稳定错误码（spec §5 精神，与 HardwareError 同风格）。
    pub fn code(&self) -> &'static str {
        match self {
            VideoError::NoDevice => "VIDEO_NO_DEVICE",
            VideoError::EnumerationTimeout(_) => "VIDEO_ENUM_TIMEOUT",
            VideoError::OpenFailed(_) => "VIDEO_OPEN_FAILED",
            VideoError::FormatUnsupported(_) => "VIDEO_FORMAT_UNSUPPORTED",
            VideoError::FrameTimeout => "VIDEO_FRAME_TIMEOUT",
            VideoError::Disconnected => "VIDEO_DISCONNECTED",
            VideoError::StreamUnreachable(_) => "VIDEO_STREAM_UNREACHABLE",
            VideoError::FfmpegExited(_) => "VIDEO_FFMPEG_EXITED",
            VideoError::ControlUnsupported => "VIDEO_CONTROL_UNSUPPORTED",
            VideoError::DiscoveryFailed(_) => "VIDEO_DISCOVERY_FAILED",
            VideoError::ControlDisconnected => "VIDEO_CONTROL_DISCONNECTED",
            VideoError::CrcMismatch => "VIDEO_CRC_MISMATCH",
            VideoError::WifiFailed(_) => "VIDEO_WIFI_FAILED",
            VideoError::FtpIncomplete => "VIDEO_FTP_INCOMPLETE",
            VideoError::NotRunning => "VIDEO_NOT_RUNNING",
            VideoError::Io(_) => "VIDEO_IO",
        }
    }
}

// Tauri IPC：结构化返回 code + message，前端按 code 分支（同 HardwareError 模式）
impl Serialize for VideoError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("VideoError", 2)?;
        s.serialize_field("code", self.code())?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}

// ── 统一探测结果（v0.3 §4.6 / §7.2）───────────────────────────────────

/// 三类来源抽平成一个结构：发现应答（M2）/ UVC 枚举 / 手填 URL。
/// 字段全 Option；`matches` 打分与 `identity_key` 都吃它。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeResult {
    pub sn: Option<String>,
    pub local_mac: Option<String>,
    /// UVC：M0 用 `uvc:<name>` 占位（cameras crate 未暴露裸 vid/pid），M4 精确化
    pub vid_pid: Option<String>,
    pub name: Option<String>,
    pub pn: Option<String>,
    pub sv: Option<String>,
    pub ip: Option<String>,
    pub com_port: Option<u16>,
    pub rtsp_port: Option<u16>,
    /// 0 = UDP, 2 = TCP（§7.2）
    pub rtsp_protocol: Option<u8>,
    /// C 类手填完整 URL
    pub rtsp_url: Option<String>,
    /// 发现应答 `first` 字段：true → 待确认态，不自动合并（§4.5）
    pub first: bool,
}

impl ProbeResult {
    /// UVC 枚举来源（M0：UsbBackend 的设备名）。
    pub fn from_uvc(name: &str) -> Self {
        Self {
            name: Some(name.to_string()),
            vid_pid: Some(format!("uvc:{name}")),
            ..Default::default()
        }
    }

    /// 稳定身份键（§4.5 公式：sn → LocalMac → vid:pid → manual）。
    pub fn identity_key(&self) -> Option<String> {
        super::registry::identity_key_of(&self.identity())
    }

    pub fn identity(&self) -> super::registry::Identity {
        super::registry::Identity {
            sn: self.sn.clone(),
            local_mac: self.local_mac.clone(),
            vid_pid: self.vid_pid.clone(),
            // §4.5 兜底：手填 URL 优先，其次设备名（UVC 有 vid_pid 时不会走到这）
            manual: self.rtsp_url.clone().or_else(|| self.name.clone()),
        }
    }

    /// 控制通道地址（ip + com_port；M0 只有发现来源才有）。
    pub fn socket_addr(&self) -> Option<std::net::SocketAddr> {
        use std::net::{IpAddr, SocketAddr};
        let ip: IpAddr = self.ip.as_deref()?.parse().ok()?;
        SocketAddr::new(ip, self.com_port.unwrap_or(8008)).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_profile_default_is_smooth_preview() {
        let p = StreamProfile::default();
        // 本地 USB 预览默认 30fps（早期 10fps 会让相机低帧率出流 + 发送节流 → 卡顿）
        assert_eq!((p.width, p.height, p.fps), (1280, 720, 30));
        assert!(p.prefer_mjpeg);
    }

    #[test]
    fn payload_kind_labels() {
        assert_eq!(FramePayload::Rgba(vec![]).kind(), "rgba");
        assert_eq!(FramePayload::Jpeg(vec![]).kind(), "jpeg");
    }

    #[test]
    fn error_display_matches_doc() {
        assert_eq!(VideoError::NoDevice.to_string(), "未发现可用展台设备");
        assert_eq!(VideoError::FrameTimeout.to_string(), "帧超时");
    }
}
