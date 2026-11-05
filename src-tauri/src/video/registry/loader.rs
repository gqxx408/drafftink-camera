//! DeviceRegistry（设计文档 v0.3 §4.7 / §8.5 / 附录 I）。
//!
//! 内存台账 + `devices.d/*.toml` 持久层 + mtime 热加载（5s，NFR-4）
//! + 未知设备入册（三条铁律：未知不丢弃、先出帧后补控制、只重建受影响 source）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};

use super::profile::{
    AdapterKind, DeviceProfile, DeviceRecord, DeviceSummary,
    Overrides, RegistryEvent,
};
use super::store::{GlobalDefaults, RegistryStore};
use crate::video::types::{Capabilities, ProbeResult, VideoError};

/// 主相机策略（§4.9）。默认 `last_used`；自动切换仅在当前主相机离线时发生。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryStrategy {
    #[default]
    LastUsed,
    Priority,
    Manual,
}

/// 入册结果（附录 I `on_probe` 三分支）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// 命中且启用：已刷新地址/能力/在线态
    Known,
    /// 命中但禁用：静默跳过，不产生重连噪声（NFR-3）
    Disabled,
    /// 新草稿已生成：返回 identity_key，前端弹「发现新展台」（§4.8）
    DraftCreated(String),
    /// 无身份字段，无法建档（防御分支，正常流程不应出现）
    Skipped,
}

struct RegistryInner {
    records: BTreeMap<String, DeviceRecord>,
    global: GlobalDefaults,
    primary_key: Option<String>,
    primary_strategy: PrimaryStrategy,
    mtime_devices: Option<SystemTime>,
    mtime_school: Option<SystemTime>,
    mtime_defaults: Option<SystemTime>,
}

pub struct DeviceRegistry {
    store: RegistryStore,
    inner: Mutex<RegistryInner>,
    subscribers: Mutex<Vec<mpsc::Sender<RegistryEvent>>>,
}

impl DeviceRegistry {
    /// 构造并初始加载。加载失败**只降级不 panic**（NFR-6）：空台账照常启动。
    pub fn new(store: RegistryStore) -> Self {
        let reg = Self {
            store,
            inner: Mutex::new(RegistryInner {
                records: BTreeMap::new(),
                global: GlobalDefaults::default(),
                primary_key: None,
                primary_strategy: PrimaryStrategy::default(),
                mtime_devices: None,
                mtime_school: None,
                mtime_defaults: None,
            }),
            subscribers: Mutex::new(Vec::new()),
        };
        if let Err(e) = reg.load_all() {
            log::warn!("[registry] 初始加载失败，空台账启动（NFR-6）: {e}");
        }
        reg
    }

    /// 默认存储位置（§4.7：`%APPDATA%/XiVO/devices.d`；Linux 走 XDG）。
    pub fn default_store() -> RegistryStore {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(std::env::temp_dir)
            .join("XiVO");
        RegistryStore {
            devices_dir: base.join("devices.d"),
            school_file: Some(base.join("school.toml")),
            defaults_file: None, // 内置默认随资源分发，M2 接入 resources 路径
        }
    }

    // ── 加载与热加载 ──────────────────────────────────────────────────

