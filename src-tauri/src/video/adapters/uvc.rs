//! UVC 适配器（§4.1 B 类：畅言等纯 UVC 有线）。
//!
//! 复用 `UsbBackend`（cameras crate，Windows 走 Media Foundation）；
//! 适配器层只做「打分 + 组装」，采集细节全在 backend（R5 收敛）。

use super::{MatchScore, SourceAdapter};
use crate::video::config::VideoConfig;
use crate::video::registry::{AdapterKind, DeviceRecord};
use crate::video::types::{ProbeResult, VideoError};
use crate::video::{VideoSource, usb_backend};

pub struct UvcAdapter;

impl SourceAdapter for UvcAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Uvc
    }

    fn matches(&self, probe: &ProbeResult) -> MatchScore {
        // 发现应答特征（sn/MAC/控制端口）→ 那是 A 类的事
        if probe.sn.is_some() || probe.local_mac.is_some() || probe.com_port.is_some() {
            return 0;
        }
        // UVC 枚举来源（vid_pid = "uvc:<name>"）
        if probe.vid_pid.as_deref().unwrap_or("").starts_with("uvc:") {
            return 100;
        }
        // 有名字、无任何网络特征 → 疑似 UVC
        if probe.rtsp_url.is_none() && probe.name.is_some() {
            return 60;
        }
        0
    }

    fn build(
        &self,
        rec: &DeviceRecord,
        _cfg: &VideoConfig,
    ) -> Result<Box<dyn VideoSource>, VideoError> {
        // M0：设备名编码在 vid_pid = "uvc:<name>"（cameras 未暴露裸 vid/pid）。
        // M4 平台枚举精确化 vid:pid 后，此解析换成档案 `identity.vid_pid` 直读。
        let vid_pid = rec
            .profile
            .identity
            .vid_pid
            .as_deref()
            .and_then(|v| v.strip_prefix("uvc:"))
            .ok_or_else(|| VideoError::OpenFailed("UVC 档案缺少 uvc:<name> 身份".into()))?
            .to_string();

        let profile = rec.profile.overrides.preview_profile();
        // 一次持锁完成「枚举 + 打开」（两处 MF 操作必须互斥，且不可二次取锁自死锁）
        let backend = usb_backend::open_by_name(&vid_pid, profile)?;
        Ok(Box::new(backend))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoring_separates_uvc_from_discovery() {
        let uvc = ProbeResult::from_uvc("畅言展台");
        assert_eq!(UvcAdapter.matches(&uvc), 100);

        let discovery = ProbeResult {
            sn: Some("SC08X".into()),
            local_mac: Some("AA:BB".into()),
            ..Default::default()
        };
        assert_eq!(UvcAdapter.matches(&discovery), 0, "发现应答特征是 A 类");

        let bare_name = ProbeResult {
            name: Some("怪展台".into()),
            ..Default::default()
        };
        assert_eq!(UvcAdapter.matches(&bare_name), 60, "疑似 UVC 次级分");
    }
}
