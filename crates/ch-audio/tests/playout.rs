//! 对照 PlayoutBacklogTrimmerTests 和 MacPlayoutSnapshotTests。

use ch_audio::FRAME_SAMPLES;
use ch_audio::playout::{BacklogTrimmer, end_key_delay, pending_millis};
use std::time::Duration;

/// 用指定峰值的非零帧铺满噪声底窗口，返回尚未丢帧的追赶器。
fn primed(peak: i16) -> BacklogTrimmer {
    let mut trimmer = BacklogTrimmer::new();
    for _ in 0..150 {
        assert!(!trimmer.should_drop(&[peak; FRAME_SAMPLES], 0, 6));
    }
    trimmer
}

#[test]
fn trim_only_above_target_plus_forty_milliseconds() {
    let mut trimmer = primed(40);
    assert!(!trimmer.should_drop(&[40; FRAME_SAMPLES], 100, 6));
    assert!(trimmer.should_drop(&[40; FRAME_SAMPLES], 101, 6));
    assert!(!trimmer.should_drop(&[40; FRAME_SAMPLES], 300, 6));
    assert!(!trimmer.should_drop(&[40; FRAME_SAMPLES], 200, 16));
}

#[test]
fn discard_at_most_every_other_quiet_frame() {
    let mut trimmer = primed(40);
    let drops = std::array::from_fn(|_| trimmer.should_drop(&[40; FRAME_SAMPLES], 300, 6));
    assert_eq!(drops, [true, false, true, false, true, false]);
}

#[test]
fn preserve_speech_above_low_and_high_noise_floors() {
    for (noise, speech) in [(46, 260), (2_068, 5_827)] {
        let mut trimmer = primed(noise);
        for _ in 0..10 {
            assert!(!trimmer.should_drop(&[speech; FRAME_SAMPLES], 900, 6));
        }
    }
}

#[test]
fn zero_levels_do_not_lower_the_noise_floor() {
    let mut trimmer = primed(260);
    for _ in 0..5 {
        assert!(!trimmer.should_drop(&[0; FRAME_SAMPLES], 0, 6));
    }
    assert!(trimmer.should_drop(&[260; FRAME_SAMPLES], 300, 6));
}

#[test]
fn noise_floor_follows_the_last_150_nonzero_levels() {
    let mut trimmer = primed(130);
    for _ in 0..149 {
        assert!(!trimmer.should_drop(&[1_036; FRAME_SAMPLES], 300, 6));
    }
    assert!(trimmer.should_drop(&[1_036; FRAME_SAMPLES], 300, 6));
}

#[test]
fn reset_discards_previous_decision_and_noise_floor() {
    let mut trimmer = primed(800);
    assert!(trimmer.should_drop(&[800; FRAME_SAMPLES], 300, 6));
    trimmer.reset();
    assert!(trimmer.should_drop(&[0; FRAME_SAMPLES], 300, 6));
    for _ in 0..149 {
        assert!(!trimmer.should_drop(&[800; FRAME_SAMPLES], 900, 6));
    }
    assert!(trimmer.should_drop(&[800; FRAME_SAMPLES], 900, 6));
}

#[test]
fn trim_silent_backlog_without_dropping_following_speech() {
    let mut trimmer = BacklogTrimmer::new();
    let pending = pending_millis(0, 14_400);
    let dropped = (0..20)
        .filter(|_| trimmer.should_drop(&[30; FRAME_SAMPLES], pending, 10))
        .count();
    assert_eq!(dropped, 10);
    for _ in 0..5 {
        assert!(!trimmer.should_drop(&[12_000; FRAME_SAMPLES], pending, 10));
    }
}

#[test]
fn pending_uses_mono_samples_and_only_whole_milliseconds() {
    assert_eq!(pending_millis(0, 0), 0);
    assert_eq!(pending_millis(2, 4_800), 120);
    assert_eq!(pending_millis(3, 47), 30);
    assert_eq!(pending_millis(3, 48), 31);
    assert_eq!(pending_millis(16, 48_000), 1_160);
}

#[test]
fn recent_audio_or_pending_samples_protect_the_tail() {
    let edge = Duration::from_millis(200);
    let stale = edge + Duration::from_nanos(1);
    assert_eq!(end_key_delay(0, None), None);
    assert_eq!(end_key_delay(0, Some(stale)), None);
    assert_eq!(
        end_key_delay(0, Some(edge)),
        Some(Duration::from_millis(300))
    );
    for age in [None, Some(stale), Some(Duration::ZERO)] {
        assert_eq!(end_key_delay(120, age), Some(Duration::from_millis(420)));
    }
}

#[test]
fn key_delay_is_capped_at_one_and_a_half_seconds() {
    for pending in [1_200, 1_400, u64::MAX] {
        assert_eq!(
            end_key_delay(pending, Some(Duration::ZERO)),
            Some(Duration::from_millis(1_500))
        );
    }
}
