//! 几何变换（文档 §7）：全软件层，不碰硬件。
//!
//! 变换顺序约定：预览 CSS 为 `scaleX(-1) rotate(θ)`（CSS 从右向左应用，即先旋转后镜像），
//! 拍照落盘走 [`apply_for_capture`]（先旋转后镜像），保证"预览 = 照片"。

use crate::capture::frame::RgbFrame;
use crate::error::HardwareError;

/// 校验旋转角度：只接受 0/90/180/270（文档 §7 RotateAngle 步进）。
pub(crate) fn validate_rotate_deg(deg: u16) -> Result<(), HardwareError> {
    if deg.is_multiple_of(90) && deg < 360 {
        Ok(())
    } else {
        Err(HardwareError::BadArgument(format!(
            "旋转角度必须是 90 的倍数且小于 360，收到 {deg}"
        )))
    }
}

/// 水平镜像（等价于预览 CSS `scaleX(-1)`）。
pub fn mirror_horizontal(src: &RgbFrame) -> RgbFrame {
    let w = src.width as usize;
    let h = src.height as usize;
    let mut data = Vec::with_capacity(src.data.len());
    for y in 0..h {
        for x in (0..w).rev() {
            let i = (y * w + x) * 3;
            data.extend_from_slice(&src.data[i..i + 3]);
        }
    }
    RgbFrame {
        width: src.width,
        height: src.height,
        data,
        seq: src.seq,
        ts_ms: src.ts_ms,
    }
}

/// 顺时针旋转 0/90/180/270。90°/270° 时宽高互换。
pub fn rotate_clockwise(src: &RgbFrame, deg: u16) -> Result<RgbFrame, HardwareError> {
    validate_rotate_deg(deg)?;
    if deg == 0 {
        return Ok(src.clone());
    }
    let w = src.width as usize;
    let h = src.height as usize;
    let (nw, nh) = if deg == 180 { (w, h) } else { (h, w) };
    let mut data = vec![0u8; src.data.len()];
    for y in 0..h {
        for x in 0..w {
            // src(x, y) 的目标坐标：
            // 90°: dst(h-1-y, x)；180°: dst(w-1-x, h-1-y)；270°: dst(y, w-1-x)
            let (dx, dy) = match deg {
                90 => (h - 1 - y, x),
                180 => (w - 1 - x, h - 1 - y),
                270 => (y, w - 1 - x),
                _ => unreachable!("validate_rotate_deg 已拦截"),
            };
            let si = (y * w + x) * 3;
            let di = (dy * nw + dx) * 3;
            data[di..di + 3].copy_from_slice(&src.data[si..si + 3]);
        }
    }
    Ok(RgbFrame {
        width: nw as u32,
        height: nh as u32,
        data,
        seq: src.seq,
        ts_ms: src.ts_ms,
    })
}

/// 拍照落盘统一变换（文档 §7）：先旋转后镜像，与预览 CSS 视觉一致。
pub fn apply_for_capture(
    src: &RgbFrame,
    mirror: bool,
    rotate_deg: u16,
) -> Result<RgbFrame, HardwareError> {
    let rotated = rotate_clockwise(src, rotate_deg)?;
    Ok(if mirror {
        mirror_horizontal(&rotated)
    } else {
        rotated
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3×2 帧，6 个互异像素：p(x,y) = [x*40 + y*100, x, y]，便于逐像素断言。
    fn frame_3x2() -> RgbFrame {
        let mut data = Vec::new();
        for y in 0..2u8 {
            for x in 0..3u8 {
                data.extend_from_slice(&[x * 40 + y * 100, x, y]);
            }
        }
        RgbFrame::new(3, 2, data, 7, 99).unwrap()
    }

    fn px(f: &RgbFrame, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * f.width + x) * 3) as usize;
        [f.data[i], f.data[i + 1], f.data[i + 2]]
    }

    #[test]
    fn mirror_flips_rows() {
        let src = frame_3x2();
        let m = mirror_horizontal(&src);
        assert_eq!((m.width, m.height), (3, 2));
        assert_eq!(px(&m, 0, 0), px(&src, 2, 0));
        assert_eq!(px(&m, 2, 1), px(&src, 0, 1));
        assert_eq!(px(&m, 1, 0), px(&src, 1, 0));
    }

    #[test]
    fn rotate_90_swaps_dimensions() {
        let r = rotate_clockwise(&frame_3x2(), 90).unwrap();
        assert_eq!((r.width, r.height), (2, 3));
        // src(0,0) 左上 -> dst(1,0) 右上
        assert_eq!(px(&r, 1, 0), [0, 0, 0]);
        // src(2,0) 右上 -> dst(1,2) 右下
        assert_eq!(px(&r, 1, 2), [80, 2, 0]);
    }

    #[test]
    fn rotate_180_keeps_dimensions() {
        let r = rotate_clockwise(&frame_3x2(), 180).unwrap();
        assert_eq!((r.width, r.height), (3, 2));
        // dst(0,0) = src(w-1, h-1) = src(2,1)
        assert_eq!(px(&r, 0, 0), [180, 2, 1]);
    }

    #[test]
    fn rotate_270_maps_top_left_to_bottom_left() {
        let r = rotate_clockwise(&frame_3x2(), 270).unwrap();
        assert_eq!((r.width, r.height), (2, 3));
        assert_eq!(px(&r, 0, 2), [0, 0, 0]);
    }

    #[test]
    fn rotate_zero_is_identity() {
        assert_eq!(rotate_clockwise(&frame_3x2(), 0).unwrap().data, frame_3x2().data);
    }

    #[test]
    fn capture_compose_matches_css_order() {
        // CSS `scaleX(-1) rotate(90)`：先旋转后镜像
        let src = frame_3x2();
        let composed = apply_for_capture(&src, true, 90).unwrap();
        let manual = mirror_horizontal(&rotate_clockwise(&src, 90).unwrap());
        assert_eq!(composed.data, manual.data);
    }

    #[test]
    fn invalid_rotate_rejected() {
        assert_eq!(
            rotate_clockwise(&frame_3x2(), 45).unwrap_err().code(),
            "HW_BAD_ARGUMENT"
        );
        assert!(rotate_clockwise(&frame_3x2(), 360).is_err());
        assert!(rotate_clockwise(&frame_3x2(), 0).is_ok());
    }
}
