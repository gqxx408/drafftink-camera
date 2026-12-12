/**
 * Tauri IPC 封装：类型化调用后端命令。
 * 错误统一为 { code, message }（Rust HardwareError 的序列化形态）。
 * 所有返回结构 Rust 侧已 #[serde(rename_all = "camelCase")]，字段名与 TS 一一对应。
 */
import { invoke } from '@tauri-apps/api/core'
import { open, save } from '@tauri-apps/plugin-dialog'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

export interface ProbeInfo {
  backend: string
  knownModels: string[]
  hardwarePresent: boolean
}

export interface CameraStatus {
  backend: string
  lightOn: boolean | null
  mirror: boolean | null
  rotateDeg: number | null
  snapshotCount: number | null
}

/** 视频源（serde tag = kind） */
export type VideoSource =
  | { kind: 'uvc'; device: string }
  | { kind: 'test_pattern' }
  | { kind: 'image'; path: string }
  | { kind: 'mock_frame' }

/** 预览引擎推送的单帧（PNG base64，preview:frame 事件） */
export interface FrameEvent {
  seq: number
  width: number
  height: number
  mime: string
  dataB64: string
  tsMs: number
}

/** 预览管线状态：前端受控 UI 的唯一来源（几何/模式/分辨率/拍照数/流端口/探测型号） */
export interface PreviewStatus {
  running: boolean
  source: VideoSource
  mode: string
  width: number
  height: number
  fps: number
  mirror: boolean
  rotateDeg: number
  snapshotCount: number
  /** 本地 MJPEG 流端口（null = 流服务未运行，走 preview:frame 事件路径） */
  streamPort: number | null
  /** 真机探测命中的希沃型号（null = 未检测到） */
  detectedModel: string | null
}

export interface SnapshotInfo {
  /** 落盘绝对路径 */
  path: string
  width: number
  height: number
  bytes: number
  /** 拍到的源帧号 */
  seq: number
  /** 240px 宽缩略图（PNG base64） */
  thumbnail: string
}

/** 选择试卷/课件图片，返回绝对路径（取消返回 null） */
export async function pickImageFile(): Promise<string | null> {
  const sel = await open({
    multiple: false,
    directory: false,
    filters: [{ name: '图片', extensions: ['png', 'jpg', 'jpeg'] }],
  })
  return typeof sel === 'string' ? sel : null
}

/** 对应 Rust FocusMode（serde externally tagged）：'auto' / 'lock' / { manual: 42 } */
export type FocusMode = 'auto' | 'lock' | { manual: number }

export interface HwError {
  code: string
  message: string
}

export function probeCamera(): Promise<ProbeInfo> {
  return invoke('probe_camera')
}

export function cameraStatus(): Promise<CameraStatus> {
  return invoke('camera_status')
}

export function setLight(on: boolean): Promise<string> {
  return invoke('set_light', { on })
}

/** 软件几何：镜像（文档 §7），返回 flip 回显 */
export function setMirror(flip: boolean): Promise<boolean> {
  return invoke('set_mirror', { flip })
}

/** 软件几何：顺时针旋转 0/90/180/270，返回 deg 回显 */
export function rotate(deg: number): Promise<number> {
  return invoke('rotate', { deg })
}

/**
 * 下发透视校正逆映射矩阵 H⁻¹（行主序 3×3，由四角经 rectifyMatrix 求得后转置）。
 * null = 关闭。Rust 侧拍照落盘与前端 GPU 预览共用这一份矩阵，保证「预览 = 照片」。
 * 拖拽时会高频调用，后端只做校验 + 写锁，不触发编解码。
 */
export function setPerspectiveMatrix(matrix: number[] | null): Promise<void> {
  return invoke('set_perspective_matrix', { matrix })
}

/**
 * 下发降噪强度（0..1），与 GPU 预览共用同一档位。
 * Rust 侧拍照落盘用同一强度做 CPU 保边滤波，保证降噪后「预览 = 照片」。
 */
export function setDenoiseStrength(strength: number): Promise<number> {
  return invoke('set_denoise_strength', { strength })
}

