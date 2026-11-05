//! 视频源抽象（文档 §3）：无硬件也能验证整条渲染链路。

use serde::{Deserialize, Serialize};

/// 视频来源。无硬件默认 `TestPattern` 彩条。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VideoSource {
    /// 真实 UVC 设备（真展台或普通摄像头）
    Uvc { device: String },
    /// 彩条测试图——无硬件默认
    #[default]
    TestPattern,
    /// 用试卷图片当课件
    Image { path: String },
    /// 噪点 + 时间戳，验证渲染链路
    MockFrame,
}
