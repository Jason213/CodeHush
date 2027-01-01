//! Mac 播放端的积压追赶与尾音保护。时长按单声道计，复制为双声道不会改变待播时长。

use std::time::Duration;

use crate::meter::frame_level;
use crate::{FRAME_MILLIS, Frame, SAMPLE_RATE};

/// 取最近 150 个非零电平估计噪声底，窗口填满前不把非零帧当成背景音。
const FLOOR_WINDOW: usize = 150;

/// 在安静片段中追赶播放积压。每条音频流使用独立的噪声底和丢帧记录。
pub struct BacklogTrimmer {
    levels: [f32; FLOOR_WINDOW],
    next: usize,
    filled: bool,
    dropped_previous: bool,
}

impl Default for BacklogTrimmer {
    fn default() -> Self {
        Self {
            levels: [0.0; FLOOR_WINDOW],
            next: 0,
            filled: false,
            dropped_previous: false,
        }
    }
}

impl BacklogTrimmer {
    /// 返回尚未记录背景音的追赶器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 按写入当前帧前的待播毫秒数和抖动缓冲目标帧数，返回是否应丢掉这一帧。
    ///
    /// 只追赶超过目标 40 毫秒的积压，连续两帧最多丢一帧。
    /// 静音不参与噪声底估计，否则缺帧补偿会把噪声底拉到零。
    pub fn should_drop(
        &mut self,
        frame: &Frame,
        pending_millis: u64,
        target_frames: usize,
    ) -> bool {
        let level = frame_level(frame);
        if level > 0.0 {
            self.levels[self.next] = level;
            self.next = (self.next + 1) % FLOOR_WINDOW;
            self.filled |= self.next == 0;
        }
        let limit = target_frames as u64 * FRAME_MILLIS + 40;
        // 电平刻度上的 0.1 相当于高出噪声底 6 dB。
        let quiet = level == 0.0
            || (self.filled && level <= self.levels.iter().copied().fold(1.0, f32::min) + 0.1);
        self.dropped_previous = pending_millis > limit && quiet && !self.dropped_previous;
        self.dropped_previous
    }

    /// 新会话开始时丢弃上一条流的噪声底和连续丢帧记录。
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// 将抖动缓冲中的帧和输出环中未读的单声道样本合计为待播时长，舍去不足一毫秒的部分。
pub fn pending_millis(jitter_frames: usize, unread_samples: usize) -> u64 {
    jitter_frames as u64 * FRAME_MILLIS + unread_samples as u64 / u64::from(SAMPLE_RATE / 1_000)
}

/// 根据待播毫秒数和距上一帧到达的时长，返回发出结束键前的等待时长。
///
/// 尚未收到帧时传 None。最近 200 毫秒内有帧或仍有积压时，
/// 为驱动和听写应用再留 300 毫秒，总等待不超过 1.5 秒。否则返回 None，表示立即发键。
pub fn end_key_delay(pending_millis: u64, since_last_frame: Option<Duration>) -> Option<Duration> {
    let recent = since_last_frame.is_some_and(|age| age <= Duration::from_millis(200));
    (pending_millis > 0 || recent).then(|| Duration::from_millis(pending_millis.min(1_200) + 300))
}
