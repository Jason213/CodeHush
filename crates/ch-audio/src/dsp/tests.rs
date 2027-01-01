//! 对照 QuietVoiceProcessorTests。信号与测量用双精度，处理链保持单精度。

use super::{Preset, QuietVoice};
use crate::{FRAME_SAMPLES, Frame, SAMPLE_RATE};
use std::f64::consts::{SQRT_2, TAU};

/// 生成指定序号和均方根电平(dBFS)的 300 Hz 单音，保持跨帧相位连续。
fn sine(sequence: usize, db: f64) -> Frame {
    let peak = (10.0_f64.powf(db / 20.0) * SQRT_2).min(1.0);
    std::array::from_fn(|offset| {
        let sample = sequence * FRAME_SAMPLES + offset;
        let phase = TAU * 300.0 * sample as f64 / f64::from(SAMPLE_RATE);
        (phase.sin() * peak * f64::from(i16::MAX)).round() as i16
    })
}

/// 沿用原测试的固定种子，按整段均方根标定到 −60 dBFS，返回指定帧数的噪声。
fn noise(count: usize) -> Vec<Frame> {
    let mut state = 0x4d59_5df4_d0f3_3173_u64;
    let samples: Vec<_> = (0..count * FRAME_SAMPLES)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 32) as f64 / f64::from(u32::MAX) * 2.0 - 1.0
        })
        .collect();
    let rms = (samples.iter().map(|x| x * x).sum::<f64>() / samples.len() as f64).sqrt();
    let scale = 0.001 / rms;
    samples
        .as_chunks::<FRAME_SAMPLES>()
        .0
        .iter()
        .map(|chunk| {
            std::array::from_fn(|i| (chunk[i] * scale * f64::from(i16::MAX)).round() as i16)
        })
        .collect()
}

/// 返回样本的均方根电平(dBFS)，数字静音为负无穷。
fn rms_db(samples: &[i16]) -> f64 {
    let power = samples
        .iter()
        .map(|&sample| (f64::from(sample) / 32_768.0).powi(2))
        .sum::<f64>();
    10.0 * (power / samples.len() as f64).log10()
}

/// 返回相对于满量程的峰值，先转浮点以覆盖最小负数。
fn peak(samples: &[i16]) -> f64 {
    samples
        .iter()
        .map(|&sample| f64::from(sample).abs() / 32_768.0)
        .fold(0.0, f64::max)
}

/// 以指定预设处理 240 帧单音，返回从指定帧开始的稳定段样本。
fn steady_tone(preset: Preset, db: f64, start: usize) -> Vec<i16> {
    let mut processor = QuietVoice::new(preset);
    let mut samples = Vec::new();
    for sequence in 0..240 {
        let mut frame = sine(sequence, db);
        processor.process(&mut frame);
        if sequence >= start {
            samples.extend_from_slice(&frame);
        }
    }
    samples
}

#[test]
fn presets_have_fixed_parameters_and_default_to_automatic() {
    assert_eq!(Preset::default(), Preset::Automatic);
    for (preset, expected) in [
        (Preset::Raw, [0.0, 1.0, 0.0, 1.0, 0.0, 0.0]),
        (Preset::Gentle, [70.0, 1.25, -26.0, 2.0, 12.0, -1.0]),
        (Preset::Standard, [80.0, 1.5, -30.0, 3.0, 18.0, -1.0]),
        (Preset::Strong, [100.0, 2.0, -34.0, 4.0, 24.0, -1.0]),
        (Preset::Automatic, [80.0, 1.0, -30.0, 3.0, 42.0, -1.0]),
    ] {
        let p = preset.parameters();
        assert_eq!(
            [
                p.high_pass_hz,
                p.expander_ratio,
                p.compressor_threshold_db,
                p.compressor_ratio,
                p.max_makeup_db,
                p.limiter_ceiling_db
            ],
            expected
        );
    }
}

#[test]
fn raw_preserves_every_bit() {
    let pattern = [i16::MIN, i16::MAX, 0, -1, 1, -12_345, 12_345, -32_000];
    let input = std::array::from_fn(|i| pattern[i % pattern.len()]);
    let mut output = input;
    QuietVoice::new(Preset::Raw).process(&mut output);
    assert_eq!(output, input);
}

#[test]
fn switching_presets_does_not_carry_over_envelopes() {
    let mut processor = QuietVoice::new(Preset::Strong);
    for preset in [
        Preset::Standard,
        Preset::Automatic,
        Preset::Automatic,
        Preset::Raw,
    ] {
        processor.process(&mut sine(0, -3.0));
        processor.set_preset(preset);
        assert_eq!(processor.preset(), preset);
        let mut actual = sine(1, -52.0);
        let mut expected = actual;
        processor.process(&mut actual);
        QuietVoice::new(preset).process(&mut expected);
        assert_eq!(actual, expected);
    }
}

#[test]
fn standard_limits_alternating_full_scale_samples() {
    let mut frame = std::array::from_fn(|i| if i % 2 == 0 { i16::MIN } else { i16::MAX });
    QuietVoice::new(Preset::Standard).process(&mut frame);
    assert!(peak(&frame) <= 10.0_f64.powf(-1.0 / 20.0) + 1.0 / 32_768.0);
}

