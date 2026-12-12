//! `MockDocCamera`：记录调用、维护状态、返回假帧（文档 §3，单测与前端联调用）。

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};

use serde::Serialize;

use super::doc_camera::{CameraStatus, DocCamera, FocusMode, StreamHandle, validate_rotate_deg};
use crate::capture::VideoSource;
use crate::error::HardwareError;

/// 一次方法调用的记录（测试断言 + 前端 dev 面板展示）
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallRecord {
    pub seq: u64,
    pub method: &'static str,
    pub args: String,
}

/// 状态化 Mock：模拟一台"存在但内容是假的"展台。
#[derive(Debug, Default)]
pub struct MockDocCamera {
    calls: Mutex<Vec<CallRecord>>,
    seq: AtomicU64,
    light_on: AtomicBool,
    mirror: AtomicBool,
    rotate_deg: AtomicU16,
    snapshots: AtomicUsize,
}

impl MockDocCamera {
    pub fn new() -> Self {
        Self::default()
    }

    fn record(&self, method: &'static str, args: String) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        log::debug!("[mock backend] #{seq} {method}({args})");
        self.calls
            .lock()
            .unwrap()
            .push(CallRecord { seq, method, args });
    }

    // ---- 供测试与 dev IPC 读取的状态 ----

    pub fn light_on(&self) -> bool {
        self.light_on.load(Ordering::SeqCst)
    }

    pub fn mirror(&self) -> bool {
        self.mirror.load(Ordering::SeqCst)
    }

    pub fn rotate_deg(&self) -> u16 {
        self.rotate_deg.load(Ordering::SeqCst)
    }

    pub fn snapshot_count(&self) -> usize {
        self.snapshots.load(Ordering::SeqCst)
    }

    /// 调用记录（单测断言 + 未来 dev 诊断 IPC 用）
    #[allow(dead_code)]
    pub fn calls(&self) -> Vec<CallRecord> {
        self.calls.lock().unwrap().clone()
    }
}

impl DocCamera for MockDocCamera {
    fn open(&self) -> Result<(), HardwareError> {
        self.record("open", String::new());
        Ok(())
    }

    fn set_light(&self, on: bool) -> Result<(), HardwareError> {
        self.record("set_light", format!("on={on}"));
        self.light_on.store(on, Ordering::SeqCst);
        Ok(())
    }

    fn set_mirror(&self, flip: bool) -> Result<(), HardwareError> {
        self.record("set_mirror", format!("flip={flip}"));
        self.mirror.store(flip, Ordering::SeqCst);
        Ok(())
    }

    fn rotate(&self, deg: u16) -> Result<(), HardwareError> {
        // 先记录调用（含失败尝试，便于调试），再校验
        self.record("rotate", format!("deg={deg}"));
        validate_rotate_deg(deg)?;
        self.rotate_deg.store(deg, Ordering::SeqCst);
        Ok(())
    }

    fn focus_once(&self, mode: FocusMode) -> Result<(), HardwareError> {
        self.record("focus_once", format!("{mode:?}"));
        Ok(())
    }

    fn snapshot(&self) -> Result<Vec<u8>, HardwareError> {
        self.record("snapshot", String::new());
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        Ok(mock_ppm_frame())
    }

    fn video_stream(&self) -> Result<StreamHandle, HardwareError> {
        self.record("video_stream", String::new());
        Ok(StreamHandle {
            source: VideoSource::MockFrame,
            backend: "mock".into(),
        })
    }

    fn status(&self) -> CameraStatus {
        CameraStatus {
            backend: "mock".into(),
            light_on: Some(self.light_on()),
            mirror: Some(self.mirror()),
            rotate_deg: Some(self.rotate_deg()),
            snapshot_count: Some(self.snapshot_count() as u64),
        }
    }

    fn backend_name(&self) -> &'static str {
        "mock"
    }
}

/// 生成一张 8x8 彩条 PPM（P6）假帧：真实可解析，验证渲染/落盘链路时够用。
fn mock_ppm_frame() -> Vec<u8> {
    const W: usize = 8;
    const H: usize = 8;
    let palette: [[u8; 3]; 8] = [
        [255, 255, 255],
        [255, 255, 0],
        [0, 255, 255],
        [0, 255, 0],
        [255, 0, 255],
        [255, 0, 0],
        [0, 0, 255],
        [0, 0, 0],
    ];
    let mut data = Vec::with_capacity(64 + 15);
    data.extend_from_slice(format!("P6\n{W} {H}\n255\n").as_bytes());
    for y in 0..H {
        for x in 0..W {
            data.extend_from_slice(&palette[(x + y) % 8]);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_calls_in_order() {
        let cam = MockDocCamera::new();
        cam.open().unwrap();
        cam.set_light(true).unwrap();
        cam.rotate(90).unwrap();
        cam.snapshot().unwrap();

        let calls = cam.calls();
        let methods: Vec<_> = calls.iter().map(|c| c.method).collect();
        assert_eq!(methods, ["open", "set_light", "rotate", "snapshot"]);
        assert_eq!(calls[1].args, "on=true");
    }

    #[test]
    fn tracks_state_transitions() {
        let cam = MockDocCamera::new();
        assert!(!cam.light_on());
        cam.set_light(true).unwrap();
        assert!(cam.light_on());
        cam.rotate(180).unwrap();
        assert_eq!(cam.rotate_deg(), 180);
        cam.snapshot().unwrap();
        cam.snapshot().unwrap();
        assert_eq!(cam.snapshot_count(), 2);
    }

    #[test]
    fn rejects_invalid_rotate() {
        let cam = MockDocCamera::new();
        let err = cam.rotate(45).unwrap_err();
        assert_eq!(err.code(), "HW_BAD_ARGUMENT");
        // 失败调用同样留痕，且状态未被污染
        assert_eq!(cam.calls().last().unwrap().method, "rotate");
        assert_eq!(cam.rotate_deg(), 0);
    }

    #[test]
    fn snapshot_returns_parseable_ppm() {
        let cam = MockDocCamera::new();
        let frame = cam.snapshot().unwrap();
        let header = String::from_utf8_lossy(&frame[..11]).to_string();
        assert!(header.starts_with("P6\n8 8\n"), "got: {header}");
        assert!(frame.len() > 64);
    }
}
