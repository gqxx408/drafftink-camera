/**
 * useVideoEngine —— video-engine 前端状态中心（设计文档 v0.2/v0.3 §8/§10/§14）。
 *
 * 与旧 useDocCam（capture/ 链路）**并存**：本 store 驱动 video_* 新链路，
 * Canvas 由 GlBackground 渲染（WebGL 背景纹理 + 灰屏占位），批注层继续叠加。
 *
 * 帧通道：FrameReceiver（Channel 收 MJPEG 单帧 + 500ms 灰屏看门狗，§21 R7）。
 * 台账：video_rescan/list_devices/set_primary/remove/enable（§8.5，NFR-1/3）。
 */
import { computed, onMounted, onUnmounted, ref } from 'vue'
import {
  trace,
  videoCapture,
  videoGetProfile,
  videoListDevices,
  videoRemoveDevice,
  videoRescan,
  videoSetDeviceEnabled,
  videoSetPrimary,
  videoStart,
  videoStatus,
  videoStop,
  videoUpsertProfile,
  setPerspectiveMatrix,
  setDenoiseStrength,
  videoCaptureHandoff,
  type DeviceSummary,
  type EngineStatus,
} from './ipc'
import { pushToast } from './toast'
import {
  IDENTITY_CORNERS,
  cloneCorners,
  rectifyMatrix,
  type Corners,
} from './homography'
import { FrameReceiver } from '../engine/frame-receiver'
import { GlBackground } from '../engine/gl-background'
import type { BoardStore } from './board'
import type { PictureTag } from './picture'

