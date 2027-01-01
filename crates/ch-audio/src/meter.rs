//! 手机用原始采集信号显示电平，Mac 用同一刻度判断播放帧是否安静。

use crate::Frame;

/// 返回帧内峰值在 −60 至 0 dBFS 区间的位置，范围为 0 至 1。
///
/// 对数刻度让轻声也能在电平表上看清。最小负样本和最大正样本都算满量程。
pub fn frame_level(frame: &Frame) -> f32 {
    let peak = frame
        .iter()
        .map(|sample| sample.saturating_abs())
        .max()
        .unwrap_or(0);
    if peak == 0 {
        return 0.0;
    }
    let db = 20.0 * (f32::from(peak) / f32::from(i16::MAX)).log10();
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// 跨帧平滑的输入电平表，每次采集单独计时。
#[derive(Default)]
pub struct InputMeter {
    frames: u64,
    quiet_frames: u64,
    level: f32,
    published_level: f32,
    published_at: u64,
}

impl InputMeter {
    /// 返回尚未接收样本、显示为零的电平表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 送入轻声处理前的一帧。需要刷新界面时返回电平，否则返回 None。
    ///
    /// 每 100 毫秒采样一次，快速上升、缓慢回落。稳定时每半秒更新一次，
    /// 连续安静半秒后只发布一次零，避免静音时反复刷新。
    pub fn push(&mut self, frame: &Frame) -> Option<f32> {
        let raw = frame_level(frame);
        self.frames += 1;
        self.quiet_frames = if raw <= 0.25 {
            self.quiet_frames + 1
        } else {
            0
        };
        if self.quiet_frames >= 50 {
            self.level = 0.0;
            if self.published_level == 0.0 {
                return None;
            }
        } else {
            if !self.frames.is_multiple_of(10) {
                return None;
            }
            let smoothing = if raw > self.level { 0.7 } else { 0.25 };
            self.level += (raw - self.level) * smoothing;
            if (self.level - self.published_level).abs() < 0.02
                && self.frames - self.published_at < 50
            {
                return None;
            }
        }
        self.published_at = self.frames;
        self.published_level = self.level;
        Some(self.level)
    }

    /// 停止采集时清空平滑与刷新记录，由调用方同时将界面归零。
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}
