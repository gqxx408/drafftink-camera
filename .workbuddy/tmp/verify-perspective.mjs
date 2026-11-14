/**
 * 透视校正 shader 端到端实测（Edge headless + CDP）。
 * 动态 import 项目真实模块，不做逻辑复刻。
 *
 * 造一张「坐标编码图」：R = u*255, G = v*255, B = 128，
 * 于是任意一个像素的 RGB 直接暴露了它被采样到的源坐标。
 * 设梯形四角后，逐点比对 GPU 实际输出与 rectifyMatrix 的数学期望，
 * 可一次性验证：矩阵方向、列主序转置、透视除法、uv 方向、开关可逆性。
 *
 * 用法：
 *   1) cd src-frontend && npx vite --port 5199 --host 127.0.0.1
 *   2) msedge.exe --headless=new --remote-debugging-port=9222 ... about:blank
 *   3) node .workbuddy/tmp/verify-perspective.mjs
 */
import { setTimeout as delay } from 'node:timers/promises'

const CDP = 'http://127.0.0.1:9222'
const APP = 'http://127.0.0.1:5199/'

let ws, mid = 0
const pending = new Map()
function send(method, params = {}) {
  const id = ++mid
  ws.send(JSON.stringify({ id, method, params }))
  return new Promise((res, rej) => pending.set(id, { res, rej }))
}
async function evalJs(expression) {
  const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
  if (r.exceptionDetails) throw new Error('JS 异常: ' + JSON.stringify(r.exceptionDetails).slice(0, 500))
  return r.result?.value
}
function check(label, ok, detail = '') {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${label}${detail ? '  → ' + detail : ''}`)
  if (!ok) process.exitCode = 1
}

const PAGE_TEST = `(async () => {
  const hom = await import('/src/lib/homography.ts')
  const { GlBackground } = await import('/src/engine/gl-background.ts')
  const W = 200, H = 200

  // 坐标编码图：R=u*255, G=v*255（u 向右、v 向下，图像坐标）
  const src = document.createElement('canvas'); src.width = W; src.height = H
  const sctx = src.getContext('2d')
  const img = sctx.createImageData(W, H)
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      const i = (y * W + x) * 4
      img.data[i] = Math.round(x / (W - 1) * 255)
      img.data[i+1] = Math.round(y / (H - 1) * 255)
      img.data[i+2] = 128
      img.data[i+3] = 255
    }
  }
  sctx.putImageData(img, 0, 0)
  const bmp = await createImageBitmap(src)

  const cv = document.createElement('canvas')
  document.body.appendChild(cv)
  const glb = new GlBackground(cv)
  const gl = cv.getContext('webgl')
  const read = () => {
    const b = new Uint8Array(cv.width * cv.height * 4)
    gl.readPixels(0, 0, cv.width, cv.height, gl.RGBA, gl.UNSIGNED_BYTE, b)
    return b
  }
  const px = (b, x, py) => {
    const i = (py * W + x) * 4
    return [b[i], b[i+1], b[i+2]]
  }

  glb.draw(bmp)
  const raw = read()
  const base = [[50, 50], [150, 150], [100, 100]].map(([x, py]) => ({
    x, py, color: px(raw, x, py),
  }))

  // 上窄下宽梯形
  const corners = [
    { x: 0.20, y: 0.10 }, { x: 0.80, y: 0.10 },
    { x: 0.95, y: 0.90 }, { x: 0.05, y: 0.90 },
  ]
  const R = hom.rectifyMatrix(corners)
  if (!R) return { error: 'rectifyMatrix 返回 null' }
  glb.setHomography(R)
  const corrected = read()

  // 列主序 → 行主序
  const M = [R[0], R[3], R[6], R[1], R[4], R[7], R[2], R[5], R[8]]
  const samples = [
    [50, 50], [150, 50], [50, 150], [150, 150],
    [100, 100], [25, 100], [175, 100], [100, 25], [100, 175],
  ].map(([x, py]) => {
    // readPixels 原点在左下：py 行对应图像 v = (H-1-py)/(H-1)
    const u = x / (W - 1)
    const v = (H - 1 - py) / (H - 1)
    const w = M[6] * u + M[7] * v + M[8]
    const su = (M[0] * u + M[1] * v + M[2]) / w
    const sv = (M[3] * u + M[4] * v + M[5]) / w
    return {
      x, py,
      src: [su, sv],
      expected: [su * 255, sv * 255, 128],
      actual: px(corrected, x, py),
    }
  })

  // 关闭后应精确恢复未校正画面
  glb.setHomography(null)
  const restored = read()
  const restoredSamples = [[50, 50], [150, 150], [100, 100]].map(([x, py]) => ({
    x, py, color: px(restored, x, py),
  }))

  // 与旋转组合：90° 时透视与 geom 的顺序不应让画面变全黑
  glb.setGeometry(90, false)
  glb.setHomography(R)
  const combined = read()
  let nonDark = 0
  for (let i = 0; i < combined.length; i += 4) {
    if (combined[i] > 20 || combined[i+1] > 20) nonDark++
  }

  return { base, samples, restoredSamples, baseRaw: base, nonDark, total: W * H }
})()`

function baseExpect(x, py, W = 200, H = 200) {
  // 未校正：输出 px 直接取同坐标源像素（图像坐标 v = (H-1-py)/(H-1)）
  return [x / (W - 1) * 255, (H - 1 - py) / (H - 1) * 255, 128]
}

async function main() {
  for (let i = 0; i < 40; i++) {
    try { await fetch(`${CDP}/json/version`).then((r) => r.json()); break }
    catch { await delay(500) }
  }
  const list = await fetch(`${CDP}/json/list`).then((r) => r.json())
  const page = list.find((t) => t.type === 'page')
  ws = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((r) => (ws.onopen = r))
  ws.onmessage = (ev) => {
    const m = JSON.parse(ev.data)
    if (m.id && pending.has(m.id)) {
      const p = pending.get(m.id); pending.delete(m.id)
      m.error ? p.rej(new Error(JSON.stringify(m.error))) : p.res(m.result)
    }
  }
  await send('Page.enable')
  await send('Runtime.enable')
  await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false })
  await send('Page.navigate', { url: APP })
  await delay(2500)

  const r = await evalJs(PAGE_TEST)
  if (r.error) throw new Error(r.error)

  console.log('\n--- 1. 未校正基线 ---')
  for (const b of r.base) {
    const e = baseExpect(b.x, b.py)
    const ok = b.color.every((v, i) => Math.abs(v - e[i]) < 4)
    check(`基线 (${b.x},${b.py}) 与源坐标一致`, ok, `实测 ${b.color} / 期望 ${e.map(Math.round)}`)
  }

  console.log('\n--- 2. 透视校正：GPU 输出 vs 数学期望 ---')
  let maxErr = 0
  for (const s of r.samples) {
    const err = Math.max(...s.actual.map((v, i) => Math.abs(v - s.expected[i])))
    maxErr = Math.max(maxErr, err)
    console.log(`    (${s.x},${s.py}) 源(${s.src[0].toFixed(3)},${s.src[1].toFixed(3)}) ` +
      `实测 ${s.actual.join(',')} / 期望 ${s.expected.map(Math.round).join(',')}`)
  }
  check('9 个采样点全部与单应性数学期望吻合（误差 < 6）', maxErr < 6, `最大误差 ${maxErr}`)
  // 若矩阵方向/转置错了，误差会远大于 6
  check('校正确实改变了画面（非直通）',
    Math.abs(r.samples[4].actual[0] - r.base[2].color[0]) > 2 ||
    Math.abs(r.samples[4].actual[1] - r.base[2].color[1]) > 2)

  console.log('\n--- 3. 关闭后恢复 ---')
  for (const b of r.restoredSamples) {
    const e = baseExpect(b.x, b.py)
    check(`恢复 (${b.x},${b.py})`, b.color.every((v, i) => Math.abs(v - e[i]) < 4),
      `实测 ${b.color}`)
  }

  console.log('\n--- 4. 与旋转组合 ---')
  check('旋转 90° + 透视校正后画面非全黑', r.nonDark > r.total * 0.5,
    `有效像素 ${r.nonDark}/${r.total}`)

  console.log('\n完成。exitCode =', process.exitCode ?? 0)
  ws.close()
}
main().catch((e) => { console.error('验证脚本异常:', e.message); process.exit(1) })
