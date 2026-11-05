//! `devices.d/*.toml` 文件存取 + 三层加载 + 导入导出（§4.7 / 附录 H）。
//!
//! 三层：内置 defaults（只读）→ 学校包 school.toml（统一下发）
//!       → 本机档案 devices.d/*.toml（界面可写）。
//! 同一 identity_key 字段级合并，后者覆盖前者。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::migrate::migrate;
use super::profile::{DeviceProfile, SCHEMA_VERSION};
use crate::video::types::VideoError;

pub struct RegistryStore {
    /// 本机档案目录（界面可写层）
    pub devices_dir: PathBuf,
    /// 学校级覆盖（可不存在）
    pub school_file: Option<PathBuf>,
    /// 内置默认（可不存在）
    pub defaults_file: Option<PathBuf>,
}

/// 全局默认层（附录 H.4 `[school_defaults]` 段）：内置 defaults.toml ← school.toml。
/// 不是逐台设备档案——为所有档案提供「缺失字段的安全默认」。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_tcp: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtsp_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_fps: Option<u32>,
    /// 新入册设备显示名前缀（如 "光启-"）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name_prefix: Option<String>,
}

/// defaults.toml / school.toml 的文件结构：`[school_defaults]` 段。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DefaultsFile {
    #[serde(default)]
    pub school_defaults: GlobalDefaults,
}

impl GlobalDefaults {
    pub fn merge_from(&mut self, other: &GlobalDefaults) {
        if other.use_tcp.is_some() { self.use_tcp = other.use_tcp; }
        if other.rtsp_path.is_some() { self.rtsp_path = other.rtsp_path.clone(); }
        if other.preview_width.is_some() { self.preview_width = other.preview_width; }
        if other.preview_height.is_some() { self.preview_height = other.preview_height; }
        if other.preview_fps.is_some() { self.preview_fps = other.preview_fps; }
        if other.display_name_prefix.is_some() { self.display_name_prefix = other.display_name_prefix.clone(); }
    }
}

/// identity_key → Windows 合法文件名（`:` 非法；mac 地址冒号同被替换）。
/// 键由固定前缀生成，替换不引入碰撞；M0 接受此近似。
pub(crate) fn safe_filename(key: &str) -> String {
    key.chars()
        .map(|c| match c {
            ':' => '-',
            '<' | '>' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect()
}

impl RegistryStore {
    pub fn new(devices_dir: PathBuf) -> Self {
        Self {
            devices_dir,
            school_file: None,
            defaults_file: None,
        }
    }

    /// 读全局默认层：defaults.toml（内置，只读）← school.toml（学校覆盖）。
    pub fn load_global_defaults(&self) -> Result<GlobalDefaults, VideoError> {
        let mut merged = GlobalDefaults::default();
        if let Some(f) = &self.defaults_file
            && f.exists()
        {
            let text = std::fs::read_to_string(f)
                .map_err(|e| VideoError::Io(format!("读默认配置失败: {e}")))?;
            let file: DefaultsFile = toml::from_str(&text)
                .map_err(|e| VideoError::Io(format!("解析默认配置失败 {}: {e}", f.display())))?;
            merged.merge_from(&file.school_defaults);
        }
        if let Some(f) = &self.school_file
            && f.exists()
        {
            let text = std::fs::read_to_string(f)
                .map_err(|e| VideoError::Io(format!("读学校配置失败: {e}")))?;
            let file: DefaultsFile = toml::from_str(&text)
                .map_err(|e| VideoError::Io(format!("解析学校配置失败 {}: {e}", f.display())))?;
            merged.merge_from(&file.school_defaults);
        }
        Ok(merged)
    }

    /// 读取单份 TOML；损坏 → Err（由调用方决定降级，NFR-6 不 panic）。
    pub fn read_profile(path: &Path) -> Result<DeviceProfile, VideoError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| VideoError::Io(format!("读取档案失败 {}: {e}", path.display())))?;
        let raw: DeviceProfile = toml::from_str(&text)
            .map_err(|e| VideoError::Io(format!("解析档案失败 {}: {e}", path.display())))?;
        migrate(raw)
    }

    /// 写单份档案（原子写：临时文件 + rename，防半写损坏）。
    pub fn write_profile(&self, key: &str, profile: &DeviceProfile) -> Result<PathBuf, VideoError> {
        let dir = &self.devices_dir;
        std::fs::create_dir_all(dir).map_err(|e| VideoError::Io(e.to_string()))?;
        let fname = safe_filename(key);
        let path = dir.join(format!("{fname}.toml"));
        let text = toml::to_string_pretty(profile)
            .map_err(|e| VideoError::Io(format!("序列化档案失败: {e}")))?;
        let tmp = dir.join(format!("{fname}.toml.tmp"));
        std::fs::write(&tmp, text).map_err(|e| VideoError::Io(e.to_string()))?;
        std::fs::rename(&tmp, &path).map_err(|e| VideoError::Io(e.to_string()))?;
        Ok(path)
    }

    pub fn remove_profile(&self, key: &str) -> Result<(), VideoError> {
        let path = self.devices_dir.join(format!("{}.toml", safe_filename(key)));
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| VideoError::Io(format!("删除档案失败 {}: {e}", path.display())))?;
        }
        Ok(())
    }

    /// 列出 devices.d 下全部档案（key = 文件名去 .toml）。
    /// 单个文件损坏：记日志、跳过、继续（NFR-6）。
    pub fn load_device_files(&self) -> Result<BTreeMap<String, DeviceProfile>, VideoError> {
        let mut map = BTreeMap::new();
        if !self.devices_dir.exists() {
            return Ok(map);
        }
        let entries = std::fs::read_dir(&self.devices_dir)
            .map_err(|e| VideoError::Io(format!("读档案目录失败: {e}")))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let Some(key) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            match Self::read_profile(&path) {
                Ok(p) => {
                    map.insert(key.to_string(), p);
                }
                Err(e) => {
                    log::warn!("[registry] 档案损坏已跳过 {}: {e}", path.display());
                }
            }
        }
        Ok(map)
    }

    /// 导出全部本机档案到目标文件（单个合并 TOML，NFR-5 跨校复制）。
    pub fn export_all(&self, dest: &Path) -> Result<usize, VideoError> {
        let devices = self.load_device_files()?;
        let mut out = String::from(
            "# XiVO 设备台账导出（字段级合并回 devices.d/；不含运行时实测数据）\n\
             # 由 Drafftink Whiteboard 生成，可直接拷贝到另一台机器的 devices.d/ 导入\n\n",
        );
        let count = devices.len();
        for (key, p) in &devices {
            let text = toml::to_string_pretty(p)
                .map_err(|e| VideoError::Io(e.to_string()))?;
            out.push_str(&format!("# ── 档案: {key}\n"));
            out.push_str(&text);
            out.push_str("\n\n");
        }
        std::fs::write(dest, out).map_err(|e| VideoError::Io(e.to_string()))?;
        Ok(count)
    }

    /// 导入：逐档案字段级合并进 devices.d（返回导入条数）。
    pub fn import_file(&self, src: &Path) -> Result<usize, VideoError> {
        let text = std::fs::read_to_string(src)
            .map_err(|e| VideoError::Io(format!("读取导入文件失败: {e}")))?;
        // 支持单档案或 §H.4 式多档案拼接：按 [identity] 块切分代价高，
        // M0 约定导出格式 = 每台一个文件拼接且以注释分隔；
        // 解析策略：整文按 "# ── 档案:" 切块，逐块解析。
        let mut count = 0usize;
        for chunk in split_export(&text) {
            let profile: DeviceProfile = match toml::from_str(&chunk) {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("[registry] 导入块解析失败，跳过: {e}");
                    continue;
                }
            };
            let profile = migrate(profile)?;
            let Some(key) = profile.identity_key() else {
                log::warn!("[registry] 导入块无身份字段，跳过");
                continue;
            };
            let existing = self.load_device_files()?.remove(&key);
            let mut merged = existing.unwrap_or_default();
            merged.merge_from(&profile);
            merged.schema_version = SCHEMA_VERSION;
            self.write_profile(&key, &merged)?;
            count += 1;
        }
        Ok(count)
    }
}

