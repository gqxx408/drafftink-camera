/**
 * 课堂留痕 —— 单文件离线笔记包（zip）。
 *
 * 设计原则（同一内核的第二个出口，不新建状态/渲染路径）：
 *  - 只序列化**已有运行时状态**：白板笔迹栈、拍照图片、软件几何；
 *  - 开放格式：PNG 图片 + TOML 索引，无私有二进制、无绝对路径、无密钥；
 *  - 可回放：strokes.toml 带逐笔时间戳与点级 dt，manifest 带坐标基准；
 *  - 单个 zip：老师一键发家长群，不需要自己压缩。
 *
 * 包内结构：
 *   manifest.toml      索引 / schema 版本 / 会话与坐标基准 / 几何状态
 *   strokes.toml       笔迹时间线（可回放）
 *   board.png          批注合成图（可直接查看/发送）
 *   board-base.png     无批注底图（回放用）
 *   annotation.png     独立批注层（回放用，透明背景）
 *   images/NNN.png     每帧拍照原图
 *   README.txt         人读说明
 *
 * ZIP 用 store（不压缩）：PNG/JPEG 本已压缩，二次压缩几乎无收益，
 * 且省掉一个运行时依赖。仅实现写入所需的固定字段，UTF-8 文件名。
 */
import type { Picture } from './picture'

// ── 与 Whiteboard.vue 共用的导出数据模型 ────────────────────────────

export interface StrokeRecord {
  type: 'pen' | 'eraser'
  color: string
  width: number
  /** 相对会话起点的落笔时刻（ms） */
  tMs: number
  /** 各采样点相对落笔时刻的偏移（ms），与 points 等长 */
  pointDtMs: number[]
  /** 画面区 CSS 像素坐标 */
  points: [number, number][]
}

export interface WhiteboardSnapshot {
  strokes: StrokeRecord[]
  /** 笔迹坐标基准（画面区 CSS 像素） */
  canvasW: number
  canvasH: number
  /** 批注层 PNG（透明背景，仅笔迹；backing 尺寸 = CSS×dpr） */
  annotationPng: Uint8Array
  /** 会话起点（epoch ms），笔迹 t_ms 的基准 */
  sessionStartedAt: number
}

export interface LessonGeometry {
  mirror: boolean
  rotateDeg: number
  perspective: boolean
  denoise: number
}

export interface LessonNoteInput {
  whiteboard: WhiteboardSnapshot
  /** 图片层 PNG（backing 尺寸 = CSS×dpr） */
  basePng: Uint8Array
  pictures: Picture[]
  geometry: LessonGeometry
  appVersion: string
}

// ── 通用小工具 ──────────────────────────────────────────────────────

const enc = new TextEncoder()

function toBytes(s: string): Uint8Array {
  return enc.encode(s)
}

/** TOML basic string：JSON.stringify 的转义规则与 TOML 基本字符串兼容 */
function tomlStr(s: string): string {
  return JSON.stringify(s)
}

function tomlNum(n: number): string {
  if (!Number.isFinite(n)) return '0'
  return Number.isInteger(n) ? String(n) : n.toFixed(3)
}

function canvasToPngBytes(canvas: HTMLCanvasElement): Promise<Uint8Array> {
  return new Promise((resolve, reject) => {
    canvas.toBlob(
      async (blob) => {
        if (!blob) {
          reject(new Error('canvas.toBlob 返回空'))
          return
        }
        resolve(new Uint8Array(await blob.arrayBuffer()))
      },
      'image/png',
    )
  })
}

async function pngToBitmap(bytes: Uint8Array): Promise<ImageBitmap> {
  // 复制一份，避免 Blob 持有调用方可能为共享缓冲的视图
  const copy = new Uint8Array(bytes.length)
  copy.set(bytes)
  return createImageBitmap(new Blob([copy], { type: 'image/png' }))
}

/** 把任意 PNG 缩放到目标 CSS 尺寸（让 PNG 与笔迹坐标 1:1 对应） */
async function scalePng(
  bytes: Uint8Array,
  w: number,
  h: number,
): Promise<Uint8Array> {
  if (bytes.length === 0) return new Uint8Array()
  const bmp = await pngToBitmap(bytes)
  const c = document.createElement('canvas')
  c.width = Math.max(1, Math.round(w))
  c.height = Math.max(1, Math.round(h))
  const ctx = c.getContext('2d')!
  ctx.drawImage(bmp, 0, 0, c.width, c.height)
  bmp.close()
  return canvasToPngBytes(c)
}

/** JPEG 拍照原图 → PNG（开放格式统一） */
async function jpegToPng(jpeg: Uint8Array): Promise<Uint8Array> {
  const copy = new Uint8Array(jpeg.length)
  copy.set(jpeg)
  const bmp = await createImageBitmap(new Blob([copy], { type: 'image/jpeg' }))
  const c = document.createElement('canvas')
  c.width = bmp.width
  c.height = bmp.height
  c.getContext('2d')!.drawImage(bmp, 0, 0)
  bmp.close()
  return canvasToPngBytes(c)
}

// ── ZIP（store / method 0）──────────────────────────────────────────

