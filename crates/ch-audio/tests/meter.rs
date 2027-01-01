//! 对照 AudioPacketTests 和手机端的 AdaptiveInputMeter。

use ch_audio::meter::{InputMeter, frame_level};
use ch_audio::{FRAME_MILLIS, FRAME_SAMPLES, Frame, SAMPLE_RATE};

#[test]
fn frame_holds_exactly_ten_milliseconds() {
    assert_eq!(SAMPLE_RATE, 48_000);
    assert_eq!(FRAME_MILLIS, 10);
    assert_eq!(FRAME_SAMPLES, 480);
    assert_eq!(size_of::<Frame>(), 960);
    for size in [479, 481] {
        assert!(Frame::try_from(vec![0; size]).is_err());
    }
}

#[test]
fn peak_makes_quiet_speech_visible_and_handles_negative_full_scale() {
    assert_eq!(frame_level(&[0; FRAME_SAMPLES]), 0.0);
    assert_eq!(frame_level(&[30; FRAME_SAMPLES]), 0.0);
    let mut frame = [0; FRAME_SAMPLES];
    frame[FRAME_SAMPLES - 1] = -328;
    assert!((frame_level(&frame) - 1.0 / 3.0).abs() < 0.001);
    for extreme in [i16::MAX, i16::MIN] {
        frame[0] = extreme;
        assert_eq!(frame_level(&frame), 1.0);
    }
}

#[test]
fn meter_smooths_rise_and_fall_on_every_tenth_frame() {
    let mut meter = InputMeter::new();
    for _ in 0..9 {
        assert_eq!(meter.push(&[i16::MAX; FRAME_SAMPLES]), None);
    }
    assert_eq!(meter.push(&[i16::MAX; FRAME_SAMPLES]), Some(0.7));
    for _ in 0..9 {
        assert_eq!(meter.push(&[0; FRAME_SAMPLES]), None);
    }
    assert_eq!(meter.push(&[0; FRAME_SAMPLES]), Some(0.7 * 0.75));
}

#[test]
fn steady_input_suppresses_small_changes_but_refreshes_every_half_second() {
    let mut meter = InputMeter::new();
    let updates: Vec<_> = (1..=100)
        .filter(|_| meter.push(&[i16::MAX; FRAME_SAMPLES]).is_some())
        .collect();
    // 第 40 帧相差 0.0189，未达阈值。第 50 帧相对上次发布已相差 0.02457。
    assert_eq!(updates, [10, 20, 30, 50, 100]);
}

#[test]
fn quiet_input_returns_to_zero_once_and_reset_clears_the_history() {
    let mut meter = InputMeter::new();
    for _ in 0..100 {
        assert_eq!(meter.push(&[0; FRAME_SAMPLES]), None);
    }
    for _ in 0..10 {
        meter.push(&[8_000; FRAME_SAMPLES]);
    }
    for _ in 0..49 {
        assert_ne!(meter.push(&[100; FRAME_SAMPLES]), Some(0.0));
    }
    assert_eq!(meter.push(&[100; FRAME_SAMPLES]), Some(0.0));
    assert_eq!(meter.push(&[100; FRAME_SAMPLES]), None);
    meter.reset();
    for _ in 0..9 {
        assert_eq!(meter.push(&[i16::MAX; FRAME_SAMPLES]), None);
    }
    assert_eq!(meter.push(&[i16::MAX; FRAME_SAMPLES]), Some(0.7));
    meter.reset();
    for _ in 0..10 {
        assert_eq!(meter.push(&[0; FRAME_SAMPLES]), None);
    }
}
