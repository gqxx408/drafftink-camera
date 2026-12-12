//! 私有协议适配器（§4.1 A 类：希沃无线热点 / SC08 RNDIS / 疑似同套杂牌）。
//!
//! M0：打分 + 注册就位，`build` 等 M2 五通道（Discovery/TcpControl/RtspMedia）
//! 落地后接入——协议结构已逆向确定，cmd 编号回填（R8）不阻塞媒体通道。

use super::{MatchScore, SourceAdapter};
use crate::video::VideoSource;
use crate::video::config::VideoConfig;
use crate::video::registry::{AdapterKind, DeviceRecord};
use crate::video::types::{ProbeResult, VideoError};

pub struct PrivateProtocolAdapter;

impl SourceAdapter for PrivateProtocolAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::PrivateProtocol
    }

    fn matches(&self, probe: &ProbeResult) -> MatchScore {
        // 完整发现应答：sn + MAC + 控制端口 → 确定
        if probe.sn.is_some() && probe.local_mac.is_some() && probe.com_port.is_some() {
            return 100;
        }
        // 有 sn + MAC、端口未知（UDP 应答被截断等）→ 高度疑似
        if probe.sn.is_some() && probe.local_mac.is_some() {
            return 80;
        }
        // 只有网络特征、无身份 → 待确认（向导人工归入 A 或手填 URL）
        if probe.com_port.is_some() || probe.rtsp_protocol.is_some() {
            return 40;
        }
        0
    }

    fn build(
        &self,
        _rec: &DeviceRecord,
        _cfg: &VideoConfig,
    ) -> Result<Box<dyn VideoSource>, VideoError> {
        // M2 接入：Discovery(ip) → TcpControl(8008) → RtspMedia(rtsp://ip/live)
        // 组装 PrivateProtocolBackend；cmd_map 覆盖自档案（§7.5）。
        Err(VideoError::OpenFailed(
            "私有协议五通道尚未实现（M2 里程碑）".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoring_prioritizes_full_discovery_answer() {
        let full = ProbeResult {
            sn: Some("S".into()),
            local_mac: Some("M".into()),
            com_port: Some(8008),
            ..Default::default()
        };
        assert_eq!(PrivateProtocolAdapter.matches(&full), 100);

        let partial = ProbeResult {
            sn: Some("S".into()),
            ..Default::default()
        };
        assert_eq!(
            PrivateProtocolAdapter.matches(&partial),
            0,
            "只有 sn 不够（可能是 UVC 设备名撞了）"
        );
    }
}
