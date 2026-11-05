<script setup lang="ts">
/**
 * 白板画布 v2：全屏批注层（覆盖在预览画面之上）。
 *
 * - strokes 栈：每笔记录 { color, width, points }，重绘/撤销/橡皮全走栈
 * - 工具模式（props.mode）：move=透传（无笔迹）；pen=批注；eraser=点线命中删除
 * - dpr 适配：坐标存 CSS 像素，绘制时按 devicePixelRatio 缩放，高分屏笔迹清晰
 * - 橡皮命中：点到线段距离 <= max(10, width/2 + 6) 删除整笔（希沃大屏手感）
 */
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'

export type BoardMode = 'move' | 'pen' | 'eraser'

interface Stroke {
  color: string
  width: number
  points: [number, number][]
}

const props = defineProps<{
  mode: BoardMode
  color: string
  width: number
}>()

const canvasRef = ref<HTMLCanvasElement | null>(null)
const strokes = ref<Stroke[]>([])

let drawing = false
let current: Stroke | null = null
let dpr = 1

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
  for (const s of strokes.value) {
    if (s.points.length < 2) continue
    ctx.strokeStyle = s.color
    ctx.lineWidth = s.width
    ctx.beginPath()
    ctx.moveTo(s.points[0]![0], s.points[0]![1])
    for (const [x, y] of s.points.slice(1)) ctx.lineTo(x, y)
    ctx.stroke()
  }
}

function pos(e: PointerEvent): [number, number] {
  const rect = canvasRef.value!.getBoundingClientRect()
  return [e.clientX - rect.left, e.clientY - rect.top]
}

function distToSeg(p: [number, number], a: [number, number], b: [number, number]): number {
  const [px, py] = p
  const [ax, ay] = a
  const [bx, by] = b
  const dx = bx - ax
  const dy = by - ay
  const len2 = dx * dx + dy * dy
  let t = len2 === 0 ? 0 : ((px - ax) * dx + (py - ay) * dy) / len2
  t = Math.max(0, Math.min(1, t))
  const cx = ax + t * dx
  const cy = ay + t * dy
  return Math.hypot(px - cx, py - cy)
}

function eraseAt(p: [number, number]) {
  const threshold = Math.max(10, props.width / 2 + 6)
  const before = strokes.value.length
  strokes.value = strokes.value.filter(
    (s) => !s.points.some((pt, i) => i > 0 && distToSeg(p, s.points[i - 1]!, pt) <= threshold),
  )
  if (strokes.value.length !== before) redraw()
}

function onDown(e: PointerEvent) {
  if (!active.value) return
  drawing = true
  canvasRef.value?.setPointerCapture(e.pointerId)
  const p = pos(e)
  if (props.mode === 'eraser') {
    eraseAt(p)
    return
  }
  current = { color: props.color, width: props.width, points: [p] }
  strokes.value.push(current)
}

function onMove(e: PointerEvent) {
  if (!drawing) return
  const p = pos(e)
  if (props.mode === 'eraser') {
    eraseAt(p)
    return
  }
  if (!current) return
  current.points.push(p)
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

/** 撤销最后一笔（BottomToolbar 调用） */
function undo() {
  if (!strokes.value.pop()) return
  redraw()
}

/** 清空全部批注 */
function clearAll() {
  strokes.value = []
  redraw()
}

defineExpose({ undo, clearAll })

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
</style>