pub const DEFAULTS_KEY: &str = "__defaults__";
pub const SCHOOL_KEY: &str = "__school__";

/// 导出文件中的档案分隔注释头。
pub const EXPORT_MARKER: &str = "# ── 档案:";

/// 按导出注释头切块（无块分隔 = 单档案整文）。
fn split_export(text: &str) -> Vec<String> {
    if !text.contains(EXPORT_MARKER) {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut seen_marker = false;
    for line in text.lines() {
        if line.starts_with(EXPORT_MARKER) {
            if seen_marker && !current.trim().is_empty() {
                chunks.push(std::mem::take(&mut current));
            }
            seen_marker = true;
            continue;
        }
        current.push_str(line);
        current.push('\n');
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::registry::profile::{AdapterKind, DeviceProfile, Identity};

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("xivo-reg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn write_read_roundtrip_and_atomic() {
        let dir = tmpdir("rw");
        let store = RegistryStore::new(dir.clone());
        let p = DeviceProfile::draft_from(
            Identity { sn: Some("SC08X".into()), ..Default::default() },
            AdapterKind::PrivateProtocol,
            Some("测试展台".into()),
        );
        let key = p.identity_key().unwrap();
        let path = store.write_profile(&key, &p).unwrap();
        assert!(path.exists());
        assert!(dir.join(format!("{key}.toml.tmp")).exists() == false, "临时文件已 rename");
        let back = RegistryStore::read_profile(&path).unwrap();
        assert_eq!(back.display_name.as_deref(), Some("测试展台"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_import_roundtrip_preserves_fields() {
        let src_dir = tmpdir("exp-src");
        let dst_dir = tmpdir("exp-dst");
        let store = RegistryStore::new(src_dir.clone());
        let p = DeviceProfile {
            identity: Identity { sn: Some("SC08Y".into()), ..Default::default() },
            display_name: Some("市四-展台".into()),
            priority: 20,
            ..Default::default()
        };
        let key = p.identity_key().unwrap();
        store.write_profile(&key, &p).unwrap();

        let export_file = tmpdir("exp-file").join("profiles.toml");
        assert_eq!(store.export_all(&export_file).unwrap(), 1);

        let dst_store = RegistryStore::new(dst_dir.clone());
        assert_eq!(dst_store.import_file(&export_file).unwrap(), 1);
        let imported = dst_store.load_device_files().unwrap();
        let rec = imported
            .values()
            .find(|p| p.identity_key().as_deref() == Some(key.as_str()))
            .expect("导入后必须存在（身份以档案内容为准）");
        assert_eq!(rec.display_name.as_deref(), Some("市四-展台"));
        assert_eq!(rec.priority, 20);
        assert_eq!(rec.identity.sn.as_deref(), Some("SC08Y"));

        for d in [src_dir, dst_dir, export_file.parent().unwrap().to_path_buf()] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn corrupted_file_is_skipped_not_fatal() {
        let dir = tmpdir("corrupt");
        std::fs::write(dir.join("bad.toml"), "this is [not valid toml ===").unwrap();
        let store = RegistryStore::new(dir.clone());
        let map = store.load_device_files().unwrap();
        assert!(map.is_empty(), "损坏档案跳过，不阻断启动（NFR-6）");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
