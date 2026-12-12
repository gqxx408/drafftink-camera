//! UsbBackend（设计文档 v0.2 §1.2 B 类 / §16）：B 类纯 UVC 有线设备主实现。
//!
//! - `cameras` crate（Windows 走 Media Foundation，Linux V4L2）——
//!   GStreamer 退役后 B 类的采集底座，crate 调用**全部收敛在本文件**（§21 R5）
//! - 格式协商基于 `cameras::probe` 的**真实枚举能力**：MJPEG 优先（透传零重编码），
//!   其余格式兜底（to_rgba8 重编码）；分辨率/帧率从相机原生支持的档位里挑，
//!   **不再写死**（旧实现写死 1280×720/640×480，遇不支持的档位被逼走 MF 实时转码或
//!   纯软件重编码，出帧率掉到 1~2fps → 灰屏看门狗反复触发 → 一闪一闪）。
//! - 错误映射：`cameras::Error` → `VideoError`（保持 §7.4 契约）

use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cameras::{self, Camera, Device, PixelFormat};

use super::source::VideoSource;
use super::types::{
    BackendType, Capabilities, DeviceInfo, Frame, FramePayload, StreamProfile, VideoError,
};

/// MF 调用（枚举/打开）等待锁的上限：超过即判定 MF 不健康，
/// 宁可返回明确错误，也不把调用方（乃至整窗）拖死。
pub const MF_WAIT_TIMEOUT: Duration = Duration::from_secs(8);

/// Media Foundation 全局互斥（**可超时**）。
///
/// 为什么不用裸 `Mutex`——两个叠加的坑：
/// 1. MF 的设备枚举/打开在同一进程内不支持并发，并发会互锁；
/// 2. 更要命的是 `cameras` crate 每次 `devices()` 都会完整走一遍
///    `CoInitializeEx(STA)` → `MFStartup` → `MFEnumDeviceSources` → `MFShutdown` → `CoUninitialize`，
///    而这些调用线程**从不泵 Windows 消息**（STA 线程的硬性要求）。
///    实测：进程内第 1 次枚举正常，**第 2 次可能永久挂住**。
///
/// 裸 `Mutex` 下一旦某次调用挂死，锁被该线程**永久占有** → 所有后续调用方
/// （包括前端扫描）一起卡死 → 表现为整窗无响应。
///
/// 因此改用 `Mutex<bool> + Condvar` 实现「最多等 N 秒」的超时锁：
/// 等待方超时即返回 `VIDEO_ENUM_TIMEOUT`，应用降级提示重试，而不是被拖死。
///
/// ⚠️ 实现要点：内层 `Mutex` **只保护标志位的状态切换**，
/// 持锁守卫**不持有**内层互斥量（否则第二个调用者会在 `lock()` 上永久阻塞，
/// 根本走不到超时判断 —— 这正是本文件开发中踩过的坑）。
struct MfLock {
    /// true = 已被占用
    locked: Mutex<bool>,
    released: Condvar,
}

/// 持锁守卫：析构时清标志位并唤醒等待者。
///
/// 守卫持有的是「标志位所有权」而非内层互斥量。
pub struct MfGuard<'a> {
    lock: &'a MfLock,
}

impl Drop for MfGuard<'_> {
    fn drop(&mut self) {
        {
            let mut locked = self.lock.locked.lock().unwrap_or_else(|e| e.into_inner());
            *locked = false;
        }
        self.lock.released.notify_all();
    }
}

static MF_LOCK: OnceLock<MfLock> = OnceLock::new();

impl MfLock {
    /// 获取锁，最多等待 `timeout`；超时返回 `None`。
    fn acquire(&self, timeout: Duration) -> Option<MfGuard<'_>> {
        let mut locked = self.locked.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + timeout;
        while *locked {
            let remain = deadline.saturating_duration_since(Instant::now());
            if remain.is_zero() {
                return None;
            }
            let (g, res) = self
                .released
                .wait_timeout(locked, remain)
                .unwrap_or_else(|e| e.into_inner());
            locked = g;
            if res.timed_out() && *locked {
                return None;
            }
        }
        *locked = true;
        // 放掉内层互斥量：后续线程靠标志位 + Condvar 排队，
        // 而不是堵在这把内层锁上（否则超时机制形同虚设）。
        drop(locked);
        Some(MfGuard { lock: self })
    }
}

