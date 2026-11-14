<script setup lang="ts">
/**
 * 白板画布 v2：全屏批注层（覆盖在预览画面之上）。
 *
 * - strokes 栈：每笔记录 { type, color, width, points, tMs, pointDtMs }，
 *   重绘/撤销全走栈；时间戳供「课堂留痕」导出为可回放笔迹时间线
 * - 工具模式（props.mode）：move=透传（无笔迹）；pen=批注；eraser=像素级擦除
 * - 橡皮像素级：globalCompositeOperation='destination-out' 真擦画布像素（不删整笔）；
 *   橡皮笔迹作为 eraser 类型笔画入栈，可随撤销整笔回退（撤销橡皮=恢复被擦内容）
 * - dpr 适配：坐标存 CSS 像素，绘制时按 devicePixelRatio 缩放，高分屏笔迹清晰
 */
import { computed, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import type { StrokeRecord, WhiteboardSnapshot } from '../lib/lesson-note'

export type BoardMode = 'move' | 'pen' | 'eraser'

/** 笔迹 = 课堂留痕导出的 StrokeRecord（含逐笔时间戳，单一数据模型） */
type Stroke = StrokeRecord

/**
 * 撤销操作条目。
 * 之所以不直接用「笔画栈」当撤销栈：清除全部笔迹是一次**可撤销**的操作，
 * 它需要在撤销时整体恢复清除前的画面，故必须连快照一起存。
 */
type Op =
  | { kind: 'stroke' }
  | { kind: 'clear'; snapshot: Stroke[] }

function cloneStroke(s: Stroke): Stroke {
  return {
    type: s.type,
    color: s.color,
    width: s.width,
    tMs: s.tMs,
    pointDtMs: [...s.pointDtMs],
    points: s.points.map((p) => [p[0], p[1]] as [number, number]),
  }
}

/**
 * 会话起点（epoch ms）：本组件实例生命周期内固定，所有笔迹 `tMs` 以此为基准。
 * 放在模块作用域会跨组件复用，导致卸载重挂后时间线基准漂移，故放在 setup 里。
 */
const sessionStart = Date.now()

/** 把当前批注层导出为 PNG（透明背景，仅笔迹；backing 尺寸 = CSS×dpr） */
function canvasPng(c: HTMLCanvasElement): Promise<Uint8Array> {
  return new Promise((resolve, reject) => {
    c.toBlob(
      async (blob) => {
        if (!blob) {
          reject(new Error('批注层 PNG 导出失败'))
          return
        }
        resolve(new Uint8Array(await blob.arrayBuffer()))
      },
      'image/png',
    )
  })
}

const props = defineProps<{
  mode: BoardMode
  color: string
  width: number
  /** 橡皮直径（px）：与笔触粗细独立，橡皮是覆盖面积、笔触是线条宽度 */
  eraserSize: number
}>()

const emit = defineEmits<{
  /**
   * 笔画栈变化上报。
   * 走事件而不是 expose 里的 ref：expose 会把 ref 解包成快照值（不响应式），
   * 无法驱动「撤销按钮禁用态」，也无法与图片时间戳比较后触发重算。
   */
  (e: 'change', state: { canUndo: boolean; lastAt: number }): void
}>()

const canvasRef = ref<HTMLCanvasElement | null>(null)
const strokes = ref<Stroke[]>([])
/** 撤销操作栈（clear 分支带清除前的快照） */
const ops: Op[] = []

let drawing = false
let current: Stroke | null = null
let dpr = 1

/** 最近一笔笔画的时刻（ms；0 = 尚无笔画） */
const lastAt = ref(0)

/** 橡皮光标：跟随指针的圆，指示当前擦除半径 */
const cursor = reactive({ x: 0, y: 0, visible: false })

function emitChange() {
  // 可撤销性看操作栈：清空后 strokes 为空，但「清除」这一步仍可撤销
  emit('change', { canUndo: ops.length > 0, lastAt: lastAt.value })
}

const active = computed(() => props.mode !== 'move')

function ctx2d(): CanvasRenderingContext2D | null {
  const c = canvasRef.value
  return c ? c.getContext('2d') : null
}

function resizeCanvas() {
  const c = canvasRef.value
  if (!c) return
  dpr = window.devicePixelRatio || 1
  const rect = c.getBoundingClientRect()
  // ⚠️ 只在尺寸**真的变化**时才写回 canvas.width/height。
  // 无条件写会重置画布并可能改变固有尺寸 → 触发 ResizeObserver 再次回调 →
  // resizeCanvas → … 的无限反馈循环，把渲染进程打满（表现为整窗无响应、
  // IPC 响应送不回 JS）。这是 ResizeObserver 的经典反模式。
  const w = Math.max(1, Math.floor(rect.width * dpr))
  const h = Math.max(1, Math.floor(rect.height * dpr))
  if (c.width !== w) c.width = w
  if (c.height !== h) c.height = h
  resizeCount++
  if (resizeCount % 50 === 0) {
    console.warn(`[whiteboard] resizeCanvas 已触发 ${resizeCount} 次（疑似 RO 反馈循环）`)
  }
  redraw()
}

function redraw() {
  const ctx = ctx2d()
  const c = canvasRef.value
  if (!ctx || !c) return
  ctx.setTransform(1, 0, 0, 1, 0, 0)
  ctx.clearRect(0, 0, c.width, c.height)
  ctx.scale(dpr, dpr)
  ctx.lineCap = 'round'
  ctx.lineJoin = 'round'
  // 1) 先画所有 pen 笔画（实色）
  for (const s of strokes.value) {
    if (s.type !== 'pen') continue
    if (s.points.length < 2) continue
    ctx.strokeStyle = s.color
    ctx.lineWidth = s.width
    ctx.beginPath()
    ctx.moveTo(s.points[0]![0], s.points[0]![1])
    for (const [x, y] of s.points.slice(1)) ctx.lineTo(x, y)
    ctx.stroke()
  }
  // 2) 再画所有 eraser 笔画：destination-out 真擦像素（像素级擦除）
  ctx.globalCompositeOperation = 'destination-out'
  ctx.strokeStyle = '#000'
  ctx.fillStyle = '#000'
  for (const s of strokes.value) {
    if (s.type !== 'eraser') continue
    ctx.lineWidth = s.width
    ctx.beginPath()
    if (s.points.length < 2) {
      const [x, y] = s.points[0]!
      ctx.arc(x, y, Math.max(1, s.width / 2), 0, Math.PI * 2)
      ctx.fill()
      continue
    }
    ctx.moveTo(s.points[0]![0], s.points[0]![1])
    for (const [x, y] of s.points.slice(1)) ctx.lineTo(x, y)
    ctx.stroke()
  }
  ctx.globalCompositeOperation = 'source-over'
}

function pos(e: PointerEvent): [number, number] {
  const rect = canvasRef.value!.getBoundingClientRect()
  return [e.clientX - rect.left, e.clientY - rect.top]
}

/**
 * 更新橡皮光标位置。
 * 坐标相对 canvas 的父容器（画面区），与光标 div 的 absolute 定位上下文一致。
 */
function updateCursor(e: PointerEvent): void {
  const c = canvasRef.value
  const host = c?.parentElement
  if (!c || !host) return
  const hr = host.getBoundingClientRect()
  cursor.x = e.clientX - hr.left
  cursor.y = e.clientY - hr.top
  cursor.visible = true
}

function onLeave(): void {
  cursor.visible = false
}

// 橡皮改为像素级 destination-out（见 onDown / onMove / redraw），不再做整笔命中删除

function onDown(e: PointerEvent) {
  if (!active.value) return
  drawing = true
  canvasRef.value?.setPointerCapture(e.pointerId)
  const p = pos(e)
  updateCursor(e)
  // 逐笔时间戳：相对会话起点；点级 dt 相对本笔落笔时刻
  const tMs = Date.now() - sessionStart
  if (props.mode === 'eraser') {
    // 像素级擦除：destination-out 把首点处像素真擦掉（alpha 清零）
    const ctx = ctx2d()
    if (ctx) {
      ctx.save()
      ctx.globalCompositeOperation = 'destination-out'
      ctx.fillStyle = '#000'
      ctx.beginPath()
      ctx.arc(p[0], p[1], Math.max(1, props.eraserSize / 2), 0, Math.PI * 2)
      ctx.fill()
      ctx.restore()
    }
    current = { type: 'eraser', color: '', width: props.eraserSize, points: [p], tMs, pointDtMs: [0] }
    strokes.value.push(current)
    ops.push({ kind: 'stroke' })
    lastAt.value = Date.now()
    emitChange()
    return
  }
  current = { type: 'pen', color: props.color, width: props.width, points: [p], tMs, pointDtMs: [0] }
  strokes.value.push(current)
  ops.push({ kind: 'stroke' })
  lastAt.value = Date.now()
  emitChange()
}

function onMove(e: PointerEvent) {
  // 光标跟随：悬停（未落笔）时也要更新，否则看不到当前橡皮大小
  updateCursor(e)
  if (!drawing) return
  const p = pos(e)
  if (props.mode === 'eraser') {
    if (!current) return
    // 像素级擦除：destination-out 把经过的像素真擦掉（增量画最后一段）
    const ctx = ctx2d()
    if (ctx) {
      const n = current.points.length
      ctx.save()
      ctx.globalCompositeOperation = 'destination-out'
      ctx.strokeStyle = '#000'
      ctx.lineWidth = current.width
      ctx.lineCap = 'round'
      ctx.lineJoin = 'round'
      ctx.beginPath()
      ctx.moveTo(current.points[n - 1]![0], current.points[n - 1]![1])
      ctx.lineTo(p[0], p[1])
      ctx.stroke()
      ctx.restore()
    }
    current.points.push(p)
    current.pointDtMs.push(Date.now() - sessionStart - current.tMs)
    return
  }
  if (!current) return
  current.points.push(p)
  current.pointDtMs.push(Date.now() - sessionStart - current.tMs)
  const ctx = ctx2d()
  if (!ctx) return
  // 增量画最后一段（不整幅重绘，保证流畅）
  const n = current.points.length
  if (n >= 2) {
    ctx.strokeStyle = current.color
    ctx.lineWidth = current.width
    ctx.lineCap = 'round'
    ctx.lineJoin = 'round'
    ctx.beginPath()
    ctx.moveTo(current.points[n - 2]![0], current.points[n - 2]![1])
    ctx.lineTo(p[0], p[1])
    ctx.stroke()
  }
}

function onUp() {
  drawing = false
  current = null
}

/**
 * 撤销上一步操作（由 App 经 CameraView 调用；返回是否真的撤掉一步）。
 * 按操作栈回退：一笔一笔地撤；「清除全部」则整体恢复清除前的快照。
 */
function undo(): boolean {
  const op = ops.pop()
  if (!op) return false
  if (op.kind === 'clear') {
    strokes.value = op.snapshot.map(cloneStroke)
  } else {
    strokes.value.pop()
  }
  redraw()
  emitChange()
  return true
}

/**
 * 清除全部批注笔迹（长按橡皮 → 滑块清除）。
 * 作为一步可撤销操作：保存清除前快照，撤销时整体恢复。
 */
function clearAll() {
  ops.push({ kind: 'clear', snapshot: strokes.value.map(cloneStroke) })
  strokes.value = []
  redraw()
  emitChange()
}

/**
 * 导出当前批注层快照（课堂留痕）。
 * 只序列化已有状态，不新建模型：笔迹时间线 + 坐标基准 + 透明 PNG。
 */
async function exportSnapshot(): Promise<WhiteboardSnapshot> {
  const c = canvasRef.value
  const rect = c?.getBoundingClientRect()
  return {
    strokes: strokes.value.map(cloneStroke),
    canvasW: Math.round(rect?.width ?? 0),
    canvasH: Math.round(rect?.height ?? 0),
    annotationPng: c ? await canvasPng(c) : new Uint8Array(),
    sessionStartedAt: sessionStart,
  }
}

defineExpose({ undo, clearAll, exportSnapshot })

let ro: ResizeObserver | null = null
/** RO 回调节流：一帧内最多处理一次（resizeCanvas 会写 canvas 尺寸，必须防抖） */
let roPending = false
/** resizeCanvas 触发计数（诊断：异常高频 = RO 反馈循环） */
let resizeCount = 0

onMounted(() => {
  resizeCanvas()
  ro = new ResizeObserver(() => {
    if (roPending) return
    roPending = true
    requestAnimationFrame(() => {
      roPending = false
      resizeCanvas()
    })
  })
  if (canvasRef.value) ro.observe(canvasRef.value)
})

onUnmounted(() => {
  ro?.disconnect()
  ro = null
})

watch(
  () => [props.mode, props.color, props.width] as const,
  () => redraw(),
)

// 离开橡皮模式时收起光标
watch(
  () => props.mode,
  (m) => {
    if (m !== 'eraser') cursor.visible = false
  },
)

defineOptions({ inheritAttrs: false })
</script>

<template>
  <canvas
    ref="canvasRef"
    class="board"
    :class="[{ pen: mode === 'pen', eraser: mode === 'eraser' }]"
    :style="{ pointerEvents: active ? 'auto' : 'none' }"
    @pointerdown="onDown"
    @pointermove="onMove"
    @pointerup="onUp"
    @pointercancel="onUp"
    @pointerleave="onLeave"
  />

  <!-- 橡皮光标：跟随指针的圆，指示当前擦除半径（不吃指针事件） -->
  <div
    v-if="mode === 'eraser'"
    class="eraser-cursor"
    :class="{ hidden: !cursor.visible }"
    :style="{
      left: `${cursor.x}px`,
      top: `${cursor.y}px`,
      width: `${eraserSize}px`,
      height: `${eraserSize}px`,
    }"
  />
