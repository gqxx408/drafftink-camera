//! DeviceFactory（设计文档 §4.6 / §5 B4）。
//!
//! 只做「取候选 → 按 `matches` 打分排序 → `build`」，
//! **不写 `if 希沃 … else if 畅言 …`**——设备知识全在适配器与档案里（D4）。

use super::adapters::AdapterRegistry;
use super::config::VideoConfig;
use super::registry::{DeviceRecord, DeviceRegistry, ProbeOutcome};
use super::types::{ProbeResult, VideoError};
use super::VideoSource;

pub struct DeviceFactory<'a> {
    registry: &'a DeviceRegistry,
    adapters: &'a AdapterRegistry,
}

impl<'a> DeviceFactory<'a> {
    pub fn new(registry: &'a DeviceRegistry, adapters: &'a AdapterRegistry) -> Self {
        Self { registry, adapters }
    }

    /// 探测 → 入册 → 构帧。未知设备首次探测会落草稿档案并**立即出帧**
    /// （§4.8 铁律：先出帧后补控制）；禁用设备静默拒绝（NFR-3）。
    pub fn onboard_and_build(
        &self,
        probe: &ProbeResult,
        cfg: &VideoConfig,
    ) -> Result<Box<dyn VideoSource>, VideoError> {
        let Some(key) = probe.identity_key() else {
            return Err(VideoError::NoDevice);
        };

        // 档案显式 adapter 优先于打分（现场最清楚，§4.6）
        let hint = self.registry.get(&key).and_then(|r| r.profile.adapter);
        let Some(adapter) = self.adapters.best_for(probe, hint) else {
            log::info!("[factory] 无适配器愿意接手 {}: 三个后端均打 0 分", key);
            return Err(VideoError::NoDevice);
        };

        let outcome = self.registry.on_probe(probe, adapter.kind());
        if outcome == ProbeOutcome::Disabled {
            return Err(VideoError::NoDevice); // 不重连、不提醒（NFR-3）
        }

        // 生效档案（全局默认 ← 档案覆盖）→ 供 build
        let profile = self
            .registry
            .effective_profile(&key)
            .ok_or(VideoError::NoDevice)?;
        let rec = self.registry.get(&key).ok_or(VideoError::NoDevice)?;
        let rec = DeviceRecord { profile, ..rec };
        adapter.build(&rec, cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::adapters::uvc::UvcAdapter;
    use crate::video::registry::store::RegistryStore;

    #[test]
    fn factory_routes_uvc_and_rejects_disabled() {
        let dir = std::env::temp_dir().join(format!("xivo-fac-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let registry = DeviceRegistry::new(RegistryStore::new(dir.clone()));
        let mut adapters = AdapterRegistry::with_builtins();
        adapters.register(Box::new(UvcAdapter));
        let factory = DeviceFactory::new(&registry, &adapters);
        let cfg = VideoConfig::default();
        let probe = ProbeResult::from_uvc("畅言展台");

        // 入册 + 草稿出帧：UVC 适配器真实构建（无设备时 Err 而非 panic）
        let result = factory.onboard_and_build(&probe, &cfg);
        // 本机无该设备 → build 内部枚举失败；但台账已入册
        assert!(result.is_err(), "无真机时应返回 Err");
        let key = probe.identity_key().unwrap();
        assert!(registry.get(&key).is_some(), "未知不丢弃：即使构建失败也已入册");

        // 禁用后拒绝构建
        registry.set_enabled(&key, false).unwrap();
        assert!(matches!(
            factory.onboard_and_build(&probe, &cfg),
            Err(VideoError::NoDevice)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
