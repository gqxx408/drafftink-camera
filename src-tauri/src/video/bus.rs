//! FrameBus（设计文档 §5 C2 / §10 / 附录 A）：只留最新一帧的帧交换点。
//!
//! - 覆盖式：新帧到达即丢弃旧帧，无界队列风险归零（§21 R7）
//! - generation 计数：发送线程据此跳过重复帧，拍照线程随时取最新

use std::sync::Mutex;

use super::types::Frame;

#[derive(Debug, Default)]
struct BusInner {
    frame: Option<Frame>,
    generation: u64,
}

#[derive(Debug, Default)]
pub struct FrameBus {
    inner: Mutex<BusInner>,
}

impl FrameBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// 覆盖式发布，返回发布后的 generation。
    pub fn publish(&self, frame: Frame) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        inner.generation += 1;
        inner.frame = Some(frame);
        inner.generation
    }

    /// 取最新帧（克隆）+ 其 generation；空则 None。
    pub fn latest(&self) -> Option<(u64, Frame)> {
        let inner = self.inner.lock().unwrap();
        inner
            .frame
            .as_ref()
            .map(|f| (inner.generation, f.clone()))
    }

    /// 当前 generation（发送线程快速判重）。
    pub fn generation(&self) -> u64 {
        self.inner.lock().unwrap().generation
    }

    /// 清空（停止引擎时调用，避免残留旧帧被拍照误用）。
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.frame = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::types::FramePayload;
    use std::time::Instant;

    fn rgba_frame(seq: u64, source_id: &str) -> Frame {
        Frame {
            seq,
            captured_at: Instant::now(),
            width: 2,
            height: 2,
            payload: FramePayload::Rgba(vec![0; 16]),
            source_id: source_id.into(),
        }
    }

    #[test]
    fn empty_bus_returns_none() {
        let bus = FrameBus::new();
        assert!(bus.latest().is_none());
        assert_eq!(bus.generation(), 0);
    }

    #[test]
    fn publish_overwrites_and_bumps_generation() {
        let bus = FrameBus::new();
        assert_eq!(bus.publish(rgba_frame(0, "a")), 1);
        assert_eq!(bus.publish(rgba_frame(1, "a")), 2);

        let (generation, frame) = bus.latest().unwrap();
        assert_eq!(generation, 2);
        assert_eq!(frame.seq, 1, "必须只留最新帧");
    }

    #[test]
    fn clear_empties_without_resetting_generation() {
        let bus = FrameBus::new();
        bus.publish(rgba_frame(0, "a"));
        bus.clear();
        assert!(bus.latest().is_none());
        assert_eq!(bus.generation(), 1, "generation 单调，发送线程判重安全");
    }
}
