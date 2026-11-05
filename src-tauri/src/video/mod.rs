//! video-engine（设计文档 v0.2）：GStreamer 退役后的统一视频引擎。
//!
//! 里程碑（§20）：M1 = 本模块骨架 + UsbBackend + 灰屏；
//! M2 = private/ 五通道（Discovery + TcpControl + RtspMedia）；
//! M3 = SnapshotService 完整版 + Recorder + FtpPush + WifiAccess。
//!
//! 模块布局（§6）：
//! - `types`：Frame / FramePayload / BackendType / Capabilities / VideoError
//! - `source`：VideoSource trait（所有后端唯一契约）
//! - `bus`：FrameBus（有界最新帧 + generation 判重）
//! - `state`：EngineState 状态机 + 指数退避
//! - `config`：DevicePreference（设备记忆 M2 扩展为 video.toml）
//! - `usb_backend`：B 类 UVC（cameras crate，Windows MF）
//! - `engine`：VideoEngine 门面 + 采集/发送双线程
//! - `commands`：Tauri commands（video_*）

// 契约先行（§7.4 错误全量 / §8.1 trait 全量）：部分项 M2/M3 才接线，
// 报告 false positive；各里程碑接入后应逐步移除本豁免并回归 dead_code 检查。
#![allow(dead_code)]

pub mod adapters;
pub mod bus;
pub mod commands;
pub mod config;
pub mod device_commands;
pub mod engine;
pub mod factory;
pub mod registry;
pub mod source;
pub mod state;
pub mod types;
pub mod usb_backend;
pub mod watcher;

pub use engine::VideoEngine;
pub use source::VideoSource;
