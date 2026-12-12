//! 帧生成器（文档 §3 `VideoSource` 的落地）：无硬件也能驱动整条渲染链路。
//!
//! - `TestPattern`：8 竖条彩条 + 随 seq 移动的灰色方块（证明"帧在动"）
//! - `MockFrame`：随 seq 流动的对角渐变，验证编码/传输开销
//! - `Image`：磁盘图片（试卷/课件），启动时缩放到位、逐帧克隆

use std::path::{Path, PathBuf};

use crate::capture::VideoSource;
use crate::error::HardwareError;

/// 与 `hw/mock.rs` 假帧同一调色板：8 竖条。
pub(crate) const PALETTE: [[u8; 3]; 8] = [
    [255, 255, 255],
    [255, 255, 0],
    [0, 255, 255],
    [0, 255, 0],
    [255, 0, 255],
    [255, 0, 0],
    [0, 0, 255],
    [0, 0, 0],
];

/// 一帧 RGB888 图像：预览与拍照共用的最小数据单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbFrame {
    pub width: u32,
    pub height: u32,
    /// RGB888 packed，`len() == width * height * 3`
    pub data: Vec<u8>,
    /// 递增帧号
    pub seq: u64,
    /// 相对预览启动的毫秒时间戳
    pub ts_ms: u64,
}

impl RgbFrame {
    /// 构造并校验数据长度。
    pub fn new(
        width: u32,
        height: u32,
        data: Vec<u8>,
        seq: u64,
        ts_ms: u64,
    ) -> Result<Self, HardwareError> {
        let expect = (width as usize) * (height as usize) * 3;
        if data.len() != expect {
            return Err(HardwareError::BadArgument(format!(
                "RGB 数据长度不符：期望 {expect}，实际 {}",
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            data,
            seq,
            ts_ms,
        })
    }

    /// 纯色底图
    fn solid(width: u32, height: u32, rgb: [u8; 3], seq: u64, ts_ms: u64) -> Self {
        let mut data = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for _ in 0..(width as usize) * (height as usize) {
            data.extend_from_slice(&rgb);
        }
        Self {
            width,
            height,
            data,
            seq,
            ts_ms,
        }
    }

    fn put(&mut self, x: u32, y: u32, rgb: [u8; 3]) {
        let i = ((y * self.width + x) as usize) * 3;
        self.data[i..i + 3].copy_from_slice(&rgb);
    }
}

/// 预览帧来源（与 IPC 的 `VideoSource` 解耦：UVC 真管线 Phase 3 才接入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameSource {
    TestPattern,
    MockFrame,
    Image { path: PathBuf },
}

impl FrameSource {
    /// `VideoSource` -> 内部帧源。UVC 尚无真实取流后端，降级彩条并打日志。
    pub fn from_video_source(vs: &VideoSource) -> Self {
        match vs {
            VideoSource::Uvc { device } => {
                log::warn!("UVC 源（{device}）尚未接入真实管线（Phase 3），预览降级为彩条");
                Self::TestPattern
            }
            VideoSource::TestPattern => Self::TestPattern,
            VideoSource::Image { path } => Self::Image {
                path: PathBuf::from(path),
            },
            VideoSource::MockFrame => Self::MockFrame,
        }
    }
}

/// 帧生成器：持有预载缓存（Image 源），`generate` 确定性产帧（可单测）。
#[derive(Debug)]
pub struct FrameGenerator {
    source: FrameSource,
    width: u32,
    height: u32,
    image_cache: Option<RgbFrame>,
}

impl FrameGenerator {
    pub fn new(source: FrameSource, width: u32, height: u32) -> Result<Self, HardwareError> {
        let image_cache = match &source {
            FrameSource::Image { path } => Some(load_image_fitted(path, width, height)?),
            _ => None,
        };
        Ok(Self {
            source,
            width,
            height,
            image_cache,
        })
    }

    /// 生成第 `seq` 帧。
    pub fn generate(&self, seq: u64, ts_ms: u64) -> Result<RgbFrame, HardwareError> {
        match &self.source {
            FrameSource::TestPattern => Ok(gen_test_pattern(self.width, self.height, seq, ts_ms)),
            FrameSource::MockFrame => Ok(gen_mock_frame(self.width, self.height, seq, ts_ms)),
            FrameSource::Image { .. } => {
                let mut f = self
                    .image_cache
                    .clone()
                    .ok_or_else(|| HardwareError::Io("图片帧缓存丢失".into()))?;
                f.seq = seq;
                f.ts_ms = ts_ms;
                Ok(f)
            }
        }
    }

    pub fn source_name(&self) -> &'static str {
        match &self.source {
            FrameSource::TestPattern => "test_pattern",
            FrameSource::MockFrame => "mock_frame",
            FrameSource::Image { .. } => "image",
        }
    }
}

