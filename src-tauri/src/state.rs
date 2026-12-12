//! 全局应用状态：控制通道（DocCamera）+ 预览管线 + 软件几何。
//!
//! backend 选择策略（无 rusb 依赖）：
//! - 环境变量 `DRAFFTINK_MOCK_CAM=1` -> `MockDocCamera`（前端联调看得到行为变化）
//! - 其余 -> `NullDocCamera`（无硬件照常跑，点了按钮 toast + 日志）
//!
//! Phase 2 新增：
//! - `geometry`：镜像/旋转为纯软件变换（文档 §7），是预览 CSS 与拍照落盘的唯一事实来源
//! - `preview`：帧生成引擎，无硬件默认彩条，验证"生成->编码->推送->渲染"整条链路
//!
//! 真机阶段（Phase 3）：此处加 `seewo_detected()` 探测，命中则选 `SeewoUsbCamera`。

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::capability::CapabilityMatrix;
use crate::capture::VideoSource;
use crate::capture::engine::{PreviewEngine, PreviewParams};
use crate::capture::frame::RgbFrame;
use crate::capture::geometry::validate_rotate_deg;
use crate::capture::stream::StreamServer;
use crate::error::HardwareError;
use crate::hw::{DocCamera, MockDocCamera, NullDocCamera};
use crate::video::watcher::DeviceWatcher;

/// 软件几何状态（文档 §7）：镜像/旋转不进相机状态机。
/// `perspective_inv` 是前端 shader 用的同一个 H⁻¹（行主序 3×3，输出矩形→显示梯形），
/// 由前端经 `set_perspective_matrix` 下发；None = 未启用透视校正。
/// 存矩阵而非四角：GPU/CPU 共用同一份数值，避免两侧各自求解产生偏差。
/// `denoise_strength` 同理，与 GPU 预览共用同一档位，保证降噪后「预览 = 照片」。
#[derive(Debug, Default)]
pub struct GeometryState {
    mirror: AtomicBool,
    rotate_deg: AtomicU16,
    perspective_inv: RwLock<Option<[f64; 9]>>,
    denoise_strength: RwLock<f64>,
}

impl GeometryState {
    pub fn mirror(&self) -> bool {
        self.mirror.load(Ordering::SeqCst)
    }

    pub fn set_mirror(&self, flip: bool) {
        self.mirror.store(flip, Ordering::SeqCst);
    }

    pub fn rotate_deg(&self) -> u16 {
        self.rotate_deg.load(Ordering::SeqCst)
    }

    /// 校验后写入（0/90/180/270 之外拒绝）。
    pub fn set_rotate_deg(&self, deg: u16) -> Result<(), HardwareError> {
        validate_rotate_deg(deg)?;
        self.rotate_deg.store(deg, Ordering::SeqCst);
        Ok(())
    }

    /// 读取透视校正逆映射矩阵（None = 未启用）。
    pub fn perspective_inv(&self) -> Option<[f64; 9]> {
        *self
            .perspective_inv
            .read()
            .expect("geometry.perspective_inv 读锁中毒")
    }

    /// 写入透视校正逆映射矩阵。命令层负责校验数值有限性。
    pub fn set_perspective_inv(&self, m: Option<[f64; 9]>) {
        *self
            .perspective_inv
            .write()
            .expect("geometry.perspective_inv 写锁中毒") = m;
    }

    /// 读取降噪强度（0..1，0 = 关闭）。
    pub fn denoise_strength(&self) -> f64 {
        *self
            .denoise_strength
            .read()
            .expect("geometry.denoise_strength 读锁中毒")
    }

    /// 写入降噪强度。命令层负责把值钳制/校验到 0..1。
    pub fn set_denoise_strength(&self, s: f64) {
        *self
            .denoise_strength
            .write()
            .expect("geometry.denoise_strength 写锁中毒") = s;
    }
}

