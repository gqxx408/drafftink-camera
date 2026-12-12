<script setup lang="ts">
/**
 * 底部工具栏（设计稿 bottom-toolbar）：玻璃拟态 + 7 个 96×80 大按钮。
 * 弹出菜单（批注/设置）挂在对应按钮的 wrapper 内，向上弹出。
 */
import { computed, type PropType } from 'vue'
import { Hand, PenTool, Eraser, Undo2, Camera, Lightbulb, Settings } from 'lucide-vue-next'
import type { DocCamStore, ToolMode } from '../lib/useDocCam'
import type { VideoEngineStore } from '../lib/useVideoEngine'
import AnnotationPopup from './AnnotationPopup.vue'
import EraserPopup from './EraserPopup.vue'
import SettingsPopup from './SettingsPopup.vue'

const props = defineProps({
  store: { type: Object as PropType<DocCamStore>, required: true },
  /** video-engine 状态中心（台账面板用，v0.3） */
  videoStore: { type: Object as PropType<VideoEngineStore>, required: true },
  /** 弹窗控制：由 App 统一管理互斥（null = 无弹窗） */
  openMenu: {
    type: String as PropType<
      'annotation' | 'settings' | 'eraser-size' | 'eraser-clear' | null
    >,
    default: null,
  },
  /** 是否存在可撤销的内容（拍照元素或批注笔画） */
  canUndo: { type: Boolean, default: false },
  /** 课堂留痕是否正在导出（按钮禁用，防重复） */
  exporting: { type: Boolean, default: false },
})

const emit = defineEmits<{
  (e: 'set-tool', mode: ToolMode): void
  (e: 'toggle-menu', menu: 'annotation' | 'settings'): void
  (e: 'snapshot'): void
  (e: 'to-drn'): void
  (e: 'undo'): void
  /** 橡皮按钮单击：打开大小选择菜单 */
  (e: 'eraser-click'): void
  /** 橡皮按钮长按：打开清除全部笔迹菜单 */
  (e: 'eraser-longpress'): void
  /** 确认清除全部笔迹 */
  (e: 'clear-strokes'): void
  /** 课堂留痕：导出单文件离线笔记包 */
  (e: 'export-note'): void
}>()

const store = props.store

const toolMode = computed(() => store.toolMode.value)
const lightOn = computed(() => store.status.value?.lightOn === true)

// ── 橡皮按钮：单击 / 长按 区分 ──────────────────────────────────────
/** 长按阈值（ms）：超过即判为长按 → 打开「清除全部笔迹」菜单 */
const LONG_PRESS_MS = 500
/** 长按判定允许的指针位移（px）：超过说明用户在拖动按钮，不算长按 */
const LONG_PRESS_SLOP = 8

let pressTimer: number | null = null
let longPressed = false
let pressCancelled = false
let pressX = 0
let pressY = 0

function cancelPress(): void {
  if (pressTimer !== null) {
    window.clearTimeout(pressTimer)
    pressTimer = null
  }
}

function onEraserDown(e: PointerEvent): void {
  cancelPress()
  longPressed = false
  pressCancelled = false
  pressX = e.clientX
  pressY = e.clientY
  pressTimer = window.setTimeout(() => {
    pressTimer = null
    longPressed = true
    // 轻震动反馈（浏览器/设备不支持时静默忽略）
    navigator.vibrate?.(30)
    emit('eraser-longpress')
  }, LONG_PRESS_MS)
}

function onEraserMove(e: PointerEvent): void {
  if (pressTimer === null) return
  if (Math.hypot(e.clientX - pressX, e.clientY - pressY) > LONG_PRESS_SLOP) cancelPress()
}

function onEraserUp(): void {
  cancelPress()
  if (longPressed) return // 长按已处理，不再触发单击
  if (pressCancelled) return // 按下后移出按钮：意图不明，不作反应
  emit('eraser-click')
}

function onEraserCancel(): void {
  cancelPress()
  pressCancelled = true
  longPressed = false
}
</script>