/// 获取 MF 互斥锁，最多等待 `timeout`；超时返回 `None`。
pub fn mf_lock(timeout: Duration) -> Option<MfGuard<'static>> {
    let lock = MF_LOCK.get_or_init(|| MfLock {
        locked: Mutex::new(false),
        released: Condvar::new(),
    });
    lock.acquire(timeout)
}

/// 取 MF 锁（标准超时），失败转成稳定错误码 `VIDEO_ENUM_TIMEOUT`。
fn acquire_mf_lock() -> Result<MfGuard<'static>, VideoError> {
    mf_lock(MF_WAIT_TIMEOUT).ok_or(VideoError::EnumerationTimeout(MF_WAIT_TIMEOUT.as_secs()))
}

/// UVC 设备的 `source_id` 前缀（MAC 是 A 类的事，UVC 用设备名唯一化，M1 够用）。
fn uvc_source_id(name: &str) -> String {
    format!("uvc:{name}")
}

/// 内置摄像头识别（§18 #10：绝不误开笔记本人脸头）。
/// M1 用名字启发式；M2/M4 接 `cameras::Position` 与 known_devices.toml（§21 R2）。
fn is_builtin_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("integrated")
        || n.contains("built-in")
        || n.contains("builtin")
        || n.contains("internal")
        || n.contains("facetime")
}

/// 枚举结果缓存的存活期。
///
/// 短窗口内复用同一次枚举结果：**避免连续触发 `MFStartup`/`MFShutdown`**。
/// `cameras` crate 每次 `devices()` 都会完整 init/shutdown 一遍 MF，
/// 而这些调用线程从不泵 Windows 消息（STA 硬性要求），
/// 实测进程内第 2 次枚举可能永久挂住 —— 缓存把启动期的多次枚举压成 1 次。
const ENUM_CACHE_TTL: Duration = Duration::from_secs(3);

/// 枚举缓存条目：完整设备列表 + 写入时刻。
type EnumCache = Option<(Vec<DeviceInfo>, Instant)>;

static ENUM_CACHE: OnceLock<Mutex<EnumCache>> = OnceLock::new();

fn enum_cache() -> &'static Mutex<EnumCache> {
    ENUM_CACHE.get_or_init(|| Mutex::new(None))
}

/// 读缓存：未过期则命中（返回未过滤的完整列表）。
fn cached_devices() -> Option<Vec<DeviceInfo>> {
    let g = enum_cache().lock().unwrap_or_else(|e| e.into_inner());
    match &*g {
        Some((devs, at)) if at.elapsed() < ENUM_CACHE_TTL => Some(devs.clone()),
        _ => None,
    }
}

/// 写缓存。
fn store_devices(devs: &[DeviceInfo]) {
    let mut g = enum_cache().lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((devs.to_vec(), Instant::now()));
}

/// 枚举 UVC 设备（`video_list_devices` B 类部分）。
pub fn list_usb_devices(exclude_builtin: bool) -> Result<Vec<DeviceInfo>, VideoError> {
    let _g = acquire_mf_lock()?; // MF 枚举串行化（可超时：挂死的 MF 调用不拖死应用）
    list_usb_devices_locked(exclude_builtin)
}

/// 锁内枚举（**调用方须已持有 MF 锁**）：热插拔轮询复用，避免二次取锁自死锁。
pub fn list_usb_devices_locked(exclude_builtin: bool) -> Result<Vec<DeviceInfo>, VideoError> {
    let all = match cached_devices() {
        Some(c) => c,
        None => {
            let devices = enumerate_devices_timed()?;
            let all: Vec<DeviceInfo> = devices
                .into_iter()
                .map(|d: Device| {
                    let builtin = is_builtin_name(&d.name);
                    DeviceInfo {
                        backend: BackendType::Usb,
                        source_id: uvc_source_id(&d.name),
                        name: d.name,
                        ip: None,
                        mac: None,
                        rtsp_protocol: None,
                        is_builtin: builtin,
                    }
                })
                .collect();
            store_devices(&all);
            all
        }
    };
    Ok(if exclude_builtin {
        all.into_iter().filter(|d| !d.is_builtin).collect()
    } else {
        all
    })
}

