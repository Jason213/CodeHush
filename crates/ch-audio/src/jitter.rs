//! 一轮说话的播放缓冲。到达间隔来自 Mac 单调时钟，采集间隔由手机帧序号推算。

use std::collections::VecDeque;
use std::time::Duration;

use crate::{FRAME_MILLIS, FRAME_SAMPLES, Frame};

const INITIAL_TARGET: usize = 10;
const MIN_TARGET: usize = 6;
const MAX_TARGET: usize = 16;
const CAPACITY: usize = 16;

/// 单轮音频的抖动缓冲。每次插入后应反复调用 [Self::pop]，直到返回 None。
///
/// 起播后把连续可播的帧交给输出环，由音频设备决定消费节奏。
/// 目标深度的后续变化供积压追赶使用，不会让已开始的播放重新等待。
pub struct JitterBuffer {
    frames: VecDeque<(u32, Frame)>,
    // 用更宽的整数保存期望序号，取出 u32::MAX 后本轮不会回绕到零。
    next_sequence: Option<u64>,
    last_sample: i16,
    target: usize,
    previous: Option<(u32, Duration)>,
    jitter: Duration,
    last_adaptation: Option<Duration>,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self {
            // 超出容量时先插入再淘汰最旧的一帧。
            frames: VecDeque::with_capacity(CAPACITY + 1),
            next_sequence: None,
            last_sample: 0,
            target: INITIAL_TARGET,
            previous: None,
            jitter: Duration::ZERO,
            last_adaptation: None,
        }
    }
}

impl JitterBuffer {
    /// 返回初始目标为 10 帧的空缓冲，首帧到达时开始计时。
    pub fn new() -> Self {
        Self::default()
    }

    /// 按本轮序号插入一帧，arrival 是同一单调时钟相对任意固定起点的读数。
    /// 已播放的迟帧和重复帧不参与抖动估计。积压时只保留序号最大的 16 帧。
    pub fn insert(&mut self, sequence: u32, frame: Frame, arrival: Duration) {
        if self
            .next_sequence
            .is_some_and(|next| u64::from(sequence) < next)
        {
            return;
        }
        let Err(index) = self.frames.binary_search_by_key(&sequence, |&(seq, _)| seq) else {
            return;
        };
        self.frames.insert(index, (sequence, frame));
        if self.frames.len() > CAPACITY {
            self.frames.pop_front();
        }

        if let Some((prev_sequence, prev_arrival)) = self.previous
            && sequence >= prev_sequence
            && arrival >= prev_arrival
        {
            let captured =
                Duration::from_millis(u64::from(sequence - prev_sequence) * FRAME_MILLIS);
            let deviation = (arrival - prev_arrival).abs_diff(captured);
            // 每次向新偏差移动八分之一，保留纳秒整数除法的舍入方向。
            if deviation >= self.jitter {
                self.jitter += (deviation - self.jitter) / 8;
            } else {
                self.jitter -= (self.jitter - deviation) / 8;
            }
        }
        self.previous = Some((sequence, arrival));
        let last = self.last_adaptation.get_or_insert(arrival);
        if arrival < *last {
            *last = arrival;
        } else if arrival - *last >= Duration::from_secs(1) {
            if self.jitter >= Duration::from_millis(5) {
                self.target = (self.target + 1).min(MAX_TARGET);
            } else if self.jitter <= Duration::from_millis(1) {
                self.target = (self.target - 1).max(MIN_TARGET);
            }
            *last = arrival;
        }
    }

    /// 取下一帧或一帧淡出补偿。尚未攒够起播帧数或没有后续帧时返回 None。
    ///
    /// 有序通道上一个后继帧就能确认缺口。短缺口只从上一帧末样本淡出一次，
    /// 缺失至少 16 帧时直接跟上新的音频，避免用静音重新填回丢弃的积压。
    pub fn pop(&mut self) -> Option<Frame> {
        if self.next_sequence.is_none() && self.frames.len() < self.target {
            return None;
        }
        let first = u64::from(self.frames.front()?.0);
        if let Some(next) = self.next_sequence {
            let missing = first - next;
            if missing > 0 && missing < CAPACITY as u64 {
                self.next_sequence = Some(first);
                // 补偿帧的末样本为零，连续缺口不能重复播放之前的末样本。
                let last = i32::from(std::mem::take(&mut self.last_sample));
                let end = (FRAME_SAMPLES - 1) as i32;
                return Some(std::array::from_fn(|i| {
                    (last * (end - i as i32) / end) as i16
                }));
            }
        }
        let (_, frame) = self.frames.pop_front()?;
        self.next_sequence = Some(first + 1);
        self.last_sample = frame[FRAME_SAMPLES - 1];
        Some(frame)
    }

    /// 跳过起播等待，按序交出所有剩余帧和必要的淡出补偿，再回到初始状态。
    /// 即使整句只有一帧，也会在这里返回。
    pub fn finish(&mut self) -> Vec<Frame> {
        if self.next_sequence.is_none() {
            self.next_sequence = self.frames.front().map(|&(seq, _)| u64::from(seq));
        }
        let mut frames = Vec::with_capacity(self.frames.len());
        while let Some(frame) = self.pop() {
            frames.push(frame);
        }
        self.reset();
        frames
    }

    /// 返回尚未交给输出的真实帧数，不含未来可能产生的补偿帧。
    pub fn buffered_frames(&self) -> usize {
        self.frames.len()
    }

    /// 返回当前目标深度，范围为 6 至 16 帧。
    pub fn target_frames(&self) -> usize {
        self.target
    }

    /// 丢弃本轮音频、末样本与计时历史，下一轮可以从序号零开始。
    pub fn reset(&mut self) {
        self.frames.clear();
        self.next_sequence = None;
        self.last_sample = 0;
        self.target = INITIAL_TARGET;
        self.previous = None;
        self.jitter = Duration::ZERO;
        self.last_adaptation = None;
    }
}
