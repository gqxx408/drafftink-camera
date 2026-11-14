<script setup lang="ts">
/**
 * 全屏画面区（设计稿 camera-view-area）：
 * 预览帧（MJPEG 流直连优先 / preview:frame 事件回退）+ 几何 CSS 变换
 * + 未连接占位 + Whiteboard 批注覆盖层 + 拍照闪白 + 最近快照 + 状态徽标。
 *
 * 与 Rust apply_for_capture 同序：CSS `scaleX(-1) rotate(θ)` = 先旋转后镜像。
 */
import { computed, onMounted, ref, watch, type PropType } from 'vue'
import { Camera } from 'lucide-vue-next'
import Whiteboard from './Whiteboard.vue'
import WhiteboardCanvas from './WhiteboardCanvas.vue'
import PerspectiveOverlay from './PerspectiveOverlay.vue'
import type { LessonNoteInput } from '../lib/lesson-note'
import type { BoardMode } from './Whiteboard.vue'
import type { DocCamStore } from '../lib/useDocCam'
import type { VideoEngineStore } from '../lib/useVideoEngine'
import type { BoardStore } from '../lib/board'

const props = defineProps({
  store: { type: Object as PropType<DocCamStore>, required: true },
  videoStore: { type: Object as PropType<VideoEngineStore>, required: true },
  boardStore: { type: Object as PropType<BoardStore>, required: true },
  boardMode: { type: String as PropType<BoardMode>, required: true },
  boardColor: { type: String, required: true },
  boardWidth: { type: Number, required: true },
  /** 橡皮直径（px）：独立于笔触粗细 */
  eraserSize: { type: Number, required: true },
})

const emit = defineEmits<{
  /**
   * 批注笔画栈变化上报（撤销按钮禁用态 + 与图片时间戳比较决定撤销优先级）。
   * 必须走事件：expose 会把 ref 解包成快照值，父组件拿不到响应式更新。
   */
  (e: 'stroke-change', state: { canUndo: boolean; lastAt: number }): void
}>()

const boardPictures = computed(() => props.boardStore.pictures.value)

const preview = computed(() => props.store.preview.value)
const frameUrl = computed(() => props.store.frameUrl.value)
const streamUrl = computed(() => props.store.streamUrl.value)
const streamActive = computed(() => props.store.streamActive.value)
const videoShowHint = computed(() => props.videoStore.videoShowHint.value)
const videoHintText = computed(() => props.videoStore.hintText.value)

const frameStyle = computed(() => ({
  transform: `${preview.value?.mirror ? 'scaleX(-1) ' : ''}rotate(${preview.value?.rotateDeg ?? 0}deg)`,
}))

const previewMeta = computed(() => {
  // 改绑新视频引擎的真实状态：旧 useDocCam.preview 不随新链路更新，
  // 会停在陈旧默认值（如 640×480@15fps）。actual 优先（真实协商规格），回退 profile（请求档位）。
  const s = props.videoStore.status.value
  if (!s || s.state === 'idle') return ''
  const p = s.actual ?? s.profile
  const fmt = p.prefer_mjpeg ? 'MJPEG' : 'RAW'
  const src = s.source_id || 'UVC'
  return `${p.width}×${p.height} @${p.fps}fps · ${fmt} · ${src}`
})

// ── video-engine 层（v0.2/v0.3 新链路，与旧预览并存）────────────────
const videoCanvas = ref<HTMLCanvasElement | null>(null)
/** 画面视图变换包裹层（缩放/平移的 transform 作用对象） */
const videoStage = ref<HTMLDivElement | null>(null)
const videoActive = computed(() => props.videoStore.videoActive.value)
const videoStateLabel = computed(() => props.videoStore.stateLabel.value)
const videoSourceName = computed(
  () => props.videoStore.status.value?.source_id ?? '',
)

onMounted(() => {
  if (videoCanvas.value) props.videoStore.attachCanvas(videoCanvas.value)
  if (videoStage.value) props.videoStore.attachStage(videoStage.value)
})
// v-if/v-show 挂载后重新绑定（组件热切换时 canvas / stage 元素可能重建）
watch(videoCanvas, (el) => props.videoStore.attachCanvas(el))
watch(videoStage, (el) => props.videoStore.attachStage(el))

// ── 画面视图变换：缩放 + 平移 ──────────────────────────────────────
// 缩放（滚轮 / 按钮）作用于 .video-stage 的 CSS transform；移动模式下
// 拖拽指针即平移。锚点缩放保持光标下的内容点不动（store.zoomBy 内部计算）。
const viewScale = computed(() => props.videoStore.viewScale.value)
const viewPanX = computed(() => props.videoStore.viewPanX.value)
const viewPanY = computed(() => props.videoStore.viewPanY.value)
const zoomPercent = computed(() => Math.round(viewScale.value * 100))