/// 预览管线状态。
#[derive(Debug, Default)]
pub struct PreviewState {
    pub engine: PreviewEngine,
    /// 引擎线程持续写入的最新帧（拍照/流服务取帧用）
    pub latest: Arc<Mutex<Option<RgbFrame>>>,
    pub source: VideoSource,
    /// text / fluency / photo / custom（启动默认参数不属于任何模式）
    pub mode: String,
    pub params: PreviewParams,
    pub snapshot_count: u64,
    /// 本地 MJPEG 流服务（零 IPC 路径，随预览启停）
    pub stream: StreamServer,
    /// 当前 UVC 视频设备路径（v4l2 ctrl 亮度/对比度/对焦联动用；非 UVC 源为 None）
    pub video_device: Option<String>,
}

pub struct AppState {
    pub camera: Mutex<Box<dyn DocCamera>>,
    /// 当前 backend 标识（"null" / "mock" / 未来 "seewo-SC13"）
    pub backend_name: String,
    pub capabilities: CapabilityMatrix,
    pub geometry: GeometryState,
    pub preview: Mutex<PreviewState>,
    /// 真机探测命中的希沃型号（seewo_detected() 的结果，None = 未检测到）
    pub detected_model: Mutex<Option<String>>,
    /// 相机热插拔监听（在 Tauri setup 里启动；cameras crate 版，§19 去 gst）
    pub camera_watcher: Mutex<Option<DeviceWatcher>>,
    /// video-engine（设计文档 v0.2 §8.3）：GStreamer 退役后的统一引擎
    pub video: crate::video::VideoEngine,
    /// 设备台账（v0.3 §4）：devices.d/*.toml 档案库 + 热加载 + 未知入册
    pub registry: Arc<crate::video::registry::DeviceRegistry>,
    /// 适配器注册表（v0.3 §4.6）：打分选后端，新协议零改 factory
    pub adapters: Arc<crate::video::adapters::AdapterRegistry>,
    /// 引擎配置（§15 video.toml 的内存态；落盘 M2）
    pub video_config: Mutex<crate::video::config::VideoConfig>,
}

impl AppState {
    pub fn new() -> Self {
        let mock = std::env::var("DRAFFTINK_MOCK_CAM").as_deref() == Ok("1");
        let (camera, backend_name): (Box<dyn DocCamera>, String) = if mock {
            log::info!("使用 MockDocCamera（DRAFFTINK_MOCK_CAM=1）");
            (Box::new(MockDocCamera::new()), "mock".into())
        } else if let Some(cam) = crate::hw::seewo_camera::detect_camera() {
            // seewo_detected()：真机希沃展台，控制通道走 hidapi（文档 §3 选型骨架落地）
            log::info!("探测到真机希沃展台，控制通道走 hidapi（视频仍走 UVC/gst）");
            (cam, "seewo".into())
        } else {
            log::info!("未探测到希沃 HID 设备，使用 NullDocCamera");
            (Box::new(NullDocCamera::new()), "null".into())
        };
        let state = Self {
            camera: Mutex::new(camera),
            backend_name,
            capabilities: CapabilityMatrix::embedded(),
            geometry: GeometryState::default(),
            preview: Mutex::new(PreviewState {
                mode: "custom".into(),
                ..Default::default()
            }),
            detected_model: Mutex::new(None),
            camera_watcher: Mutex::new(None),
            video: crate::video::VideoEngine::new(),
            registry: Arc::new(crate::video::registry::DeviceRegistry::new(
                crate::video::registry::DeviceRegistry::default_store(),
            )),
            adapters: Arc::new(crate::video::adapters::AdapterRegistry::with_builtins()),
            video_config: Mutex::new(crate::video::config::VideoConfig::default()),
        };
        // 启动即 open：null backend no-op 成功，保证"无硬件也能启动"
        if let Err(e) = state.camera.lock().unwrap().open() {
            log::warn!("camera open 失败（不阻断启动）: {e}");
        }
        state
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}
