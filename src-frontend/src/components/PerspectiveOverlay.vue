<script setup lang="ts">
/**
 * PerspectiveOverlay —— 透视校正的四角拖拽层。
 *
 * 为什么放在 .video-stage **外面**（由 CameraView 挂成同级兄弟）：
 * .video-stage 带 CSS transform，会创建独立层叠上下文；角点层若塞进去，
 * 其内部 z-index 再高也压不过 stage 外的批注层（z-index:15），会被盖住。
 * 放外面后手动套同一份 stageStyle 即可跟随缩放/平移。
 *
 * 坐标：角点存归一化 [0,1]（相对画面纹理，与 shader v_uv 同空间）；
 * canvas 用 object-fit:contain 显示，故需按固有宽高比算出真正的内容矩形，
 * 否则角点会落在黑边上、校正结果错位。
 */
import { onBeforeUnmount, onMounted, ref, watch, type PropType } from 'vue'
import {
  clampPoint,
  cloneCorners,
  type Corners,
} from '../lib/homography'
import type { VideoEngineStore } from '../lib/useVideoEngine'

const props = defineProps({
  videoStore: { type: Object as PropType<VideoEngineStore>, required: true },
  /** WebGL 画布（读固有宽高比以还原 object-fit:contain 的内容矩形） */
  canvasEl: { type: Object as PropType<HTMLCanvasElement | null>, default: null },
})

const hostEl = ref<HTMLDivElement | null>(null)
/** 画面内容矩形（相对角点层左上角，CSS px，未计 stage 缩放） */
const rect = ref({ x: 0, y: 0, w: 1, h: 1 })

const CORNER_LABELS = ['1', '2', '3', '4']

function measure(): void {
  const host = hostEl.value
  if (!host) return
  const cw = host.clientWidth
  const ch = host.clientHeight
  if (cw <= 0 || ch <= 0) return
  const c = props.canvasEl
  // 无 WebGL 画布（引擎未启动 / 灰屏占位）时退回整个容器作为内容矩形，
  // 否则 rect 会停在初始 1×1，四个角点全挤在左上角无法拖拽。
  const ar = c && c.width > 0 && c.height > 0 ? c.width / c.height : cw / ch
  let dw: number, dh: number
  if (cw / ch > ar) {
    dh = ch
    dw = ch * ar
  } else {
    dw = cw
    dh = cw / ar
  }
  rect.value = { x: (cw - dw) / 2, y: (ch - dh) / 2, w: dw, h: dh }
}

// canvas 固有尺寸变化（分辨率切换 / 旋转）会由 GlBackground 直接写属性，
// 不会触发 ResizeObserver，故用 MutationObserver 捕获 width/height。
let mo: MutationObserver | null = null
let ro: ResizeObserver | null = null
let poll: number | null = null

onMounted(() => {
  measure()
  ro = new ResizeObserver(() => measure())
  if (hostEl.value) ro.observe(hostEl.value)
  mo = new MutationObserver(() => measure())
  if (props.canvasEl) {
    mo.observe(props.canvasEl, { attributes: true, attributeFilter: ['width', 'height'] })
  }
  window.addEventListener('resize', measure)
  // 兜底：画布元素被重建（v-if 切换）时重新挂监听
  poll = window.setInterval(measure, 500)
})

onBeforeUnmount(() => {
  ro?.disconnect()
  mo?.disconnect()
  window.removeEventListener('resize', measure)
  if (poll !== null) window.clearInterval(poll)
})

watch(() => props.canvasEl, (el) => {
  mo?.disconnect()
  if (el) {
    mo = new MutationObserver(() => measure())
    mo.observe(el, { attributes: true, attributeFilter: ['width', 'height'] })
  }
  measure()
})

watch(() => props.videoStore.rotateDeg.value, () => measure())

// ── 四角拖拽 ──────────────────────────────────────────────────────
let dragIndex = -1

function onDown(e: PointerEvent, i: number): void {
  e.preventDefault()
  e.stopPropagation()
  measure()
  dragIndex = i
  ;(e.currentTarget as Element).setPointerCapture(e.pointerId)
}