    /// 全量加载（启动 / poll 变更后调用）。运行时字段（online/last_seen/addresses）
    /// 从旧记录保留——档案重载不等于设备离线。
    /// **身份以档案内容 `identity_key()` 为准**（文件名只是存储介质，写盘时会安全化改名）。
    pub fn load_all(&self) -> Result<(), VideoError> {
        let global = self.store.load_global_defaults()?;
        let files = self.store.load_device_files()?;
        let mut inner = self.inner.lock().unwrap();

        let old = std::mem::take(&mut inner.records);
        for (_stem, profile) in files {
            let Some(key) = profile.identity_key() else {
                log::warn!("[registry] 档案无身份字段，跳过加载");
                continue;
            };
            let prev = old.get(&key);
            if prev.is_some() {
                log::warn!("[registry] 同身份多份档案，后者覆盖: {key}");
            }
            inner.records.insert(
                key.clone(),
                DeviceRecord {
                    profile,
                    identity_key: key,
                    addresses: prev.map(|r| r.addresses.clone()).unwrap_or_default(),
                    last_seen: prev.and_then(|r| r.last_seen),
                    online: prev.map(|r| r.online).unwrap_or(false),
                    capabilities: prev.map(|r| r.capabilities.clone()).unwrap_or_default(),
                    draft: prev.map(|r| r.draft).unwrap_or(false),
                },
            );
        }

        inner.global = global;
        inner.mtime_devices = dir_mtime(&self.store.devices_dir);
        inner.mtime_school = file_mtime_opt(self.store.school_file.as_deref());
        inner.mtime_defaults = file_mtime_opt(self.store.defaults_file.as_deref());
        Ok(())
    }

    /// 热加载检查（每 5s 调一次，NFR-4：保存后 ≤5s 生效）。
    /// 目录 mtime 或两层默认文件变化才重载，diff 出事件。
    pub fn poll_changes(&self) -> Vec<RegistryEvent> {
        let changed = {
            let inner = self.inner.lock().unwrap();
            dir_mtime(&self.store.devices_dir) != inner.mtime_devices
                || file_mtime_opt(self.store.school_file.as_deref()) != inner.mtime_school
                || file_mtime_opt(self.store.defaults_file.as_deref()) != inner.mtime_defaults
        };
        if !changed {
            return Vec::new();
        }

        let before: BTreeMap<String, DeviceProfile> = {
            let inner = self.inner.lock().unwrap();
            inner
                .records
                .iter()
                .map(|(k, r)| (k.clone(), r.profile.clone()))
                .collect()
        };
        if let Err(e) = self.load_all() {
            log::warn!("[registry] 热加载失败，保持旧台账: {e}");
            return Vec::new();
        }

        let mut events = Vec::new();
        let inner = self.inner.lock().unwrap();
        for key in inner.records.keys() {
            if !before.contains_key(key) {
                events.push(RegistryEvent::Added(key.clone()));
            } else if before.get(key) != inner.records.get(key).map(|r| &r.profile) {
                events.push(RegistryEvent::Updated(key.clone()));
            }
        }
        for key in before.keys() {
            if !inner.records.contains_key(key) {
                events.push(RegistryEvent::Removed(key.clone()));
            }
        }
        drop(inner);
        for e in &events {
            self.emit(e.clone());
        }
        events
    }

    // ── 入册（附录 I）────────────────────────────────────────────────

    /// 探测结果入册。`suggested` 由调用方经 AdapterRegistry 打分得出（§4.6）。
    pub fn on_probe(&self, probe: &ProbeResult, suggested: AdapterKind) -> ProbeOutcome {
        let Some(key) = probe.identity_key() else {
            log::warn!("[registry] 探测结果无身份字段，无法入册: {probe:?}");
            return ProbeOutcome::Skipped;
        };
        let mut inner = self.inner.lock().unwrap();

        if let Some(rec) = inner.records.get_mut(&key) {
            if !rec.profile.enabled {
                return ProbeOutcome::Disabled; // 静默跳过（NFR-3）
            }
            // 命中：只刷运行时字段（IP 变化不产生第二条记录，§4.5）
            if let Some(ip) = probe.socket_addr() {
                if !rec.addresses.contains(&ip) {
                    rec.addresses.push(ip); // RNDIS 与热点地址并存
                }
            }
            rec.last_seen = Some(Instant::now());
            rec.online = true;
            let key2 = key.clone();
            drop(inner);
            self.emit(RegistryEvent::Updated(key2));
            return ProbeOutcome::Known;
        }

        // 未命中 → 草稿档案（§4.8 ②）：安全默认，先出帧后补控制
        let identity = probe.identity();
        let display_name = self.compose_draft_name(&inner.global, probe);
        let draft = DeviceProfile::draft_from(identity, suggested, display_name);
        if let Err(e) = self.store.write_profile(&key, &draft) {
            log::error!("[registry] 草稿档案写盘失败 {key}: {e}");
        }
        inner.records.insert(
            key.clone(),
            DeviceRecord {
                profile: draft,
                identity_key: key.clone(),
                addresses: probe.socket_addr().into_iter().collect(),
                last_seen: Some(Instant::now()),
                online: true,
                capabilities: Capabilities::default(),
                draft: true,
            },
        );
        drop(inner);
        self.emit(RegistryEvent::Added(key.clone()));
        log::info!("[registry] 发现未知设备，已生成草稿档案: {key}（等待老师确认命名）");
        ProbeOutcome::DraftCreated(key)
    }