// ── 课堂留痕（单文件 zip 离线笔记包）────────────────────────────────

/** Uint8Array → base64（分块，避免 spread 大数组栈溢出） */
function bytesToBase64(bytes: Uint8Array): string {
  let s = ''
  const CHUNK = 0x8000
  for (let i = 0; i < bytes.length; i += CHUNK) {
    s += String.fromCharCode(...bytes.subarray(i, i + CHUNK))
  }
  return btoa(s)
}

/** 弹出保存对话框，返回用户选择的 .zip 路径；取消返回 null */
export async function pickLessonNotePath(): Promise<string | null> {
  const d = new Date()
  const p = (n: number) => String(n).padStart(2, '0')
  const name = `课堂留痕-${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}.zip`
  return save({
    defaultPath: name,
    filters: [{ name: '课堂留痕笔记包', extensions: ['zip'] }],
  })
}

/** 把笔记包 zip 写盘；返回写入字节数（payload 为 base64） */
export function saveLessonNote(path: string, zip: Uint8Array): Promise<number> {
  return invoke('save_lesson_note', { path, payload: bytesToBase64(zip) })
}

export function focusOnce(mode: FocusMode): Promise<void> {
  return invoke('focus_once', { mode })
}

/** 启动预览（已运行则按新参数重启）；source 缺省沿用当前源 */
export function previewStart(source?: VideoSource): Promise<PreviewStatus> {
  return invoke('preview_start', { source })
}

export function previewStop(): Promise<PreviewStatus> {
  return invoke('preview_stop')
}

export function previewStatus(): Promise<PreviewStatus> {
  return invoke('preview_status')
}

/** UVC 相机（gst 设备监视器枚举；无 gst feature/无设备时为空数组） */
export interface CameraInfo {
  /** 设备路径，如 /dev/video0，作为 VideoSource::Uvc 的 device */
  id: string
  /** 展示名（摄像头型号） */
  name: string
  backend: string
  /** USB VID（探测失败为 null） */
  vid: number | null
  /** USB PID（探测失败为 null） */
  pid: number | null
  /** 能力矩阵命中的希沃型号（如 "SC13"；未命中为 null） */
  model: string | null
}

/**
 * 前端步骤追踪（诊断用）：写进与后端同一个日志文件（`[fe]` 前缀）。
 * Rust 侧一旦阻塞，最后一条 `[fe]` 就是断点所在。
 */
export function trace(step: string): Promise<void> {
  return invoke('app_trace', { step })
}

export function listCameras(): Promise<CameraInfo[]> {
  return invoke('list_cameras')
}

export function onCamerasChanged(handler: () => void): Promise<UnlistenFn> {
  return listen('cameras:changed', () => handler())
}

/** 模式联动（文档 §8）：text / fluency / photo */
export function setMode(mode: string): Promise<PreviewStatus> {
  return invoke('set_mode', { mode })
}

/** 拍照：预览帧 + 统一几何变换 -> PNG 落盘 */
export function snapshot(): Promise<SnapshotInfo> {
  return invoke('snapshot')
}

/** 订阅预览帧事件，返回取消订阅函数 */
export function onPreviewFrame(handler: (frame: FrameEvent) => void): Promise<UnlistenFn> {
  return listen<FrameEvent>('preview:frame', (e) => handler(e.payload))
}

// ── video-engine（设计文档 v0.2/v0.3 §8）────────────────────────────
// 注意：video 模块的类型未做 camelCase rename，字段名与 Rust 一致（snake_case）。

export interface EngineStatus {
  state:
    | 'idle'
    | 'discovering'
    | 'wifi_connecting'
    | 'probing'
    | 'running'
    | 'reconnecting'
    | 'gray'
    | 'no_device'
  backend: 'private_protocol' | 'usb' | 'generic_rtsp' | null
  source_id: string | null
  profile: { width: number; height: number; fps: number; prefer_mjpeg: boolean }
  /** 当前实际生效的流规格（真实协商结果）；未开流为 null。徽标/诊断应以此为准 */
  actual: { width: number; height: number; fps: number; prefer_mjpeg: boolean } | null
  frames: number
}

