//! 预览引擎：独立线程 产帧 -> PNG 编码 -> sink 回调（Tauri 事件 / 测试收集器）。
//!
//! 双通道帧供给（Phase 3）：
//! - [`FrameFeed::Generator`]：合成源（TestPattern/MockFrame/Image），引擎按 fps 主动拉
//! - [`FrameFeed::Live`]：实时源（GStreamer UVC appsink），推模式经 mpsc 汇入，
//!   引擎 `recv_timeout` 驱动，天然对齐相机帧率
//!
//! 两条通道最终走同一段"latest 槽位 + 编码 + 推送"处理代码，前端渲染路径零改动。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::frame::{FrameGenerator, RgbFrame};
use crate::error::HardwareError;

/// 推送给前端的单帧事件载荷（data URL 由前端拼装）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameEvent {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub mime: &'static str,
    pub data_b64: String,
    pub ts_ms: u64,
}

/// RGB -> PNG -> base64（预览帧统一编码路径）。
pub fn encode_frame_event(frame: &RgbFrame) -> Result<FrameEvent, HardwareError> {
    let png = encode_png(frame)?;
    use base64::Engine as _;
    Ok(FrameEvent {
        seq: frame.seq,
        width: frame.width,
        height: frame.height,
        mime: "image/png",
        data_b64: base64::engine::general_purpose::STANDARD.encode(&png),
        ts_ms: frame.ts_ms,
    })
}

/// RGB888 -> PNG 字节（预览与快照共用）。
pub fn encode_png(frame: &RgbFrame) -> Result<Vec<u8>, HardwareError> {
    use image::{ExtendedColorType, ImageEncoder};
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(std::io::Cursor::new(&mut png))
        .write_image(
            &frame.data,
            frame.width,
            frame.height,
            ExtendedColorType::Rgb8,
        )
        .map_err(|e| HardwareError::Io(format!("PNG 编码失败: {e}")))?;
    Ok(png)
}

/// 预览参数（默认值用于无模式启动；切模式后来自能力矩阵 resolution_profiles）
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewParams {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Default for PreviewParams {
    fn default() -> Self {
        Self {
            width: 640,
            height: 480,
            fps: 15,
        }
    }
}

/// 实时源拉帧错误：`TimeOut` = 暂无帧（引擎检查停止标志后继续），`Failed` = 源故障。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    TimeOut,
    Failed(String),
}

/// 实时帧源抽象（GStreamer appsink / 未来 PipeWire、MF 等都实现此 trait）。
/// `next_frame` 阻塞至多 `timeout`；引擎线程里被独占调用。
pub trait LiveFeed: Send + 'static {
    fn next_frame(&mut self, timeout: Duration) -> Result<RgbFrame, FeedError>;
}

/// 帧供给：合成（拉）或实时（推）。
pub enum FrameFeed {
    Generator(FrameGenerator),
    Live(Box<dyn LiveFeed>),
}

/// 帧回调：引擎线程逐帧调用。Tauri 场景是 emit，测试场景是收集器。
pub type FrameSink = Arc<dyn Fn(FrameEvent) + Send + Sync>;

/// 预览引擎：单实例，重启 = stop + start。
#[derive(Debug, Default)]
pub struct PreviewEngine {
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
}