    fn compose_draft_name(&self, global: &GlobalDefaults, probe: &ProbeResult) -> Option<String> {
        let base = probe.name.clone()?;
        Some(match &global.display_name_prefix {
            Some(prefix) => format!("{prefix}{base}"),
            None => base,
        })
    }

    // ── 台账 CRUD（§8.5 trait）────────────────────────────────────────

    pub fn get(&self, key: &str) -> Option<DeviceRecord> {
        self.inner.lock().unwrap().records.get(key).cloned()
    }

    /// 新增 / 更新档案（界面编辑保存）。identity 至少一项，否则拒绝。
    pub fn upsert(&self, profile: DeviceProfile) -> Result<String, VideoError> {
        let key = profile
            .identity_key()
            .ok_or(VideoError::Io("档案缺少身份字段（sn/MAC/vid:pid/命名至少一项）".into()))?;
        let existed = {
            let mut inner = self.inner.lock().unwrap();
            // 先提取旧记录的运行时字段，再插入（避免借用冲突）
            let runtime = inner
                .records
                .get(&key)
                .map(|r| (r.addresses.clone(), r.last_seen, r.online, r.capabilities.clone()));
            let existed = runtime.is_some();
            let (addresses, last_seen, online, capabilities) = runtime
                .unwrap_or_else(|| (Vec::new(), None, false, Capabilities::default()));
            inner.records.insert(
                key.clone(),
                DeviceRecord {
                    profile: profile.clone(),
                    identity_key: key.clone(),
                    addresses,
                    last_seen,
                    online,
                    capabilities,
                    draft: false, // 界面保存 = 老师已确认
                },
            );
            existed
        };
        self.store.write_profile(&key, &profile)?;
        self.emit(if existed {
            RegistryEvent::Updated(key.clone())
        } else {
            RegistryEvent::Added(key.clone())
        });
        Ok(key)
    }

    pub fn set_enabled(&self, key: &str, on: bool) -> Result<(), VideoError> {
        let mut profile = self.profile_of(key)?;
        profile.enabled = on;
        self.persist_and_notify(key, profile, RegistryEvent::Updated(key.into()))
    }

    pub fn remove(&self, key: &str) -> Result<(), VideoError> {
        self.store.remove_profile(key)?;
        let mut inner = self.inner.lock().unwrap();
        inner.records.remove(key);
        if inner.primary_key.as_deref() == Some(key) {
            inner.primary_key = None;
        }
        drop(inner);
        self.emit(RegistryEvent::Removed(key.into()));
        Ok(())
    }

    pub fn set_primary(&self, key: &str) -> Result<(), VideoError> {
        {
            let mut inner = self.inner.lock().unwrap();
            if !inner.records.contains_key(key) {
                return Err(VideoError::Io(format!("设备不在台账中: {key}")));
            }
            inner.primary_key = Some(key.to_string());
        }
        self.emit(RegistryEvent::PrimaryChanged(key.into()));
        Ok(())
    }

    pub fn primary_key(&self) -> Option<String> {
        self.inner.lock().unwrap().primary_key.clone()
    }

