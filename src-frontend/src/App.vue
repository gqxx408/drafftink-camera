<script setup lang="ts">
/**
 * App 壳（设计稿 app-shell）：全屏画面区 + 底部工具栏 + 弹出菜单互斥。
 */
import { computed, onMounted, onUnmounted, ref } from 'vue'
import CameraView from './components/CameraView.vue'
import BottomToolbar from './components/BottomToolbar.vue'
import ToastHost from './components/ToastHost.vue'
import { useDocCam } from './lib/useDocCam'
import { useVideoEngine } from './lib/useVideoEngine'
import { useBoard } from './lib/board'
import { pushToast } from './lib/toast'

const store = useDocCam()
/** M1.5 融合主干：主白板元素状态（拍照入白板），与 video 链路组合 */
const boardStore = useBoard()
/** video-engine 新链路（v0.2/v0.3）：台账 + WebGL 预览 + video 拍照，与旧链路并存 */
const videoStore = useVideoEngine(boardStore)

/** 当前打开的弹窗（批注/设置/橡皮大小/橡皮清除 互斥） */
type OpenMenu = 'annotation' | 'settings' | 'eraser-size' | 'eraser-clear' | null
const openMenu = ref<OpenMenu>(null)

/** 画面区 ref：撤销/清除笔画的方法要经 CameraView 转发到 Whiteboard */
const cameraViewRef = ref<InstanceType<typeof CameraView> | null>(null)

/**
 * 批注笔画状态（由 Whiteboard 的 change 事件上报）。
 * 走事件而非从 expose 直接读：expose 会把 ref 解包成快照值，父组件拿不到响应式更新。
 */
const strokeState = ref({ canUndo: false, lastAt: 0 })

function onStrokeChange(s: { canUndo: boolean; lastAt: number }) {
  strokeState.value = s
}

/** 是否有可撤销的内容（拍照元素或批注笔画） */
const canUndo = computed(() => strokeState.value.canUndo || boardStore.canUndo.value)

function toggleMenu(menu: 'annotation' | 'settings') {
  openMenu.value = openMenu.value === menu ? null : menu
  // 打开批注菜单即进入批注模式（希沃手感：菜单+笔一体）
  if (openMenu.value === 'annotation') store.toolMode.value = 'pen'
}

function setTool(mode: 'move' | 'pen' | 'eraser') {
  store.toolMode.value = mode
  // 切回移动时收起所有弹窗
  if (mode === 'move') openMenu.value = null
}

/** 橡皮按钮单击：切换「大小选择」菜单 */
function onEraserClick() {
  openMenu.value = openMenu.value === 'eraser-size' ? null : 'eraser-size'
  store.toolMode.value = 'eraser'
}

/** 橡皮按钮长按：打开「清除全部笔迹」菜单 */
function onEraserLongPress() {
  openMenu.value = 'eraser-clear'
  store.toolMode.value = 'eraser'
}

/** 确认清除全部批注笔迹 */
function onClearStrokes() {
  cameraViewRef.value?.clearStrokes()
  openMenu.value = null
  pushToast('已清除全部笔迹', 'ok')
}

/**
 * 撤销最近一步。
 * 拍照元素与批注笔画分属两个 store，谁后做谁先撤 —— 用各自的时间戳比较。
 */
function onUndo() {
  const strokeAt = strokeState.value.lastAt
  const picAt = boardStore.lastCaptureAt.value
  if (strokeState.value.canUndo && strokeAt >= picAt) {
    cameraViewRef.value?.undoStroke()
    return
  }
  if (boardStore.canUndo.value) {
    boardStore.undo()
    return
  }
  if (strokeState.value.canUndo) cameraViewRef.value?.undoStroke()
}

/** 点击工具栏与弹窗之外的位置 → 收起弹窗 */
function onDocPointerDown(e: PointerEvent) {
  const t = e.target as HTMLElement | null
  // .btn-wrapper 内含工具按钮及其弹出菜单（批注/橡皮/设置），点它们不收起
  if (t && typeof t.closest === 'function' && t.closest('.btn-wrapper')) return
  openMenu.value = null
}

onMounted(() => window.addEventListener('pointerdown', onDocPointerDown, true))
onUnmounted(() => window.removeEventListener('pointerdown', onDocPointerDown, true))
</script>

<template>
  <div class="app-shell">
    <!-- 主内容区：全屏画面 + 批注覆盖层；点击画面收起弹窗 -->
    <CameraView
      ref="cameraViewRef"
      :store="store"
      :video-store="videoStore"
      :board-store="boardStore"
      :board-mode="store.toolMode.value"
      :board-color="store.annotationColor.value"
      :board-width="store.annotationWidth.value"
      :eraser-size="store.eraserSize.value"
      @pointerdown="openMenu = null"
      @stroke-change="onStrokeChange"
    />

    <!-- 底部工具栏 -->
    <BottomToolbar
      :store="store"
      :video-store="videoStore"
      :open-menu="openMenu"
      :can-undo="canUndo"
      @set-tool="setTool"
      @toggle-menu="toggleMenu"
      @snapshot="videoStore.captureVideo()"
      @undo="onUndo"
      @eraser-click="onEraserClick"
      @eraser-longpress="onEraserLongPress"
      @clear-strokes="onClearStrokes"
    />

    <ToastHost />
  </div>
</template>

<style scoped>
.app-shell {
  display: flex;
  flex-direction: column;
  height: 100vh;
  width: 100vw;
}
</style>
