<script setup lang="ts">
/**
 * 批注弹出菜单（设计稿 annotation-popup）：笔触粗细（3 档圆点）+ 12 色调色板。
 * 挂在批注按钮 wrapper 内，向上弹出 + 底部箭头。
 */
import { ref } from 'vue'

const props = defineProps<{
  color: string
  width: number
}>()

const emit = defineEmits<{
  (e: 'pick-color', color: string): void
  (e: 'pick-width', width: number): void
}>()

/** 设计稿 12 色（4×3） */
const COLORS = [
  '#EF4444', '#F97316', '#EAB308', '#22C55E',
  '#14B8A6', '#3B82F6', '#8B5CF6', '#EC4899',
  '#FFFFFF', '#6B7280', '#374151', '#000000',
] as const

/** 粗细三档：细 3 / 中 6 / 粗 12 */
const WIDTHS = [
  { value: 3, cls: 'thin' },
  { value: 6, cls: 'medium' },
  { value: 12, cls: 'thick' },
] as const

const picked = ref(props.width)

function pickWidth(w: number) {
  picked.value = w
  emit('pick-width', w)
}
</script>

<template>
  <div class="annotation-popup" @pointerdown.stop>
    <!-- 笔触粗细 -->
    <div class="popup-section">
      <div class="popup-section-title">笔触粗细</div>
      <div class="thickness-buttons">
        <button
          v-for="w in WIDTHS"
          :key="w.cls"
          class="thickness-btn"
          :class="{ active: width === w.value }"
          type="button"
          @click="pickWidth(w.value)"
        >
          <span class="thickness-dot" :class="w.cls" />
        </button>
      </div>
    </div>

    <div class="popup-divider" />

    <!-- 颜色选择 -->
    <div class="popup-section">
      <div class="popup-section-title">颜色</div>
      <div class="color-palette">
        <button
          v-for="c in COLORS"
          :key="c"
          class="color-btn"
          :class="{ active: color.toLowerCase() === c.toLowerCase() }"
          :style="{ backgroundColor: c, ...(c === '#FFFFFF' || c === '#000000' ? { border: '1px solid var(--brand-border)' } : {}) }"
          type="button"
          @click="emit('pick-color', c)"
        />
      </div>
    </div>
  </div>
</template>

<style scoped>
.annotation-popup {
  position: absolute;
  bottom: calc(100% + 8px);
  left: 50%;
  transform: translateX(-50%);
  width: 320px;
  background: var(--brand-popover);
  border-radius: var(--brand-radius-lg);
  box-shadow: var(--brand-shadow-2);
  padding: 20px;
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

.annotation-popup::after {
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

.thickness-buttons {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 16px;
}

.thickness-btn {
  width: 48px;
  height: 48px;
  border-radius: 50%;
  border: 2px solid transparent;
  background: transparent;
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  transition: all 0.2s ease;
  padding: 0;
}

.thickness-btn:hover {
  background: rgba(255, 255, 255, 0.05);
}

.thickness-btn.active {
  border-color: var(--brand-primary);
}

.thickness-dot {
  border-radius: 50%;
  background: #ffffff;
}

.thickness-dot.thin {
  width: 12px;
  height: 12px;
}

.thickness-dot.medium {
  width: 20px;
  height: 20px;
}

.thickness-dot.thick {
  width: 32px;
  height: 32px;
}

.popup-divider {
  height: 1px;
  background: var(--brand-border);
  margin: 16px 0;
}

.color-palette {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 12px;
  justify-items: center;
}

.color-btn {
  width: 36px;
  height: 36px;
  border-radius: 50%;
  border: 2px solid transparent;
  cursor: pointer;
  position: relative;
  transition: all 0.2s ease;
  padding: 0;
  outline: none;
}

.color-btn:hover {
  transform: scale(1.08);
}

.color-btn.active {
  border-color: #ffffff;
  box-shadow: 0 0 0 2px var(--brand-primary);
}
</style>