/// 调用 `cameras::devices()` 并记录耗时。
///
/// 诊断要点（"一开就卡死"那次的教训）：该调用内部会
/// `CoInitializeEx(STA)` → `MFStartup` → 枚举 → `MFShutdown` → `CoUninitialize`，
/// 若在 STA 线程不泵消息的情况下挂死，**日志会停在"开始"这条**——
/// 由此可判定是 MF 自身挂死，而非我们的锁或命令层问题。
fn enumerate_devices_timed() -> Result<Vec<Device>, VideoError> {
    log::info!("[video/usb] MF 枚举开始…");
    let t0 = Instant::now();
    let result = cameras::devices().map_err(cameras_err_to_video);
    match &result {
        Ok(devs) => log::info!(
            "[video/usb] MF 枚举完成：{} 台设备，耗时 {}ms",
            devs.len(),
            t0.elapsed().as_millis()
        ),
        Err(e) => log::warn!(
            "[video/usb] MF 枚举失败，耗时 {}ms: {e}",
            t0.elapsed().as_millis()
        ),
    }
    result
}

fn cameras_err_to_video(e: cameras::Error) -> VideoError {
    use cameras::Error as E;
    match e {
        E::Timeout => VideoError::FrameTimeout,
        E::StreamEnded => VideoError::Disconnected,
        E::DeviceInUse => VideoError::OpenFailed("设备被其他程序占用".into()),
        E::DeviceNotFound(id) => VideoError::OpenFailed(format!("设备不存在: {id}")),
        E::PermissionDenied => VideoError::OpenFailed("系统拒绝摄像头访问权限".into()),
        E::FormatNotSupported => VideoError::FormatUnsupported("设备不支持该流规格".into()),
        other => VideoError::OpenFailed(other.to_string()),
    }
}

pub struct UsbBackend {
    camera: Option<Camera>,
    device: Device,
    source_id: String,
    caps: Capabilities,
    profile: StreamProfile,
    /// 真实打开的像素格式是否为 MJPEG（用于状态展示；`profile.prefer_mjpeg` 是请求意图，二者不同）
    actual_is_mjpeg: bool,
}

impl UsbBackend {
    /// 按流规格打开设备，内置两级降级协商。
    ///
    /// **调用方必须持有 MF 锁**（`cameras::open` 内部也会做 MF 枚举 + 建流，
    /// 与枚举并发同样会互锁）。对外请走 [`open_by_name`]。
    fn open_locked(device: Device, profile: StreamProfile) -> Result<Self, VideoError> {
        let source_id = uvc_source_id(&device.name);
        let (camera, actual, caps) = negotiate_open(&device, &profile)?;

        // 报告完整枚举能力（所有原生格式），供 UI / 诊断（"为什么是这个档位"）
        let caps_report = build_capabilities(&caps);

        log::info!(
            "[video/usb] 打开 {}：实际协商 {}x{}@{} {:?}",
            source_id,
            actual.resolution.width,
            actual.resolution.height,
            actual.framerate,
            actual.pixel_format
        );

        Ok(Self {
            camera: Some(camera),
            device,
            source_id,
            caps: caps_report,
            profile: StreamProfile {
                width: actual.resolution.width,
                height: actual.resolution.height,
                fps: actual.framerate,
                prefer_mjpeg: profile.prefer_mjpeg,
            },
            actual_is_mjpeg: actual.pixel_format == cameras::PixelFormat::Mjpeg,
        })
    }

    /// 设备名（采集线程重开时定位用）。
    pub fn device_name(&self) -> &str {
        &self.device.name
    }

    /// 实际生效的流规格。
    pub fn current_profile(&self) -> StreamProfile {
        self.profile
    }
}

/// 按设备名重新枚举并取实体（DeviceInfo 是投影，open 需要完整 Device）。
pub fn find_device_by_name(name: &str) -> Result<Device, VideoError> {
    let _g = acquire_mf_lock()?;
    find_device_by_name_locked(name)
}

/// 锁内按名取实体（**调用方须已持有 MF 锁**）。
fn find_device_by_name_locked(name: &str) -> Result<Device, VideoError> {
    let devices = enumerate_devices_timed()?;
    devices
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| VideoError::OpenFailed(format!("设备已不在列表中: {name}")))
}