const stageStyle = computed(() => ({
  transform: `translate(${viewPanX.value}px, ${viewPanY.value}px) scale(${viewScale.value})`,
  transformOrigin: '0 0',
}))

/** 滚轮缩放：以光标在 stage 内的坐标为锚点 */
function onWheel(e: WheelEvent) {
  const stage = videoStage.value
  if (!stage) return
  const rect = stage.getBoundingClientRect()
  const ax = e.clientX - rect.left
  const ay = e.clientY - rect.top
  const factor = e.deltaY < 0 ? 1.15 : 1 / 1.15
  props.videoStore.zoomBy(factor, ax, ay)
}

// ── 软件几何 → 新引擎渲染层 ────────────────────────────────────────
// 旋转/镜像的事实来源是 Rust AppState.geometry（文档 §7），拍照落盘走同一套。
// 旧 <img> 预览用 CSS transform，新引擎 canvas 用 shader 像素级变换；
// 两条路径消费同一个状态源，切换链路时角度不丢。
watch(
  () => {
    const p = props.store.preview.value
    return [p?.rotateDeg ?? 0, p?.mirror ?? false] as const
  },
  ([deg, mirror]) => props.videoStore.setGeometry(deg, mirror),
  { immediate: true },
)

// 移动模式拖拽平移（仅在 boardMode === 'move' 时生效；其它模式由白板层捕获指针）
let dragging = false
let lastX = 0
let lastY = 0
function onStagePointerDown(e: PointerEvent) {
  if (props.boardMode !== 'move') return
  dragging = true
  lastX = e.clientX
  lastY = e.clientY
  videoStage.value?.setPointerCapture(e.pointerId)
}
function onStagePointerMove(e: PointerEvent) {
  if (!dragging) return
  const dx = e.clientX - lastX
  const dy = e.clientY - lastY
  lastX = e.clientX
  lastY = e.clientY
  props.videoStore.panBy(dx, dy)
}
function onStagePointerUp(e: PointerEvent) {
  if (!dragging) return
  dragging = false
  videoStage.value?.releasePointerCapture(e.pointerId)
}

// ── 白板批注层 ────────────────────────────────────────────────────
// App 需要命令式地撤销/清除笔画：Whiteboard 用 defineExpose 暴露方法，
// 这里持 ref 并转发。（此前 App 侧的 whiteboardRef 从未挂到组件上，
//   导致 onUndo 里 whiteboardRef.value?.undo() 恒为 no-op，笔画撤销完全失效。）
const whiteboardRef = ref<InstanceType<typeof Whiteboard> | null>(null)
const whiteboardCanvasRef = ref<InstanceType<typeof WhiteboardCanvas> | null>(null)

/**
 * 收集课堂留痕所需的所有运行时状态（不新建模型）。
 * 批注层/图片层各自导出自己的 PNG，几何状态从既有 store 读取。
 */
async function gatherLessonNote(): Promise<LessonNoteInput> {
  const wb = await whiteboardRef.value?.exportSnapshot()
  if (!wb) throw new Error('批注层尚未就绪')
  const basePng = (await whiteboardCanvasRef.value?.exportBasePng()) ?? new Uint8Array()
  return {
    whiteboard: wb,
    basePng,
    pictures: props.boardStore.pictures.value.map((p) => ({ ...p })),
    geometry: {
      mirror: props.store.preview.value?.mirror ?? false,
      rotateDeg: props.store.preview.value?.rotateDeg ?? 0,
      perspective: props.videoStore.perspectiveEnabled.value,
      denoise: props.videoStore.denoiseStrength.value,
    },
    appVersion: '0.1.0',
  }
}

/** 撤销最后一笔批注 */
function undoStroke(): boolean {
  return whiteboardRef.value?.undo() ?? false
}

/** 清除全部批注笔迹 */
function clearStrokes(): void {
  whiteboardRef.value?.clearAll()
}

/** 转发白板笔画栈变化（模板里不能写 TS 类型注解，故在 script 内转发） */
function onStrokeChange(s: { canUndo: boolean; lastAt: number }) {
  emit('stroke-change', s)
}

defineExpose({ undoStroke, clearStrokes, gatherLessonNote })

function zoomIn() {
  props.videoStore.zoomBy(1.25)
}
function zoomOut() {
  props.videoStore.zoomBy(1 / 1.25)
}
function fitReset() {
  props.videoStore.resetView()
}
</script>