<template>
  <footer class="bottom-toolbar toolbar-glass">
    <div class="toolbar-inner">
      <!-- 移动 -->
      <button
        class="toolbar-btn"
        :class="{ active: toolMode === 'move' }"
        type="button"
        title="移动模式（不批注）"
        @click="emit('set-tool', 'move')"
      >
        <span class="icon"><Hand class="icon-svg" /></span>
        <span class="label">移动</span>
      </button>

      <!-- 批注 + 弹出菜单 -->
      <div class="btn-wrapper">
        <button
          class="toolbar-btn"
          :class="{ active: toolMode === 'pen' || openMenu === 'annotation' }"
          type="button"
          @click="emit('toggle-menu', 'annotation')"
        >
          <span class="icon"><PenTool class="icon-svg" /></span>
          <span class="label">批注</span>
        </button>

        <AnnotationPopup
          v-if="openMenu === 'annotation'"
          :color="store.annotationColor.value"
          :width="store.annotationWidth.value"
          @pick-color="(c: string) => (store.annotationColor.value = c)"
          @pick-width="(w: number) => (store.annotationWidth.value = w)"
        />
      </div>

      <!-- 橡皮：单击选大小，长按清除全部笔迹 -->
      <div class="btn-wrapper">
        <button
          class="toolbar-btn"
          :class="{
            active: toolMode === 'eraser' || openMenu === 'eraser-size' || openMenu === 'eraser-clear',
          }"
          type="button"
          title="橡皮：单击选择大小，长按清除全部笔迹"
          @pointerdown="onEraserDown"
          @pointermove="onEraserMove"
          @pointerup="onEraserUp"
          @pointerleave="onEraserCancel"
          @pointercancel="onEraserCancel"
        >
          <span class="icon"><Eraser class="icon-svg" /></span>
          <span class="label">橡皮</span>
        </button>

        <EraserPopup
          v-if="openMenu === 'eraser-size'"
          mode="size"
          :size="store.eraserSize.value"
          @pick-size="(s: number) => (store.eraserSize.value = s)"
        />
        <EraserPopup
          v-else-if="openMenu === 'eraser-clear'"
          mode="clear"
          :size="store.eraserSize.value"
          @clear-all="emit('clear-strokes')"
        />
      </div>

      <!-- 撤销 -->
      <button
        class="toolbar-btn"
        type="button"
        title="撤销上一步"
        :disabled="!canUndo"
        @click="emit('undo')"
      >
        <span class="icon"><Undo2 class="icon-svg" /></span>
        <span class="label">撤销</span>
      </button>

      <!-- 拍照 -->
      <button
        class="toolbar-btn primary"
        type="button"
        :disabled="videoStore.busy.value"
        @click="emit('snapshot')"
      >
        <span class="icon"><Camera class="icon-svg" /></span>
        <span class="label">拍照</span>
      </button>

      <!-- 拍照流转到 drn 无限画布 -->
      <button
        class="toolbar-btn"
        type="button"
        title="拍照并送入 DRN 无限画布"
        :disabled="store.busy.value || videoStore.busy.value"
        @click="emit('to-drn')"
      >
        <span class="icon"><Camera class="icon-svg" /></span>
        <span class="label">送到白板</span>
      </button>

      <!-- 灯光 -->
      <button
        class="toolbar-btn"
        :class="{ 'light-on': lightOn }"
        type="button"
        :title="lightOn ? '关闭补光灯' : '打开补光灯'"
        :disabled="store.busy.value"
        @click="store.toggleLight()"
      >
        <span class="icon"><Lightbulb class="icon-svg" /></span>
        <span class="label">灯光</span>
      </button>

      <!-- 设置 + 弹出菜单 -->
      <div class="btn-wrapper">
        <button
          class="toolbar-btn"
          :class="{ 'settings-active': openMenu === 'settings' }"
          type="button"
          @click="emit('toggle-menu', 'settings')"
        >
          <span class="icon"><Settings class="icon-svg" /></span>
          <span class="label">设置</span>
        </button>

        <SettingsPopup
          v-if="openMenu === 'settings'"
          :store="store"
          :video-store="videoStore"
          :exporting="exporting"
          @export-note="emit('export-note')"
        />
      </div>
    </div>
  </footer>
</template>

<style scoped>
.bottom-toolbar {
  height: 80px;
  flex-shrink: 0;
  /* 关键：工具栏含 backdrop-filter 会创建独立层叠上下文，z-index 默认 0，
     导致内部弹层（设置/批注菜单，z-index:100）被 CameraView 内 z-index:5~20 的画面层压住。
     作为 flex item 显式抬到画面层之上，使弹层正确覆盖画面。 */
  position: relative;
  z-index: 50;
}

.toolbar-glass {
  background: rgba(15, 23, 42, 0.85);
  backdrop-filter: blur(16px);
  -webkit-backdrop-filter: blur(16px);
  border-top: 1px solid var(--brand-border);
}

.toolbar-inner {
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 16px;
  padding: 0 24px;
}

.toolbar-btn {
  width: 84px;
  height: 64px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  border-radius: var(--brand-radius-md);
  background: transparent;
  border: none;
  color: var(--brand-muted-foreground);
  transition: all 0.2s ease;
  user-select: none;
}

.toolbar-btn:hover,
.toolbar-btn:active,
.toolbar-btn.active {
  background: rgba(59, 130, 246, 0.2);
  color: #ffffff;
}

.toolbar-btn:disabled {
  opacity: 0.55;
  cursor: wait;
}

.toolbar-btn.primary {
  background: rgba(59, 130, 246, 0.32);
  color: var(--brand-primary-hover);
  font-weight: 600;
}

.toolbar-btn.primary:hover {
  background: rgba(59, 130, 246, 0.45);
  color: #ffffff;
}

.toolbar-btn.light-on {
  background: rgba(245, 158, 11, 0.2);
  color: var(--state-warning);
}

.toolbar-btn.settings-active {
  background-color: var(--brand-primary);
  color: #ffffff;
}

.toolbar-btn.settings-active:hover {
  background-color: var(--brand-primary-hover);
}

.icon {
  width: 28px;
  height: 28px;
  display: flex;
  align-items: center;
  justify-content: center;
}

.icon-svg {
  width: 26px;
  height: 26px;
}

.label {
  font-size: 14px;
  line-height: 1;
}

.btn-wrapper {
  position: relative;
  display: flex;
}
</style>