/// 按名重找设备并打开（**一次持锁完成枚举 + 打开**）。
///
/// 既用于 UVC 适配器构建（`UvcAdapter::build`），也用于采集线程断线重开
/// （`reopen_by_name`）。合成一次持锁可避免中途被其他线程插入一次枚举。
pub fn open_by_name(name: &str, profile: StreamProfile) -> Result<UsbBackend, VideoError> {
    let _g = acquire_mf_lock()?;
    let device = find_device_by_name_locked(name)?;
    UsbBackend::open_locked(device, profile)
}

/// 断线重开入口（采集线程用）：按名重找设备 + 按规格重开。
pub fn reopen_by_name(name: &str, profile: StreamProfile) -> Result<UsbBackend, VideoError> {
    open_by_name(name, profile)
}

/// 从相机真实枚举能力中挑选开流候选（**不再写死分辨率**，见 2026-11-04 排查）。
///
/// 旧实现把分辨率写死成 `profile 尺寸 / 1280×720 / 640×480`、帧率写死 `[fps, 30, 15]`，
/// 遇相机原生不支持的档位会被迫走 MF 实时转码或纯软件 JPEG 重编码，出帧率掉到 1~2fps，
/// 灰屏看门狗（500ms）反复触发 → "一闪一闪"。
///
/// 新实现：先 `cameras::probe` 拿到设备原生 `(分辨率, 帧率范围, 像素格式)`，再按
/// 「MJPEG 优先（透传零重编码）→ 其余格式兜底（to_rgba8 重编码）」排序候选；
/// 分辨率优先选**不超过期望且在预算内最大**的一档，没有则选超出预算里最小的一档；
/// 帧率夹紧到该格式真实支持的范围，避免请求越界档位被 MF 拒绝。
fn choose_stream_configs(
    caps: &cameras::Capabilities,
    profile: &StreamProfile,
) -> Vec<cameras::StreamConfig> {
    let candidates: Vec<CandidateFormat> = caps
        .formats
        // 把 cameras crate 的 #[non_exhaustive] 类型投影成本地可构造结构，便于单测
        .iter()
        .map(|f| CandidateFormat {
            width: f.resolution.width,
            height: f.resolution.height,
            min_fps: f.framerate_range.min,
            max_fps: f.framerate_range.max,
            pixel_format: f.pixel_format,
        })
        .collect();
    choose_candidates(
        &candidates,
        profile.width,
        profile.height,
        profile.fps.max(1),
    )
    .into_iter()
    .map(|c| cameras::StreamConfig {
        resolution: cameras::Resolution {
            width: c.width,
            height: c.height,
        },
        framerate: c.fps,
        pixel_format: c.pixel_format,
    })
    .collect()
}

/// 本地精简候选（不依赖 cameras crate 的 #[non_exhaustive] 类型，便于单测）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct CandidateFormat {
    width: u32,
    height: u32,
    min_fps: f64,
    max_fps: f64,
    pixel_format: cameras::PixelFormat,
}

/// `choose_candidates` 的输出：帧率已夹紧到真实支持范围。
#[derive(Clone, Copy, Debug, PartialEq)]
struct CandidateConfig {
    width: u32,
    height: u32,
    fps: u32,
    pixel_format: cameras::PixelFormat,
}

