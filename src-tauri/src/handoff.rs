//! 展台拍照 → drn 无限画布的本地交接。
//!
//! 本模块写两份文件到白名单 handoff 目录：
//!   - `<ticket>.jpg`   图片字节
//!   - `<ticket>.json`  manifest（CaptureRef 的 wire 等价结构）
//!
//! 然后返回 deep link `drafftink://notes/import?ticket=<ticket>`。
//!
//! 契约真源在 `drafftink-contracts/src/capture.rs`。本 crate 为 GPL-3.0，
//! 不直接链接 AGPL-3.0 的 contracts crate，只按 wire 格式手写等价结构。
//!
//! 安全约束：ticket 是 UUID v4；图片文件名由 ticket 派生，不含路径分隔符；
//! manifest 与图片都写在 app_data/drafftink-handoff 下，不接受前端传入路径。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::HardwareError;

const HANDOFF_VERSION: u32 = 1;
const MAX_HANDOFF_BYTES: usize = 8 * 1024 * 1024;
const HANDOFF_DIR: &str = "drafftink-handoff";

/// 跨应用共享的 handoff 根目录。两个 Tauri app 的 app_data_dir 按 identifier
/// 分隔（org.drafftink.whiteboard vs com.drn.notes），因此必须用固定公共路径。
/// Windows: %LOCALAPPDATA%/drafftink-handoff；Linux: ~/.local/share/drafftink-handoff。
pub fn shared_handoff_dir() -> Result<PathBuf, HardwareError> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| HardwareError::Io("LOCALAPPDATA 未设置".into()))?;
    #[cfg(target_os = "linux")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".local/share"))
        .ok_or_else(|| HardwareError::Io("HOME 未设置".into()))?;
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let base = std::env::temp_dir();

    Ok(base.join(HANDOFF_DIR))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSource {
    DocCamera,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRef {
    pub version: u32,
    pub handoff_id: String,
    pub source: CaptureSource,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub sha256_hex: String,
    pub image_file: String,
    pub captured_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffResult {
    pub ticket: String,
    pub manifest_path: String,
    pub image_path: String,
    pub deep_link: String,
    pub bytes: usize,
    pub sha256_hex: String,
}

/// 拍照并交接给 drn：复用 video-engine 的统一几何变换，写 handoff 包，拉起深链。
#[tauri::command]
pub fn video_capture_handoff(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::state::AppState>,
) -> Result<HandoffResult, HardwareError> {
    use crate::capture::geometry::CaptureTransform;
    use tauri::Manager;

    let base = app
        .path()
        .app_data_dir()
        .map(|d| d.join("video"))
        .map_err(|e| HardwareError::Io(format!("无法定位应用数据目录: {e}")))?;
    let transform = CaptureTransform {
        mirror: state.geometry.mirror(),
        rotate_deg: state.geometry.rotate_deg(),
        perspective_inv: state.geometry.perspective_inv(),
        denoise_strength: state.geometry.denoise_strength(),
    };
    let info = state
        .video
        .capture(&base, &transform)
        .map_err(|e| HardwareError::Io(format!("拍照失败: {e}")))?;
    let result = write_handoff(&info.jpeg, info.width, info.height, "image/jpeg")?;
    open_deep_link(&result.deep_link)?;
    log::info!("[handoff] ticket={} -> {}", result.ticket, result.deep_link);
    Ok(result)
}

/// 用系统默认处理器打开深链。不引入额外 Tauri 插件。
fn open_deep_link(url: &str) -> Result<(), HardwareError> {
    #[cfg(target_os = "windows")]
    let result = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .map(|_| ());
    #[cfg(target_os = "linux")]
    let result = std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ());
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let result = {
        log::warn!("[handoff] 当前平台未实现深链拉起，请手动打开: {url}");
        Ok(())
    };

    result.map_err(|e| HardwareError::Io(format!("拉起 drn 失败: {e}")))
}

/// 写入 handoff 包。调用方传入已应用几何变换的 JPEG 字节。
pub fn write_handoff(
    jpeg: &[u8],
    width: u32,
    height: u32,
    mime: &str,
) -> Result<HandoffResult, HardwareError> {
    if jpeg.is_empty() || jpeg.len() > MAX_HANDOFF_BYTES {
        return Err(HardwareError::BadArgument("handoff 图片大小超限".into()));
    }
    if width == 0 || height == 0 {
        return Err(HardwareError::BadArgument("handoff 图片尺寸非法".into()));
    }
    if !matches!(mime, "image/jpeg" | "image/png" | "image/webp") {
        return Err(HardwareError::BadArgument("handoff mime 不支持".into()));
    }

    let dir = shared_handoff_dir()?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| HardwareError::Io(format!("创建 handoff 目录失败: {e}")))?;

    let ticket = uuid::Uuid::new_v4().to_string();
    let image_file = format!("{ticket}.jpg");
    let image_path = dir.join(&image_file);
    let manifest_path = dir.join(format!("{ticket}.json"));

    std::fs::write(&image_path, jpeg)
        .map_err(|e| HardwareError::Io(format!("写 handoff 图片失败: {e}")))?;

    let digest = Sha256::digest(jpeg);
    let sha256_hex = hex::encode(digest);
    let manifest = CaptureRef {
        version: HANDOFF_VERSION,
        handoff_id: ticket.clone(),
        source: CaptureSource::DocCamera,
        mime: mime.to_owned(),
        width,
        height,
        bytes: jpeg.len(),
        sha256_hex: sha256_hex.clone(),
        image_file: image_file.clone(),
        captured_at: chrono_ts(),
    };
    let json = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| HardwareError::Io(format!("序列化 manifest 失败: {e}")))?;
    std::fs::write(&manifest_path, json)
        .map_err(|e| HardwareError::Io(format!("写 manifest 失败: {e}")))?;

    Ok(HandoffResult {
        ticket: ticket.clone(),
        manifest_path: manifest_path.display().to_string(),
        image_path: image_path.display().to_string(),
        deep_link: format!("drafftink://notes/import?ticket={ticket}"),
        bytes: jpeg.len(),
        sha256_hex,
    })
}

fn chrono_ts() -> String {
    // 不引 chrono：用系统时间格式化成 RFC3339 UTC 的简化形式（秒精度）。
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant 的 civil_from_days：仅用于生成 manifest 时间戳。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_793), (2026, 12, 6));
    }

    #[test]
    fn handoff_dir_name_is_fixed() {
        assert_eq!(HANDOFF_DIR, "drafftink-handoff");
    }
}
