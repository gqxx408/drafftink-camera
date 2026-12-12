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

// ── 透视校正（预览 = 落盘照片）──────────────────────────────────────
//
// 前端 shader 的变换链：
//   v_uv(输出矩形) --H⁻¹--> 显示画面梯形坐标 --geom(旋转/镜像)--> 原纹理
// Rust 侧等价做法：先用现有正向函数生成「显示画面」display = M∘R(src)，
//   再对 display 做透视逆向采样 output(p) = display(H⁻¹(p))。
// 两者合成同为 rectify(M∘R(src))，顺序一致。
// 逆映射矩阵由前端算好后经 IPC 下发（不在 Rust 重复实现 DLT），
// 保证 GPU 与 CPU 用的是**同一个矩阵**。

/// 校正区域外的填充色，与片元着色器 `vec4(0.04,0.04,0.045,1)` 对齐。
const OUTSIDE_COLOR: [u8; 3] = [10, 10, 11];

/// 应用齐次 3×3 矩阵（行主序）并做透视除法。退化时返回 None。
fn apply_homography(m: &[f64; 9], u: f64, v: f64) -> Option<(f64, f64)> {
    let w = m[6] * u + m[7] * v + m[8];
    if !w.is_finite() || w.abs() < 1e-9 {
        return None;
    }
    let qu = (m[0] * u + m[1] * v + m[2]) / w;
    let qv = (m[3] * u + m[4] * v + m[5]) / w;
    if qu.is_finite() && qv.is_finite() {
        Some((qu, qv))
    } else {
        None
    }
}

/// 双线性采样（浮点，0..255），语义对齐 WebGL 的 `LINEAR` + `CLAMP_TO_EDGE`。
/// 纹理坐标 (u,v) 对应纹素中心 `u*W - 0.5`（与 shader 的 v_uv 像素中心一致）。
/// **不做 round**：shader 的 `texture2D` 返回浮点并直接参与降噪权重计算，
/// 若在此提前量化成 u8，透视开启时邻域落在非纹素中心会引入偏差。
fn sample_bilinear_f64(src: &RgbFrame, u: f64, v: f64) -> [f64; 3] {
    let w = src.width as usize;
    let h = src.height as usize;
    if w == 0 || h == 0 {
        return OUTSIDE_COLOR.map(|x| x as f64);
    }
    let fx = (u * w as f64 - 0.5).clamp(0.0, (w - 1) as f64);
    let fy = (v * h as f64 - 0.5).clamp(0.0, (h - 1) as f64);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f64;
    let ty = fy - y0 as f64;
    let p = |x: usize, y: usize, c: usize| -> f64 { src.data[(y * w + x) * 3 + c] as f64 };
    let mut out = [0.0f64; 3];
    for (c, dst) in out.iter_mut().enumerate() {
        let top = p(x0, y0, c) * (1.0 - tx) + p(x1, y0, c) * tx;
        let bot = p(x0, y1, c) * (1.0 - tx) + p(x1, y1, c) * tx;
        *dst = top * (1.0 - ty) + bot * ty;
    }
    out
}