impl PreviewEngine {
    pub fn is_running(&self) -> bool {
        self.stop
            .as_ref()
            .map(|s| !s.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    /// 启动预览循环。已运行则先停旧线程（重启语义，模式切换复用）。
    pub fn start(
        &mut self,
        mut feed: FrameFeed,
        params: PreviewParams,
        sink: FrameSink,
        latest: Arc<Mutex<Option<RgbFrame>>>,
    ) -> Result<(), HardwareError> {
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let period = Duration::from_millis((1000 / params.fps.max(1)) as u64);
        let thread = std::thread::Builder::new()
            .name("preview-engine".into())
            .spawn(move || {
                let t0 = Instant::now();
                let mut seq: u64 = 0;
                while !stop_flag.load(Ordering::Relaxed) {
                    let frame = match &mut feed {
                        FrameFeed::Generator(g) => {
                            let f = g.generate(seq, t0.elapsed().as_millis() as u64);
                            // 合成源按 fps 节流；实时源由 recv_timeout 天然节流
                            std::thread::sleep(period);
                            f
                        }
                        FrameFeed::Live(l) => match l.next_frame(period) {
                            Ok(f) => Ok(f),
                            Err(FeedError::TimeOut) => continue,
                            Err(FeedError::Failed(e)) => {
                                log::error!("[preview] 实时源故障，停止引擎：{e}");
                                break;
                            }
                        },
                    };
                    match frame.and_then(|mut f| {
                        // 引擎统一编号：合成源自带相同 seq，实时源以引擎序号为准
                        f.seq = seq;
                        f.ts_ms = t0.elapsed().as_millis() as u64;
                        if let Ok(mut slot) = latest.lock() {
                            *slot = Some(f.clone());
                        }
                        encode_frame_event(&f)
                    }) {
                        Ok(ev) => sink(ev),
                        Err(e) => log::warn!("[preview] 帧处理失败: {e}"),
                    }
                    seq += 1;
                }
                log::info!("[preview] 引擎线程退出（共 {seq} 帧）");
                // feed 在此 drop：GstUvcFeed 的 Drop 会把管线切回 Null
                drop(feed);
            })
            .map_err(|e| HardwareError::Io(format!("预览线程启动失败: {e}")))?;
        self.stop = Some(stop);
        self.thread = Some(thread);
        log::info!(
            "[preview] 启动 {}x{}@{}fps",
            params.width,
            params.height,
            params.fps
        );
        Ok(())
    }

    /// 停止并回收线程（幂等）。
    pub fn stop(&mut self) {
        if let Some(flag) = self.stop.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for PreviewEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::frame::FrameSource;
    use std::sync::mpsc;

    fn test_params() -> PreviewParams {
        PreviewParams {
            width: 16,
            height: 12,
            fps: 60,
        }
    }

    #[test]
    fn png_event_has_magic() {
        let frame = RgbFrame::new(4, 4, vec![128; 48], 1, 2).unwrap();
        let ev = encode_frame_event(&frame).unwrap();
        assert_eq!(ev.mime, "image/png");
        assert_eq!((ev.width, ev.height), (4, 4));
        use base64::Engine as _;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(&ev.data_b64)
            .unwrap();
        assert!(
            raw.starts_with(&[0x89, b'P', b'N', b'G']),
            "必须是 PNG 魔数"
        );
    }

    #[test]
    fn generator_feed_emits_and_stops() {
        let generator = FrameGenerator::new(FrameSource::TestPattern, 16, 12).unwrap();
        let mut engine = PreviewEngine::default();
        let seen: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_sink = seen.clone();
        let sink: FrameSink = Arc::new(move |ev| seen_sink.lock().unwrap().push(ev.seq));
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(None));
        engine
            .start(
                FrameFeed::Generator(generator),
                test_params(),
                sink,
                latest.clone(),
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(120));
        engine.stop();
        let got = seen.lock().unwrap().len();
        assert!(got >= 2, "120ms@60fps 应至少产出 2 帧，实际 {got}");
        assert!(!engine.is_running());
        // 停止后帧数不再增长
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(seen.lock().unwrap().len(), got, "stop 后不应再产帧");
        // 最新帧槽位已填充
        assert!(latest.lock().unwrap().is_some());
    }

    #[test]
    fn engine_restart_is_idempotent() {
        let mut engine = PreviewEngine::default();
        let sink: FrameSink = Arc::new(|_| {});
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(None));
        for _ in 0..3 {
            let generator = FrameGenerator::new(FrameSource::MockFrame, 8, 8).unwrap();
            engine
                .start(
                    FrameFeed::Generator(generator),
                    PreviewParams {
                        width: 8,
                        height: 8,
                        fps: 30,
                    },
                    sink.clone(),
                    latest.clone(),
                )
                .unwrap();
            std::thread::sleep(Duration::from_millis(30));
        }
        engine.stop();
        assert!(!engine.is_running());
    }

    #[test]
    fn stop_without_start_is_noop() {
        let mut engine = PreviewEngine::default();
        engine.stop();
        assert!(!engine.is_running());
    }

    /// mpsc 假实时源：验证 Live 通道"推送 -> 引擎 -> sink"整条链路（不依赖 GStreamer）。
    struct ChanFeed(mpsc::Receiver<RgbFrame>);

    impl LiveFeed for ChanFeed {
        fn next_frame(&mut self, timeout: Duration) -> Result<RgbFrame, FeedError> {
            self.0.recv_timeout(timeout).map_err(|_| FeedError::TimeOut)
        }
    }

    #[test]
    fn live_feed_pumps_real_frames() {
        let (tx, rx) = mpsc::channel::<RgbFrame>();
        let mut engine = PreviewEngine::default();
        let seen: Arc<Mutex<Vec<(u32, u32)>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_sink = seen.clone();
        let sink: FrameSink = Arc::new(move |ev| {
            seen_sink.lock().unwrap().push((ev.width, ev.height));
        });
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(None));
        engine
            .start(
                FrameFeed::Live(Box::new(ChanFeed(rx))),
                test_params(),
                sink,
                latest,
            )
            .unwrap();
        // 模拟相机：不同分辨率的帧混发
        for (w, h) in [(64u32, 48u32), (32, 24), (16, 12)] {
            tx.send(RgbFrame::new(w, h, vec![9; (w * h * 3) as usize], 0, 0).unwrap())
                .unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(100));
        engine.stop();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![(64, 48), (32, 24), (16, 12)],
            "实时帧必须按序透传到 sink"
        );
    }

    #[test]
    fn live_feed_failure_stops_engine() {
        struct DeadFeed;
        impl LiveFeed for DeadFeed {
            fn next_frame(&mut self, _timeout: Duration) -> Result<RgbFrame, FeedError> {
                Err(FeedError::Failed("设备拔出".into()))
            }
        }
        let mut engine = PreviewEngine::default();
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(None));
        engine
            .start(
                FrameFeed::Live(Box::new(DeadFeed)),
                test_params(),
                Arc::new(|_| {}),
                latest,
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(80));
        engine.stop();
        assert!(!engine.is_running(), "实时源故障应终止引擎");
    }
}