</template>

<style scoped>
.board {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  touch-action: none;
  /* 关键：新视频引擎的 <canvas class="video-canvas"> 带 z-index:5，且默认 videoActive 后即渲染；
     白板批注层若为 z-auto 会被该画布压在下面并吃掉指针事件 → 画不出来。
     抬到 15：高于视频画布(5)/占位(6)/徽标(10)，低于拍照闪白(20)与工具栏弹层(50/100)，
     既保证批注可绘制，又不影响闪白与菜单。 */
  z-index: 15;
}

.board.pen {
  cursor: crosshair;
}

.board.eraser {
  cursor: cell;
}

/* 橡皮光标：与 canvas 同级（absolute 相对画面区），指示当前擦除半径。
   z-index 16：高于批注画布(15)，低于拍照闪白(20)与工具栏弹层(50)。 */
.eraser-cursor {
  position: absolute;
  transform: translate(-50%, -50%);
  border: 1.5px solid rgba(255, 255, 255, 0.9);
  border-radius: 50%;
  box-shadow:
    0 0 0 1px rgba(0, 0, 0, 0.45),
    inset 0 0 0 1px rgba(0, 0, 0, 0.25);
  pointer-events: none;
  z-index: 16;
  transition: opacity 0.15s ease;
}

.eraser-cursor.hidden {
  opacity: 0;
}
</style>
