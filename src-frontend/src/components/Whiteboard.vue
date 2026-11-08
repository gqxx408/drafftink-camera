<script setup lang="ts">
/**
 * 白板画布 v2：全屏批注层（覆盖在预览画面之上）。
 *
 * - strokes 栈：每笔记录 { type, color, width, points }，重绘/撤销全走栈
 * - 工具模式（props.mode）：move=透传（无笔迹）；pen=批注；eraser=像素级擦除
 * - 橡皮像素级：globalCompositeOperation='destination-out' 真擦画布像素（不删整笔）；
 *   橡皮笔迹作为 eraser 类型笔画入栈，可随撤销整笔回退（撤销橡皮=恢复被擦内容）
 * - dpr 适配：坐标存 CSS 像素，绘制时按 devicePixelRatio 缩放，高分屏笔迹清晰
 */
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'

export type BoardMode = 'move' | 'pen' | 'eraser'

interface Stroke {
  type: 'pen' | 'eraser'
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

// 橡皮改为像素级 destination-out（见 onDown / onMove / redraw），不再做整笔命中删除

function onDown(e: PointerEvent) {
  if (!active.value) return
  drawing = true
  canvasRef.value?.setPointerCapture(e.pointerId)
  const p = pos(e)
  if (props.mode === 'eraser') {
    // 像素级擦除：destination-out 把首点处像素真擦掉（alpha 清零）
    const ctx = ctx2d()
    if (ctx) {
      ctx.save()
      ctx.globalCompositeOperation = 'destination-out'
      ctx.fillStyle = '#000'
      ctx.beginPath()
      ctx.arc(p[0], p[1], Math.max(1, props.width / 2), 0, Math.PI * 2)
      ctx.fill()
      ctx.restore()
    }
    current = { type: 'eraser', color: '', width: props.width, points: [p] }
    strokes.value.push(current)
    return
  }
  current = { type: 'pen', color: props.color, width: props.width, points: [p] }
  strokes.value.push(current)
}

function onMove(e: PointerEvent) {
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
