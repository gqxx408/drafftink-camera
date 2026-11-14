<script setup lang="ts">
/**
 * 设置弹出菜单（设计稿 settings-popup）：设备选择 / 分辨率 / 旋转 / 降噪 / 透视校正。
 * - 设备：内置源 + 相机列表（热插拔刷新）
 * - 分辨率：映射能力矩阵三模式（text/fluency/photo）
 * - 旋转：软件几何 90° 步进（Rust 单一事实来源；新引擎用 shader 像素级旋转，与落盘照片一致）
 * - 降噪：GPU 保边滤波四档（关/弱/中/强），仅作用于实时预览，不改落盘原图
 * - 透视校正：手动四角拖拽 + GPU 单应性，把倾斜文档梯形拉回矩形
 * - 课堂留痕：导出单文件 zip 离线笔记包（PNG + TOML 索引 + 可回放笔迹时间线）
 */
import { computed } from 'vue'
import { ChevronDown } from 'lucide-vue-next'
import type { PropType } from 'vue'
import type { DocCamStore } from '../lib/useDocCam'
import type { VideoEngineStore } from '../lib/useVideoEngine'
import DeviceRegistryPanel from './DeviceRegistryPanel.vue'

const props = defineProps({
  store: { type: Object as PropType<DocCamStore>, required: true },
  videoStore: { type: Object as PropType<VideoEngineStore>, required: true },
  /** 课堂留痕正在导出（按钮禁用） */
  exporting: { type: Boolean, default: false },
})

const emit = defineEmits<{
  (e: 'export-note'): void
}>()

const store = props.store
const videoStore = props.videoStore
const preview = computed(() => store.preview.value)

/** 设备 select 当前值：跟随新引擎当前源（identity_key），无则为空 */
const deviceValue = computed(() => videoStore.status.value?.source_id ?? '')

function onDeviceChange(e: Event) {
  const v = (e.target as HTMLSelectElement).value
  if (!v) return
  // 切到新引擎预览链路（MJPEG 直推），不再走旧彩条 / capture 链路
  void videoStore.switchTo(v)
}

const modeValue = computed(() =>
  ['text', 'fluency', 'photo'].includes(preview.value?.mode ?? '')
    ? (preview.value?.mode as 'text' | 'fluency' | 'photo')
    : '__custom__',
)

function onModeChange(e: Event) {
  const v = (e.target as HTMLSelectElement).value
  if (v !== '__custom__') void store.applyMode(v)
}

/** 降噪当前档位（GPU 保边滤波强度） */
const denoiseValue = computed(() => videoStore.denoiseStrength.value)

function onDenoiseChange(e: Event) {
  const v = Number((e.target as HTMLSelectElement).value)
  videoStore.setDenoise(v)
}

function onPerspectiveChange(e: Event) {
  videoStore.setPerspectiveEnabled((e.target as HTMLInputElement).checked)
}
</script>

<template>
  <div class="settings-popup" @pointerdown.stop>
    <div class="popup-header">设置</div>

    <!-- 设备选择 -->
    <div class="menu-item">
      <div class="menu-item-label">
        <span class="title">设备选择</span>
        <span class="desc">{{ videoStore.devices.value.length }} 台在册</span>
      </div>
      <div class="custom-select">
        <select :value="deviceValue" :disabled="videoStore.busy.value" @change="onDeviceChange">
          <option v-if="deviceValue === ''" value="">未连接展台</option>
          <option
            v-for="d in videoStore.devices.value"
            :key="d.identity_key"
            :value="d.identity_key"
          >
            {{ d.display_name }}<template v-if="d.is_primary">（主相机）</template>
          </option>
        </select>
        <span class="select-arrow"><ChevronDown class="w-4 h-4" /></span>
      </div>
    </div>

    <!-- 分辨率调整 -->
    <div class="menu-item">
      <div class="menu-item-label">
        <span class="title">分辨率</span>
        <span class="desc">按能力矩阵模式联动</span>
      </div>
      <div class="custom-select">
        <select :value="modeValue" :disabled="store.busy.value" @change="onModeChange">
          <option v-for="r in store.RESOLUTIONS" :key="r.key" :value="r.key">
            {{ r.label }}
          </option>
          <option v-if="modeValue === '__custom__'" value="__custom__">默认 (640×480)</option>
        </select>
        <span class="select-arrow"><ChevronDown class="w-4 h-4" /></span>
      </div>
    </div>

    <!-- 旋转（软件几何，Rust 单一事实来源，落盘照片同角度） -->
    <div class="menu-item">
      <div class="menu-item-label">
        <span class="title">旋转</span>
        <span class="desc">当前 {{ videoStore.rotateDeg.value }}°</span>
      </div>
      <button
        class="action-btn"
        type="button"
        :disabled="store.busy.value"
        @click="store.rotateStep()"
      >
        旋转 90°
      </button>
    </div>

    <!-- 降噪（GPU 保边滤波，仅作用于实时预览，不改落盘原图） -->
    <div class="menu-item">
      <div class="menu-item-label">
        <span class="title">降噪</span>
        <span class="desc">抑制画面噪点，不影响原图</span>
      </div>
      <div class="custom-select">
        <select :value="denoiseValue" @change="onDenoiseChange">
          <option
            v-for="l in videoStore.DENOISE_LEVELS"
            :key="l.value"
            :value="l.value"
          >
            {{ l.label }}
          </option>
        </select>
        <span class="select-arrow"><ChevronDown class="w-4 h-4" /></span>
      </div>
    </div>

    <!-- 透视校正（手动四角 + GPU 单应性，仅作用于实时预览，不改落盘原图） -->
    <div class="menu-item">
      <div class="menu-item-label">
        <span class="title">透视校正</span>
        <span class="desc">拖动画面四角拉正倾斜文档</span>
      </div>
      <label class="switch" title="开启后在画面上拖动 1–4 号角点">
        <input
          type="checkbox"
          :checked="videoStore.perspectiveEnabled.value"
          @change="onPerspectiveChange"
        />
        <span class="switch-slider" />
      </label>
    </div>

    <div v-if="videoStore.perspectiveEnabled.value" class="menu-item sub-item">
      <div class="menu-item-label">
        <span class="desc">拖动画面上的 1–4 号角点对齐文档四角</span>
      </div>
      <button class="action-btn" type="button" @click="videoStore.resetCorners()">
        重置四角
      </button>
    </div>

    <!-- 课堂留痕：导出单文件 zip 离线笔记包 -->
    <div class="menu-item">
      <div class="menu-item-label">
        <span class="title">课堂留痕</span>
        <span class="desc">PNG + 笔迹时间线，单个 zip</span>
      </div>
      <button
        class="action-btn"
        type="button"
        :disabled="exporting"
        @click="emit('export-note')"
      >
        {{ exporting ? '导出中…' : '导出笔记包' }}
      </button>
    </div>

    <!-- 设备台账（v0.3：扫描/命名/切换/停用/导出导入，换设备不改代码） -->
    <DeviceRegistryPanel :video-store="videoStore" />
  </div>
