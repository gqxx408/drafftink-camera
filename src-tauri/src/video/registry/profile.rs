//! 设备档案数据模型（设计文档 v0.3 §4.4 / §7.5 / 附录 H）。
//!
//! 立场（§4.4）：档案是「这台设备大概是什么、老师怎么叫它」，
//! 不是「固件精确长什么样」——探测结果覆盖档案提示，档案只提供兜底与人工修正。

use std::net::SocketAddr;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::video::types::{Capabilities, StreamProfile};

pub const SCHEMA_VERSION: u32 = 1;

// ── 身份（§4.5：稳定身份键 = sn → LocalMac → vid:pid → manual）──────────

/// 身份字段组：至少命中一项；**不落盘 IP**（IP 是瞬时可达性）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Identity {
    /// 序列号（发现应答 `sn`）——最高优先级身份
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
    /// 展台 MAC（发现应答 `LocalMac`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_mac: Option<String>,
    /// UVC 的 `vid:pid`（M0 用 `uvc:<name>` 占位，精确化留 M4 平台枚举）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vid_pid: Option<String>,
    /// 手填设备（§4.5 兜底：`manual:` + 现场命名）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manual: Option<String>,
}

impl Identity {
    pub fn is_empty(&self) -> bool {
        self.sn.is_none()
            && self.local_mac.is_none()
            && self.vid_pid.is_none()
            && self.manual.is_none()
    }
}

/// 稳定身份键（§4.5 公式）。IP / 端口**不参与**。
pub fn identity_key_of(id: &Identity) -> Option<String> {
    if let Some(sn) = id.sn.as_deref().filter(|s| !s.trim().is_empty()) {
        return Some(format!("sn:{sn}"));
    }
    if let Some(mac) = id.local_mac.as_deref().filter(|s| !s.trim().is_empty()) {
        return Some(format!("mac:{mac}"));
    }
    if let Some(vp) = id.vid_pid.as_deref().filter(|s| !s.trim().is_empty()) {
        return Some(format!("vp:{vp}"));
    }
    id.manual
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|m| format!("manual:{m}"))
}

// ── 展示与位置 ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Location {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub school: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

// ── 路由 ──────────────────────────────────────────────────────────────

/// 适配器种类（§7.5）。档案里留空 = 由 AdapterRegistry 打分（§4.6）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
    PrivateProtocol,
    Uvc,
    GenericRtsp,
}

// ── 覆盖参数（现场修正口，§7.5）───────────────────────────────────────

/// 字段全 Option，None = 用默认/实测。扁平 TOML（对齐附录 H）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtsp_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtsp_port: Option<u16>,
    /// 异协议手填完整 URL（附录 H.3）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtsp_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tcp_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_tcp: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_fps: Option<u32>,
    /// 固件升级后现场修命令映射（§7.5，M2 起消费）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cmd_map: Option<std::collections::HashMap<String, u8>>,
}

impl Overrides {
    /// 字段级合并：`other` 的非 None 值覆盖 `self`（§4.7，非整文件替换）。
    pub fn merge_from(&mut self, other: &Overrides) {
        if other.rtsp_path.is_some() {
            self.rtsp_path = other.rtsp_path.clone();
        }
        if other.rtsp_port.is_some() {
            self.rtsp_port = other.rtsp_port;
        }
        if other.rtsp_url.is_some() {
            self.rtsp_url = other.rtsp_url.clone();
        }
        if other.tcp_port.is_some() {
            self.tcp_port = other.tcp_port;
        }
        if other.use_tcp.is_some() {
            self.use_tcp = other.use_tcp;
        }
        if other.preview_width.is_some() {
            self.preview_width = other.preview_width;
        }
        if other.preview_height.is_some() {
            self.preview_height = other.preview_height;
        }
        if other.preview_fps.is_some() {
            self.preview_fps = other.preview_fps;
        }
        if other.cmd_map.is_some() {
            self.cmd_map = other.cmd_map.clone();
        }
    }

    /// 合并出的预览档位（缺失走全局默认）。
    pub fn preview_profile(&self) -> StreamProfile {
        StreamProfile {
            width: self.preview_width.unwrap_or(1280),
            height: self.preview_height.unwrap_or(720),
            fps: self.preview_fps.unwrap_or(10),
            prefer_mjpeg: true,
        }
    }
}

// ── 档案本体 ──────────────────────────────────────────────────────────

/// 一台设备 = 一份档案（§7.5 `DeviceProfile`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeviceProfile {
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Identity::is_empty")]
    pub identity: Identity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// None = AdapterRegistry 打分；显式值优先于打分（现场最清楚，§4.6）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter: Option<AdapterKind>,
    #[serde(skip_serializing_if = "Location::is_empty")]
    pub location: Location,
    /// 越大越优先，默认 0
    pub priority: i32,
    pub enabled: bool,
    pub ignored: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Overrides::is_default")]
    pub overrides: Overrides,
}

impl Default for DeviceProfile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            identity: Identity::default(),
            display_name: None,
            adapter: None,
            location: Location::default(),
            priority: 0,
            enabled: true,
            ignored: false,
            tags: Vec::new(),
            overrides: Overrides::default(),
        }
    }
}

impl Overrides {
    fn is_default(&self) -> bool {
        *self == Overrides::default()
    }
}

impl Location {
    fn is_empty(&self) -> bool {
        self.school.is_none() && self.room.is_none() && self.note.is_none()
    }
}