export function useVideoEngine(board?: BoardStore) {
  const status = ref<EngineStatus | null>(null)
  const devices = ref<DeviceSummary[]>([])
  const scanning = ref(false)
  const busy = ref(false)

  /** 是否收到过实时帧（用于灰底占位显隐：无实时帧则显示"请连接展台"） */
  const liveFrame = ref(false)

  /** 拍照闪白（与旧链路同一交互语言） */
  const flashing = ref(false)

  // ── 画面视图变换：缩放 + 平移 ──────────────────────────────────────
  // 用 CSS transform（translate + scale）作用于 .video-stage 包裹层，
  // 统一缩放/平移视频画布与旧 <img>，无需改动 WebGL 渲染器。
  // 移动模式下用鼠标拖拽平移（panBy）；滚轮 / 按钮缩放（zoomBy）。

  /** 缩放倍数：1 = 原始尺寸（填满 stage），最大 8 倍 */
  const viewScale = ref(1)
  /** 平移量（CSS px，相对 stage 左上角，origin:0 0） */
  const viewPanX = ref(0)
  const viewPanY = ref(0)
  const MIN_VIEW_SCALE = 1
  const MAX_VIEW_SCALE = 8

  /** 钳制平移：缩放后内容尺寸 = stage * scale（origin:0 0），
   * 要求内容始终覆盖 stage（不露黑边），即可平移区间：
   * panX ∈ [w*(1-scale), 0]，panY 同理。 */
  function clampPan() {
    const stage = stageEl.value
    if (!stage) return
    const w = stage.clientWidth
    const h = stage.clientHeight
    const s = viewScale.value
    const minX = w * (1 - s)
    const minY = h * (1 - s)
    viewPanX.value = Math.min(0, Math.max(minX, viewPanX.value))
    viewPanY.value = Math.min(0, Math.max(minY, viewPanY.value))
  }

  /** 锚点缩放：以 stage 坐标 (anchorX, anchorY) 为不动点放大/缩小，
   * 重算 pan 使"锚点下的内容点"在缩放后保持屏幕位置不变。
   * 不传锚点则默认以 stage 中心为锚点。 */
  function zoomBy(factor: number, anchorX?: number, anchorY?: number) {
    const next = Math.min(
      MAX_VIEW_SCALE,
      Math.max(MIN_VIEW_SCALE, viewScale.value * factor),
    )
    if (next === viewScale.value) return
    const stage = stageEl.value
    const w = stage?.clientWidth ?? 0
    const h = stage?.clientHeight ?? 0
    const ax = anchorX ?? w / 2
    const ay = anchorY ?? h / 2
    // 内容点坐标 = (anchor - pan) / scale；缩放后令其仍等于 (anchor - pan')
    // => pan' = anchor - (anchor - pan) * (next / scale)
    const ratio = next / viewScale.value
    viewPanX.value = ax - (ax - viewPanX.value) * ratio
    viewPanY.value = ay - (ay - viewPanY.value) * ratio
    viewScale.value = next
    clampPan()
  }

  /** 拖拽平移：dx/dy 为指针相对上一帧的位移（CSS px） */
  function panBy(dx: number, dy: number) {
    if (viewScale.value <= MIN_VIEW_SCALE) {
      // 未放大时不允许平移，避免画面被拖离可视区
      viewPanX.value = 0
      viewPanY.value = 0
      return
    }
    viewPanX.value += dx
    viewPanY.value += dy
    clampPan()
  }

  /** 复位视图变换到原始填满态 */
  function resetView() {
    viewScale.value = 1
    viewPanX.value = 0
    viewPanY.value = 0
  }

  // ── 画面处理：旋转 / 镜像 / 降噪（GPU 侧，v0.4 新增）──────────────
  // 旋转与镜像的事实来源是 Rust AppState.geometry（软件几何，文档 §7），
  // 拍照落盘也走同一套 ⇒ 预览与落盘照片一致。
  // 降噪是纯显示增强，GPU 侧保边滤波，不影响落盘原图。

  /** 旋转角 0/90/180/270（顺时针） */
  const rotateDeg = ref(0)
  /** 水平镜像 */
  const mirrorOn = ref(false)
  /** 降噪强度 0..1（0 = 关闭） */
  const denoiseStrength = ref(0)

  /** 降噪档位：关 / 弱 / 中 / 强 */
  const DENOISE_LEVELS = [
    { value: 0, label: '关闭' },
    { value: 0.4, label: '弱' },
    { value: 0.7, label: '中' },
    { value: 1.0, label: '强' },
  ] as const

  /** 应用画面几何到渲染层 */
  function setGeometry(deg: number, mirror: boolean): void {
    rotateDeg.value = deg
    mirrorOn.value = mirror
    gl?.setGeometry(deg, mirror)
  }

  /** 上次已下发给 Rust 的降噪强度（去重） */
  let lastDenoiseKey = ''

  /** 应用降噪强度到渲染层，并同步给落盘侧（保证照片与预览一致） */
  function setDenoise(strength: number): void {
    denoiseStrength.value = strength
    gl?.setDenoise(strength)
    const key = String(strength)
    if (key === lastDenoiseKey) return
    lastDenoiseKey = key
    void setDenoiseStrength(strength).catch((e) => {
      // IPC 失败不阻断预览（如浏览器调试环境无 Tauri runtime）
      console.warn('[video] 落盘降噪强度同步失败', e)
    })
  }

  /** 是否启用透视校正 */
  const perspectiveEnabled = ref(false)
  /** 用户在画面上拖出的文档四角（归一化坐标，顺时针 TL/TR/BR/BL） */
  const corners = ref<Corners>(cloneCorners(IDENTITY_CORNERS))

  /** 上次已下发给 Rust 的矩阵（去重，避免拖拽时重复 IPC） */
  let lastPerspectiveKey = ''

  /** 把当前四角编译成 shader 矩阵并下发；退化角点时自动退回无校正 */
  function applyPerspective(): void {
    const col = perspectiveEnabled.value ? rectifyMatrix(corners.value) : null
    gl?.setHomography(col)

    // 落盘侧与预览共用同一个 H⁻¹：shader 要列主序，Rust 要行主序，此处转置。
    // 只传矩阵而不传四角，后端无需重复实现 DLT，两侧数值严格一致。
    const row = col
      ? [col[0], col[3], col[6], col[1], col[4], col[7], col[2], col[5], col[8]]
      : null
    const key = row ? row.join(',') : 'null'
    if (key === lastPerspectiveKey) return
    lastPerspectiveKey = key
    void setPerspectiveMatrix(row).catch((e) => {
      // IPC 失败不阻断预览（如浏览器调试环境无 Tauri runtime）
      console.warn('[video] 落盘透视矩阵同步失败', e)
    })
  }

  function setPerspectiveEnabled(on: boolean): void {
    perspectiveEnabled.value = on
    applyPerspective()
  }

  function setCorners(next: Corners): void {
    corners.value = next
    applyPerspective()
  }

  function resetCorners(): void {
    setCorners(cloneCorners(IDENTITY_CORNERS))
  }

  // ── 渲染绑定：Canvas + FrameReceiver ──────────────────────────────

  let gl: GlBackground | null = null
  /** .video-stage 包裹层 DOM（缩放/平移的 transform 作用对象，锚点计算需要其尺寸） */
  const stageEl = ref<HTMLElement | null>(null)

  const receiver = new FrameReceiver({
    onFrame: ({ bitmap }) => {
      liveFrame.value = true
      gl?.draw(bitmap)
      // ImageBitmap 需显式 close 释放；HTMLImageElement（<img> 兜底解码）无需
      if (typeof (bitmap as ImageBitmap).close === 'function') {
        (bitmap as ImageBitmap).close()
      }
    },
    onGray: () => {
      liveFrame.value = false
      gl?.drawGray()
      // 状态轮询兜底：灰屏后马上刷一次 status（Reconnecting/NoDevice 徽标）
      void refreshStatus()
    },
    onLive: () => {
      liveFrame.value = true
    },
  })

  /** CameraView 挂载 canvas 后调用；重复调用切换目标画布。 */
  function attachCanvas(el: HTMLCanvasElement | null) {
    if (!el) {
      gl?.dispose()
      gl = null
      return
    }
    gl = new GlBackground(el)
    // 画布可能晚于状态变化才挂载（如组件重建），补设当前几何与降噪
    gl.setGeometry(rotateDeg.value, mirrorOn.value)
    gl.setDenoise(denoiseStrength.value)
    gl.setHomography(perspectiveEnabled.value ? rectifyMatrix(corners.value) : null)
  }

  /** CameraView 挂载 .video-stage 包裹层后调用（供锚点缩放取尺寸）。 */
  function attachStage(el: HTMLElement | null) {
    stageEl.value = el
  }

  /** 引擎运行中才开帧通道（Channel 注册后 Rust 侧开始推送）。 */
  async function ensureReceiverOpen() {
    const s = status.value
    if (s && s.state !== 'idle') {
      try {
        await receiver.open()
      } catch (e) {
        console.warn('[video] 帧通道注册失败', e)
      }
    }
  }

  // ── 状态与动作 ────────────────────────────────────────────────────

  /** 引擎层是否应该显示 canvas（idle = 未启用新链路，让位旧预览） */
  const videoActive = computed(
    () => !!status.value && status.value.state !== 'idle',
  )

  /** 灰底占位文案：无实时帧（未连接 / 信号丢失 / 重连中）时显示 */
  const hintText = computed(() => {
    const s = status.value?.state
    if (s === 'reconnecting') return '正在重连展台…'
    if (s === 'no_device') return '未发现展台设备'
    return '请连接展台设备'
  })

  /** 是否显示灰底占位（覆盖在 canvas 之上）：引擎未启动 或 暂无实时帧 */
  const videoShowHint = computed(() => !videoActive.value || !liveFrame.value)

  const stateLabel = computed(() => {
    const s = status.value?.state
    return s === 'running'
      ? '运行中'
      : s === 'reconnecting'
        ? '重连中'
        : s === 'gray'
          ? '信号丢失'
          : s === 'no_device'
            ? '设备离线'
            : s === 'idle'
              ? ''
              : '发现中'
  })

  async function refreshStatus() {
    try {
      void trace('ve:refreshStatus 调用 video_status')
      status.value = await videoStatus()
      void trace('ve:refreshStatus 返回')
    } catch (e) {
      console.warn('video_status 失败', e)
    }
  }

  async function refreshDevices() {
    try {
      void trace('ve:refreshDevices 调用 video_list_devices')
      devices.value = await videoListDevices()
      void trace('ve:refreshDevices 返回')
    } catch (e) {
      console.warn('video_list_devices 失败', e)
    }
  }

  async function refreshAll() {
    await refreshStatus()
    await refreshDevices()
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

  /** 扫描：UVC 重枚举 + 档案热加载；未知设备落草稿（NFR-1） */
  async function rescan() {
    if (scanning.value) return
    scanning.value = true
    try {
      const before = new Set(devices.value.map((d) => d.identity_key))
      void trace('rescan: 调用 video_rescan')
      devices.value = await videoRescan()
      void trace('rescan: video_rescan 返回')
      const fresh = devices.value.filter(
        (d) => d.draft && !before.has(d.identity_key),
      )
      if (fresh.length > 0) {
        pushToast(`发现 ${fresh.length} 台新展台，请在设置中命名确认`, 'ok')
      }
    } catch (e) {
      const err = e as { code?: string; message?: string }
      pushToast(err?.message ?? String(e), 'error')
    } finally {
      scanning.value = false
    }
  }

  /** 启动引擎（key 缺省 = 主相机策略）并打开帧通道 */
  async function startDevice(key?: string) {
    await runBusy(async () => {
      status.value = await videoStart(key ? { sourceId: key } : undefined)
      await ensureReceiverOpen()
    })
  }

  /** 启动即自动连接主相机（用户要求"默认就要连接摄像头"）。
   * 开箱无相机（VIDEO_NO_DEVICE）属正常态：保持灰底占位，不弹错误。 */
  async function autoStart() {
    if (status.value && status.value.state !== 'idle') return
    try {
      const s = await videoStart()
      status.value = s
      if (s.state !== 'idle') await ensureReceiverOpen()
    } catch (e) {
      const err = e as { code?: string; message?: string }
      if ((err?.code ?? '') !== 'VIDEO_NO_DEVICE') {
        pushToast(err?.message ?? String(e), 'error')
      }
    }
  }

  async function stopEngine() {
    await runBusy(async () => {
      await videoStop()
      receiver.close()
    })
  }

  /** 一键切换：设为主相机 + 启动（§4.9 工具栏语义） */
  async function switchTo(key: string) {
    await runBusy(async () => {
      await videoSetPrimary(key)
      status.value = await videoStart({ sourceId: key })
      await ensureReceiverOpen()
    }, `已切换预览设备`)
  }

  async function setPrimary(key: string) {
    await runBusy(() => videoSetPrimary(key), '已设为主相机')
  }

  async function removeDevice(key: string) {
    await runBusy(async () => {
      await videoRemoveDevice(key)
    }, '已删除设备档案')
  }

  /** 禁用 / 启用（NFR-3：禁用后扫描静默跳过） */
  async function toggleEnabled(dev: DeviceSummary) {
    await runBusy(async () => {
      await videoSetDeviceEnabled(dev.identity_key, !dev.enabled)
    }, dev.enabled ? '已禁用' : '已启用')
  }

  /** 草稿确认（§4.8 ③④）：命名 → 保存 → 立即生效 */
  async function confirmDraft(key: string, displayName: string) {
    const name = displayName.trim()
    if (!name) {
      pushToast('请先输入设备名称', 'error')
      return
    }
    await runBusy(async () => {
      const profile = await videoGetProfile(key)
      profile.display_name = name
      await videoUpsertProfile(profile)
    }, '已确认设备命名')
  }

  /** 当前拍照应归属的 tag：主相机 → 'camera'（四宫格），其它来源 → 'generic' */
  function tagForCurrent(): PictureTag {
    const sid = status.value?.source_id
    const dev = devices.value.find((d) => d.identity_key === sid)
    if (dev) return dev.is_primary ? 'camera' : 'generic'
    return 'camera'
  }

  /** 拍照（video 链路：最新原帧 JPEG92）→ 落盘（Rust 已完成）+ 入白板 */
  async function captureVideo() {
    if (busy.value) return
    busy.value = true
    try {
      flashing.value = true
      setTimeout(() => (flashing.value = false), 220)
      const info = await videoCapture()
      // M1.5 融合主干：除 toast 外，把照片按 tag 路由插入主白板
      board?.addCapture(info, tagForCurrent())
      const name = info.path.split(/[\\/]/).pop() ?? info.path
      pushToast(`已拍照并入白板：${name}（${info.width}×${info.height}）`, 'ok')
    } catch (e) {
      const err = e as { code?: string; message?: string }
      pushToast(err?.message ?? String(e), 'error')
    } finally {
      busy.value = false
    }
  }

  /** 拍照 → handoff 包 → 拉起 drn；同时也在本地白板留一份。 */
  async function captureToDrn() {
    if (busy.value) return
    busy.value = true
    try {
      flashing.value = true
      setTimeout(() => (flashing.value = false), 220)
      const info = await videoCapture()
      board?.addCapture(info, tagForCurrent())
      const result = await videoCaptureHandoff()
      // 开发态未注册 drafftink:// 协议时，deepLink 可手动粘到浏览器/运行框。
      pushToast(
        `已送出到 DRN 白板（ticket ${result.ticket.slice(0, 8)}；未自动打开时请访问 ${result.deepLink}）`,
        'ok',
      )
    } catch (e) {
      const err = e as { code?: string; message?: string }
      pushToast(err?.message ?? String(e), 'error')
    } finally {
      busy.value = false
    }
  }

  onMounted(async () => {
    void trace('ve:1 onMounted 开始')
    await refreshAll()
    void trace('ve:2 refreshAll 完成')
    await ensureReceiverOpen()
    void trace('ve:3 ensureReceiverOpen 完成')
    // 启动自动扫描：让台账开箱即有内容（未知设备落草稿，NFR-1）。
    // 后端枚举结果有 3s 缓存，本次扫描与首屏 listCameras 共用同一次 MF 枚举，
    // 不会额外触发 MFStartup/MFShutdown（那正是"第二次枚举挂死"的来源）。
    void rescan()
    await autoStart()
    void trace('ve:4 已触发 rescan')
  })

  onUnmounted(() => {
    receiver.close()
    gl?.dispose()
    gl = null
  })

  return {
    status,
    devices,
    scanning,
    busy,
    flashing,
    videoActive,
    hintText,
    videoShowHint,
    stateLabel,
    attachCanvas,
    attachStage,
    // 画面视图变换：缩放 + 平移
    viewScale,
    viewPanX,
    viewPanY,
    MIN_VIEW_SCALE,
    MAX_VIEW_SCALE,
    zoomBy,
    panBy,
    resetView,
    // 画面处理：旋转 / 镜像 / 降噪
    rotateDeg,
    mirrorOn,
    denoiseStrength,
    DENOISE_LEVELS,
    setGeometry,
    setDenoise,
    // 透视校正（手动四角 + GPU 单应性）
    perspectiveEnabled,
    corners,
    setPerspectiveEnabled,
    setCorners,
    resetCorners,
    refreshAll,
    refreshDevices,
    rescan,
    startDevice,
    stopEngine,
    switchTo,
    setPrimary,
    removeDevice,
    toggleEnabled,
    confirmDraft,
    captureVideo,
    captureToDrn,
  }
}

export type VideoEngineStore = ReturnType<typeof useVideoEngine>