#[test]
fn automatic_raises_very_quiet_speech_without_clipping() {
    let output = steady_tone(Preset::Automatic, -55.0, 200);
    let level = rms_db(&output);
    assert!((-20.0..=-13.0).contains(&level), "输出电平 {level} dBFS");
    assert!(peak(&output) <= 10.0_f64.powf(-1.0 / 20.0) + 1.0 / 32_768.0);
}

#[test]
fn digital_silence_remains_silent() {
    for preset in [Preset::Automatic, Preset::Standard] {
        let mut processor = QuietVoice::new(preset);
        let mut frame = [0; FRAME_SAMPLES];
        for _ in 0..300 {
            processor.process(&mut frame);
            assert_eq!(frame, [0; FRAME_SAMPLES]);
        }
    }
}

#[test]
fn quiet_speech_gain_increases_across_presets() {
    let input_db = rms_db(&sine(0, -45.0));
    let gains = [Preset::Gentle, Preset::Standard, Preset::Strong]
        .map(|preset| rms_db(&steady_tone(preset, -45.0, 230)) - input_db);
    assert!((8.0..=12.5).contains(&gains[0]));
    assert!((14.0..=18.5).contains(&gains[1]));
    assert!((20.0..=24.5).contains(&gains[2]));
    assert!(gains[0] < gains[1] && gains[1] < gains[2]);
    assert!(rms_db(&steady_tone(Preset::Standard, -45.0, 200)) - input_db >= 8.0);
}

#[test]
fn standard_keeps_steady_noise_below_minus_45_dbfs() {
    let mut processor = QuietVoice::new(Preset::Standard);
    let mut frames = noise(240);
    for frame in &mut frames {
        processor.process(frame);
    }
    assert!(rms_db(frames[200..].as_flattened()) <= -45.0);
}

#[test]
fn standard_preserves_the_last_thirty_milliseconds_of_a_decaying_tone() {
    let mut processor = QuietVoice::new(Preset::Standard);
    for sequence in 0..200 {
        processor.process(&mut sine(sequence, -45.0));
    }
    let mut tail = Vec::new();
    for offset in 0..10 {
        let mut frame = sine(200 + offset, -45.0 - 3.0 * offset as f64);
        processor.process(&mut frame);
        if offset >= 7 {
            tail.extend_from_slice(&frame);
        }
    }
    assert!(tail.iter().filter(|&&x| x != 0).count() > tail.len() / 2);
    assert!(rms_db(&tail) > -80.0);
}

#[test]
fn standard_soft_limits_impulses_and_steady_full_scale_tones() {
    let mut impulse = [0; FRAME_SAMPLES];
    impulse[0] = i16::MAX;
    QuietVoice::new(Preset::Standard).process(&mut impulse);
    let tone = steady_tone(Preset::Standard, -3.0103, 239);
    let ceiling = 10.0_f64.powf(-1.0 / 20.0);
    for level in [peak(&impulse), peak(&tone)] {
        assert!(
            level > ceiling * 0.85 && level < ceiling - 0.01,
            "峰值 {level}"
        );
    }
}

#[test]
fn five_seconds_of_silence_do_not_pump_up_noise() {
    let mut processor = QuietVoice::new(Preset::Standard);
    for _ in 0..500 {
        processor.process(&mut [0; FRAME_SAMPLES]);
    }
    for window in noise(60).chunks_mut(10) {
        for frame in &mut *window {
            processor.process(frame);
        }
        assert!(rms_db(window.as_flattened()) <= -45.5);
    }
}

#[test]
fn compressor_keeps_harmonic_distortion_below_minus_30_db() {
    let samples = steady_tone(Preset::Standard, -20.0, 230);
    let amplitude = |frequency: f64| {
        let (mut cosine, mut sine) = (0.0, 0.0);
        for (i, &sample) in samples.iter().enumerate() {
            let phase = TAU * frequency * i as f64 / f64::from(SAMPLE_RATE);
            cosine += f64::from(sample) * phase.cos();
            sine += f64::from(sample) * phase.sin();
        }
        cosine.hypot(sine)
    };
    let harmonics = (2..=10)
        .map(|n| amplitude(300.0 * f64::from(n)).powi(2))
        .sum::<f64>()
        .sqrt();
    let thd_db = 20.0 * (harmonics / amplitude(300.0)).log10();
    assert!(thd_db <= -30.0, "总谐波失真 {thd_db} dB");
}

#[test]
fn scratch_storage_is_reused_for_ten_thousand_frames() {
    let mut processor = QuietVoice::new(Preset::Standard);
    let storage = processor.scratch.as_ptr();
    for _ in 0..10_000 {
        processor.process(&mut [3; FRAME_SAMPLES]);
    }
    assert_eq!(processor.scratch.len(), FRAME_SAMPLES);
    assert_eq!(processor.scratch.as_ptr(), storage);
}
