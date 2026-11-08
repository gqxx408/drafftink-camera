/**
 * useDocCam —— 展台前端状态中心（从 DocCamPanel 迁移）。
 *
 * 职责：预览（流直连/事件帧回退）、相机列表与热插拔、模式联动、
 * 软件几何、拍照（闪白+缩略图）、灯光。App 调用一次，向下传 props/事件。
 */
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import {
  cameraStatus,
  listCameras,
  onCamerasChanged,
  onPreviewFrame,
  pickImageFile,
  previewStart,
  previewStatus,
  probeCamera,
  rotate,
  setLight,
  setMode,
  snapshot,
  trace,
  type CameraInfo,
  type CameraStatus,
  type PreviewStatus,
  type ProbeInfo,
  type SnapshotInfo,
  type VideoSource,
} from './ipc'
import { pushToast } from './toast'

export type ToolMode = 'move' | 'pen' | 'eraser'

export function useDocCam() {
  const probe = ref<ProbeInfo | null>(null)
  const status = ref<CameraStatus | null>(null)
  const preview = ref<PreviewStatus | null>(null)
  const cameras = ref<CameraInfo[]>([])
  const selectedCamera = ref('')
  const lastSnapshot = ref<SnapshotInfo | null>(null)
  const busy = ref(false)
  const flashing = ref(false)

  /** 事件帧 data URL（流直连失败时兜底） */
  const frameUrl = ref('')
  /** MJPEG 流直连失败标志 */
  const streamFailed = ref(false)

  /** 工具模式：move=移动（无笔迹）；pen=批注；eraser=橡皮 */
  const toolMode = ref<ToolMode>('move')
  /** 批注颜色（设计稿 12 色） */
  const annotationColor = ref('#ef4444')
  /** 批注粗细（细 3 / 中 6 / 粗 12） */
  const annotationWidth = ref(6)
  /**
   * 橡皮直径（px）：**独立于笔触粗细**。
   * 笔触 3/6/12 是线条宽度，橡皮是覆盖面积，量纲不同，故分开设。
   * 档位 12 / 24 / 40 / 64（见 EraserPopup）。
   */
  const eraserSize = ref(24)

  let unlistenFrame: (() => void) | null = null
  let unlistenCameras: (() => void) | null = null

  const backendLabel = computed(() => {
    if (!probe.value) return '检测中…'
    if (probe.value.backend === 'mock') return 'Mock 展台'
    if (probe.value.backend === 'seewo') return '希沃展台（HID）'
    return '未连接展台'
  })

  /** 本地 MJPEG 流地址（后端随预览启停，端口动态） */
  const streamUrl = computed(() =>
    preview.value?.streamPort ? `http://127.0.0.1:${preview.value.streamPort}/mjpeg` : '',
  )

  const streamActive = computed(() => !!streamUrl.value && !streamFailed.value)

  // 端口变化（预览重启）后重试流直连
  watch(() => preview.value?.streamPort, () => {
    streamFailed.value = false
  })

  /** 画面区是否显示"请连接展台设备"占位 */
  const showPlaceholder = computed(
    () => !streamActive.value && !frameUrl.value,
  )

  async function refreshAll() {
    try {
      status.value = await cameraStatus()
    } catch (e) {
      console.warn('camera_status 失败', e)
    }
    try {
      preview.value = await previewStatus()
      if (preview.value.source.kind === 'uvc') {
        selectedCamera.value = preview.value.source.device
      }
    } catch (e) {
      console.warn('preview_status 失败', e)
    }
  }

  async function refreshCameras() {
    try {
      cameras.value = await listCameras()
    } catch (e) {
      console.warn('list_cameras 失败', e)
      cameras.value = []
    }
  }

  async function runBusy(action: () => Promise<unknown>, okText?: string) {
    if (busy.value) return
    busy.value = true
    try {
      await action()
      if (okText) pushToast(okText, 'ok')
    } catch (e) {
      const err = e as { code?: string; message?: string }
      pushToast(err?.message ?? String(e), 'error')
    } finally {
      await refreshAll()
      busy.value = false
    }
  }

  const toggleLight = () => runBusy(() => setLight(!(status.value?.lightOn ?? false)))
  const rotateStep = () =>
    runBusy(() => rotate(((preview.value?.rotateDeg ?? 0) + 90) % 360))

  /** 分辨率三档（映射能力矩阵模式） */
  const RESOLUTIONS = [
    { key: 'text', label: '1080P (文本模式)' },
    { key: 'fluency', label: '720P (动态模式)' },
    { key: 'photo', label: '1080P (拍照模式)' },
  ] as const

  const applyMode = (key: string) =>
    runBusy(() => setMode(key), `已切换：${key} 模式`)

  const applySource = (source: VideoSource) => runBusy(() => previewStart(source))

  /** 选相机：GStreamer 打不开时后端自动降级彩条，这里把降级如实提示出来 */
  async function applyCamera(device: string) {
    if (busy.value || !device) return
    busy.value = true
    try {
      await previewStart({ kind: 'uvc', device })
    } catch (e) {
      const err = e as { code?: string; message?: string }
      pushToast(err?.message ?? String(e), 'error')
    } finally {
      await refreshAll()
      busy.value = false
      if (preview.value?.source.kind === 'uvc') {
        pushToast(`已切换相机：${preview.value.source.device}`, 'ok')
      } else {
        pushToast('相机打开失败，已降级为彩条（详见应用日志）', 'error')
      }
    }
  }

  /** 选试卷/课件图片 -> Image 源（文档 §3：用试卷图片当课件） */
  async function applyImageFile() {
    if (busy.value) return
    busy.value = true
    try {
      const path = await pickImageFile()
      if (!path) return
      await previewStart({ kind: 'image', path })
    } catch (e) {
      const err = e as { code?: string; message?: string }
      pushToast(err?.message ?? String(e), 'error')
    } finally {
      await refreshAll()
      busy.value = false
      if (preview.value?.source.kind === 'image') {
        pushToast('已切换为图片源', 'ok')
      } else {
        pushToast('图片源打开失败，已降级为彩条（详见应用日志）', 'error')
      }
    }
  }

  async function takeSnapshot() {
    if (busy.value) return
    busy.value = true
    try {
      // 闪白先行（预览帧拍照的即时反馈，文档 §10）
      flashing.value = true
      setTimeout(() => (flashing.value = false), 220)
      const info = await snapshot()
      lastSnapshot.value = info
      const name = info.path.split(/[\\/]/).pop() ?? info.path
      pushToast(`已拍照：${name}（${info.width}×${info.height}）`, 'ok')
    } catch (e) {
      const err = e as { code?: string; message?: string }
      pushToast(err?.message ?? String(e), 'error')
    } finally {
      await refreshAll()
      busy.value = false
    }
  }

  onMounted(async () => {
    void trace('doc:1 onMounted 开始')
    unlistenFrame = await onPreviewFrame((f) => {
      // 流直连生效时跳过事件帧，避免无谓的 data URL 组装
      if (streamActive.value) return
      frameUrl.value = `data:${f.mime};base64,${f.dataB64}`
    })
    void trace('doc:2 preview:frame 监听完成')
    unlistenCameras = await onCamerasChanged(() => {
      void refreshCameras()
    })
    void trace('doc:3 cameras:changed 监听完成')
    try {
      probe.value = await probeCamera()
    } catch (e) {
      console.warn('probe_camera 失败', e)
    }
    void trace('doc:4 probe_camera 完成')
    // 预览不再自启彩条：默认预览交给新 video 引擎（灰底 + 请连接展台 + 自动连摄像头）。
    // 旧 capture/hw 链路仅保留 snapshot/rotate/light 等指令能力，由用户手动触发。
    void trace('doc:5 跳过旧链路自启')
    await refreshAll()
    void trace('doc:6 refreshAll 完成')
    await refreshCameras()
    void trace('doc:7 refreshCameras 完成')
  })

  onUnmounted(() => {
    unlistenFrame?.()
    unlistenFrame = null
    unlistenCameras?.()
    unlistenCameras = null
  })

  return {
    // 状态
    probe,
    status,
    preview,
    cameras,
    selectedCamera,
    lastSnapshot,
    busy,
    flashing,
    frameUrl,
    streamUrl,
    streamActive,
    streamFailed,
    showPlaceholder,
    backendLabel,
    toolMode,
    annotationColor,
    annotationWidth,
    eraserSize,
    RESOLUTIONS,
    // 动作
    refreshAll,
    refreshCameras,
    toggleLight,
    rotateStep,
    applyMode,
    applySource,
    applyCamera,
    applyImageFile,
    takeSnapshot,
  }
}

export type DocCamStore = ReturnType<typeof useDocCam>
