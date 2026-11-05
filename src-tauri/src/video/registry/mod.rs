//! 设备台账（v0.3 §4）：档案模型、持久层、热加载、入册。
//!
//! - `profile`：DeviceProfile / DeviceRecord / identity_key / 合并
//! - `store`：devices.d/*.toml 读写 + 三层默认 + 导入导出
//! - `loader`：DeviceRegistry（内存台账 + on_probe + poll_changes）
//! - `migrate`：schema_version 迁移

pub mod loader;
pub mod migrate;
pub mod profile;
pub mod store;

pub use loader::{DeviceRegistry, PrimaryStrategy, ProbeOutcome};
pub use profile::{identity_key_of, AdapterKind, DeviceProfile, DeviceRecord, DeviceSummary, Identity};
