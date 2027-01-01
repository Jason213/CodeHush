//! 手机与 Mac 共用的音频处理逻辑。调用方负责采集、传输和设备播放。

#![forbid(unsafe_code)]

pub mod dsp;
pub mod jitter;
pub mod meter;
pub mod playout;

/// 单声道 PCM 的采样率，单位为赫兹。
pub const SAMPLE_RATE: u32 = 48_000;
/// 每帧的单声道样本数，与音频线上格式一致。
pub const FRAME_SAMPLES: usize = 480;
/// 每帧覆盖的采集时长，单位为毫秒。
pub const FRAME_MILLIS: u64 = 10;
/// 48 kHz 单声道的 10 毫秒有符号 PCM。定长数组保证处理过程中帧长不变。
pub type Frame = [i16; FRAME_SAMPLES];