/** 台账条目（v0.3 §8.5 DeviceSummary） */
export interface DeviceSummary {
  identity_key: string
  display_name: string
  adapter: 'private_protocol' | 'uvc' | 'generic_rtsp' | null
  school: string | null
  room: string | null
  online: boolean
  /** 草稿态：待老师确认命名（§4.8 向导） */
  draft: boolean
  enabled: boolean
  ignored: boolean
  priority: number
  is_primary: boolean
  last_seen_ago_ms: number | null
}

/** 设备档案（v0.3 §7.5 DeviceProfile；字段全可省，后端 serde default 兜底） */
export interface DeviceProfile {
  schema_version?: number
  identity?: {
    sn?: string
    local_mac?: string
    vid_pid?: string
    manual?: string
  }
  display_name?: string | null
  adapter?: 'private_protocol' | 'uvc' | 'generic_rtsp' | null
  location?: { school?: string; room?: string; note?: string }
  priority?: number
  enabled?: boolean
  ignored?: boolean
  tags?: string[]
  overrides?: {
    rtsp_path?: string
    rtsp_port?: number
    rtsp_url?: string
    tcp_port?: number
    use_tcp?: boolean
    preview_width?: number
    preview_height?: number
    preview_fps?: number
    cmd_map?: Record<string, number>
  }
}

export interface VideoCaptureInfo {
  path: string
  width: number
  height: number
  bytes: number
  seq: number
  /** JPEG 字节（M1.5 融合：前端直接消费，免读盘）。Rust Vec<u8> → number[]。 */
  jpeg: number[]
}

export function videoStatus(): Promise<EngineStatus> {
  return invoke('video_status')
}

/** 启动引擎；sourceId = identity_key（缺省走主相机策略，§4.9） */
export function videoStart(pref?: { sourceId?: string }): Promise<EngineStatus> {
  return invoke('video_start', {
    preference: pref ? { source_id: pref.sourceId } : null,
  })
}

export function videoStop(): Promise<void> {
  return invoke('video_stop')
}

/** 拍照：最新原帧 → JPEG(92) 落盘 app_data/video/YYYY-MM-DD/ */
export function videoCapture(): Promise<VideoCaptureInfo> {
  return invoke('video_capture')
}

/** handoff 交接结果（对应 Rust handoff::HandoffResult）。 */
export interface HandoffResult {
  ticket: string
  manifestPath: string
  imagePath: string
  deepLink: string
  bytes: number
  sha256Hex: string
}

/** 拍照并流转到 drn 无限画布：Rust 侧写 handoff 包并拉起深链。 */
export function videoCaptureHandoff(): Promise<HandoffResult> {
  return invoke('video_capture_handoff')
}

// ── 台账（v0.3 §8.5）─────────────────────────────────────────────────

export function videoListDevices(): Promise<DeviceSummary[]> {
  return invoke('video_list_devices')
}

/** 扫描：UVC 重枚举 + 档案热加载（M2 追加 UDP 7877 发现）；未知设备落草稿 */
export function videoRescan(): Promise<DeviceSummary[]> {
  return invoke('video_rescan')
}

export function videoUpsertProfile(profile: DeviceProfile): Promise<string> {
  return invoke('video_upsert_profile', { profile })
}

export function videoGetProfile(key: string): Promise<DeviceProfile> {
  return invoke('video_get_profile', { key })
}

export function videoRemoveDevice(key: string): Promise<void> {
  return invoke('video_remove_device', { key })
}

export function videoSetPrimary(key: string): Promise<void> {
  return invoke('video_set_primary', { key })
}

export function videoSetDeviceEnabled(key: string, on: boolean): Promise<void> {
  return invoke('video_set_device_enabled', { key, on })
}

export function videoExportProfiles(path: string): Promise<number> {
  return invoke('video_export_profiles', { path })
}

export function videoImportProfiles(path: string): Promise<number> {
  return invoke('video_import_profiles', { path })
}
