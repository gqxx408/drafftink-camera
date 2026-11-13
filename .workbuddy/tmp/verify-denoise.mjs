/**
 * 降噪 / 旋转的 GPU 实测（Edge headless + CDP）。
 * 直接动态 import 项目里的 src/engine/gl-background.ts，用真实 WebGL 跑，
 * 不做任何逻辑复刻 —— 测的就是项目代码本身。
 *
 * 用法：
 *   1) cd src-frontend && npx vite --port 5199 --host 127.0.0.1
 *   2) msedge.exe --headless=new --remote-debugging-port=9222 ... about:blank
 *   3) node .workbuddy/tmp/verify-denoise.mjs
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
  const r = await send('Runtime.evaluate', {
    expression,
    returnByValue: true,
    awaitPromise: true,
  })
  if (r.exceptionDetails) {
    throw new Error('JS 异常: ' + JSON.stringify(r.exceptionDetails).slice(0, 400))
  }
  return r.result?.value
}

function check(label, ok, detail = '') {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${label}${detail ? '  → ' + detail : ''}`)
  if (!ok) process.exitCode = 1
  return ok
}

const PAGE_TEST = `(async () => {
  const mod = await import('/src/engine/gl-background.ts')
  const W = 200, H = 200

  const cv = document.createElement('canvas')
  document.body.appendChild(cv)
  const glb = new mod.GlBackground(cv)
  const gl = cv.getContext('webgl')

  const readPixels = () => {
    const px = new Uint8Array(cv.width * cv.height * 4)
    gl.readPixels(0, 0, cv.width, cv.height, gl.RGBA, gl.UNSIGNED_BYTE, px)
    return px
  }
  // 图像坐标 (x 向右, y 向下) → readPixels 下标（readPixels 原点在左下）
  const at = (px, x, y) => {
    const i = ((H - 1 - y) * W + x) * 4
    return [px[i], px[i + 1], px[i + 2]]
  }
  const variance = (px, x0, x1, y0, y1) => {
    let n = 0, s = 0, s2 = 0
    for (let y = y0; y < y1; y++) {
      for (let x = x0; x < x1; x++) {
        const v = px[((H - 1 - y) * W + x) * 4]
        s += v; s2 += v * v; n++
      }
    }
    const m = s / n
    return s2 / n - m * m
  }

  // ── 1. 噪声图：白底 + 均匀噪声 + 一条黑线 ─────────────────────────
  const src = document.createElement('canvas'); src.width = W; src.height = H
  const sctx = src.getContext('2d')
  const img = sctx.createImageData(W, H)
  let seed = 12345
  const rnd = () => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed / 0x7fffffff }
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      const i = (y * W + x) * 4
      let v = 200 + (rnd() - 0.5) * 90
      if (x >= 95 && x < 105) v = 20          // 黑线（保边参照）
      img.data[i] = v; img.data[i+1] = v; img.data[i+2] = v; img.data[i+3] = 255
    }
  }
  sctx.putImageData(img, 0, 0)
  const bmp = await createImageBitmap(src)

  glb.draw(bmp)
  const raw = readPixels()
  const v0 = variance(raw, 20, 80, 20, 80)       // 平坦区（避开黑线）
  const line0 = at(raw, 100, 100)

  glb.setDenoise(1.0)
  const den = readPixels()
  const v1 = variance(den, 20, 80, 20, 80)
  const line1 = at(den, 100, 100)

  glb.setDenoise(0)
  const back = readPixels()
  const v2 = variance(back, 20, 80, 20, 80)

  // ── 2. 四象限彩色图：验证旋转方向 ─────────────────────────────────
  const q = document.createElement('canvas'); q.width = W; q.height = H
  const qctx = q.getContext('2d')
  qctx.fillStyle = '#ff0000'; qctx.fillRect(0, 0, W / 2, H / 2)        // 图像左上 红
  qctx.fillStyle = '#00ff00'; qctx.fillRect(W / 2, 0, W / 2, H / 2)    // 图像右上 绿
  qctx.fillStyle = '#0000ff'; qctx.fillRect(0, H / 2, W / 2, H / 2)    // 图像左下 蓝
  qctx.fillStyle = '#ffff00'; qctx.fillRect(W / 2, H / 2, W / 2, H / 2) // 图像右下 黄
  const qbmp = await createImageBitmap(q)

  const corners = (px) => ({
    tl: at(px, 50, 50), tr: at(px, 150, 50),
    bl: at(px, 50, 150), br: at(px, 150, 150),
  })

  glb.draw(qbmp)
  const rot0 = corners(readPixels())
  glb.setGeometry(90, false)
  const rot90 = corners(readPixels())
  const cw = cv.width, ch = cv.height
  glb.setGeometry(180, false)
  const rot180 = corners(readPixels())
  glb.setGeometry(270, false)
  const rot270 = corners(readPixels())
  glb.setGeometry(0, false)
  const rot0back = corners(readPixels())

  return {
    noise: { v0, v1, v2, line0, line1 },
    rotate: { rot0, rot90, rot180, rot270, rot0back, canvasSize: [cw, ch] },
  }
})()`

async function main() {
  for (let i = 0; i < 40; i++) {
    try {
      await fetch(`${CDP}/json/version`).then((r) => r.json())
      break
    } catch {
      await delay(500)
    }
  }
  const list = await fetch(`${CDP}/json/list`).then((r) => r.json())
  const page = list.find((t) => t.type === 'page')
  ws = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((r) => (ws.onopen = r))
  ws.onmessage = (ev) => {
    const m = JSON.parse(ev.data)
    if (m.id && pending.has(m.id)) {
      const p = pending.get(m.id)
      pending.delete(m.id)
      m.error ? p.rej(new Error(JSON.stringify(m.error))) : p.res(m.result)
    }
  }
  await send('Page.enable')
  await send('Runtime.enable')
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1440, height: 900, deviceScaleFactor: 1, mobile: false,
  })
  await send('Page.navigate', { url: APP })
  await delay(2500)

  const r = await evalJs(PAGE_TEST)

  console.log('\n--- 1. 降噪（平坦区方差） ---')
  console.log(`    原始方差 v0 = ${r.noise.v0.toFixed(1)}`)
  console.log(`    降噪后方差 v1 = ${r.noise.v1.toFixed(1)}`)
  console.log(`    关闭后回到   v2 = ${r.noise.v2.toFixed(1)}`)
  check('降噪显著压制噪声（v1 < v0×0.4）', r.noise.v1 < r.noise.v0 * 0.4,
    `${r.noise.v0.toFixed(1)} → ${r.noise.v1.toFixed(1)}`)
  check('关闭降噪后噪声恢复（v2 ≈ v0）',
    Math.abs(r.noise.v2 - r.noise.v0) < r.noise.v0 * 0.05,
    `v2=${r.noise.v2.toFixed(1)}`)
  check('黑线仍保留（降噪未糊掉边缘）',
    r.noise.line1[0] < r.noise.line0[0] + 12,
    `线中心 ${r.noise.line0[0]} → ${r.noise.line1[0]}`)

  const eq = (a, b) => a[0] === b[0] && a[1] === b[1] && a[2] === b[2]
  const R = r.rotate
  console.log('\n--- 2. 旋转 ---')
  console.log(`    0°  象限 tl=${R.rot0.tl} tr=${R.rot0.tr} bl=${R.rot0.bl} br=${R.rot0.br}`)
  console.log(`    90° tl=${R.rot90.tl} tr=${R.rot90.tr} bl=${R.rot90.bl} br=${R.rot90.br}`)
  console.log(`    180° tl=${R.rot180.tl} tr=${R.rot180.tr} bl=${R.rot180.bl} br=${R.rot180.br}`)
  console.log(`    270° tl=${R.rot270.tl} tr=${R.rot270.tr} bl=${R.rot270.bl} br=${R.rot270.br}`)
  check('0° 保持原样（左上=红）', eq(R.rot0.tl, [255, 0, 0]))
  check('90° 顺时针：左上←源左下(蓝)', eq(R.rot90.tl, [0, 0, 255]))
  check('90°：右上←源左上(红)', eq(R.rot90.tr, [255, 0, 0]))
  check('180°：左上←源右下(黄)', eq(R.rot180.tl, [255, 255, 0]))
  check('270°：左上←源右上(绿)', eq(R.rot270.tl, [0, 255, 0]))
  check('转回 0° 恢复原样', eq(R.rot0back.tl, [255, 0, 0]))

  console.log('\n完成。exitCode =', process.exitCode ?? 0)
  ws.close()
}

main().catch((e) => {
  console.error('验证脚本异常:', e.message)
  process.exit(1)
})