<template>
  <section class="camera-view camera-grid-bg">
    <!-- 未连接 / 信号丢失占位（灰底 + 请连接展台，覆盖在 canvas 之上） -->
    <div v-if="videoShowHint" class="placeholder">
      <div class="placeholder-icon">
        <Camera class="placeholder-camera" />
      </div>
      <p class="placeholder-text">{{ videoHintText }}</p>
    </div>

    <!-- 画面视图变换包裹层：缩放 + 平移统一作用于此（含新旧两条预览链路） -->
    <div
      class="video-stage"
      :class="{ 'is-move': boardMode === 'move' }"
      :style="stageStyle"
      ref="videoStage"
      @wheel.prevent="onWheel"
      @pointerdown="onStagePointerDown"
      @pointermove="onStagePointerMove"
      @pointerup="onStagePointerUp"
      @pointercancel="onStagePointerUp"
    >
      <!-- 预览帧：MJPEG 流直连优先，失败回落事件帧 -->
      <img
        v-if="streamActive"
        :src="streamUrl"
        class="frame"
        :style="frameStyle"
        alt="展台预览"
        draggable="false"
        @error="store.streamFailed.value = true"
      />
      <img
        v-else-if="frameUrl"
        :src="frameUrl"
        class="frame"
        :style="frameStyle"
        alt="展台预览"
        draggable="false"
      />

      <!-- video-engine 层（WebGL 背景纹理 + 灰屏占位，v-if 挂载即渲染灰底） -->
      <canvas
        v-if="videoActive"
        ref="videoCanvas"
        class="frame video-canvas"
      />
    </div>

    <!-- 主白板画布（M1.5 融合主干：拍照入白板，z-index:8 在视频与批注之间） -->
    <WhiteboardCanvas ref="whiteboardCanvasRef" :pictures="boardPictures" />

    <!-- 批注覆盖层 -->
    <Whiteboard
      ref="whiteboardRef"
      :mode="boardMode"
      :color="boardColor"
      :width="boardWidth"
      :eraser-size="eraserSize"
      @change="onStrokeChange"
    />

    <!-- 透视校正四角拖拽层：必须放在 .video-stage 外（stage 的 transform 会创建
         层叠上下文，放内部会被批注层盖住），手动套同一 stageStyle 跟随缩放平移 -->
    <PerspectiveOverlay
      v-if="videoStore.perspectiveEnabled.value"
      :video-store="videoStore"
      :canvas-el="videoCanvas"
      :style="stageStyle"
    />

    <!-- 右上角状态徽标 -->
    <div class="corner-badges">
      <span v-if="videoActive" class="badge video">
        {{ videoStateLabel }}<template v-if="videoSourceName"> · {{ videoSourceName }}</template>
      </span>
      <span v-if="preview?.detectedModel" class="badge seewo">
        希沃 {{ preview.detectedModel }}
      </span>
      <span class="badge" :class="store.probe.value?.backend">
        {{ store.backendLabel.value }}
      </span>
    </div>

    <!-- 画面元信息（左下角） -->
    <span v-if="previewMeta" class="view-meta">{{ previewMeta }}</span>

    <!-- 最近快照缩略图（左上角） -->
    <div v-if="store.lastSnapshot.value" class="thumb-card">
      <img
        :src="`data:image/png;base64,${store.lastSnapshot.value.thumbnail}`"
        class="thumb"
        alt="最近快照"
        draggable="false"
      />
      <div class="thumb-meta">
        <div class="thumb-title">最近快照</div>
        <div class="thumb-path" :title="store.lastSnapshot.value.path">
          {{ store.lastSnapshot.value.path.split(/[\\/]/).pop() }}
        </div>
      </div>
    </div>

    <!-- 缩放控制（滚轮缩放 / 按钮缩放 / 复位，桌面端常用手势） -->
    <div class="zoom-controls">
      <button class="zoom-btn" type="button" title="放大" @click="zoomIn">＋</button>
      <div class="zoom-readout">{{ zoomPercent }}%</div>
      <button class="zoom-btn" type="button" title="缩小" @click="zoomOut">－</button>
      <button
        class="zoom-btn reset"
        type="button"
        title="复位（1:1 填满）"
        :disabled="viewScale <= 1"
        @click="fitReset"
      >
        ⤢
      </button>
    </div>

    <!-- 拍照闪白层 -->
    <Transition name="flash">
      <div v-if="store.flashing.value || videoStore.flashing.value" class="flash" />
    </Transition>
  </section>
</template>

<style scoped>
.camera-view {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: hidden;
  background: var(--brand-background);
}

.camera-grid-bg {
  background-image:
    linear-gradient(rgba(255, 255, 255, 0.03) 1px, transparent 1px),
    linear-gradient(90deg, rgba(255, 255, 255, 0.03) 1px, transparent 1px);
  background-size: 40px 40px;
}