interface ZipEntry {
  name: string
  data: Uint8Array
}

function crc32(data: Uint8Array): number {
  let c = 0xffffffff
  for (let i = 0; i < data.length; i++) {
    c ^= data[i]!
    for (let k = 0; k < 8; k++) {
      c = (c >>> 1) ^ (0xedb88320 & -(c & 1))
    }
  }
  return (c ^ 0xffffffff) >>> 0
}

function dosDateTime(d: Date): { time: number; date: number } {
  return {
    time: (d.getHours() << 11) | (d.getMinutes() << 5) | (d.getSeconds() >> 1),
    date:
      ((Math.max(1980, d.getFullYear()) - 1980) << 9) |
      ((d.getMonth() + 1) << 5) |
      d.getDate(),
  }
}

function u16(v: number): Uint8Array {
  return new Uint8Array([v & 0xff, (v >>> 8) & 0xff])
}

function u32(v: number): Uint8Array {
  return new Uint8Array([
    v & 0xff,
    (v >>> 8) & 0xff,
    (v >>> 16) & 0xff,
    (v >>> 24) & 0xff,
  ])
}

function concat(chunks: Uint8Array[]): Uint8Array {
  const total = chunks.reduce((n, c) => n + c.length, 0)
  const out = new Uint8Array(total)
  let off = 0
  for (const c of chunks) {
    out.set(c, off)
    off += c.length
  }
  return out
}

/** 生成标准 zip（可被系统解压/Python zipfile 读取）。 */
export function makeZip(entries: ZipEntry[]): Uint8Array {
  const { time, date } = dosDateTime(new Date())
  const locals: Uint8Array[] = []
  const centrals: Uint8Array[] = []
  let offset = 0

  for (const e of entries) {
    const name = toBytes(e.name)
    const crc = crc32(e.data)
    const size = e.data.length
    const local = concat([
      u32(0x04034b50),
      u16(20), // version needed
      u16(0x0800), // UTF-8 文件名
      u16(0), // method: store
      u16(time),
      u16(date),
      u32(crc),
      u32(size),
      u32(size),
      u16(name.length),
      u16(0), // extra len
      name,
      e.data,
    ])
    locals.push(local)

    centrals.push(
      concat([
        u32(0x02014b50),
        u16(20), // version made by
        u16(20), // version needed
        u16(0x0800),
        u16(0),
        u16(time),
        u16(date),
        u32(crc),
        u32(size),
        u32(size),
        u16(name.length),
        u16(0), // extra
        u16(0), // comment
        u16(0), // disk start
        u16(0), // internal attrs
        u32(0), // external attrs
        u32(offset),
        name,
      ]),
    )
    offset += local.length
  }

  const central = concat(centrals)
  const eocd = concat([
    u32(0x06054b50),
    u16(0),
    u16(0),
    u16(entries.length),
    u16(entries.length),
    u32(central.length),
    u32(offset),
    u16(0),
  ])
  return concat([...locals, central, eocd])
}

// ── TOML 索引 ───────────────────────────────────────────────────────

function buildManifest(
  input: LessonNoteInput,
  imageRows: { file: string; width: number; height: number; tag: string; row: number; col: number; seq: number }[],
): string {
  const wb = input.whiteboard
  const now = new Date()
  const started = new Date(wb.sessionStartedAt)
  const L: string[] = [
    '# Drafftink 课堂留痕 · 开放格式索引',
    `schema = ${tomlStr('drafftink-lesson-note/1')}`,
    `app = ${tomlStr('Drafftink Whiteboard')}`,
    `app_version = ${tomlStr(input.appVersion)}`,
    `exported_at = ${tomlStr(now.toISOString())}`,
    `session_started_at = ${tomlStr(started.toISOString())}`,
    `session_duration_ms = ${Math.max(0, Math.round(now.getTime() - wb.sessionStartedAt))}`,
    `image_format = ${tomlStr('png')}`,
    '',
    '[canvas]',
    `width = ${Math.round(wb.canvasW)}`,
    `height = ${Math.round(wb.canvasH)}`,
    `coordinate_space = ${tomlStr('css-px')}`,
    `note = ${tomlStr('笔迹坐标相对画面区左上角，单位 CSS 像素；回放时按此尺寸建画布或等比缩放')}`,
    '',
    '[geometry]',
    `mirror = ${input.geometry.mirror}`,
    `rotate_deg = ${Math.round(input.geometry.rotateDeg)}`,
    `perspective = ${input.geometry.perspective}`,
    `denoise = ${tomlNum(input.geometry.denoise)}`,
    '',
    '[board]',
    `base = ${tomlStr('board-base.png')}`,
    `annotation = ${tomlStr('annotation.png')}`,
    `composed = ${tomlStr('board.png')}`,
    `strokes = ${tomlStr('strokes.toml')}`,
    `stroke_count = ${wb.strokes.length}`,
    '',
  ]
  for (const r of imageRows) {
    L.push('[[images]]')
    L.push(`file = ${tomlStr(r.file)}`)
    L.push(`width = ${r.width}`)
    L.push(`height = ${r.height}`)
    L.push(`tag = ${tomlStr(r.tag)}`)
    L.push(`row = ${r.row}`)
    L.push(`col = ${r.col}`)
    L.push(`seq = ${r.seq}`)
    L.push('')
  }
  return L.join('\n')
}