    pub fn set_strategy(&self, strategy: PrimaryStrategy) {
        self.inner.lock().unwrap().primary_strategy = strategy;
    }

    /// 实时台账视图（§8.5 `list()`：含在线/草稿/禁用/主相机标记）。
    pub fn list(&self) -> Vec<DeviceSummary> {
        let inner = self.inner.lock().unwrap();
        inner
            .records
            .values()
            .map(|r| DeviceSummary {
                identity_key: r.identity_key.clone(),
                display_name: r
                    .profile
                    .display_name
                    .clone()
                    .unwrap_or_else(|| r.identity_key.clone()),
                adapter: r.profile.adapter,
                school: r.profile.location.school.clone(),
                room: r.profile.location.room.clone(),
                online: r.online,
                draft: r.draft,
                enabled: r.profile.enabled,
                ignored: r.profile.ignored,
                priority: r.profile.priority,
                is_primary: inner.primary_key.as_deref() == Some(r.identity_key.as_str()),
                last_seen_ago_ms: r
                    .last_seen
                    .map(|t| Instant::now().duration_since(t).as_millis()),
            })
            .collect()
    }

    /// 生效档案：全局默认（defaults ← school）← 设备档案覆盖（§4.7 字段级）。
    /// adapter 构建时必须经此取参数，不得直读 `record.profile`。
    pub fn effective_profile(&self, key: &str) -> Option<DeviceProfile> {
        let inner = self.inner.lock().unwrap();
        let rec = inner.records.get(key)?;
        let mut eff = rec.profile.clone();

        let mut base = Overrides {
            use_tcp: inner.global.use_tcp,
            rtsp_path: inner.global.rtsp_path.clone(),
            preview_width: inner.global.preview_width,
            preview_height: inner.global.preview_height,
            preview_fps: inner.global.preview_fps,
            ..Overrides::default()
        };
        base.merge_from(&eff.overrides); // 设备档案覆盖全局默认
        eff.overrides = base;

        // 草稿未命名 → 前缀 + 键兜底，老师看得懂
        if eff.display_name.is_none() {
            eff.display_name = Some(
                inner
                    .global
                    .display_name_prefix
                    .clone()
                    .unwrap_or_default()
                    + key,
            );
        }
        Some(eff)
    }

    pub fn export(&self, path: &Path) -> Result<usize, VideoError> {
        self.store.export_all(path)
    }

    pub fn import(&self, path: &Path) -> Result<usize, VideoError> {
        let n = self.store.import_file(path)?;
        self.load_all()?;
        Ok(n)
    }

    /// 订阅台账事件（文档 §8.5 写 tokio broadcast；M0 用 std mpsc，
    /// M2 Discovery 接入 tokio 运行时后按需统一）。
    pub fn subscribe(&self) -> mpsc::Receiver<RegistryEvent> {
        let (tx, rx) = mpsc::channel();
        self.subscribers.lock().unwrap().push(tx);
        rx
    }

    // ── 内部 ──────────────────────────────────────────────────────────

    fn profile_of(&self, key: &str) -> Result<DeviceProfile, VideoError> {
        self.inner
            .lock()
            .unwrap()
            .records
            .get(key)
            .map(|r| r.profile.clone())
            .ok_or_else(|| VideoError::Io(format!("设备不在台账中: {key}")))
    }

    fn persist_and_notify(
        &self,
        key: &str,
        profile: DeviceProfile,
        event: RegistryEvent,
    ) -> Result<(), VideoError> {
        self.store.write_profile(key, &profile)?;
        if let Some(rec) = self.inner.lock().unwrap().records.get_mut(key) {
            rec.profile = profile;
        }
        self.emit(event);
        Ok(())
    }

    fn emit(&self, event: RegistryEvent) {
        let mut subs = self.subscribers.lock().unwrap();
        subs.retain(|tx| tx.send(event.clone()).is_ok());
    }
}

