<script setup lang="ts">
/**
 * DeviceRegistryPanel —— 设备台账面板（设计文档 v0.3 §4.8/§4.10/§8.5）。
 *
 * 信息老师的全部现场操作入口：扫描入册 → 草稿命名 → 一键切换 →
 * 禁用/删除 → 导出/导入。全程不改代码、不重启应用（NFR-1/3/5）。
 *
 * 嵌在 SettingsPopup 底部（旧设备下拉保留，双链路过渡期并存）。
 */
import { ref } from 'vue'
import { Loader2, Plus, Upload, Download, Star, Trash2, Power, Check } from 'lucide-vue-next'
import { save, open } from '@tauri-apps/plugin-dialog'
import type { PropType } from 'vue'
import type { VideoEngineStore } from '../lib/useVideoEngine'
import { pushToast } from '../lib/toast'
import { videoExportProfiles, videoImportProfiles } from '../lib/ipc'

const props = defineProps({
  videoStore: { type: Object as PropType<VideoEngineStore>, required: true },
})

const store = props.videoStore

/** 草稿命名输入（key -> 草稿名） */
const draftNames = ref<Record<string, string>>({})
/** 正在展开编辑草稿的 key */
const editingKey = ref<string | null>(null)

const adapterLabel: Record<string, string> = {
  private_protocol: '私有协议',
  uvc: 'UVC',
  generic_rtsp: '网络流',
}

function beginDraft(key: string) {
  editingKey.value = key
  draftNames.value[key] = draftNames.value[key] ?? ''
}

async function exportProfiles() {
  const dest = await save({
    title: '导出设备台账',
    defaultPath: 'xivo-devices.toml',
    filters: [{ name: '设备台账', extensions: ['toml'] }],
  })
  if (!dest) return
  try {
    const n = await videoExportProfiles(dest)
    pushToast(`已导出 ${n} 台设备档案`, 'ok')
  } catch (e) {
    pushToast(String(e), 'error')
  }
}

async function importProfiles() {
  const src = await open({
    multiple: false,
    directory: false,
    filters: [{ name: '设备台账', extensions: ['toml'] }],
  })
  if (typeof src !== 'string') return
  try {
    const n = await videoImportProfiles(src)
    pushToast(`已导入 ${n} 台设备档案`, 'ok')
    void store.refreshDevices()
  } catch (e) {
    pushToast(String(e), 'error')
  }
}
</script>

<template>
  <div class="registry-panel">
    <div class="menu-item">
      <div class="menu-item-label">
        <span class="title">设备台账</span>
        <span class="desc">
          {{ store.devices.value.length }} 台在册 · 引擎
          {{ store.stateLabel.value || '未启动' }}
        </span>
      </div>
      <div class="registry-actions">
        <button
          class="icon-btn"
          type="button"
          title="扫描（UVC 枚举 + 档案热加载）"
          :disabled="store.scanning.value"
          @click="store.rescan()"
        >
          <Loader2 v-if="store.scanning.value" class="w-4 h-4 spin" />
          <Plus v-else class="w-4 h-4" />
        </button>
        <button
          class="icon-btn"
          type="button"
          title="导出台账（跨校复用）"
          @click="exportProfiles"
        >
          <Download class="w-4 h-4" />
        </button>
        <button
          class="icon-btn"
          type="button"
          title="导入台账（字段级合并）"
          @click="importProfiles"
        >
          <Upload class="w-4 h-4" />
        </button>
      </div>
    </div>

    <!-- 引擎启停 -->
    <div class="menu-item">
      <button
        class="action-btn"
        type="button"
        :disabled="store.busy.value"
        @click="store.videoActive.value ? store.stopEngine() : store.startDevice()"
      >
        {{ store.videoActive.value ? '停止视频引擎' : '启动视频引擎（主相机）' }}
      </button>
    </div>

    <!-- 台账列表 -->
    <ul class="device-list">
      <li
        v-for="d in store.devices.value"
        :key="d.identity_key"
        class="device-row"
        :class="{ offline: !d.online, disabled: !d.enabled, primary: d.is_primary }"
      >
        <div class="device-main">
          <span class="dot" :class="d.online ? 'on' : 'off'" />
          <div class="device-text">
            <div class="device-name">
              {{ d.display_name }}
              <span v-if="d.is_primary" class="tag primary-tag">主相机</span>
              <span v-if="d.draft" class="tag draft-tag">待确认</span>
              <span v-if="!d.enabled" class="tag off-tag">已停用</span>
            </div>
            <div class="device-sub">
              {{ [d.school, d.room].filter(Boolean).join(' · ') || '未分教室' }}
              <template v-if="d.adapter"> · {{ adapterLabel[d.adapter] ?? d.adapter }}</template>
            </div>

            <!-- 草稿命名（§4.8 ③）：命名 → 保存 → 立即出帧 -->
            <div v-if="d.draft && editingKey === d.identity_key" class="draft-edit">
              <input
                v-model="draftNames[d.identity_key]"
                class="draft-input"
                type="text"
                placeholder="给这台展台起个名字，如：初三(2)班"
                @keydown.enter="store.confirmDraft(d.identity_key, draftNames[d.identity_key] ?? '')"
              />
              <button
                class="icon-btn confirm"
                type="button"
                title="确认命名"
                @click="store.confirmDraft(d.identity_key, draftNames[d.identity_key] ?? '')"
              >
                <Check class="w-4 h-4" />
              </button>
            </div>
          </div>
        </div>

        <div class="device-actions">
          <button
            v-if="d.draft && editingKey !== d.identity_key"
            class="icon-btn"
            type="button"
            title="命名并确认"
            @click="beginDraft(d.identity_key)"
          >
            <Check class="w-4 h-4" />
          </button>
          <button
            v-if="!d.is_primary && d.enabled"
            class="icon-btn"
            type="button"
            title="设为主相机并预览"
            :disabled="store.busy.value"
            @click="store.switchTo(d.identity_key)"
          >
            <Star class="w-4 h-4" />
          </button>
          <button
            class="icon-btn"
            type="button"
            :title="d.enabled ? '停用（报废/送修）' : '重新启用'"
            @click="store.toggleEnabled(d)"
          >
            <Power class="w-4 h-4" />
          </button>
          <button
            class="icon-btn danger"
            type="button"
            title="删除档案"
            @click="store.removeDevice(d.identity_key)"
          >
            <Trash2 class="w-4 h-4" />
          </button>
        </div>
      </li>
      <li v-if="store.devices.value.length === 0" class="empty-row">
        台账为空：点击 <Plus class="w-3 h-3 inline" /> 扫描，接入的展台会自动出现在这里
      </li>
    </ul>
  </div>