function buildStrokes(wb: WhiteboardSnapshot): string {
  const L: string[] = [
    '# 笔迹时间线：按 t_ms 升序重放即可还原书写过程',
    `schema = ${tomlStr('drafftink-strokes/1')}`,
    `canvas_width = ${Math.round(wb.canvasW)}`,
    `canvas_height = ${Math.round(wb.canvasH)}`,
    `count = ${wb.strokes.length}`,
    `composite_order = ${tomlStr('pen-then-eraser-destination-out')}`,
    `note = ${tomlStr('先画全部 pen，再按栈序用 destination-out 重放 eraser；否则擦除效果不对')}`,
    '',
  ]
  for (const s of wb.strokes) {
    L.push('[[stroke]]')
    L.push(`type = ${tomlStr(s.type)}`)
    L.push(`color = ${tomlStr(s.color)}`)
    L.push(`width = ${tomlNum(s.width)}`)
    L.push(`t_ms = ${Math.round(s.tMs)}`)
    const pts = s.points
      .map(([x, y]) => `[${x.toFixed(2)}, ${y.toFixed(2)}]`)
      .join(', ')
    L.push(`points = [${pts}]`)
    L.push(`point_dt_ms = [${s.pointDtMs.map((v) => Math.round(v)).join(', ')}]`)
    L.push('')
  }
  return L.join('\n')
}

const README = `Drafftink 课堂留痕 · 离线笔记包

这是一份开放格式的课堂记录，可离线查看，不依赖 Drafftink 软件。

文件说明
  board.png          批注合成后的画面（可直接查看或转发）
  board-base.png     未加批注的底图
  annotation.png     独立批注层（透明背景）
  images/NNN.png     本节课每帧拍照原图
  strokes.toml       笔迹时间线（含逐笔时间戳，可按顺序回放书写过程）
  manifest.toml      索引：schema 版本、会话时间、画布坐标基准、几何状态

如何回放
  1. 读 manifest.toml 的 [canvas] width/height 作为坐标系基准；
  2. 以 board-base.png 为底图，按 strokes.toml 的 t_ms 升序绘制每一笔；
  3. pen 用实色描线，eraser 使用 destination-out 合成（先画完全部 pen 再重放橡皮）；
  4. 结果与 board.png 一致。

隐私说明
  包内不含本机绝对路径、账号、密钥或网络地址。
`

// ── 构建入口 ────────────────────────────────────────────────────────

/**
 * 构建笔记包 zip 字节（纯构建，不碰 IPC / 文件系统，可在浏览器里独立验证）。
 */
export async function buildLessonNote(input: LessonNoteInput): Promise<Uint8Array> {
  const wb = input.whiteboard
  const cssW = Math.max(1, Math.round(wb.canvasW))
  const cssH = Math.max(1, Math.round(wb.canvasH))

  // 三层 PNG 统一缩放到 CSS 尺寸，使 PNG 像素与笔迹坐标 1:1
  const [base, annotation] = await Promise.all([
    scalePng(input.basePng, cssW, cssH),
    scalePng(wb.annotationPng, cssW, cssH),
  ])

  // 合成图 = 底图 + 批注层
  const composed = await (async () => {
    if (base.length === 0 && annotation.length === 0) return new Uint8Array()
    const c = document.createElement('canvas')
    c.width = cssW
    c.height = cssH
    const ctx = c.getContext('2d')!
    if (base.length) {
      const b = await pngToBitmap(base)
      ctx.drawImage(b, 0, 0, cssW, cssH)
      b.close()
    }
    if (annotation.length) {
      const a = await pngToBitmap(annotation)
      ctx.drawImage(a, 0, 0, cssW, cssH)
      a.close()
    }
    return canvasToPngBytes(c)
  })()

  // 拍照原图 → PNG
  const imageRows: {
    file: string
    width: number
    height: number
    tag: string
    row: number
    col: number
    seq: number
  }[] = []
  const entries: ZipEntry[] = []
  for (let i = 0; i < input.pictures.length; i++) {
    const p = input.pictures[i]!
    const file = `images/${String(i + 1).padStart(3, '0')}.png`
    try {
      const png = await jpegToPng(p.jpeg)
      entries.push({ name: file, data: png })
      imageRows.push({
        file,
        width: p.width,
        height: p.height,
        tag: p.tag,
        row: p.row,
        col: p.col,
        seq: p.seq,
      })
    } catch (e) {
      console.warn('[lesson-note] 跳过无法解码的拍照帧', p.id, e)
    }
  }

  entries.push(
    { name: 'manifest.toml', data: toBytes(buildManifest(input, imageRows)) },
    { name: 'strokes.toml', data: toBytes(buildStrokes(wb)) },
    { name: 'README.txt', data: toBytes(README) },
    { name: 'board-base.png', data: base },
    { name: 'annotation.png', data: annotation },
    { name: 'board.png', data: composed },
  )
  return makeZip(entries)
}
