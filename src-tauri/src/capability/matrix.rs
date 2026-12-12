//! 能力矩阵（文档 §4）：一张 JSON + 一个参数化实现，拒绝希沃式 25 个 Controller 子类。

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::hw::seewo_hid::HidCommandDef;

/// `src-tauri/protocols/capability.json` 原文（编译期嵌入，真机调参时可被磁盘文件覆盖）
pub const EMBEDDED_CAPABILITY_JSON: &str = include_str!("../../protocols/capability.json");

/// 十六进制 VID/PID 反序列化：`"0x1FF7"` -> 8183
fn deserialize_hex_u16<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    let t = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    u16::from_str_radix(t, 16).map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CapabilityFile {
    /// JSON 里键名带 `$` 前缀
    #[serde(default, rename = "$schema")]
    pub schema: String,
    pub models: BTreeMap<String, ModelCapability>,
    /// 未识别型号的兜底能力（文档 §4 fallback）
    pub fallback: ModelCapability,
    pub resolution_profiles: BTreeMap<String, ResolutionProfile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelCapability {
    #[serde(deserialize_with = "deserialize_hex_u16")]
    pub vid: u16,
    #[serde(deserialize_with = "deserialize_hex_u16")]
    pub pid: u16,
    pub light: LightCapability,
    pub focus: FocusCapability,
    #[serde(default)]
    pub denoise: bool,
    #[serde(default)]
    pub mirror_default: bool,
    pub capture: CaptureCapability,
    /// 该型号的 HID 命令表（verified 标志决定闸门放行与否）
    #[serde(default)]
    pub hid_commands: Vec<HidCommandDef>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LightCapability {
    /// HID PWM 多档（如 SC13：25/50/100）
    HidPwm {
        levels: Vec<u8>,
    },
    /// 无实体灯，用 UVC BacklightCompensation 模拟（SC05）
    UvcBacklightCompensation,
    /// 简单开关（由 HID 命令表承接）
    SimpleSwitch,
    None,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FocusCapability {
    UvcManual { range: [u16; 2] },
    UvcAuto,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum CaptureCapability {
    PreviewFrame {
        #[serde(default = "default_capture_timeout_ms")]
        timeout_ms: u64,
    },
    StillPin {
        /// 失败降级路径，如 "preview_frame"（文档 §1.6：Still Pin 不存在则降级）
        fallback: Option<String>,
    },
}

fn default_capture_timeout_ms() -> u64 {
    5000
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ResolutionProfile {
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    /// 文本模式固定亮度/对比度（文档 §8：Brightness=20, Contrast=76）
    pub brightness: Option<i32>,
    pub contrast: Option<i32>,
    #[serde(default)]
    pub auto_light: bool,
    #[serde(default)]
    pub denoise: bool,
}

/// 能力矩阵门面：加载 + 查询。
#[derive(Debug, Clone)]
pub struct CapabilityMatrix {
    file: CapabilityFile,
}

impl CapabilityMatrix {
    pub fn from_str(json: &str) -> Result<Self, crate::error::HardwareError> {
        let file: CapabilityFile = serde_json::from_str(json).map_err(|e| {
            crate::error::HardwareError::Config(format!("capability.json 解析失败：{e}"))
        })?;
        Ok(Self { file })
    }

    /// 使用编译期嵌入的默认矩阵
    pub fn embedded() -> Self {
        Self::from_str(EMBEDDED_CAPABILITY_JSON).expect("嵌入的 capability.json 必须合法")
    }

    /// 按 VID/PID 命中型号；未命中返回 ("fallback", fallback 能力)
    #[allow(dead_code)] // Phase 3 真机探测接线
    pub fn model_for(&self, vid: u16, pid: u16) -> (&str, &ModelCapability) {
        for (name, m) in &self.file.models {
            if m.vid == vid && m.pid == pid {
                return (name, m);
            }
        }
        ("fallback", &self.file.fallback)
    }

    /// 按型号名查询 HID 命令定义（fallback 型号无 HID 命令）
    #[allow(dead_code)] // Phase 3 真机 HID 接线
    pub fn hid_command(&self, model: &str, name: &str) -> Option<&HidCommandDef> {
        self.file
            .models
            .get(model)?
            .hid_commands
            .iter()
            .find(|c| c.name == name)
    }

    pub fn resolution_profile(&self, name: &str) -> Option<&ResolutionProfile> {
        self.file.resolution_profiles.get(name)
    }

    pub fn model_names(&self) -> Vec<&str> {
        self.file.models.keys().map(|s| s.as_str()).collect()
    }

    pub fn schema(&self) -> &str {
        &self.file.schema
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_json_parses() {
        let m = CapabilityMatrix::embedded();
        assert_eq!(m.schema(), "camera-capability-v1");
        assert!(m.model_names().contains(&"SC13"));
    }

    #[test]
    fn vid_pid_hex_deserialization() {
        let m = CapabilityMatrix::embedded();
        let (name, cap) = m.model_for(0x1FF7, 0x00A1);
        assert_eq!(name, "SC13");
        assert_eq!(
            cap.light,
            LightCapability::HidPwm {
                levels: vec![25, 50, 100]
            }
        );
    }

    #[test]
    fn unknown_model_falls_back() {
        let m = CapabilityMatrix::embedded();
        let (name, cap) = m.model_for(0x1234, 0x5678);
        assert_eq!(name, "fallback");
        assert_eq!(cap.light, LightCapability::None);
        assert_eq!(
            cap.capture,
            CaptureCapability::PreviewFrame { timeout_ms: 5000 }
        );
    }

    #[test]
    fn sc05_uses_uvc_backlight_simulation() {
        let m = CapabilityMatrix::embedded();
        let (name, cap) = m.model_for(0x1FF7, 0x00A2);
        assert_eq!(name, "SC05");
        assert_eq!(cap.light, LightCapability::UvcBacklightCompensation);
        assert!(cap.mirror_default, "SC05 默认镜像（悬挂式规则例外）");
    }

    #[test]
    fn sc13_light_commands_are_unverified() {
        let m = CapabilityMatrix::embedded();
        let cmd = m
            .hid_command("SC13", "light_on")
            .expect("SC13 必须有 light_on");
        assert!(
            !cmd.verified,
            "逆向所得命令在真机验证前必须是 verified:false"
        );
        assert_eq!(
            cmd.bytes().unwrap(),
            vec![0xAA, 0xBB, 0xCC, 0x02, 0x02, 0x02, 0x00, 0x01]
        );
    }

    #[test]
    fn resolution_profiles_match_doc() {
        let m = CapabilityMatrix::embedded();
        let text = m.resolution_profile("text").unwrap();
        assert_eq!((text.w, text.h, text.fps), (1920, 1080, 10));
        assert_eq!(text.brightness, Some(20));
        assert_eq!(text.contrast, Some(76));

        let fluency = m.resolution_profile("fluency").unwrap();
        assert_eq!((fluency.w, fluency.h, fluency.fps), (1280, 720, 20));
        assert!(fluency.auto_light);

        let photo = m.resolution_profile("photo").unwrap();
        assert_eq!((photo.w, photo.h), (1920, 1080));
        assert!(photo.denoise);
    }

    #[test]
    fn broken_json_reports_config_error() {
        let err = CapabilityMatrix::from_str("{ nope").unwrap_err();
        assert_eq!(err.code(), "HW_CONFIG");
    }
}