fn dir_mtime(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

fn file_mtime_opt(path: Option<&Path>) -> Option<SystemTime> {
    path.and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::registry::profile::Identity;
    use crate::video::registry::store::RegistryStore;

    fn tmp_registry(name: &str) -> (DeviceRegistry, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("xivo-reg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = DeviceRegistry::new(RegistryStore::new(dir.clone()));
        (reg, dir)
    }

    fn uvc_probe(name: &str) -> ProbeResult {
        ProbeResult::from_uvc(name)
    }

    #[test]
    fn unknown_probe_creates_draft_then_known() {
        let (reg, dir) = tmp_registry("draft");
        let probe = uvc_probe("畅言展台");

        // 第一次：未知 → 草稿（未知不丢弃）
        let out = reg.on_probe(&probe, AdapterKind::Uvc);
        let ProbeOutcome::DraftCreated(key) = out else {
            panic!("必须是 DraftCreated");
        };
        assert!(key.starts_with("vp:uvc:"), "M0 用 uvc:<name> 作稳定键");
        let rec = reg.get(&key).unwrap();
        assert!(rec.draft, "草稿态待老师确认");
        assert!(rec.online);

        // 草稿已落盘
        assert!(dir.join(format!("{}.toml", crate::video::registry::store::safe_filename(&key))).exists());

        // 第二次：命中 → Known，不重复建档
        assert_eq!(reg.on_probe(&probe, AdapterKind::Uvc), ProbeOutcome::Known);
        assert_eq!(reg.list().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_probe_is_silent() {
        let (reg, dir) = tmp_registry("disabled");
        let probe = uvc_probe("报废展台");
        let ProbeOutcome::DraftCreated(key) = reg.on_probe(&probe, AdapterKind::Uvc) else {
            panic!()
        };
        reg.set_enabled(&key, false).unwrap();
        assert_eq!(reg.on_probe(&probe, AdapterKind::Uvc), ProbeOutcome::Disabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_profile_merges_global_then_device() {
        let (reg, dir) = tmp_registry("eff");
        {
            let mut inner = reg.inner.lock().unwrap();
            inner.global.use_tcp = Some(true);
            inner.global.preview_fps = Some(10);
        }
        let mut profile = DeviceProfile::draft_from(
            Identity { sn: Some("S1".into()), ..Default::default() },
            AdapterKind::PrivateProtocol,
            None,
        );
        profile.overrides.preview_fps = Some(20); // 设备覆盖全局
        let key = reg.upsert(profile).unwrap();

        let eff = reg.effective_profile(&key).unwrap();
        assert_eq!(eff.overrides.use_tcp, Some(true), "全局默认透传");
        assert_eq!(eff.overrides.preview_fps, Some(20), "设备覆盖全局");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_requires_identity_and_confirms_draft() {
        let (reg, dir) = tmp_registry("upsert");
        let bad = DeviceProfile::default(); // 无任何身份
        assert!(reg.upsert(bad).is_err());

        let probe = uvc_probe("新展台");
        let ProbeOutcome::DraftCreated(key) = reg.on_probe(&probe, AdapterKind::Uvc) else {
            panic!()
        };
        let mut profile = reg.get(&key).unwrap().profile;
        profile.display_name = Some("初三(2)班展台".into());
        reg.upsert(profile).unwrap();
        assert!(!reg.get(&key).unwrap().draft, "界面保存即确认草稿");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_clears_primary() {
        let (reg, dir) = tmp_registry("rm");
        let probe = uvc_probe("X");
        let ProbeOutcome::DraftCreated(key) = reg.on_probe(&probe, AdapterKind::Uvc) else {
            panic!()
        };
        reg.set_primary(&key).unwrap();
        assert!(reg.list().iter().any(|s| s.is_primary));
        reg.remove(&key).unwrap();
        assert!(reg.primary_key().is_none(), "删除主相机必须清空标记");
        assert!(reg.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