function onMove(e: PointerEvent): void {
  if (dragIndex < 0) return
  const host = hostEl.value
  if (!host) return
  // hostRect 已含 stage 的 translate + scale（transformOrigin: 0 0）；
  // 除以缩放倍率换算回未变换的局部坐标。
  const hr = host.getBoundingClientRect()
  const s = props.videoStore.viewScale.value || 1
  const lx = (e.clientX - hr.left) / s
  const ly = (e.clientY - hr.top) / s
  const r = rect.value
  const next: Corners = cloneCorners(props.videoStore.corners.value)
  next[dragIndex] = clampPoint({
    x: (lx - r.x) / Math.max(1, r.w),
    y: (ly - r.y) / Math.max(1, r.h),
  })
  props.videoStore.setCorners(next)
}

function onUp(): void {
  dragIndex = -1
}

function cornerPx(p: { x: number; y: number }): { x: number; y: number } {
  const r = rect.value
  return { x: p.x * r.w, y: p.y * r.h }
}

const pointsAttr = (): string =>
  props.videoStore.corners.value
    .map((p) => {
      const q = cornerPx(p)
      return `${q.x},${q.y}`
    })
    .join(' ')
</script>

<template>
  <div
    ref="hostEl"
    class="perspective-overlay"
    @pointermove="onMove"
    @pointerup="onUp"
    @pointercancel="onUp"
  >
    <svg
      class="overlay-svg"
      :style="{
        left: `${rect.x}px`,
        top: `${rect.y}px`,
        width: `${rect.w}px`,
        height: `${rect.h}px`,
      }"
    >
      <polygon :points="pointsAttr()" class="quad" />
      <g
        v-for="(p, i) in videoStore.corners.value"
        :key="i"
        :transform="`translate(${cornerPx(p).x}, ${cornerPx(p).y})`"
        class="corner"
        @pointerdown="onDown($event, i)"
      >
        <circle r="15" class="corner-halo" />
        <circle r="11" class="corner-dot" />
        <text text-anchor="middle" dominant-baseline="central" class="corner-label">
          {{ CORNER_LABELS[i] }}
        </text>
      </g>
    </svg>

    <!-- 重置入口放在画面内：拖角点会让设置菜单收起（App 的 pointerdown 捕获
         会关弹窗），菜单里的按钮届时不可达。 -->
    <div class="hint">
      拖动 1–4 号角点对齐文档四角
      <button class="reset-btn" type="button" @click="videoStore.resetCorners()">
        重置
      </button>
    </div>
  </div>
</template>

<style scoped>
.perspective-overlay {
  position: absolute;
  inset: 0;
  z-index: 18; /* 高于批注层(15)，低于拍照闪白(20) */
  pointer-events: none; /* 只有角点本身吃指针，批注/平移不受影响 */
  transform-origin: 0 0;
}

.overlay-svg {
  position: absolute;
  overflow: visible;
  pointer-events: none;
}

.quad {
  fill: rgba(59, 130, 246, 0.1);
  stroke: #60a5fa;
  stroke-width: 2;
  stroke-dasharray: 8 5;
}

.corner {
  pointer-events: auto;
  cursor: grab;
}

.corner:active {
  cursor: grabbing;
}

.corner-halo {
  fill: rgba(59, 130, 246, 0.25);
  stroke: rgba(255, 255, 255, 0.65);
  stroke-width: 1.5;
}

.corner-dot {
  fill: #ffffff;
  stroke: #3b82f6;
  stroke-width: 2.5;
}

.corner-label {
  fill: #1e3a8a;
  font-size: 12px;
  font-weight: 700;
  pointer-events: none;
  user-select: none;
}

.hint {
  position: absolute;
  left: 50%;
  bottom: 16px;
  transform: translateX(-50%);
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 8px 6px 14px;
  border-radius: 999px;
  background: rgba(15, 23, 42, 0.82);
  border: 1px solid var(--brand-border);
  color: var(--brand-foreground);
  font-size: 12px;
  white-space: nowrap;
  pointer-events: none;
}

.reset-btn {
  pointer-events: auto; /* 父级 hint 不吃指针，只有按钮可点 */
  padding: 3px 10px;
  border-radius: 999px;
  border: 1px solid var(--brand-border);
  background: rgba(59, 130, 246, 0.25);
  color: #ffffff;
  font-size: 12px;
  cursor: pointer;
}

.reset-btn:hover {
  background: rgba(59, 130, 246, 0.45);
}
</style>
