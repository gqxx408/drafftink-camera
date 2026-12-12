//! 希沃 HID 私有协议层（文档 §1.2 / 硬件分析 §2）。
//!
//! Phase 1 范围：**协议常量 + 帧构造 + 未验证命令闸门**。
//! 真正的 USB 写入（rusb / hidapi）留到真机阶段接入——
//! 本模块现在就能完整测试"verified: false 的命令只打日志不真发"。
//!
//! 注意：本模块大部分 API 在 Phase 2 真机接线前不会有非测试调用方，
//! 模块级 `allow(dead_code)` 仅针对协议预留部分，接线后移除。
#![allow(dead_code)]

/// HID 帧头
pub const HID_FRAME_HEADER: [u8; 3] = [0xAA, 0xBB, 0xCC];

/// 希沃展台 USB VID（8183）
pub const SEEWO_VID: u16 = 0x1FF7;

/// 主命令码（来源：`CommonCommandSet.cs` 常量表，行为规格）
pub mod main_cmd {
    /// 实体按键回报
    pub const BUTTON: u8 = 0x01;
    /// 补光灯
    pub const LED: u8 = 0x02;
    /// 触摸灯
    pub const TOUCH_LED: u8 = 0x03;
    /// 心跳
    pub const HEARTBEAT: u8 = 0x04;
    /// 补光状态回报（设备 -> 主机）
    pub const LIGHTING_LED_NOTIFY: u8 = 0x05;
    /// MCU 版本
    pub const MCU_VERSION: u8 = 0x06;
    /// 中心对焦校准（SC07F）
    pub const CENTER_FOCUS_CALIBRATE: u8 = 0x07;
    /// SC08 直播/文件模式切换通知
    pub const SC08_CHANGE_MODE: u8 = 0x09;
    /// AI 键
    pub const AI_KEY: u8 = 0x0D;
}

/// 按帧样本推导的结构：`[AA BB CC][main][sub][tail...]`，数据从 index 6 开始。
///
/// 已知样本（均为逆向所得、**待真机验证**）：
/// - 补光开：`AA BB CC 02 02 02 00 01`
/// - 补光关：`AA BB CC 02 02 02 00 00`（硬件分析文档记录为 9 字节 `... 00 00 00`，以真机为准）
/// - 中心校准（SC07F）：`AA BB CC 07 00 02 00`
pub fn build_frame(main: u8, sub: u8, tail: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(5 + tail.len());
    frame.extend_from_slice(&HID_FRAME_HEADER);
    frame.push(main);
    frame.push(sub);
    frame.extend_from_slice(tail);
    frame
}

/// 补光灯开关帧（按开源文档 §1.2 样本；档位型号尾字节带档位，走能力矩阵）
pub fn light_frame(on: bool) -> Vec<u8> {
    build_frame(main_cmd::LED, 0x02, &[0x02, 0x00, u8::from(on)])
}

/// 能力矩阵中的一条 HID 命令定义。
///
/// `verified: false` 的命令：闸门只记日志、**绝不写 USB**，
/// 避免乱发字节把固件搞进奇怪状态（文档 §4 设计红线）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HidCommandDef {
    /// 命令名，如 `light_on`
    pub name: String,
    /// 十六进制串，如 `"AA BB CC 02 02 02 00 01"`
    pub bytes_hex: String,
    #[serde(default)]
    pub verified: bool,
}

impl HidCommandDef {
    /// 解析十六进制串为字节帧
    pub fn bytes(&self) -> Result<Vec<u8>, crate::error::HardwareError> {
        parse_hex(&self.bytes_hex).ok_or_else(|| {
            crate::error::HardwareError::Config(format!(
                "HID 命令 {} 的字节串无法解析: {}",
                self.name, self.bytes_hex
            ))
        })
    }
}

/// 解析 `"AA BB CC"` 形式的十六进制串
pub fn parse_hex(s: &str) -> Option<Vec<u8>> {
    s.split_whitespace()
        .map(|tok| {
            u8::from_str_radix(tok.trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
        })
        .collect()
}

/// 未验证命令闸门：返回帧字节，未验证则拦截并返回错误。
///
/// 全部 USB 写入路径必须经过本函数——这是"未验证命令不真发"的唯一收口。
pub fn verified_frame(cmd: &HidCommandDef) -> Result<Vec<u8>, crate::error::HardwareError> {
    if !cmd.verified {
        log::warn!(
            "[hid-gate] 拦截未验证命令 '{}'（{}）——只记日志，不写 USB",
            cmd.name,
            cmd.bytes_hex
        );
        return Err(crate::error::HardwareError::UnverifiedCommand(
            cmd.name.clone(),
        ));
    }
    cmd.bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::HardwareError;

    #[test]
    fn frame_layout_matches_samples() {
        // 开灯样本：AA BB CC 02 02 02 00 01
        assert_eq!(
            light_frame(true),
            vec![0xAA, 0xBB, 0xCC, 0x02, 0x02, 0x02, 0x00, 0x01]
        );
        assert_eq!(
            light_frame(false),
            vec![0xAA, 0xBB, 0xCC, 0x02, 0x02, 0x02, 0x00, 0x00]
        );
        // 校准样本：AA BB CC 07 00 02 00
        assert_eq!(
            build_frame(main_cmd::CENTER_FOCUS_CALIBRATE, 0x00, &[0x02, 0x00]),
            vec![0xAA, 0xBB, 0xCC, 0x07, 0x00, 0x02, 0x00]
        );
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex("AA BB CC"), Some(vec![0xAA, 0xBB, 0xCC]));
        assert_eq!(parse_hex("0x01 0x0f"), Some(vec![0x01, 0x0F]));
        assert_eq!(parse_hex("AA ZZ"), None);
    }

    #[test]
    fn gate_blocks_unverified_command() {
        let cmd = HidCommandDef {
            name: "light_on".into(),
            bytes_hex: "AA BB CC 02 02 02 00 01".into(),
            verified: false,
        };
        let err = verified_frame(&cmd).unwrap_err();
        match err {
            HardwareError::UnverifiedCommand(name) => assert_eq!(name, "light_on"),
            other => panic!("expected UnverifiedCommand, got {other:?}"),
        }
    }

    #[test]
    fn gate_passes_verified_command() {
        let cmd = HidCommandDef {
            name: "light_on".into(),
            bytes_hex: "AA BB CC 02 02 02 00 01".into(),
            verified: true,
        };
        assert_eq!(
            verified_frame(&cmd).unwrap(),
            vec![0xAA, 0xBB, 0xCC, 0x02, 0x02, 0x02, 0x00, 0x01]
        );
    }

    #[test]
    fn gate_rejects_malformed_hex() {
        let cmd = HidCommandDef {
            name: "broken".into(),
            bytes_hex: "AA ZZ".into(),
            verified: true,
        };
        assert_eq!(verified_frame(&cmd).unwrap_err().code(), "HW_CONFIG");
    }
}
