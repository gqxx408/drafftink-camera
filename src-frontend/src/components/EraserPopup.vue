<script setup lang="ts">
/**
 * 橡皮菜单（挂在橡皮按钮 wrapper 内，向上弹出）：
 *  - size  模式：单击橡皮按钮触发，选擦除直径（4 档）；
 *  - clear 模式：长按橡皮按钮触发，含滑块，拖到最右松开即清除全部笔迹。
 *
 * 滑块刻意不做「边拖边删」：清除全部笔迹不可逆，若拖到一半松手就全清，
 * 误触代价太大（老师一滑就丢掉整堂课的板书）。故在 change（松手）时判定，
 * 未达阈值则回弹为 0，等于要用户明确推到头。
 */
import { computed, ref, watch } from 'vue'

const props = defineProps<{
  mode: 'size' | 'clear'
  /** 当前橡皮直径（size 模式回显选中档） */
  size: number
}>()

const emit = defineEmits<{
  (e: 'pick-size', size: number): void
  (e: 'clear-all'): void
}>()

/** 橡皮档位（直径 px）：小 / 中 / 大 / 特大 */
const SIZES = [12, 24, 40, 64] as const
const SIZE_LABELS = ['小', '中', '大', '特大'] as const

/** 清除进度 0..100 */
const progress = ref(0)
/** 触发清除的阈值（松手时判定） */
const CLEAR_THRESHOLD = 95

/** 已推到底：滑块进入"待释放"状态 */
const armed = computed(() => progress.value >= CLEAR_THRESHOLD)

function onInput(e: Event) {
  progress.value = Number((e.target as HTMLInputElement).value)
}

function onCommit() {
  if (armed.value) emit('clear-all')
  progress.value = 0
}

// 切回 size 模式时清掉未完成的进度，避免残留"已推到底"的危险态
watch(
  () => props.mode,
  () => {
    progress.value = 0
  },
)
</script>

<template>
  <div class="eraser-popup" @pointerdown.stop>
    <!-- 单击：选择橡皮大小 -->
    <template v-if="mode === 'size'">
      <div class="popup-section-title">橡皮大小</div>
      <div class="size-buttons">
        <button
          v-for="(s, i) in SIZES"
          :key="s"
          class="size-btn"
          :class="{ active: size === s }"
          type="button"
          :title="`${SIZE_LABELS[i]}（直径 ${s}px）`"
          @click="emit('pick-size', s)"
        >
          <span
            class="size-dot"
            :style="{ width: `${Math.min(s, 40)}px`, height: `${Math.min(s, 40)}px` }"
          />
          <span class="size-label">{{ SIZE_LABELS[i] }}</span>
        </button>
      </div>
    </template>

    <!-- 长按：滑动清除全部笔迹 -->
    <template v-else>
      <div class="popup-section-title">清除全部笔迹</div>
      <p class="clear-hint">向右拖动滑块，松开即清除</p>
      <input
        class="clear-slider"
        type="range"
        min="0"
        max="100"
        step="1"
        :value="progress"
        :class="{ armed }"
        @input="onInput"
        @change="onCommit"
      />
      <div class="clear-readout" :class="{ armed }">
        {{ armed ? '松开即清除全部笔迹' : `清除进度 ${progress}%` }}
      </div>
    </template>
  </div>
</template>

<style scoped>
.eraser-popup {
  position: absolute;
  bottom: calc(100% + 8px);
  left: 50%;
  transform: translateX(-50%);
  width: 248px;
  background: var(--brand-popover);
  border-radius: var(--brand-radius-lg);
  box-shadow: var(--brand-shadow-2);
  padding: 18px;
  animation: popupSlideUp 0.25s cubic-bezier(0.16, 1, 0.3, 1);
  z-index: 100;
  border: 1px solid var(--brand-border);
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

.eraser-popup::after {
  content: '';
  position: absolute;
  bottom: -7px;
  left: 50%;
  transform: translateX(-50%) rotate(45deg);
  width: 14px;
  height: 14px;
  background: var(--brand-popover);
  border-right: 1px solid var(--brand-border);
  border-bottom: 1px solid var(--brand-border);
}

.popup-section-title {
  font-size: 14px;
  color: var(--brand-muted-foreground);
  margin-bottom: 12px;
  font-weight: 500;
}

/* ── 大小档位 ── */
.size-buttons {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 8px;
}

.size-btn {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 8px 4px;
  border-radius: var(--brand-radius-md);
  border: 2px solid transparent;
  background: transparent;
  cursor: pointer;
  transition: all 0.2s ease;
}

.size-btn:hover {
  background: rgba(255, 255, 255, 0.05);
}

.size-btn.active {
  border-color: var(--brand-primary);
  background: rgba(59, 130, 246, 0.12);
}

.size-dot {
  border-radius: 50%;
  background: rgba(255, 255, 255, 0.85);
  box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.3);
}

.size-label {
  font-size: 12px;
  color: var(--brand-muted-foreground);
}

.size-btn.active .size-label {
  color: #ffffff;
}

/* ── 清除滑块 ── */
.clear-hint {
  margin: 0 0 12px;
  font-size: 12px;
  color: var(--brand-muted-foreground);
}

.clear-slider {
  width: 100%;
  height: 6px;
  appearance: none;
  -webkit-appearance: none;
  background: rgba(255, 255, 255, 0.15);
  border-radius: 999px;
  outline: none;
  cursor: pointer;
}

.clear-slider::-webkit-slider-thumb {
  -webkit-appearance: none;
  appearance: none;
  width: 22px;
  height: 22px;
  border-radius: 50%;
  background: #ffffff;
  border: 2px solid var(--brand-primary);
  cursor: pointer;
}

.clear-slider.armed::-webkit-slider-thumb {
  border-color: #ef4444;
  background: #ef4444;
}

.clear-slider.armed {
  background: rgba(239, 68, 68, 0.45);
}

.clear-readout {
  margin-top: 10px;
  font-size: 12px;
  color: var(--brand-muted-foreground);
  text-align: center;
}

.clear-readout.armed {
  color: #f87171;
  font-weight: 600;
}
</style>
