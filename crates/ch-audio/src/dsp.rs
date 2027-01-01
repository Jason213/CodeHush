//! 手机端轻声增强。滤波、噪声估计和增益包络都跨帧延续，整条处理链使用单精度。

use crate::{FRAME_SAMPLES, Frame, SAMPLE_RATE};
use std::f32::consts::TAU;

#[cfg(test)]
mod tests;

/// 数字静音需要有限的对数电平，避免后续增益计算出现无穷值。
const POWER_FLOOR: f32 = 1e-12;
const MIN_NOISE_DB: f32 = -58.5;

/// 声音处理预设。固定参数与旧轻码一致，默认使用自动增益。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Preset {
    /// 原声，保留输入的每个样本。
    Raw,
    /// 轻柔，最多补偿 12 dB。
    Gentle,
    /// 标准，最多补偿 18 dB。
    Standard,
    /// 强力，最多补偿 24 dB。
    Strong,
    /// 自动，跳过向下扩展，按每帧电平调节补偿增益。
    #[default]
    Automatic,
}

struct Parameters {
    high_pass_hz: f32,
    expander_ratio: f32,
    compressor_threshold_db: f32,
    compressor_ratio: f32,
    max_makeup_db: f32,
    limiter_ceiling_db: f32,
}

impl Preset {
    /// 返回该预设的滤波频率、扩展与压缩参数、补偿增益上限和限幅上限。
    fn parameters(self) -> Parameters {
        let [
            high_pass_hz,
            expander_ratio,
            compressor_threshold_db,
            compressor_ratio,
            max_makeup_db,
            limiter_ceiling_db,
        ] = match self {
            Self::Raw => [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
            Self::Gentle => [70.0, 1.25, -26.0, 2.0, 12.0, -1.0],
            Self::Standard => [80.0, 1.5, -30.0, 3.0, 18.0, -1.0],
            Self::Strong => [100.0, 2.0, -34.0, 4.0, 24.0, -1.0],
            Self::Automatic => [80.0, 1.0, -30.0, 3.0, 42.0, -1.0],
        };
        Parameters {
            high_pass_hz,
            expander_ratio,
            compressor_threshold_db,
            compressor_ratio,
            max_makeup_db,
            limiter_ceiling_db,
        }
    }
}

/// 将分贝增益转成用于乘以样本幅度的线性系数。
fn linear_gain(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// 将归一化的均方功率换成分贝，输入由各级包络保证不低于功率下限。
fn power_db(power: f32) -> f32 {
    10.0 * power.log10()
}

/// 用旧值的权重平滑到目标值，保留原处理链的浮点运算顺序。
fn smooth(previous: f32, target: f32, coefficient: f32) -> f32 {
    coefficient * previous + (1.0 - coefficient) * target
}

/// 一路单声道的轻声处理器。每条采集流独立持有包络和固定大小的工作区。
pub struct QuietVoice {
    preset: Preset,
    parameters: Parameters,
    high_pass: f32,
    rms: f32,
    noise_rise: f32,
    noise_fall: f32,
    attack: f32,
    expansion_release: f32,
    compressor_envelope: f32,
    compressor_release: f32,
    gain_increase: f32,
    gain_reduction: f32,
    min_noise_power: f32,
    makeup_gain: f32,
    knee: f32,
    soft_ceiling: f32,

    previous_input: f32,
    previous_filtered: f32,
    rms_power: f32,
    noise_power: f32,
    expansion_gain: f32,
    compressor_power: f32,
    compressor_gain: f32,
    automatic_gain: f32,
    scratch: [f32; FRAME_SAMPLES],
}

impl QuietVoice {
    /// 按指定预设建立处理器，噪声底从 −58.5 dB 起算，自动补偿从 36 dB 起算。
    pub fn new(preset: Preset) -> Self {
        let parameters = preset.parameters();
        let rate = SAMPLE_RATE as f32;
        let coefficient = |seconds: f32| (-1.0 / (seconds * rate)).exp();
        let frame_seconds = FRAME_SAMPLES as f32 / rate;
        let min_noise_power = 10.0_f32.powf(MIN_NOISE_DB / 10.0);
        let ceiling = linear_gain(parameters.limiter_ceiling_db);
        Self {
            preset,
            high_pass: (-TAU * parameters.high_pass_hz / rate).exp(),
            rms: coefficient(0.020),
            noise_rise: coefficient(2.0),
            noise_fall: coefficient(0.100),
            attack: coefficient(0.005),
            expansion_release: coefficient(0.080),
            compressor_envelope: coefficient(0.050),
            compressor_release: coefficient(0.100),
            gain_increase: (-frame_seconds / 0.020).exp(),
            gain_reduction: (-frame_seconds / 0.005).exp(),
            min_noise_power,
            makeup_gain: linear_gain(parameters.max_makeup_db),
            knee: ceiling * 0.85,
            soft_ceiling: ceiling * 0.98,
            parameters,
            previous_input: 0.0,
            previous_filtered: 0.0,
            rms_power: min_noise_power,
            noise_power: min_noise_power,
            expansion_gain: 1.0,
            compressor_power: POWER_FLOOR,
            compressor_gain: 1.0,
            automatic_gain: linear_gain(36.0),
            scratch: [0.0; FRAME_SAMPLES],
        }
    }

    /// 返回当前的声音处理预设。
    pub fn preset(&self) -> Preset {
        self.preset
    }

    /// 应用指定预设并清除滤波和增益历史，重复选择同一预设也会重建状态。
    pub fn set_preset(&mut self, preset: Preset) {
        *self = Self::new(preset);
    }

    /// 原地处理一帧采集信号。按采集顺序连续调用，避免打断跨帧包络。
    /// 原声直接返回，其他预设复用同一块工作区，不在处理时分配内存。
    pub fn process(&mut self, frame: &mut Frame) {
        if self.preset == Preset::Raw {
            return;
        }
        let p = &self.parameters;
        for (&sample, out) in frame.iter().zip(&mut self.scratch) {
            let input = f32::from(sample) / 32_768.0;
            let filtered = self.high_pass * (self.previous_filtered + input - self.previous_input);
            self.previous_input = input;
            self.previous_filtered = filtered;

            // 自动模式需要保留很轻的声音，跳过固定预设的向下扩展。
            let mut expanded = filtered;
            if self.preset != Preset::Automatic {
                self.rms_power =
                    smooth(self.rms_power, filtered * filtered, self.rms).max(POWER_FLOOR);
                let level = power_db(self.rms_power);
                // 静音和语音都不应抬高背景噪声估计。
                if (-90.0..=-50.0).contains(&level) {
                    let coefficient = if self.rms_power > self.noise_power {
                        self.noise_rise
                    } else {
                        self.noise_fall
                    };
                    self.noise_power = smooth(self.noise_power, self.rms_power, coefficient)
                        .max(self.min_noise_power);
                }
                let threshold = power_db(self.noise_power) + 6.0;
                let target = if level < threshold {
                    linear_gain((threshold - level) * (1.0 - p.expander_ratio))
                } else {
                    1.0
                };
                let coefficient = if target < self.expansion_gain {
                    self.attack
                } else {
                    self.expansion_release
                };
                self.expansion_gain = smooth(self.expansion_gain, target, coefficient);
                expanded *= self.expansion_gain;
            }

            // 取扩展后的功率包络，避免逐样本压缩给稳态单音带来谐波。
            self.compressor_power = smooth(
                self.compressor_power,
                expanded * expanded,
                self.compressor_envelope,
            )
            .max(POWER_FLOOR);
            let level = power_db(self.compressor_power);
            let threshold = p.compressor_threshold_db;
            let target = if level > threshold {
                let compressed = threshold + (level - threshold) / p.compressor_ratio;
                linear_gain(compressed - level)
            } else {
                1.0
            };
            let coefficient = if target < self.compressor_gain {
                self.attack
            } else {
                self.compressor_release
            };
            self.compressor_gain = smooth(self.compressor_gain, target, coefficient);
            *out = expanded * self.compressor_gain;
        }

        // 自动增益按压缩后整帧的均方功率调整，减小增益比增大更快。
        let gain = if self.preset == Preset::Automatic {
            let power = self.scratch.iter().map(|x| x * x).sum::<f32>() / FRAME_SAMPLES as f32;
            let target_db = (-16.0 - power_db(power.max(POWER_FLOOR))).clamp(30.0, p.max_makeup_db);
            let target = linear_gain(target_db);
            let coefficient = if target < self.automatic_gain {
                self.gain_reduction
            } else {
                self.gain_increase
            };
            self.automatic_gain = smooth(self.automatic_gain, target, coefficient);
            self.automatic_gain
        } else {
            self.makeup_gain
        };

        // 在上限的 85% 处开始平滑转折，渐近至 98%，最后才量化回整数样本。
        let width = self.soft_ceiling - self.knee;
        for (output, &sample) in frame.iter_mut().zip(&self.scratch) {
            let value = sample * gain;
            let excess = value.abs() - self.knee;
            let limited = if excess > 0.0 {
                let curved = self.knee + width * (1.0 - (-excess / width).exp());
                curved.min(self.soft_ceiling).copysign(value)
            } else {
                value
            };
            *output = (limited * 32_768.0).round() as i16;
        }
    }
}
