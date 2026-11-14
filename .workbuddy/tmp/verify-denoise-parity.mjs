/**
 * 降噪 GPU/CPU 一致性验证（Edge headless + CDP）。
 *
 * 浏览器里同时跑：
 *  - 项目真实的 GlBackground shader（setDenoise(1.0)）
 *  - 一份与 Rust `denoise_sample` 逐行同构的 JS 参考实现
 * 逐像素比对，证明「预览降噪」与「落盘降噪」是同一个算法。
 *
 * 前置：vite 5199 + Edge CDP 9222。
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
  if (r.exceptionDetails) throw new Error('JS 异常: ' + JSON.stringify(r.exceptionDetails).slice(0, 400))
  return r.result?.value
}
function check(label, ok, detail = '') {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${label}${detail ? '  → ' + detail : ''}`)
  if (!ok) process.exitCode = 1
}

const PAGE_TEST = `(async () => {
  const { GlBackground } = await import('/src/engine/gl-background.ts')
  const W = 48, H = 48

  // ── 固定 seed 噪声图（RGB 灰度）──
  const rgb = new Uint8Array(W * H * 3)
  let seed = 98765
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      seed = (Math.imul(seed, 1103515245) + 12345) >>> 0
      const n = (seed >>> 16) & 0xff
      let v = Math.round(200 + (n / 255 - 0.5) * 90)
      if (x >= W / 2 - 2 && x < W / 2 + 2) v = 20   // 黑线（保边参照）
      const i = (y * W + x) * 3
      rgb[i] = v; rgb[i+1] = v; rgb[i+2] = v
    }
  }
  const src = document.createElement('canvas'); src.width = W; src.height = H
  const sctx = src.getContext('2d')
  const img = sctx.createImageData(W, H)
  for (let p = 0; p < W * H; p++) {
    img.data[p*4] = rgb[p*3]; img.data[p*4+1] = rgb[p*3+1]
    img.data[p*4+2] = rgb[p*3+2]; img.data[p*4+3] = 255
  }
  sctx.putImageData(img, 0, 0)
  const bmp = await createImageBitmap(src)

  // ── GPU 实测 ──
  const cv = document.createElement('canvas'); document.body.appendChild(cv)
  const glb = new GlBackground(cv)
  const gl = cv.getContext('webgl')
  glb.draw(bmp)
  glb.setDenoise(1.0)
  const buf = new Uint8Array(cv.width * cv.height * 4)
  gl.readPixels(0, 0, cv.width, cv.height, gl.RGBA, gl.UNSIGNED_BYTE, buf)

  // ── JS 参考实现（与 Rust denoise_sample 逐行同构）──
  const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), hi)
  const sampleF64 = (u, v) => {
    const fx = clamp(u * W - 0.5, 0, W - 1)
    const fy = clamp(v * H - 0.5, 0, H - 1)
    const x0 = Math.floor(fx), y0 = Math.floor(fy)
    const x1 = Math.min(x0 + 1, W - 1), y1 = Math.min(y0 + 1, H - 1)
    const tx = fx - x0, ty = fy - y0
    const p = (x, y, c) => rgb[(y * W + x) * 3 + c]
    const out = [0, 0, 0]
    for (let c = 0; c < 3; c++) {
      const top = p(x0,y0,c)*(1-tx) + p(x1,y0,c)*tx
      const bot = p(x0,y1,c)*(1-tx) + p(x1,y1,c)*tx
      out[c] = top*(1-ty) + bot*ty
    }
    return out
  }
  const denoiseRef = (x, y, strength) => {
    const u = (x + 0.5) / W, v = (y + 0.5) / H
    const c = sampleF64(u, v).map(t => t / 255)
    const tx = 1 / W, ty = 1 / H
    const sum = [0,0,0]; let wsum = 0
    for (let j = -1; j <= 1; j++) {
      for (let i = -1; i <= 1; i++) {
        const s = sampleF64(u + i*tx, v + j*ty).map(t => t / 255)
        const sw = (i === 0 && j === 0) ? 1.0 : ((i === 0 || j === 0) ? 0.75 : 0.5)
        const d = Math.abs(s[0]-c[0])*0.3333 + Math.abs(s[1]-c[1])*0.3333 + Math.abs(s[2]-c[2])*0.3333
        const w = sw / (1 + d*d*12)
        for (let k = 0; k < 3; k++) sum[k] += s[k]*w
        wsum += w
      }
    }
    return c.map((ck,k) => Math.round(clamp((ck*(1-strength) + (sum[k]/wsum)*strength)*255, 0, 255)))
  }

  // readPixels 原点在左下：图像坐标 y → 行 H-1-y
  const gpuAt = (x, y) => {
    const i = ((H - 1 - y) * W + x) * 4
    return [buf[i], buf[i+1], buf[i+2]]
  }
  const points = [
    [5,5],[10,20],[22,10],[22,22],[24,24],[26,24],
    [30,8],[40,40],[8,40],[42,15],[15,42],[35,35],
  ]
  const rows = points.map(([x,y]) => ({
    x, y,
    gpu: gpuAt(x,y),
    cpuRef: denoiseRef(x,y,1.0),
    raw: [rgb[(y*W+x)*3], rgb[(y*W+x)*3+1], rgb[(y*W+x)*3+2]],
  }))
  return { rows, lineRaw: rgb[(24*W+24)*3], lineGpu: gpuAt(24,24) }
})()`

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
  let maxErr = 0
  console.log('\n=== GPU shader vs CPU 参考实现（strength=1.0）===')
  for (const row of r.rows) {
    const err = Math.max(...row.gpu.map((v, i) => Math.abs(v - row.cpuRef[i])))
    maxErr = Math.max(maxErr, err)
    console.log(`  (${row.x},${row.y})  原值 ${row.raw[0]}  GPU ${row.gpu.join(',')}  CPU参考 ${row.cpuRef.join(',')}`)
  }
  check('12 个采样点 GPU 与 CPU 参考逐像素吻合（误差 ≤ 2）', maxErr <= 2, `最大误差 ${maxErr}`)
  check('降噪确实生效（GPU 输出不等于原值）',
    r.rows.some((x) => Math.abs(x.gpu[0] - x.raw[0]) > 3))
  check('黑线中心保持暗（保边，未被糊掉）', r.lineGpu[0] < 60,
    `原 ${r.lineRaw} → GPU ${r.lineGpu[0]}`)

  console.log('\n完成。exitCode =', process.exitCode ?? 0)
  ws.close()
}
main().catch((e) => { console.error('验证脚本异常:', e.message); process.exit(1) })
