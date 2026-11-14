/**
 * homography.ts 数值单测（Node 22 --experimental-strip-types，零依赖）。
 *   node --experimental-strip-types .workbuddy/tmp/verify-homography.mjs
 *
 * 单应矩阵最容易错在「方向」和「行/列主序」上，故逐项验证：
 *  - H 必须把用户拖出的梯形四角精确映射到单位矩形四角；
 *  - rectifyMatrix（H⁻¹，列主序）必须把矩形四角映回梯形四角；
 *  - 退化输入（共线/重合）必须返回 null 而不是产出 NaN 把画面搞花。
 */
import {
  IDENTITY_CORNERS,
  computeHomography,
  invert3,
  rectifyMatrix,
  clampPoint,
} from '../../src-frontend/src/lib/homography.ts'

let failed = 0
function check(label, ok, detail = '') {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${label}${detail ? '  → ' + detail : ''}`)
  if (!ok) failed++
}

/** 行主序 3×3 作用于齐次点 */
function applyRow(H, p) {
  const [a, b, c, d, e, f, g, h, i] = H
  const w = g * p.x + h * p.y + i
  return { x: (a * p.x + b * p.y + c) / w, y: (d * p.x + e * p.y + f) / w }
}

/** 列主序（WebGL 形态）还原成行主序后作用于点 */
function applyCol(M, p) {
  const row = [M[0], M[3], M[6], M[1], M[4], M[7], M[2], M[5], M[8]]
  return applyRow(row, p)
}

const near = (a, b, eps = 1e-5) => Math.abs(a - b) < eps
const nearPt = (a, b, eps = 1e-5) => near(a.x, b.x, eps) && near(a.y, b.y, eps)

// ── 1. 单位四角：应得单位矩阵（无校正） ────────────────────────────
const M0 = rectifyMatrix(IDENTITY_CORNERS)
check('单位四角 → 矩阵非 null', M0 !== null)
check('单位四角 → 列主序单位矩阵',
  M0 && Array.from(M0).every((v, i) => near(v, [1, 0, 0, 0, 1, 0, 0, 0, 1][i], 1e-6)),
  M0 ? Array.from(M0).map((v) => v.toFixed(3)).join(',') : 'null')
check('单位矩阵作用于角点保持不动', M0 && nearPt(applyCol(M0, { x: 0.37, y: 0.62 }), { x: 0.37, y: 0.62 }))

// ── 2. 梯形 → 矩形：H 的四点映射 ───────────────────────────────────
// 上窄下宽（展台俯拍试卷的典型透视）
const TRAPEZOID = [
  { x: 0.20, y: 0.10 }, // TL
  { x: 0.80, y: 0.10 }, // TR
  { x: 0.95, y: 0.90 }, // BR
  { x: 0.05, y: 0.90 }, // BL
]
const H = computeHomography(TRAPEZOID, IDENTITY_CORNERS)
check('梯形单应矩阵可解', H !== null)
if (H) {
  const mapped = TRAPEZOID.map((p) => applyRow(H, p))
  const ok = mapped.every((q, i) => nearPt(q, IDENTITY_CORNERS[i], 1e-4))
  check('H 把梯形四角精确映到矩形四角', ok,
    mapped.map((q) => `(${q.x.toFixed(3)},${q.y.toFixed(3)})`).join(' '))
  // 射影变换不保持「算术中心」（上窄下宽的梯形上半部会被拉伸，
  // 几何中点映射后会偏下），保持的是**对角线交点**。
  // TL→BR 与 TR→BL 的交点：本例为 (0.5, 0.42)，应映到矩形中心 (0.5, 0.5)。
  const diagCross = { x: 0.5, y: 0.42 }
  const q = applyRow(H, diagCross)
  check('对角线交点 → 矩形中心（射影不变量）',
    near(q.x, 0.5, 0.02) && near(q.y, 0.5, 0.02),
    `(${diagCross.x},${diagCross.y}) → (${q.x.toFixed(3)},${q.y.toFixed(3)})`)
  check('左右对称保持（x=0.5 的点仍在 x=0.5）',
    near(applyRow(H, { x: 0.5, y: 0.5 }).x, 0.5, 1e-6))
}

// ── 3. rectifyMatrix 是 H⁻¹ 且为 WebGL 列主序 ──────────────────────
const R = rectifyMatrix(TRAPEZOID)
check('梯形 rectifyMatrix 非 null', R !== null)
if (R) {
  const back = IDENTITY_CORNERS.map((p) => applyCol(R, p))
  const ok = back.every((q, i) => nearPt(q, TRAPEZOID[i], 1e-4))
  check('H⁻¹（列主序）把矩形四角映回梯形四角', ok,
    back.map((q) => `(${q.x.toFixed(3)},${q.y.toFixed(3)})`).join(' '))
  check('矩阵元素全部有限（无 NaN/Inf）', Array.from(R).every(Number.isFinite))
}

// ── 4. invert3 通用正确性：H · H⁻¹ ≈ I ─────────────────────────────
if (H) {
  const inv = invert3(H)
  check('invert3 可解', inv !== null)
  if (inv) {
    // 取几个随机点做「先 H 后 H⁻¹」往返
    let worst = 0
    for (const p of [{ x: 0.1, y: 0.2 }, { x: 0.5, y: 0.5 }, { x: 0.9, y: 0.75 }]) {
      const q = applyRow(H, p)
      const back = applyRow(inv, q)
      worst = Math.max(worst, Math.abs(back.x - p.x), Math.abs(back.y - p.y))
    }
    check('H⁻¹ 往返误差 < 1e-5', worst < 1e-5, `最大误差 ${worst.toExponential(2)}`)
  }
}

// ── 5. 退化输入必须安全返回 null ───────────────────────────────────
const COLLINEAR = [
  { x: 0.0, y: 0.0 }, { x: 0.3, y: 0.0 }, { x: 0.6, y: 0.0 }, { x: 0.9, y: 0.0 },
]
check('四点共线 → computeHomography 返回 null', computeHomography(COLLINEAR, IDENTITY_CORNERS) === null)
check('四点共线 → rectifyMatrix 返回 null', rectifyMatrix(COLLINEAR) === null)
const DUPLICATE = [
  { x: 0.2, y: 0.2 }, { x: 0.2, y: 0.2 }, { x: 0.8, y: 0.8 }, { x: 0.2, y: 0.8 },
]
check('角点重合 → rectifyMatrix 返回 null', rectifyMatrix(DUPLICATE) === null)

// ── 6. 拖拽越界钳制 ───────────────────────────────────────────────
check('clampPoint 钳制负值与超界',
  nearPt(clampPoint({ x: -0.3, y: 1.7 }), { x: 0, y: 1 }))

console.log(`\n结果: ${failed === 0 ? '全部通过' : failed + ' 项失败'}`)
process.exit(failed === 0 ? 0 : 1)
