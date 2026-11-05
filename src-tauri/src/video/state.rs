//! 引擎状态机 + 重连策略（设计文档 §14 / §9.4.2）。
//!
//! M1 落地：Idle / Running / Reconnecting / Gray / NoDevice +
//! 指数退避（1/2/4/8 s，上限 30 s）。
//! Discovering / WifiConnecting / Probing 由 M2 的五通道驱动。

use serde::{Deserialize, Serialize};

/// 引擎状态（§14 状态图全量定义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineState {
    Idle,
    Discovering,
    WifiConnecting,
    Probing,
    Running,
    Reconnecting,
    Gray,
    NoDevice,
}

/// 指数退避：1/2/4/8/16 s，封顶 30 s（§9.4.2 "指数退避重连 1/2/4/8 s（上限 30 s）"）。
#[derive(Debug)]
pub struct Backoff {
    attempt: u32,
}

impl Backoff {
    pub fn new() -> Self {
        Self { attempt: 0 }
    }

    /// 下一次重连等待（毫秒），单调递增，封顶 30_000。
    pub fn next_delay(&mut self) -> u64 {
        self.attempt = self.attempt.saturating_add(1);
        let shift = (self.attempt - 1).min(5);
        (1000u64 << shift).min(30_000)
    }

    /// 重连成功后复位。
    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_sequence_is_exponential_capped_30s() {
        let mut b = Backoff::new();
        let seq: Vec<u64> = (0..7).map(|_| b.next_delay()).collect();
        assert_eq!(seq, vec![1000, 2000, 4000, 8000, 16_000, 30_000, 30_000]);
    }

    #[test]
    fn backoff_reset_restarts_sequence() {
        let mut b = Backoff::new();
        b.next_delay();
        b.next_delay();
        b.reset();
        assert_eq!(b.next_delay(), 1000);
        assert_eq!(b.attempt(), 1);
    }

    #[test]
    fn engine_state_serializes_snake_case() {
        let s = serde_json::to_string(&EngineState::WifiConnecting).unwrap();
        assert_eq!(s, r#""wifi_connecting""#);
    }
}
