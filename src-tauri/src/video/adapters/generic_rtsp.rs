//! 通用网络流适配器（§4.1 C 类：异协议手填 URL，附录 H.3）。
//!
//! M0：打分就位；`build` 等 `ffmpeg.rs`（§6）落地后接——
//! 手填 URL 任何封装/编码都可能，统一走 FFmpeg sidecar 最稳。

use super::{MatchScore, SourceAdapter};
use crate::video::VideoSource;
use crate::video::config::VideoConfig;
use crate::video::registry::{AdapterKind, DeviceRecord};
use crate::video::types::{ProbeResult, VideoError};

pub struct GenericRtspAdapter;

impl SourceAdapter for GenericRtspAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::GenericRtsp
    }

    fn matches(&self, probe: &ProbeResult) -> MatchScore {
        // 手填完整 URL 是唯一强特征（A 类路径由发现应答生成，不算手填）
        if probe.rtsp_url.is_some() && probe.sn.is_none() {
            return 100;
        }
        0
    }

    fn build(
        &self,
        _rec: &DeviceRecord,
        _cfg: &VideoConfig,
    ) -> Result<Box<dyn VideoSource>, VideoError> {
        // M2/M3 接入：ffmpeg -rtsp_transport tcp -i <url> → image2pipe / avframes
        Err(VideoError::OpenFailed(
            "通用网络流后端尚未实现（依赖 ffmpeg.rs，M2 里程碑）".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_manual_urls_score() {
        let manual = ProbeResult {
            rtsp_url: Some("rtsp://192.168.1.77:8554/stream".into()),
            ..Default::default()
        };
        assert_eq!(GenericRtspAdapter.matches(&manual), 100);

        let discovery_url = ProbeResult {
            rtsp_url: Some("rtsp://1.2.3.4/live".into()),
            sn: Some("S".into()), // 有 sn = A 类路径，不抢
            ..Default::default()
        };
        assert_eq!(GenericRtspAdapter.matches(&discovery_url), 0);
    }
}
