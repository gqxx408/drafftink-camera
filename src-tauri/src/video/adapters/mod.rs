//! SourceAdapter 注册表（设计文档 v0.3 §4.6 / §8.5）。
//!
//! 新协议 / 新型号 = 加一个适配器 + 一份档案，`factory.rs` 零改动（D4）。
//! 档案里显式 `adapter` 优先于自动打分——现场最清楚那台怪展台该走哪条路。

pub mod generic_rtsp;
pub mod private_protocol;
pub mod uvc;

use super::VideoSource;
use super::config::VideoConfig;
use super::registry::{AdapterKind, DeviceRecord};
use super::types::{ProbeResult, VideoError};

/// 打分（§4.6）：0 = 不匹配，100 = 确定。
pub type MatchScore = u8;

/// 一个适配器 = 一种「怎么把设备变成帧」的完整知识。
pub trait SourceAdapter: Send + Sync {
    fn kind(&self) -> AdapterKind;

    /// 对探测结果打分；档案显式指定时跳过打分。
    fn matches(&self, probe: &ProbeResult) -> MatchScore;

    /// 构建VideoSource（只管出帧；控制走 DocCamera，生命周期独立，§1.2）。
    /// 档案覆盖参数从 `rec.profile.overrides` 取，全局默认已由
    /// `DeviceRegistry::effective_profile` 合并——构建前先取生效档案。
    fn build(
        &self,
        rec: &DeviceRecord,
        cfg: &VideoConfig,
    ) -> Result<Box<dyn VideoSource>, VideoError>;
}

/// 注册表：启动时注册内置三个，未来 D/E/F 类运行时再注册。
pub struct AdapterRegistry {
    adapters: Vec<Box<dyn SourceAdapter>>,
}

impl AdapterRegistry {
    /// 内置三适配器（§4.6）。
    pub fn with_builtins() -> Self {
        Self {
            adapters: vec![
                Box::new(super::adapters::private_protocol::PrivateProtocolAdapter),
                Box::new(super::adapters::uvc::UvcAdapter),
                Box::new(super::adapters::generic_rtsp::GenericRtspAdapter),
            ],
        }
    }

    pub fn register(&mut self, a: Box<dyn SourceAdapter>) {
        self.adapters.push(a);
    }

    /// 选适配器：档案显式 `adapter` 优先；否则最高分（平分时先注册者优先）。
    pub fn best_for(
        &self,
        probe: &ProbeResult,
        hint: Option<AdapterKind>,
    ) -> Option<&dyn SourceAdapter> {
        if let Some(kind) = hint {
            return self
                .adapters
                .iter()
                .find(|a| a.kind() == kind)
                .map(|b| &**b);
        }
        self.adapters
            .iter()
            .map(|a| (a.matches(probe), a))
            .filter(|(s, _)| *s > 0)
            .max_by_key(|(s, _)| *s)
            .map(|(_, a)| &**a)
    }
}
