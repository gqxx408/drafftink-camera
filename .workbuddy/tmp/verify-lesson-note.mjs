/**
 * 课堂留痕笔记包端到端验收（Edge headless + CDP）。
 *
 * 浏览器里直接调用项目真实的 `buildLessonNote`（含手写 ZIP writer），
 * 把 zip 字节以 base64 传回 Node 写盘；随后由 Python zipfile + tomllib
 * 做**独立实现**的解包验证，确保格式是真正开放的（不依赖本项目代码）。
 *
 * 前置：vite 5199 + Edge CDP 9222。
 */
import { writeFileSync } from 'node:fs'
import { setTimeout as delay } from 'node:timers/promises'
const CDP = 'http://127.0.0.1:9222'
const APP = 'http://127.0.0.1:5199/'
const OUT = 'C:/My-project/My-Project/My-project/drafftink-camera/.workbuddy/tmp/lesson-note-test.zip'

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

const PAGE_TEST = `(async () => {
  const { buildLessonNote } = await import('/src/lib/lesson-note.ts')
  const W = 320, H = 200

  const pngOf = (c) => new Promise((res, rej) => c.toBlob(async b => {
    if (!b) return rej(new Error('toBlob failed'))
    res(new Uint8Array(await b.arrayBuffer()))
  }, 'image/png'))
  const jpegOf = (c) => new Promise((res, rej) => c.toBlob(async b => {
    if (!b) return rej(new Error('toBlob failed'))
    res(new Uint8Array(await b.arrayBuffer()))
  }, 'image/jpeg', 0.9))

  // 图片层底图（浅灰 + 网格）
  const base = document.createElement('canvas'); base.width = W*2; base.height = H*2
  const bctx = base.getContext('2d')
  bctx.fillStyle = '#dddddd'; bctx.fillRect(0,0,base.width,base.height)
  bctx.strokeStyle = '#aaaaaa'
  for (let x=0; x<base.width; x+=40) { bctx.beginPath(); bctx.moveTo(x,0); bctx.lineTo(x,base.height); bctx.stroke() }

  // 批注层（透明背景 + 红线）
  const ann = document.createElement('canvas'); ann.width = W*2; ann.height = H*2
  const actx = ann.getContext('2d')
  actx.strokeStyle = '#ef4444'; actx.lineWidth = 8; actx.lineCap = 'round'
  actx.beginPath(); actx.moveTo(40,40); actx.lineTo(500,320); actx.stroke()

  // 两张拍照原图（JPEG）
  const pics = []
  for (let k = 0; k < 2; k++) {
    const c = document.createElement('canvas'); c.width = 64; c.height = 48
    const x = c.getContext('2d')
    x.fillStyle = k === 0 ? '#3b82f6' : '#22c55e'; x.fillRect(0,0,64,48)
    x.fillStyle = '#ffffff'; x.font = '20px sans-serif'; x.fillText(String(k+1), 20, 30)
    pics.push({
      id: 'pic-'+k, tag: k === 0 ? 'camera' : 'generic',
      path: '', width: 64, height: 48, seq: k+1,
      jpeg: await jpegOf(c), row: 0, col: k,
    })
  }

  const strokes = [
    { type:'pen', color:'#ef4444', width:6, tMs:1200,
      points:[[20,20],[40,40],[60,55]], pointDtMs:[0,16,33] },
    { type:'pen', color:'#3b82f6', width:4, tMs:3400,
      points:[[100,80],[140,90]], pointDtMs:[0,22] },
    { type:'eraser', color:'', width:24, tMs:5100,
      points:[[45,42],[50,45]], pointDtMs:[0,18] },
  ]

  const zip = await buildLessonNote({
    whiteboard: {
      strokes, canvasW: W, canvasH: H,
      annotationPng: await pngOf(ann),
      sessionStartedAt: Date.now() - 6000,
    },
    basePng: await pngOf(base),
    pictures: pics,
    geometry: { mirror: false, rotateDeg: 90, perspective: true, denoise: 0.7 },
    appVersion: '0.1.0',
  })

  // base64（分块避免 spread 溢出）
  let s = ''
  for (let i=0;i<zip.length;i+=0x8000) s += String.fromCharCode(...zip.subarray(i,i+0x8000))
  return { b64: btoa(s), size: zip.length }
})()`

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
const bytes = Buffer.from(r.b64, 'base64')
writeFileSync(OUT, bytes)
console.log(`笔记包已写出: ${OUT}`)
console.log(`大小: ${bytes.length} 字节 (${(bytes.length / 1024).toFixed(1)} KB)`)
console.log(`ZIP 魔数: ${bytes.subarray(0, 4).toString('hex')} (应为 504b0304)`)
ws.close()