/// 双线性采样后量化为 u8（用于无降噪时的直接出图）。
fn sample_bilinear(src: &RgbFrame, u: f64, v: f64) -> [u8; 3] {
    let c = sample_bilinear_f64(src, u, v);
    let mut out = [0u8; 3];
    for (k, dst) in out.iter_mut().enumerate() {
        *dst = c[k].round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// 3×3 保边降噪单点采样，**精确复刻** `gl-background.ts` 的片元着色器。
///
/// ⚠️ 颜色必须归一化到 0..1 再算 `d`：shader 里 `s`、`c` 是 vec3(0..1)，
/// 权重为 `sw / (1 + d²·12)`；若直接用 u8(0..255) 求 d，d² 会放大 255² 倍，
/// 权重几乎全被压掉，降噪会「看着开了但没效果」。
///
/// 邻域在 **display 空间**取样（shader 里是 geom() 之后的纹理空间，两者只差
/// 刚性的 90° 旋转/镜像，而 3×3 权重对该变换不变，故结果一致）。
fn denoise_sample(src: &RgbFrame, u: f64, v: f64, strength: f64) -> [u8; 3] {
    let c = sample_bilinear_f64(src, u, v).map(|x| x / 255.0);
    let tx = 1.0 / src.width.max(1) as f64;
    let ty = 1.0 / src.height.max(1) as f64;
    let mut sum = [0.0f64; 3];
    let mut wsum = 0.0;
    for j in -1i32..=1 {
        for i in -1i32..=1 {
            let s =
                sample_bilinear_f64(src, u + i as f64 * tx, v + j as f64 * ty).map(|x| x / 255.0);
            // 中心 1.0 / 边 0.75 / 角 0.5（与 shader 的 sw 完全一致）
            let sw = if i == 0 && j == 0 {
                1.0
            } else if i == 0 || j == 0 {
                0.75
            } else {
                0.5
            };
            // dot(abs(s - c), vec3(0.3333))
            let d = (s[0] - c[0]).abs() * 0.3333
                + (s[1] - c[1]).abs() * 0.3333
                + (s[2] - c[2]).abs() * 0.3333;
            let w = sw / (1.0 + d * d * 12.0);
            for k in 0..3 {
                sum[k] += s[k] * w;
            }
            wsum += w;
        }
    }
    // mix(c, sum/wsum, strength)
    let mut out = [0u8; 3];
    for (k, dst) in out.iter_mut().enumerate() {
        let filtered = sum[k] / wsum;
        let mixed = c[k] * (1.0 - strength) + filtered * strength;
        *dst = (mixed * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// 生成最终输出：可选透视逆映射 + 可选保边降噪，一次采样到位。
///
/// 降噪邻域在 display 空间（`qu,qv` 附近）取，而不是在输出画面上取：
/// 透视开启时输出像素对应的 display 步长是非均匀的，在输出空间滤波会与
/// GPU（在纹理空间取邻域）不一致。
fn render_output(display: &RgbFrame, inv: Option<&[f64; 9]>, denoise_strength: f64) -> RgbFrame {
    let w = display.width as usize;
    let h = display.height as usize;
    // 与 shader `if (u_denoise > 0.001)` 同阈值
    let denoise_on = denoise_strength > 0.001;
    let mut data = vec![0u8; w * h * 3];
    for y in 0..h {
        let v = (y as f64 + 0.5) / h as f64;
        for x in 0..w {
            let u = (x as f64 + 0.5) / w as f64;
            let di = (y * w + x) * 3;
            let q = match inv {
                Some(m) => apply_homography(m, u, v),
                None => Some((u, v)),
            };
            let px = match q {
                Some((qu, qv)) if (0.0..=1.0).contains(&qu) && (0.0..=1.0).contains(&qv) => {
                    if denoise_on {
                        denoise_sample(display, qu, qv, denoise_strength)
                    } else {
                        sample_bilinear(display, qu, qv)
                    }
                }
                _ => OUTSIDE_COLOR,
            };
            data[di..di + 3].copy_from_slice(&px);
        }
    }
    RgbFrame {
        width: display.width,
        height: display.height,
        data,
        seq: display.seq,
        ts_ms: display.ts_ms,
    }
}

/// 把显示画面上的梯形拉成整个矩形（输出尺寸不变）。
/// `inv` 是 H⁻¹（输出矩形 → 显示梯形），行主序 3×3。
pub fn rectify_perspective(display: &RgbFrame, inv: &[f64; 9]) -> RgbFrame {
    render_output(display, Some(inv), 0.0)
}

/// 拍照落盘的变换参数集合。
/// `video_capture` 从 `AppState.geometry` 组装后传给 VideoEngine；
/// `snapshot` 直接读同一份状态。两条路径由此共用同一套几何。
#[derive(Debug, Clone, Default)]
pub struct CaptureTransform {
    pub mirror: bool,
    pub rotate_deg: u16,
    /// 前端下发的 H⁻¹（行主序）；None = 未启用透视校正
    pub perspective_inv: Option<[f64; 9]>,
    /// 降噪强度 0..1（与 GPU 预览同一档位）
    pub denoise_strength: f64,
}

impl CaptureTransform {
    /// 是否需要解码/重编码。全默认值时保持 JPEG 无损透传（原行为）。
    pub fn has_effect(&self) -> bool {
        self.mirror
            || self.rotate_deg != 0
            || self.perspective_inv.is_some()
            || self.denoise_strength > 0.001
    }
}

/// 拍照落盘统一变换（含透视校正）：先旋转后镜像（与预览 CSS 同序），
/// 再做透视逆向采样。`None` 时与 [`apply_for_capture`] 完全一致。
pub fn apply_for_capture_with_perspective(
    src: &RgbFrame,
    mirror: bool,
    rotate_deg: u16,
    perspective_inv: Option<&[f64; 9]>,
) -> Result<RgbFrame, HardwareError> {
    apply_for_capture_full(src, mirror, rotate_deg, perspective_inv, 0.0)
}

/// 完整落盘变换：旋转/镜像 → 透视 → 降噪。
///
/// 与 WebGL shader 的变换链等价：`display = M∘R(src)`，
/// 输出像素经 H⁻¹ 回到 display 坐标后，在 display 空间做 3×3 保边滤波。
/// 全无变换时直接返回 display，不进逐像素循环（避免无谓重采样）。
pub fn apply_for_capture_full(
    src: &RgbFrame,
    mirror: bool,
    rotate_deg: u16,
    perspective_inv: Option<&[f64; 9]>,
    denoise_strength: f64,
) -> Result<RgbFrame, HardwareError> {
    let display = apply_for_capture(src, mirror, rotate_deg)?;
    let needs_render = perspective_inv.is_some() || denoise_strength > 0.001;
    Ok(if needs_render {
        render_output(&display, perspective_inv, denoise_strength)
    } else {
        display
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
        assert_eq!(
            rotate_clockwise(&frame_3x2(), 0).unwrap().data,
            frame_3x2().data
        );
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

    // ── 透视校正 ────────────────────────────────────────────────────

    const IDENTITY_3: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

    #[test]
    fn homography_perspective_division() {
        // 仿射：w=1
        let (qu, qv) =
            apply_homography(&[2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0], 0.25, 0.25).unwrap();
        assert!((qu - 0.5).abs() < 1e-12 && (qv - 0.5).abs() < 1e-12);
        // 真透视：w = v + 1，验证做了除法而不是当成仿射
        let m = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0];
        let (qu, qv) = apply_homography(&m, 0.5, 0.5).unwrap();
        assert!((qu - 1.0 / 3.0).abs() < 1e-12);
        assert!((qv - 1.0 / 3.0).abs() < 1e-12);
        // 退化 w≈0 必须安全返回 None
        assert!(
            apply_homography(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0], 0.0, 0.0).is_none()
        );
    }

    #[test]
    fn bilinear_at_texel_center_is_exact() {
        let f = frame_3x2();
        // 像素中心：u=(0+0.5)/3=1/6 → sx=0；v=(0+0.5)/2=0.25 → sy=0
        assert_eq!(sample_bilinear(&f, 1.0 / 6.0, 0.25), px(&f, 0, 0));
        // u=(2+0.5)/3=5/6 → sx=2；v=(1+0.5)/2=0.75 → sy=1
        assert_eq!(sample_bilinear(&f, 5.0 / 6.0, 0.75), px(&f, 2, 1));
    }

    #[test]
    fn rectify_identity_is_noop() {
        let f = frame_3x2();
        let out = rectify_perspective(&f, &IDENTITY_3);
        assert_eq!((out.width, out.height), (f.width, f.height));
        assert_eq!(out.data, f.data);
    }

    #[test]
    fn capture_without_perspective_matches_legacy() {
        // 保证旧调用点/旧测试的行为一字不变
        let f = frame_3x2();
        let legacy = apply_for_capture(&f, true, 90).unwrap();
        let new = apply_for_capture_with_perspective(&f, true, 90, None).unwrap();
        assert_eq!(legacy.data, new.data);
        assert_eq!(legacy.width, new.width);
    }

    #[test]
    fn rectify_outside_region_fills_dark() {
        // diag(2,2,1)：右下部分 H⁻¹(u,v) 超出 [0,1] → 深灰
        let f = frame_3x2();
        let inv = [2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0];
        let out = rectify_perspective(&f, &inv);
        // 输出 (2,1): u=2.5/3 → qu=1.667 > 1
        assert_eq!(px(&out, 2, 1), OUTSIDE_COLOR);
        // 左上仍在范围内，不应为深灰
        assert_ne!(px(&out, 0, 0), OUTSIDE_COLOR);
    }

    #[test]
    fn capture_compose_perspective_after_geometry() {
        // 顺序：先旋转/镜像生成 display，再透视。用单位矩阵验证合成不破坏尺寸。
        let f = frame_3x2();
        let out = apply_for_capture_with_perspective(&f, false, 90, Some(&IDENTITY_3)).unwrap();
        assert_eq!((out.width, out.height), (2, 3));
        assert_eq!(out.data, rotate_clockwise(&f, 90).unwrap().data);
    }

    #[test]
    fn perspective_matches_frontend_gpu_matrix() {
        // 跨语言一致性：下面是前端 homography.ts 对梯形四角
        // TL(0.2,0.1) TR(0.8,0.1) BR(0.95,0.9) BL(0.05,0.9)
        // 实算出的 H⁻¹，经「列主序→行主序」转置后由 set_perspective_matrix 下发。
        // 前端 GPU 实测（verify-perspective.mjs）已证明该矩阵产生的画面与解析解吻合，
        // 这里证明 Rust CPU 采样用同一矩阵也得到同一解析解 ⇒ 预览 = 照片。
        let inv = [
            0.562_5_f64,
            -0.156_25,
            0.187_5,
            0.0,
            0.468_75,
            0.093_75,
            0.0,
            -0.312_5,
            0.937_5,
        ];
        const W: usize = 200;
        const H: usize = 200;
        // 坐标编码帧：颜色直接暴露纹理坐标，与 shader 的像素中心 uv 同一标定
        let mut data = Vec::with_capacity(W * H * 3);
        for y in 0..H {
            for x in 0..W {
                data.push(((x as f64 + 0.5) / W as f64 * 255.0).round() as u8);
                data.push(((y as f64 + 0.5) / H as f64 * 255.0).round() as u8);
                data.push(128);
            }
        }
        let src = RgbFrame::new(W as u32, H as u32, data, 1, 0).unwrap();
        let out = rectify_perspective(&src, &inv);

        for (x, y) in [(20, 20), (100, 100), (180, 40), (40, 180), (150, 150)] {
            let u = (x as f64 + 0.5) / W as f64;
            let v = (y as f64 + 0.5) / H as f64;
            let (qu, qv) = apply_homography(&inv, u, v).unwrap();
            let expected = [
                (qu * 255.0).round() as u8,
                (qv * 255.0).round() as u8,
                128u8,
            ];
            let got = px(&out, x as u32, y as u32);
            for c in 0..3 {
                assert!(
                    (got[c] as i32 - expected[c] as i32).abs() <= 3,
                    "输出({x},{y}) 通道{c}: Rust 实测 {} vs 解析期望 {}",
                    got[c],
                    expected[c]
                );
            }
        }
    }

    // ── CPU 降噪（对齐 WebGL shader）─────────────────────────────────

    /// 固定 seed 的噪声帧；`with_line` 时在中列画一条 4px 黑线（保边参照）。
    fn noise_frame(w: u32, h: u32, with_line: bool) -> RgbFrame {
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        let mut seed: u64 = 12_345;
        for y in 0..h {
            for x in 0..w {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let n = ((seed >> 16) & 0xff) as f64;
                let mut v = 200.0 + (n / 255.0 - 0.5) * 90.0;
                if with_line && x >= w / 2 - 2 && x < w / 2 + 2 {
                    v = 20.0;
                }
                let b = v.round().clamp(0.0, 255.0) as u8;
                data.extend_from_slice(&[b, b, b]);
            }
        }
        RgbFrame::new(w, h, data, 1, 0).unwrap()
    }

    fn variance(f: &RgbFrame, x0: u32, x1: u32, y0: u32, y1: u32) -> f64 {
        let mut s = 0.0;
        let mut s2 = 0.0;
        let mut n = 0.0;
        for y in y0..y1 {
            for x in x0..x1 {
                let v = f.data[((y * f.width + x) * 3) as usize] as f64;
                s += v;
                s2 += v * v;
                n += 1.0;
            }
        }
        s2 / n - (s / n).powi(2)
    }

    #[test]
    fn denoise_zero_is_identity() {
        let f = noise_frame(40, 40, true);
        let out = apply_for_capture_full(&f, false, 0, None, 0.0).unwrap();
        assert_eq!(out.data, f.data, "强度 0 必须不进逐像素循环");
    }

    #[test]
    fn denoise_reduces_noise_variance() {
        let f = noise_frame(60, 60, false);
        let v0 = variance(&f, 5, 25, 5, 25);
        let out = apply_for_capture_full(&f, false, 0, None, 1.0).unwrap();
        let v1 = variance(&out, 5, 25, 5, 25);
        assert!(v1 < v0 * 0.5, "平坦区方差应大幅下降: {v0} → {v1}");
    }

    #[test]
    fn denoise_preserves_black_line() {
        // 若忘了把颜色归一化到 0..1，d²·12 会放大 255² 倍，权重全被压平，
        // 黑线会被糊掉 —— 这条测试同时守住归一化系数。
        let f = noise_frame(60, 60, true);
        let out = apply_for_capture_full(&f, false, 0, None, 1.0).unwrap();
        let before = px(&f, 30, 30)[0];
        let after = px(&out, 30, 30)[0];
        assert!(after < before + 20, "黑线中心应保持暗: {before} → {after}");
        // 远处背景仍应明显亮于线心（边缘没被抹平）
        assert!(px(&out, 10, 30)[0] - after > 100);
    }

    #[test]
    fn denoise_uniform_frame_is_unchanged() {
        let f = RgbFrame::new(8, 8, vec![137u8; 8 * 8 * 3], 1, 0).unwrap();
        let out = apply_for_capture_full(&f, false, 0, None, 1.0).unwrap();
        assert!(out.data.iter().all(|&v| (v as i32 - 137).abs() <= 1));
    }

    #[test]
    fn denoise_combines_with_perspective() {
        // 单位矩阵透视 + 降噪：尺寸不变、区域外无深灰、噪声仍被压制
        let f = noise_frame(40, 40, false);
        let out = apply_for_capture_full(&f, false, 0, Some(&IDENTITY_3), 1.0).unwrap();
        assert_eq!((out.width, out.height), (40, 40));
        assert!(variance(&out, 5, 20, 5, 20) < variance(&f, 5, 20, 5, 20) * 0.6);
        assert_ne!(px(&out, 0, 0), OUTSIDE_COLOR);
    }
}