</template>

<style scoped>
.settings-popup {
  position: absolute;
  bottom: calc(100% + 8px);
  left: 50%;
  transform: translateX(-50%);
  width: 360px;
  background-color: var(--brand-popover);
  border-radius: var(--brand-radius-lg);
  box-shadow: var(--brand-shadow-2);
  padding: 16px;
  z-index: 100;
  border: 1px solid var(--brand-border);
  animation: popupSlideUp 0.25s cubic-bezier(0.16, 1, 0.3, 1);
}

@keyframes popupSlideUp {
  from {
    opacity: 0;
    transform: translateX(-50%) translateY(12px) scale(0.95);
  }
  to {
    opacity: 1;
    transform: translateX(-50%) translateY(0) scale(1);
  }
}

.settings-popup::after {
  content: '';
  position: absolute;
  bottom: -8px;
  left: 50%;
  transform: translateX(-50%);
  width: 0;
  height: 0;
  border-left: 10px solid transparent;
  border-right: 10px solid transparent;
  border-top: 10px solid var(--brand-popover);
}

.popup-header {
  font-size: 16px;
  font-weight: 700;
  color: #ffffff;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--brand-border);
  margin-bottom: 4px;
}

.menu-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: 56px;
  padding: 0 4px;
  border-bottom: 1px solid rgba(71, 85, 105, 0.4);
}

.menu-item:last-child {
  border-bottom: none;
}

.menu-item.sub-item {
  min-height: 42px;
  padding-left: 12px;
  border-bottom: none;
}

.menu-item-label {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.menu-item-label .title {
  font-size: 14px;
  color: #ffffff;
}

.menu-item-label .desc {
  font-size: 12px;
  color: var(--brand-muted-foreground);
}

.custom-select {
  position: relative;
  width: 200px;
}

.custom-select select {
  width: 100%;
  appearance: none;
  -webkit-appearance: none;
  background-color: var(--brand-surface);
  border: 1px solid var(--brand-border);
  border-radius: 6px;
  padding: 8px 36px 8px 12px;
  font-size: 13px;
  color: var(--brand-foreground);
  cursor: pointer;
  outline: none;
  transition: border-color 0.2s ease;
}

.custom-select select:hover {
  border-color: var(--brand-muted-foreground);
}

.custom-select select:focus {
  border-color: var(--brand-primary);
  box-shadow: 0 0 0 2px rgba(59, 130, 246, 0.2);
}

.custom-select .select-arrow {
  position: absolute;
  right: 10px;
  top: 50%;
  transform: translateY(-50%);
  pointer-events: none;
  color: var(--brand-muted-foreground);
}

.action-btn {
  padding: 8px 16px;
  border-radius: 6px;
  border: 1px solid var(--brand-border);
  background: var(--brand-surface);
  color: var(--brand-foreground);
  font-size: 13px;
  transition: border-color 0.2s ease;
}

.action-btn:hover {
  border-color: var(--brand-primary);
}

.switch {
  position: relative;
  width: 48px;
  height: 28px;
  cursor: pointer;
  display: inline-block;
}

.switch input {
  opacity: 0;
  width: 0;
  height: 0;
}

.switch-slider {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  bottom: 0;
  background-color: var(--brand-muted);
  border-radius: 28px;
  transition: background-color 0.2s ease;
}

.switch-slider::before {
  content: '';
  position: absolute;
  width: 22px;
  height: 22px;
  left: 3px;
  top: 3px;
  background-color: #ffffff;
  border-radius: 50%;
  transition: transform 0.2s ease;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.3);
}

.switch input:checked + .switch-slider {
  background-color: var(--brand-primary);
}

.switch input:checked + .switch-slider::before {
  transform: translateX(20px);
}

.switch input:disabled + .switch-slider {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