impl DeviceProfile {
    /// 字段级合并（§4.7）：`other`（更高层）非默认字段覆盖 `self`。
    pub fn merge_from(&mut self, other: &DeviceProfile) {
        // 身份逐项合并
        if other.identity.sn.is_some() {
            self.identity.sn = other.identity.sn.clone();
        }
        if other.identity.local_mac.is_some() {
            self.identity.local_mac = other.identity.local_mac.clone();
        }
        if other.identity.vid_pid.is_some() {
            self.identity.vid_pid = other.identity.vid_pid.clone();
        }
        if other.identity.manual.is_some() {
            self.identity.manual = other.identity.manual.clone();
        }
        if other.display_name.is_some() {
            self.display_name = other.display_name.clone();
        }
        if other.adapter.is_some() {
            self.adapter = other.adapter;
        }
        if other.location.school.is_some() {
            self.location.school = other.location.school.clone();
        }
        if other.location.room.is_some() {
            self.location.room = other.location.room.clone();
        }
        if other.location.note.is_some() {
            self.location.note = other.location.note.clone();
        }
        if other.priority != 0 {
            self.priority = other.priority;
        }
        if !other.enabled {
            self.enabled = false;
        } // 任一层禁用即禁用（安全侧）
        if other.ignored {
            self.ignored = true;
        }
        if !other.tags.is_empty() {
            self.tags = other.tags.clone();
        }
        self.overrides.merge_from(&other.overrides);
    }

    /// 未知设备草稿（附录 I `draft_from`）：安全默认——TCP / 720p10 / 控制隐藏。
    pub fn draft_from(
        identity: Identity,
        adapter: AdapterKind,
        display_name: Option<String>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            identity,
            display_name,
            adapter: Some(adapter),
            enabled: true,
            ignored: false,
            ..Default::default()
        }
    }

    pub fn identity_key(&self) -> Option<String> {
        identity_key_of(&self.identity)
    }
}

// ── 运行时记录与台账视图 ──────────────────────────────────────────────

/// 档案 + 运行时状态（§7.5 `DeviceRecord`；addresses/last_seen **不落盘**）。
#[derive(Debug, Clone)]
pub struct DeviceRecord {
    pub profile: DeviceProfile,
    pub identity_key: String,
    /// 运行时可达地址（每次发现刷新；RNDIS 与热点可并存两条）
    pub addresses: Vec<SocketAddr>,
    pub last_seen: Option<Instant>,
    pub online: bool,
    /// 实测能力，覆盖档案提示（§1.3 原则 10）
    pub capabilities: Capabilities,
    /// 待老师确认的草稿（§4.8）
    pub draft: bool,
}

/// 台账列表视图（§8.5 `list()`）。
#[derive(Debug, Clone, Serialize)]
pub struct DeviceSummary {
    pub identity_key: String,
    pub display_name: String,
    pub adapter: Option<AdapterKind>,
    pub school: Option<String>,
    pub room: Option<String>,
    pub online: bool,
    pub draft: bool,
    pub enabled: bool,
    pub ignored: bool,
    pub priority: i32,
    pub is_primary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_ago_ms: Option<u128>,
}

/// 台账事件（§7.5）。热加载 / 发现 / 界面操作都会产生。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryEvent {
    /// 新档案落盘（含草稿）→ 前端弹「发现新展台」
    Added(String),
    Updated(String),
    Removed(String),
    PrimaryChanged(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_key_priority_sn_over_mac_over_vidpid() {
        let mut id = Identity {
            sn: Some("SC08A1".into()),
            local_mac: Some("AA:BB".into()),
            vid_pid: Some("1234:5678".into()),
            manual: None,
        };
        assert_eq!(identity_key_of(&id).unwrap(), "sn:SC08A1");

        id.sn = Some("  ".into()); // 空白占位不算
        assert_eq!(identity_key_of(&id).unwrap(), "mac:AA:BB");

        id.local_mac = None;
        assert_eq!(identity_key_of(&id).unwrap(), "vp:1234:5678");

        id.vid_pid = None;
        id.manual = Some("我的展台".into());
        assert_eq!(identity_key_of(&id).unwrap(), "manual:我的展台");

        id.manual = None;
        assert!(identity_key_of(&id).is_none());
    }

    #[test]
    fn merge_is_field_level_not_whole_file() {
        let mut base = DeviceProfile {
            display_name: Some("原名".into()),
            priority: 5,
            ..Default::default()
        };
        let upper = DeviceProfile {
            identity: Identity {
                local_mac: Some("AA".into()),
                ..Default::default()
            },
            display_name: Some("新名".into()),
            ..Default::default()
        };
        base.merge_from(&upper);
        assert_eq!(base.display_name.as_deref(), Some("新名"));
        assert_eq!(base.priority, 5, "上层未写的字段必须保留下层值");
        assert_eq!(base.identity.local_mac.as_deref(), Some("AA"));
    }

    #[test]
    fn disabled_wins_safety_side() {
        let mut base = DeviceProfile::default(); // enabled: true
        let upper = DeviceProfile {
            enabled: false,
            ..Default::default()
        };
        base.merge_from(&upper);
        assert!(!base.enabled, "任一层禁用即禁用");
    }

    #[test]
    fn toml_roundtrip_minimal_draft() {
        let draft = DeviceProfile::draft_from(
            Identity {
                local_mac: Some("11:22:33:44:55:66".into()),
                ..Default::default()
            },
            AdapterKind::PrivateProtocol,
            None,
        );
        let text = toml::to_string(&draft).unwrap();
        let back: DeviceProfile = toml::from_str(&text).unwrap();
        assert_eq!(back.identity.local_mac, draft.identity.local_mac);
        assert_eq!(back.adapter, Some(AdapterKind::PrivateProtocol));
        assert!(back.enabled);
        // serde 大小写敏感：schema_version 落盘
        assert!(text.contains("schema_version = 1"));
    }

    #[test]
    fn overrides_preview_defaults() {
        let o = Overrides::default();
        let p = o.preview_profile();
        assert_eq!((p.width, p.height, p.fps), (1280, 720, 10));
    }
}
