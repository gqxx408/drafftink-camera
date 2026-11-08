<script setup lang="ts">
/**
 * App 壳（设计稿 app-shell）：全屏画面区 + 底部工具栏 + 弹出菜单互斥。
 */
import { ref } from 'vue'
import CameraView from './components/CameraView.vue'
import BottomToolbar from './components/BottomToolbar.vue'
import ToastHost from './components/ToastHost.vue'
import { useDocCam } from './lib/useDocCam'
import { useVideoEngine } from './lib/useVideoEngine'
import { useBoard } from './lib/board'
import type Whiteboard from './components/Whiteboard.vue'

const store = useDocCam()
/** M1.5 融合主干：主白板元素状态（拍照入白板），与 video 链路组合 */
const boardStore = useBoard()
/** video-engine 新链路（v0.2/v0.3）：台账 + WebGL 预览 + video 拍照，与旧链路并存 */
const videoStore = useVideoEngine(boardStore)

/** 当前打开的弹窗（批注/设置互斥；点击画面区关闭） */
const openMenu = ref<'annotation' | 'settings' | null>(null)

const whiteboardRef = ref<InstanceType<typeof Whiteboard> | null>(null)

function toggleMenu(menu: 'annotation' | 'settings') {
  openMenu.value = openMenu.value === menu ? null : menu
  // 打开批注菜单即进入批注模式（希沃手感：菜单+笔一体）
  if (openMenu.value === 'annotation') store.toolMode.value = 'pen'
}

function setTool(mode: 'move' | 'pen' | 'eraser') {
  store.toolMode.value = mode
  // 切回移动时收起批注菜单
  if (mode === 'move' && openMenu.value === 'annotation') openMenu.value = null
}

function onUndo() {
  // 先撤白板元素（连拍一步撤），无元素可撤再撤批注笔画
  if (!boardStore.undo()) whiteboardRef.value?.undo()
}
</script>

<template>
  <div class="app-shell">
    <!-- 主内容区：全屏画面 + 批注覆盖层；点击画面收起弹窗 -->
    <CameraView
      :store="store"
      :video-store="videoStore"
      :board-store="boardStore"
      :board-mode="store.toolMode.value"
      :board-color="store.annotationColor.value"
      :board-width="store.annotationWidth.value"
      @pointerdown="openMenu = null"
    />

    <!-- 底部工具栏 -->
    <BottomToolbar
      :store="store"
      :video-store="videoStore"
      :open-menu="openMenu"
      @set-tool="setTool"
      @toggle-menu="toggleMenu"
      @snapshot="videoStore.captureVideo()"
      @undo="onUndo"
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
