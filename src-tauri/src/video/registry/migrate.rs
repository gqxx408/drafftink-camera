//! `schema_version` 迁移（§4.7 / §21 R14）。
//!
//! 当前仅 v1；未来 v2 出现时：逐版 `v1 → v2 → …` 迁移，
//! 未知字段忽略（前向兼容固件升级后的新增字段），缺失走默认。

use super::profile::{DeviceProfile, SCHEMA_VERSION};
use crate::video::types::VideoError;

/// 迁移到当前版本。M0：v1 = 恒等；结构变化时在此逐版补齐。
pub fn migrate(mut profile: DeviceProfile) -> Result<DeviceProfile, VideoError> {
    // 未来示例：
    // if profile.schema_version < 2 { profile = v1_to_v2(profile)?; }
    profile.schema_version = SCHEMA_VERSION;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_is_identity_for_v1() {
        let p = DeviceProfile::default();
        let m = migrate(p.clone()).unwrap();
        assert_eq!(m.schema_version, SCHEMA_VERSION);
        assert_eq!(m.identity.sn, p.identity.sn);
    }
}