fn gen_test_pattern(w: u32, h: u32, seq: u64, ts_ms: u64) -> RgbFrame {
    let mut f = RgbFrame::solid(w, h, [0, 0, 0], seq, ts_ms);
    for y in 0..h {
        for x in 0..w {
            let bar = ((x as usize) * 8 / w as usize).min(7);
            f.put(x, y, PALETTE[bar]);
        }
    }
    // 移动方块：直观证明帧序列是活的（位置由 seq 确定性导出，便于单测）
    let sq = (h / 10).clamp(4, 64);
    let range_x = w.saturating_sub(sq).max(1) as u64;
    let range_y = h.saturating_sub(sq).max(1) as u64;
    let bx = ((seq * 17) % range_x) as u32;
    let by = ((seq * 11) % range_y) as u32;
    for y in by..by + sq {
        for x in bx..bx + sq {
            f.put(x, y, [70, 70, 70]);
        }
    }
    f
}

fn gen_mock_frame(w: u32, h: u32, seq: u64, ts_ms: u64) -> RgbFrame {
    let mut data = Vec::with_capacity((w as usize) * (h as usize) * 3);
    let t = ((seq % 512) as i32) * 4;
    let denom = (w + h).max(1) as i32;
    for y in 0..h {
        for x in 0..w {
            let v = ((x as i32 + y as i32) * 255 / denom + t).rem_euclid(256) as u8;
            data.push(v);
            data.push(255 - v);
            data.push((v as u16 * 3 % 256) as u8);
        }
    }
    RgbFrame {
        width: w,
        height: h,
        data,
        seq,
        ts_ms,
    }
}

/// 磁盘图片 -> 等比缩放到 w×h 内 -> 深灰底画布居中。
fn load_image_fitted(path: &Path, w: u32, h: u32) -> Result<RgbFrame, HardwareError> {
    let img = image::ImageReader::open(path)
        .map_err(|e| HardwareError::Io(format!("无法打开图片 {}: {e}", path.display())))?
        .with_guessed_format()
        .map_err(|e| HardwareError::Io(format!("识别图片格式失败 {}: {e}", path.display())))?
        .decode()
        .map_err(|e| HardwareError::Io(format!("图片解码失败 {}: {e}", path.display())))?;
    let fitted = img
        .resize(w, h, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut canvas = image::RgbImage::from_pixel(w, h, image::Rgb([16, 16, 16]));
    let dx = ((w - fitted.width()) / 2) as i64;
    let dy = ((h - fitted.height()) / 2) as i64;
    image::imageops::overlay(&mut canvas, &fitted, dx, dy);
    Ok(RgbFrame {
        width: w,
        height: h,
        data: canvas.into_raw(),
        seq: 0,
        ts_ms: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pattern_layout() {
        let f = gen_test_pattern(64, 48, 0, 0);
        assert_eq!((f.width, f.height), (64, 48));
        assert_eq!(f.data.len(), 64 * 48 * 3);
        // 第 0 列 -> 白条（seq=0 时移动方块在原点 4x4，故取 y=20 避开）
        let i = (20 * 64) * 3;
        assert_eq!(&f.data[i..i + 3], &[255, 255, 255]);
        // x=32 -> 第 4 条（洋红）
        assert_eq!(&f.data[32 * 3..32 * 3 + 3], &[255, 0, 255]);
        // x=63 -> 第 7 条（黑）
        assert_eq!(&f.data[63 * 3..63 * 3 + 3], &[0, 0, 0]);
        // seq=0 移动方块在原点：像素 (1,1) 应是方块灰
        assert_eq!(&f.data[0..3], &[70, 70, 70]);
    }

    #[test]
    fn test_pattern_animates() {
        assert_ne!(
            gen_test_pattern(64, 48, 0, 0).data,
            gen_test_pattern(64, 48, 1, 33).data,
            "移动方块必须让相邻帧不同"
        );
    }

    #[test]
    fn mock_frame_animates_and_sized() {
        let a = gen_mock_frame(32, 24, 0, 0);
        let b = gen_mock_frame(32, 24, 3, 200);
        assert_eq!(a.data.len(), 32 * 24 * 3);
        assert_ne!(a.data, b.data);
    }

    #[test]
    fn rgb_frame_length_validated() {
        let err = RgbFrame::new(4, 4, vec![0; 10], 0, 0).unwrap_err();
        assert_eq!(err.code(), "HW_BAD_ARGUMENT");
        assert!(RgbFrame::new(4, 4, vec![0; 48], 0, 0).is_ok());
    }

    #[test]
    fn image_source_missing_file_is_io_error() {
        let generator = FrameGenerator::new(
            FrameSource::Image {
                path: PathBuf::from("/nonexistent/drafftink-nope.png"),
            },
            64,
            48,
        );
        assert_eq!(generator.unwrap_err().code(), "HW_IO");
    }

    #[test]
    fn uvc_source_degrades_to_test_pattern() {
        let vs = VideoSource::Uvc {
            device: "/dev/video0".into(),
        };
        assert_eq!(
            FrameSource::from_video_source(&vs),
            FrameSource::TestPattern
        );
    }
}
