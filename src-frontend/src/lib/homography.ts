/**
 * homography.ts —— 透视校正的单应性矩阵求解（纯 TS，零依赖）。
 *
 * 展台拍摄倾斜试卷时，用户在画面上拖出文档的四个角（梯形），
 * 我们把这四个点映射回单位矩形，得到单应矩阵 H；
 * shader 采样需要的是「输出像素 → 源像素」，故传 H 的逆矩阵。
 *
 * 约定：
 *  - 坐标全部归一化到 [0,1]（相对画面纹理），与 shader 的 v_uv 同一空间；
 *  - 角点按顺时针：TL → TR → BR → BL；
 *  - 矩阵一律 **行主序** Float32Array(9)，只有传给 WebGL 前才转列主序。
 */

export interface Point {
  x: number
  y: number
}

/** 顺时针四角：左上 / 右上 / 右下 / 左下 */
export type Corners = [Point, Point, Point, Point]

/** 未校正状态：四角贴合画面边缘，此时单应为单位矩阵、画面不变 */
export const IDENTITY_CORNERS: Corners = [
  { x: 0, y: 0 },
  { x: 1, y: 0 },
  { x: 1, y: 1 },
  { x: 0, y: 1 },
]

export function cloneCorners(c: Corners): Corners {
  return c.map((p) => ({ x: p.x, y: p.y })) as Corners
}

/**
 * 8×8 线性方程组高斯消元（部分主元）。
 * A 会被原地改写；求解 A·x = b。奇异/近奇异时返回 null。
 */
function solve8(A: number[][], b: number[]): number[] | null {
  const n = 8
  for (let i = 0; i < n; i++) A[i]![n] = b[i]!

  for (let col = 0; col < n; col++) {
    let pivot = col
    for (let r = col + 1; r < n; r++) {
      if (Math.abs(A[r]![col]!) > Math.abs(A[pivot]![col]!)) pivot = r
    }
    if (Math.abs(A[pivot]![col]!) < 1e-10) return null

    const tmp = A[col]!
    A[col] = A[pivot]!
    A[pivot] = tmp

    const pv = A[col]![col]!
    for (let j = col; j <= n; j++) A[col]![j]! /= pv

    for (let r = 0; r < n; r++) {
      if (r === col) continue
      const f = A[r]![col]!
      if (Math.abs(f) < 1e-15) continue
      for (let j = col; j <= n; j++) A[r]![j]! -= f * A[col]![j]!
    }
  }
  return A.map((row) => row[n]!)
}

/**
 * 由 4 对对应点求单应矩阵 H（dst = H·src，齐次坐标，h33 固定为 1）。
 *
 * 每个点对给出两条方程（DLT）：
 *   [x, y, 1, 0, 0, 0, -u·x, -u·y] · h = u
 *   [0, 0, 0, x, y, 1, -v·x, -v·y] · h = v
 * 共 8 条解 8 个未知数 h11..h32。
 *
 * @returns 行主序 3×3；四点共线/重合等退化情形返回 null。
 */
export function computeHomography(src: Corners, dst: Corners): Float32Array | null {
  const A: number[][] = []
  const b: number[] = []
  for (let i = 0; i < 4; i++) {
    const { x, y } = src[i]!
    const { x: u, y: v } = dst[i]!
    A.push([x, y, 1, 0, 0, 0, -u * x, -u * y])
    b.push(u)
    A.push([0, 0, 0, x, y, 1, -v * x, -v * y])
    b.push(v)
  }
  const h = solve8(A, b)
  if (!h || h.some((v) => !Number.isFinite(v))) return null
  return new Float32Array([...h, 1])
}

/** 3×3 矩阵求逆（行主序）。行列式近零返回 null。 */
export function invert3(m: Float32Array): Float32Array | null {
  const [a, b, c, d, e, f, g, h, i] = m as unknown as number[]
  const A = e! * i! - f! * h!
  const B = -(d! * i! - f! * g!)
  const C = d! * h! - e! * g!
  const det = a! * A + b! * B + c! * C
  if (!Number.isFinite(det) || Math.abs(det) < 1e-12) return null

  const invDet = 1 / det
  return new Float32Array([
    A * invDet,
    (c! * h! - b! * i!) * invDet,
    (b! * f! - c! * e!) * invDet,
    B * invDet,
    (a! * i! - c! * g!) * invDet,
    (c! * d! - a! * f!) * invDet,
    C * invDet,
    (b! * g! - a! * h!) * invDet,
    (a! * e! - b! * d!) * invDet,
  ])
}

/** 行主序 → WebGL uniformMatrix3fv 期望的列主序 */
export function toColumnMajor3(m: Float32Array): Float32Array {
  return new Float32Array([
    m[0]!, m[3]!, m[6]!,
    m[1]!, m[4]!, m[7]!,
    m[2]!, m[5]!, m[8]!,
  ])
}

/** WebGL 单位矩阵（列主序） */
export const IDENTITY_MAT3_COL = new Float32Array([
  1, 0, 0,
  0, 1, 0,
  0, 0, 1,
])

/**
 * 计算 shader 需要的「输出矩形 → 源画面」逆映射矩阵。
 *
 * corners 是用户在**源画面**上拖出的文档四角；先把它们映射到单位矩形得 H，
 * 再取逆：输出像素落在矩形上，经 H⁻¹ 找到该取源画面的哪个像素。
 *
 * @returns 列主序 Float32Array(9) 可直接喂 uniformMatrix3fv；退化时返回 null。
 */
export function rectifyMatrix(corners: Corners): Float32Array | null {
  const H = computeHomography(corners, IDENTITY_CORNERS)
  if (!H) return null
  const inv = invert3(H)
  if (!inv || inv.some((v) => !Number.isFinite(v))) return null
  return toColumnMajor3(inv)
}

/** 把点钳制到 [0,1]（拖拽越界保护） */
export function clampPoint(p: Point): Point {
  return {
    x: Math.min(1, Math.max(0, p.x)),
    y: Math.min(1, Math.max(0, p.y)),
  }
}