.placeholder {
  position: absolute;
  inset: 0;
  z-index: 6;
  background: #17171a;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 16px;
  text-align: center;
}

.placeholder-icon {
  width: 80px;
  height: 80px;
  border-radius: 50%;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(59, 130, 246, 0.1);
}

.placeholder-camera {
  width: 40px;
  height: 40px;
  color: var(--brand-muted-foreground);
}

.placeholder-text {
  font-size: 18px;
  color: var(--brand-muted-foreground);
}

.frame {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: contain;
  transition: transform 0.25s ease;
  user-select: none;
}

/* 画面视图变换包裹层：CSS transform（translate + scale）统一缩放/平移
   视频画布与旧 <img>，不改动 WebGL 渲染器。origin:0 0 使平移/锚点缩放数学简洁。 */
.video-stage {
  position: absolute;
  inset: 0;
  will-change: transform;
  /* 拖拽平移需要：禁止浏览器把指针移动当成滚动/缩放手势（尤其触控板/触屏） */
  touch-action: none;
}

/* 仅在移动模式下把指针事件交给 stage 拖拽（其它模式白板层（z-index:15）捕获并批注） */
.video-stage.is-move {
  cursor: grab;
}

.video-stage.is-move:active {
  cursor: grabbing;
}

/* video-engine WebGL 层：引擎运行时盖住旧预览，批注层（z-index 更高的兄弟节点）继续叠加 */
.video-canvas {
  z-index: 5;
  background: #17171a;
}

.badge.video {
  border-color: #22c55e;
  color: #22c55e;
}

.corner-badges {
  position: absolute;
  top: 12px;
  right: 12px;
  display: flex;
  gap: 8px;
  z-index: 10;
}

.badge {
  font-size: 11px;
  font-weight: 500;
  padding: 4px 10px;
  border-radius: 999px;
  border: 1px solid var(--brand-border);
  color: var(--brand-muted-foreground);
  background: rgba(15, 23, 42, 0.75);
}

.badge.mock,
.badge.seewo {
  border-color: var(--brand-primary);
  color: var(--brand-primary-hover);
}

.view-meta {
  position: absolute;
  left: 12px;
  bottom: 10px;
  font-size: 11px;
  color: var(--brand-muted-foreground);
  background: rgba(15, 23, 42, 0.75);
  padding: 3px 10px;
  border-radius: 999px;
  pointer-events: none;
  z-index: 10;
}

/* 缩放控制条：固定在右下角（避开 toolbar 80px，留 12px 余量） */
.zoom-controls {
  position: absolute;
  right: 16px;
  bottom: 92px;
  z-index: 12;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 6px 4px;
  border-radius: var(--brand-radius-md);
  border: 1px solid var(--brand-border);
  background: rgba(15, 23, 42, 0.78);
  backdrop-filter: blur(8px);
  -webkit-backdrop-filter: blur(8px);
}

.zoom-btn {
  width: 36px;
  height: 36px;
  border: none;
  border-radius: 8px;
  background: transparent;
  color: var(--brand-foreground);
  font-size: 19px;
  line-height: 1;
  cursor: pointer;
  user-select: none;
  transition: background 0.15s ease, color 0.15s ease;
}

.zoom-btn:hover:not(:disabled) {
  background: rgba(59, 130, 246, 0.25);
  color: #ffffff;
}

.zoom-btn:disabled {
  opacity: 0.4;
  cursor: default;
}

.zoom-readout {
  font-size: 11px;
  color: var(--brand-muted-foreground);
  min-width: 36px;
  text-align: center;
}

.thumb-card {
  position: absolute;
  top: 12px;
  left: 12px;
  display: flex;
  gap: 10px;
  align-items: center;
  padding: 8px;
  border: 1px solid var(--brand-border);
  border-radius: var(--brand-radius-lg);
  background: rgba(30, 41, 59, 0.9);
  z-index: 10;
}

.thumb {
  width: 72px;
  height: 54px;
  object-fit: cover;
  border-radius: 6px;
  border: 1px solid var(--brand-border);
}

.thumb-meta {
  min-width: 0;
  font-size: 11px;
  color: var(--brand-muted-foreground);
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.thumb-title {
  color: var(--brand-foreground);
  font-weight: 600;
}

.thumb-path {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 150px;
}

.flash {
  position: absolute;
  inset: 0;
  background: #fff;
  z-index: 20;
}

.flash-enter-active {
  transition: opacity 0.2s ease-out;
}

.flash-leave-active {
  transition: opacity 0.2s ease-in;
}

.flash-enter-from,
.flash-leave-to {
  opacity: 0;
}

.flash-enter-to,
.flash-leave-from {
  opacity: 1;
}
</style>