/// 纯选择逻辑（可单测）：输入本地候选 + 期望规格，输出按优先级排列的开流候选。
///
/// 优先级：MJPEG 组先于其余格式组；组内按「预算内优先且越大越好 → 预算外取最小」排序，
/// 帧率上限更高的档位优先（更流畅）。
fn choose_candidates(
    formats: &[CandidateFormat],
    desired_w: u32,
    desired_h: u32,
    desired_fps: u32,
) -> Vec<CandidateConfig> {
    let score = |f: &CandidateFormat| -> (i64, i64) {
        let w = f.width as i64;
        let h = f.height as i64;
        let dw = desired_w as i64;
        let dh = desired_h as i64;
        let pixels = w * h;
        if w <= dw && h <= dh {
            (0, -pixels) // 预算内：组 0，像素越大越好
        } else {
            (1, pixels) // 预算外：组 1，像素越小越好
        }
    };
    let mut mjpeg: Vec<&CandidateFormat> = formats
        .iter()
        .filter(|f| f.pixel_format == cameras::PixelFormat::Mjpeg)
        .collect();
    mjpeg.sort_by(|a, b| {
        score(a)
            .cmp(&score(b))
            .then_with(|| (b.max_fps as i64).cmp(&(a.max_fps as i64)))
    });
    let mut others: Vec<&CandidateFormat> = formats
        .iter()
        .filter(|f| f.pixel_format != cameras::PixelFormat::Mjpeg)
        .collect();
    // 非 MJPEG（BGRA8 等）：每帧需纯软件 JPEG 重编码，编码成本随分辨率平方上升。
    // 因此**优先最小分辨率**以保流畅——预览清晰度让位于 MJPEG 路径；仅当相机无 MJPEG
    // 才走此兜底，此时"帧率"比"分辨率"重要（否则高分辨率软重编码会拖到个位数 fps）。
    others.sort_by(|a, b| {
        let pa = (a.width as i64) * (a.height as i64);
        let pb = (b.width as i64) * (b.height as i64);
        pa.cmp(&pb)
            .then_with(|| (b.max_fps as i64).cmp(&(a.max_fps as i64)))
    });

    let mut out = Vec::new();
    for f in mjpeg.iter().chain(others.iter()) {
        let min_fps = (f.min_fps.ceil() as i64).max(1) as u32;
        let max_fps = (f.max_fps.floor() as i64).max(1) as u32;
        let fps = desired_fps.clamp(min_fps, max_fps);
        out.push(CandidateConfig {
            width: f.width,
            height: f.height,
            fps,
            pixel_format: f.pixel_format,
        });
    }
    out
}

/// 把相机原生能力投影成前端/诊断用的精简 `Capabilities`：列出全部原生
/// (分辨率, 帧率上限, 像素格式)，便于 UI 展示与排障（"为什么是这个档位"）。
fn build_capabilities(caps: &cameras::Capabilities) -> Capabilities {
    let mut resolutions = Vec::new();
    let mut framerates = Vec::new();
    let mut formats = Vec::new();
    for f in &caps.formats {
        resolutions.push((f.resolution.width, f.resolution.height));
        framerates.push(f.framerate_range.max as u32);
        formats.push(format_name(f.pixel_format));
    }
    Capabilities {
        resolutions,
        framerates,
        formats,
        supports_control: false,
    }
}

fn format_name(fmt: cameras::PixelFormat) -> String {
    match fmt {
        cameras::PixelFormat::Bgra8 => "bgra8".into(),
        cameras::PixelFormat::Rgb8 => "rgb8".into(),
        cameras::PixelFormat::Rgba8 => "rgba8".into(),
        cameras::PixelFormat::Yuyv => "yuyv".into(),
        cameras::PixelFormat::Nv12 => "nv12".into(),
        cameras::PixelFormat::Mjpeg => "mjpeg".into(),
        other => format!("{:?}", other),
    }
}

/// 错误分类：设备级错误（权限/被占用/设备不在）换格式/分辨率重试无意义，应直接上报；
/// 其余（FormatNotSupported / Backend / Unsupported / Timeout / MjpegDecode / StreamEnded）
/// 视为"该规格不被当前环境支持"，应跳过重试下一候选。
///
/// 护栏意义：本机缺 MJPEG 解码 MFT 时，`cameras::open` 报 `Error::Backend`
/// （"SetCurrentMediaType failed for Mjpeg …"）——若把它当致命错误，MJPEG 首候选失败后
/// 会整体放弃、连 BGRA8 兜底都没机会试（2026-11-04 "HP 5MP 打不开" 的真因）。
fn is_device_fatal(err: &cameras::Error) -> bool {
    matches!(
        err,
        cameras::Error::PermissionDenied
            | cameras::Error::DeviceInUse
            | cameras::Error::DeviceNotFound(_)
    )
}