</template>

<style scoped>
.registry-panel {
  border-top: 1px solid var(--brand-border);
  margin-top: 12px;
  padding-top: 12px;
}

.registry-actions {
  display: flex;
  gap: 6px;
}

.icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  border-radius: 8px;
  border: 1px solid var(--brand-border);
  background: transparent;
  color: var(--brand-muted-foreground);
  cursor: pointer;
  transition: all 0.15s ease;
}

.icon-btn:hover:not(:disabled) {
  color: var(--brand-primary-hover);
  border-color: var(--brand-primary);
}

.icon-btn.danger:hover {
  color: #ef4444;
  border-color: #ef4444;
}

.icon-btn.confirm {
  color: #22c55e;
  border-color: #22c55e;
}

.spin {
  animation: spin 1s linear infinite;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}

.device-list {
  list-style: none;
  margin: 8px 0 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 220px;
  overflow-y: auto;
}

.device-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  border: 1px solid var(--brand-border);
  border-radius: 10px;
  background: rgba(15, 23, 42, 0.4);
}

.device-row.offline {
  opacity: 0.75;
}

.device-row.disabled {
  opacity: 0.45;
}

.device-row.primary {
  border-color: var(--brand-primary);
}

.device-main {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  min-width: 0;
  flex: 1;
}

.dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  margin-top: 5px;
  flex: none;
}

.dot.on {
  background: #22c55e;
  box-shadow: 0 0 6px rgba(34, 197, 94, 0.6);
}

.dot.off {
  background: #64748b;
}

.device-text {
  min-width: 0;
}

.device-name {
  font-size: 13px;
  font-weight: 600;
  color: var(--brand-foreground);
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.device-sub {
  font-size: 11px;
  color: var(--brand-muted-foreground);
  margin-top: 2px;
}

.tag {
  font-size: 10px;
  padding: 1px 6px;
  border-radius: 999px;
  border: 1px solid transparent;
  font-weight: 500;
}

.primary-tag {
  color: var(--brand-primary-hover);
  border-color: var(--brand-primary);
}

.draft-tag {
  color: #f59e0b;
  border-color: #f59e0b;
}

.off-tag {
  color: #94a3b8;
  border-color: #94a3b8;
}

.device-actions {
  display: flex;
  gap: 4px;
  flex: none;
}

.draft-edit {
  display: flex;
  gap: 6px;
  margin-top: 6px;
}

.draft-input {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  padding: 5px 8px;
  border-radius: 8px;
  border: 1px solid var(--brand-border);
  background: rgba(2, 6, 23, 0.5);
  color: var(--brand-foreground);
  outline: none;
}

.draft-input:focus {
  border-color: var(--brand-primary);
}

.empty-row {
  font-size: 12px;
  color: var(--brand-muted-foreground);
  padding: 10px;
  text-align: center;
  border: 1px dashed var(--brand-border);
  border-radius: 10px;
}
</style>
