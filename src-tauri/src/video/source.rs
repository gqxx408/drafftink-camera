//! 视频源唯一契约（设计文档 v0.2 §8.1）。
//!
//! 所有后端（PrivateProtocol / Usb / GenericNetwork）实现同一 trait，
//! 设备差异收敛在后端内部（§1.3 原则 1）。
//!
//! 注：trait 为**同步拉取式**（`next_frame(timeout)`），线程模型见 §13 ——
//! 采集线程可阻塞超时，主线程不阻塞。文档示例里的 `#[async_trait]` 标注
//! 与同步签名矛盾，按签名落地为纯同步 trait（无需 async_trait 依赖）。

use std::time::Duration;

use super::types::{BackendType, Capabilities, Frame, StreamProfile, VideoError};

pub trait VideoSource: Send {
    fn backend_type(&self) -> BackendType;
    fn source_id(&self) -> &str;
    fn capabilities(&self) -> &Capabilities;

    /// 拉取下一帧；超时返回 `FrameTimeout`，设备拔出返回 `Disconnected`。
    /// 实现方必须保证不 panic，全量 `Result` 化（§14）。
    fn next_frame(&mut self, timeout: Duration) -> Result<Frame, VideoError>;

    /// 调整流规格（分辨率/帧率档位）。实现方负责平滑切换或重启内部管线。
    fn set_profile(&mut self, profile: StreamProfile) -> Result<(), VideoError>;

    /// 当前实际生效的流规格（协商后真正打开的分辨率/帧率/格式），可能与请求
    /// `profile` 不同（相机不支持请求档位而回落到更小分辨率/其它像素格式）。
    /// 前端"画面规格"徽标据此显示真实值，而非陈旧或请求的档位。
    fn active_profile(&self) -> StreamProfile;

    /// 停止采集；幂等（重复调用应成功）。
    fn stop(&mut self) -> Result<(), VideoError>;
}