/// 显式协商：先枚举设备真实能力，再按 `choose_stream_configs` 优先级逐一尝试。
///
/// 关键：除"设备级"错误（权限/被占用/设备不在）外，**任何**单候选打开失败都视为
/// "该规格不被当前环境支持"，跳过重试下一候选——而不是整体失败。
/// 否则像 `SetCurrentMediaType failed for Mjpeg`（本机缺 MJPEG 解码 MFT / 相机不暴露该分辨率）
/// 这种 `Error::Backend` 会被误判为致命错误，导致 MJPEG 首候选失败后直接放弃、
/// 连 BGRA8 兜底都没机会尝试（正是 2026-11-04 那次"HP 5MP 打不开"的根因）。
fn negotiate_open(
    device: &Device,
    profile: &StreamProfile,
) -> Result<(Camera, cameras::StreamConfig, cameras::Capabilities), VideoError> {
    // 枚举设备真实支持格式（不再写死分辨率）。`cameras::probe` 在 Windows 上会短暂实例化
    // 一个 source reader；调用方（open / set_profile）均已持有 MF 锁。
    let caps = cameras::probe(device).map_err(cameras_err_to_video)?;
    let candidates = choose_stream_configs(&caps, profile);
    if candidates.is_empty() {
        return Err(VideoError::FormatUnsupported(format!(
            "设备 {} 未报告任何可输出的视频格式",
            device.name
        )));
    }
    let mut last_err: Option<cameras::Error> = None;
    for config in candidates {
        let (w, h, fps, fmt) = (
            config.resolution.width,
            config.resolution.height,
            config.framerate,
            config.pixel_format,
        );
        // `cameras::open` 内部同样走 MF（激活源 + 建流），可能挂死 —— 记录耗时便于定位
        let t0 = Instant::now();
        let opened = cameras::open(device, config);
        log::info!(
            "[video/usb] MF open {}x{}@{} {:?} → {}（耗时 {}ms）",
            w,
            h,
            fps,
            fmt,
            if opened.is_ok() { "成功" } else { "失败" },
            t0.elapsed().as_millis()
        );
        match opened {
            Ok(cam) => return Ok((cam, config, caps)),
            Err(e) => {
                if is_device_fatal(&e) {
                    return Err(cameras_err_to_video(e));
                }
                // 非设备级：视为"该规格不被当前环境支持"，跳过重试下一候选。
                last_err = Some(e);
                continue;
            }
        }
    }
    Err(VideoError::FormatUnsupported(format!(
        "{} 所有枚举到的格式（含 MJPEG/BGRA8 候选）均被拒绝（最后错误: {last_err:?}）",
        device.name
    )))
}

impl VideoSource for UsbBackend {
    fn backend_type(&self) -> BackendType {
        BackendType::Usb
    }

