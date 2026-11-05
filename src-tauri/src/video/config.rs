//! 视频引擎配置（设计文档 §15）。
//!
//! M0：`VideoConfig` 内存态（`video.toml` 落盘在 M2 与 Discovery 配置一起接）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::registry::PrimaryStrategy;

/// 设备选择偏好（§8.4 `video_start` 入参）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DevicePreference {
    /// 指定设备（identity_key：`sn:...` / `mac:...` / `vp:uvc:...` / `manual:...`）。
    /// None = 按主相机策略选（§4.9），不再「第一台自动」。
    pub source_id: Option<String>,
    /// 排除内置摄像头（§15 默认 true：绝不误开人脸头）
    pub exclude_builtin: bool,
    /// 有线 USB 优先（B 类兜底时用）
    pub prefer_usb: bool,
}

impl Default for DevicePreference {
    fn default() -> Self {
        Self {
            source_id: None,
            exclude_builtin: true,
            prefer_usb: true,
        }
    }
}

/// 引擎全局配置（§15 `%APPDATA%/XiVO/video.toml`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoConfig {
    pub prefer_usb: bool,
    pub exclude_builtin_camera: bool,
    /// 主相机策略：last_used | priority | manual（§4.9）
    pub primary_strategy: PrimaryStrategy,
    /// 未知设备自动生成草稿档案（§15）；false = 只提示不入册
    pub auto_onboard_unknown: bool,
    /// 台账目录与两层默认（None = 默认路径，M2 随 video.toml 落盘固化）
    pub devices_dir: Option<PathBuf>,
    pub school_file: Option<PathBuf>,
    pub defaults_file: Option<PathBuf>,
    /// 档案热加载周期 ms（NFR-4：≤5s 生效）
    pub hot_reload_ms: u64,
    /// 后台热插拔轮询开关（默认 **开启**）。
    ///
    /// 每轮轮询都要让 `cameras` crate 走一遍
    /// `CoInitializeEx(STA)` → `MFStartup` → 枚举 → `MFShutdown` → `CoUninitialize`，
    /// 实测单轮 3~4ms，代价可接受。
    ///
    /// 历史教训：曾因误判"周期性 MF init/shutdown 会拖垮应用"而默认关闭，
    /// 但真正卡死主线程的是 `VideoEngine::status()` 的锁自死锁（与 MF 无关）。
    /// 万一再现异常，可用环境变量 `DRAFFTINK_HOTPLUG_WATCH=0` 临时关闭排查。
    pub hotplug_watch: bool,
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            prefer_usb: false,
            exclude_builtin_camera: true,
            primary_strategy: PrimaryStrategy::LastUsed,
            auto_onboard_unknown: true,
            devices_dir: None,
            school_file: None,
            defaults_file: None,
            hot_reload_ms: 5000,
            hotplug_watch: true,
        }
    }
}