    fn source_id(&self) -> &str {
        &self.source_id
    }

    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    fn active_profile(&self) -> StreamProfile {
        // 真实打开的规格；此处 `prefer_mjpeg` 承载"实际是否为 MJPEG"语义（仅用于状态展示）
        StreamProfile {
            prefer_mjpeg: self.actual_is_mjpeg,
            ..self.profile
        }
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Frame, VideoError> {
        let camera = self.camera.as_ref().ok_or(VideoError::Disconnected)?;
        let f = cameras::next_frame(camera, timeout).map_err(cameras_err_to_video)?;

        // MJPEG 透传：plane_primary 即相机压缩后的 JPEG 字节，无需解码 / 重编码，
        // 直接作为预览帧送给前端（发送线程 `FramePayload::Jpeg` 分支原样转发）。
        // 这条路径是"帧率低 + 灰屏闪烁"的根治手段——把纯软件 JPEG 编码从热路径剔除。
        if f.pixel_format == PixelFormat::Mjpeg {
            let bytes = f.plane_primary.to_vec();
            if bytes.len() < 4 {
                return Err(VideoError::OpenFailed(format!(
                    "MJPEG 帧过小（{}B），疑似空帧",
                    bytes.len()
                )));
            }
            return Ok(Frame {
                seq: 0, // 序号由引擎侧统一分配
                captured_at: std::time::Instant::now(),
                width: f.width,
                height: f.height,
                payload: FramePayload::Jpeg(bytes),
                source_id: self.source_id.clone(),
            });
        }

        // 兜底（BGRA8 等未压缩格式）：转 RGBA 后由发送线程重编码为 JPEG。
        let rgba = cameras::to_rgba8(&f).map_err(cameras_err_to_video)?;

        // 长度防御：convert 应返回 w*h*4；不符说明 stride 处理异常，不向下传播坏帧
        let expect = (f.width as usize) * (f.height as usize) * 4;
        if rgba.len() != expect {
            return Err(VideoError::OpenFailed(format!(
                "RGBA 帧长度不符：期望 {expect}，实际 {}",
                rgba.len()
            )));
        }

        Ok(Frame {
            seq: 0, // 序号由引擎侧统一分配
            captured_at: std::time::Instant::now(),
            width: f.width,
            height: f.height,
            payload: FramePayload::Rgba(rgba),
            source_id: self.source_id.clone(),
        })
    }

    fn set_profile(&mut self, profile: StreamProfile) -> Result<(), VideoError> {
        // 最简实现：关旧流重开（MF 设备切换规格本就需要重新协商）
        self.camera = None; // drop 即停流
        // 重开走 MF，必须持锁（与枚举/其他打开互斥）
        let _g = acquire_mf_lock()?;
        let (camera, actual, caps) = negotiate_open(&self.device, &profile)?;
        self.profile = StreamProfile {
            width: actual.resolution.width,
            height: actual.resolution.height,
            fps: actual.framerate,
            prefer_mjpeg: profile.prefer_mjpeg,
        };
        self.actual_is_mjpeg = actual.pixel_format == cameras::PixelFormat::Mjpeg;
        self.caps = build_capabilities(&caps);
        self.camera = Some(camera);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), VideoError> {
        self.camera = None; // 幂等：None 时 no-op
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// 可超时锁的核心不变量（"一开就卡死"修复的回归护栏）：
    /// 1. 持锁期间，后来者**必须超时返回 None**，绝无限期阻塞；
    /// 2. 持锁者释放后，后来者必须能拿到锁。
    ///
    /// 用独立的 `MfLock` 实例测，避免与全局锁（其他测试会真实调 MF）互相干扰。
    #[test]
    fn mf_lock_times_out_instead_of_blocking_forever() {
        let lock = MfLock {
            locked: Mutex::new(false),
            released: Condvar::new(),
        };

        let first = lock
            .acquire(Duration::from_millis(50))
            .expect("首次应拿到锁");

        // 持锁未放：后来者必须在超时窗口内返回 None（而不是挂死）
        let t0 = Instant::now();
        let second = lock.acquire(Duration::from_millis(120));
        let waited = t0.elapsed();
        assert!(second.is_none(), "锁被占用时必须超时返回 None");
        assert!(
            waited < Duration::from_millis(600),
            "等待应受超时约束，实际 {waited:?}"
        );

        // 释放后可以再次获取
        drop(first);
        let third = lock
            .acquire(Duration::from_millis(200))
            .expect("释放后应能重新获取");
        drop(third);
    }

    /// 超时锁在"持有者提前释放"时会被唤醒，不必等满超时。
    #[test]
    fn mf_lock_wakes_early_when_holder_releases() {
        let lock = Arc::new(MfLock {
            locked: Mutex::new(false),
            released: Condvar::new(),
        });
        let holder = lock.clone();
        let release = std::thread::spawn(move || {
            let g = holder.acquire(Duration::from_secs(5)).expect("持锁");
            std::thread::sleep(Duration::from_millis(80));
            drop(g); // 提前释放
        });

        let t0 = Instant::now();
        let g = lock.acquire(Duration::from_secs(5)).expect("应拿到锁");
        let waited = t0.elapsed();
        drop(g);
        release.join().unwrap();
        assert!(
            waited < Duration::from_millis(2_000),
            "应在持有者释放后立即唤醒，实际等了 {waited:?}"
        );
    }

    /// 本地候选构造助手（测试用，避免直接构造 cameras crate 的 #[non_exhaustive] 类型）。
    fn cf(w: u32, h: u32, min: f64, max: f64, mjpeg: bool) -> CandidateFormat {
        CandidateFormat {
            width: w,
            height: h,
            min_fps: min,
            max_fps: max,
            pixel_format: if mjpeg {
                PixelFormat::Mjpeg
            } else {
                PixelFormat::Bgra8
            },
        }
    }

    /// MJPEG 优先护栏：只要相机暴露 MJPEG，候选必须把它排在最前
    ///（透传零重编码，是"帧率低 + 灰屏闪烁"的根治手段，与 profile.prefer_mjpeg 无关）。
    #[test]
    fn prefer_mjpeg_puts_mjpeg_candidates_first() {
        let fmts = vec![
            cf(1280, 720, 5.0, 30.0, true),
            cf(1280, 720, 5.0, 30.0, false),
        ];
        let out = choose_candidates(&fmts, 1280, 720, 10);
        assert_eq!(
            out[0].pixel_format,
            PixelFormat::Mjpeg,
            "MJPEG 必须排在最前"
        );
        assert_eq!(out.last().unwrap().pixel_format, PixelFormat::Bgra8);
    }

    /// 无 MJPEG 时，回退到其余格式（此处 BGRA8），且因需软重编码而**优先最小分辨率**保帧率。
    #[test]
    fn falls_back_to_bgra8_when_no_mjpeg() {
        let fmts = vec![
            cf(640, 480, 5.0, 30.0, false),
            cf(1280, 720, 5.0, 30.0, false),
        ];
        let out = choose_candidates(&fmts, 1280, 720, 10);
        assert_eq!(out[0].pixel_format, PixelFormat::Bgra8);
        // 软重编码成本随分辨率平方上升：兜底应挑最小分辨率（640x480）而非最大
        assert_eq!((out[0].width, out[0].height), (640, 480));
    }

    /// 分辨率从相机枚举能力里挑：期望 1280x720 时，预算内 640x480 优先于预算外 1920x1080
    ///（避免请求相机不支持的越界档位 → MF 转码/软重编码 → 帧率暴跌）。
    #[test]
    fn prefers_within_budget_resolution() {
        let fmts = vec![
            cf(1920, 1080, 5.0, 30.0, true),
            cf(640, 480, 5.0, 30.0, true),
        ];
        let out = choose_candidates(&fmts, 1280, 720, 10);
        assert_eq!((out[0].width, out[0].height), (640, 480));
    }

    /// 帧率夹紧到设备该格式真实支持的范围：设备仅 15fps 时，期望 10 应被夹到 15。
    #[test]
    fn clamps_framerate_to_range() {
        let fmts = vec![cf(1280, 720, 15.0, 15.0, true)];
        let out = choose_candidates(&fmts, 1280, 720, 10);
        assert_eq!(out[0].fps, 15, "期望帧率低于设备下限时应夹紧到下限");

        let fmts = vec![cf(1280, 720, 5.0, 30.0, true)];
        let out = choose_candidates(&fmts, 1280, 720, 10);
        assert_eq!(out[0].fps, 10, "帧率落在设备范围内应原样保留");
    }

    /// 错误分类护栏（复现 2026-11-04 "HP 5MP 打不开"）：本机缺 MJPEG 解码 MFT 时，
    /// `cameras::open` 报 `Error::Backend`（SetCurrentMediaType failed for Mjpeg），
    /// 必须判为"非设备级（可跳过）"，否则 MJPEG 首候选失败后整体放弃、连 BGRA8 兜底都不试。
    #[test]
    fn backend_error_is_skippable_not_fatal() {
        let backend = cameras::Error::Backend {
            platform: "windows",
            message: "SetCurrentMediaType failed for Mjpeg at 1280x720: 未找到合适的转换".into(),
        };
        assert!(
            !is_device_fatal(&backend),
            "Backend 错误必须可跳过，否则 MJPEG 失败会放弃 BGRA8 兜底"
        );
        // 设备级错误仍应判为致命
        assert!(is_device_fatal(&cameras::Error::DeviceInUse));
        assert!(is_device_fatal(&cameras::Error::PermissionDenied));
        assert!(is_device_fatal(&cameras::Error::DeviceNotFound("x".into())));
    }

    /// 枚举缓存：TTL 内第二次调用不再触碰 MF（返回同一份结果）。
    /// 这条保证启动期（首屏 listCameras + 台账自动扫描）只触发 **一次** MF 枚举。
    #[test]
    fn enum_cache_serves_repeat_lookups_without_mf() {
        let cache = enum_cache();
        // 预置一条缓存
        {
            let mut g = cache.lock().unwrap();
            *g = Some((
                vec![DeviceInfo {
                    backend: BackendType::Usb,
                    source_id: "uvc:test".into(),
                    name: "test".into(),
                    ip: None,
                    mac: None,
                    rtsp_protocol: None,
                    is_builtin: false,
                }],
                Instant::now(),
            ));
        }
        let hit = cached_devices().expect("TTL 内应命中缓存");
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].source_id, "uvc:test");

        // 过期后不再命中
        {
            let mut g = cache.lock().unwrap();
            *g = Some((
                vec![],
                Instant::now() - ENUM_CACHE_TTL - Duration::from_secs(1),
            ));
        }
        assert!(cached_devices().is_none(), "过期缓存不应命中");
    }
}
