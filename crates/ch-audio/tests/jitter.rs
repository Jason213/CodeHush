//! 对照 JitterBufferTests 和 MacSessionControllerTests，按有序通道的约定处理缺口。

use ch_audio::jitter::JitterBuffer;
use ch_audio::{FRAME_MILLIS, FRAME_SAMPLES, Frame};
use std::time::Duration;

/// 用序号标记整帧，便于区分真实帧与补偿帧。
fn frame(sequence: u32) -> Frame {
    [sequence as i16; FRAME_SAMPLES]
}

/// 按采集节奏插入指定序号的帧，构造无额外网络抖动的输入。
fn insert(buffer: &mut JitterBuffer, sequence: u32) {
    buffer.insert(
        sequence,
        frame(sequence),
        Duration::from_millis(u64::from(sequence) * FRAME_MILLIS),
    );
}

#[test]
fn startup_requires_ten_distinct_frames() {
    let mut buffer = JitterBuffer::new();
    assert_eq!(buffer.target_frames(), 10);
    for sequence in 0..9 {
        insert(&mut buffer, sequence);
        assert_eq!(buffer.pop(), None);
    }
    insert(&mut buffer, 8);
    assert_eq!(buffer.buffered_frames(), 9);
    assert_eq!(buffer.pop(), None);
    insert(&mut buffer, 9);
    assert_eq!(buffer.pop(), Some(frame(0)));
    assert_eq!(buffer.buffered_frames(), 9);
}

#[test]
fn reordered_frames_play_in_sequence_without_replacing_duplicates() {
    let mut buffer = JitterBuffer::new();
    for sequence in [10, 12, 11, 15, 14, 13, 19, 17, 18, 16] {
        insert(&mut buffer, sequence);
    }
    assert_eq!(buffer.pop(), Some(frame(10)));
    insert(&mut buffer, 10);
    buffer.insert(11, frame(100), Duration::from_secs(2));
    assert_eq!(buffer.buffered_frames(), 9);
    assert_eq!(buffer.target_frames(), 10);
    for sequence in 11..20 {
        assert_eq!(buffer.pop(), Some(frame(sequence)));
    }
    assert_eq!(buffer.pop(), None);
}

#[test]
fn finish_drains_short_utterances_and_accepts_sequence_zero_again() {
    let mut buffer = JitterBuffer::new();
    for count in [1, 9, 10, 1] {
        for sequence in 0..count {
            insert(&mut buffer, sequence);
        }
        assert_eq!(buffer.finish(), (0..count).map(frame).collect::<Vec<_>>());
        assert_eq!(buffer.buffered_frames(), 0);
        assert_eq!(buffer.target_frames(), 10);
        assert_eq!(buffer.pop(), None);
    }
    assert!(buffer.finish().is_empty());
}

#[test]
fn a_single_successor_is_enough_to_fade_the_missing_frame() {
    let mut buffer = JitterBuffer::new();
    for sequence in 0..9 {
        insert(&mut buffer, sequence);
    }
    let mut last = frame(9);
    last[FRAME_SAMPLES - 1] = i16::MIN;
    buffer.insert(9, last, Duration::from_millis(90));
    for _ in 0..10 {
        assert!(buffer.pop().is_some());
    }
    assert_eq!(buffer.pop(), None);
    insert(&mut buffer, 11);
    let fade = buffer.pop().unwrap();
    assert_eq!(fade[0], i16::MIN);
    assert_eq!(fade[1], (-32_768 * 478 / 479) as i16);
    assert_eq!(fade[FRAME_SAMPLES - 1], 0);
    assert!(fade.windows(2).all(|pair| pair[0] <= pair[1]));
    assert_eq!(buffer.pop(), Some(frame(11)));
    assert_eq!(buffer.pop(), None);
}

#[test]
fn finish_conceals_a_short_gap_once_without_padding_the_whole_gap() {
    let mut buffer = JitterBuffer::new();
    insert(&mut buffer, 101);
    insert(&mut buffer, 105);
    let frames = buffer.finish();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0], frame(101));
    assert_eq!(frames[1][0], 101);
    assert_eq!(frames[1][479], 0);
    assert_eq!(frames[2], frame(105));
}

#[test]
fn large_gap_jumps_to_live_audio() {
    let mut buffer = JitterBuffer::new();
    for sequence in 0..10 {
        insert(&mut buffer, sequence);
    }
    for sequence in 0..10 {
        assert_eq!(buffer.pop(), Some(frame(sequence)));
    }
    insert(&mut buffer, 26);
    assert_eq!(buffer.pop(), Some(frame(26)));
    insert(&mut buffer, 10_000);
    assert_eq!(buffer.pop(), Some(frame(10_000)));
    assert_eq!(buffer.pop(), None);
}

#[test]
fn a_thirty_frame_burst_is_drained_on_each_arrival() {
    let mut buffer = JitterBuffer::new();
    let mut played = Vec::new();
    for sequence in 0..40 {
        let arrival = if sequence < 10 { sequence * 10 } else { 390 };
        buffer.insert(
            sequence,
            frame(sequence),
            Duration::from_millis(arrival.into()),
        );
        while let Some(output) = buffer.pop() {
            played.push(output);
        }
    }
    assert_eq!(played, (0..40).map(frame).collect::<Vec<_>>());
}

#[test]
fn undrained_storage_keeps_the_newest_sixteen_frames() {
    let mut buffer = JitterBuffer::new();
    for sequence in 0..30 {
        buffer.insert(sequence, frame(sequence), Duration::ZERO);
    }
    assert_eq!(buffer.buffered_frames(), 16);
    assert_eq!(buffer.finish(), (14..30).map(frame).collect::<Vec<_>>());
}

#[test]
fn eviction_of_the_next_frame_after_start_causes_one_fade() {
    let mut buffer = JitterBuffer::new();
    for sequence in 1..=10 {
        insert(&mut buffer, sequence);
    }
    assert_eq!(buffer.pop(), Some(frame(1)));
    for sequence in 11..=18 {
        insert(&mut buffer, sequence);
    }
    assert_eq!(buffer.buffered_frames(), 16);
    let fade = buffer.pop().unwrap();
    assert_eq!((fade[0], fade[479]), (1, 0));
    assert_eq!(buffer.pop(), Some(frame(3)));
}

#[test]
fn a_fade_ends_at_zero_even_if_its_successor_is_evicted() {
    let mut buffer = JitterBuffer::new();
    for sequence in 1..=10 {
        insert(&mut buffer, sequence);
    }
    for _ in 0..10 {
        assert!(buffer.pop().is_some());
    }
    insert(&mut buffer, 12);
    assert_eq!(buffer.pop().unwrap()[0], 10);
    // 补偿后尚未播出第 12 帧就又发生淘汰，不能再次回放第 10 帧的末样本。
    for sequence in 13..=28 {
        insert(&mut buffer, sequence);
    }
    assert_eq!(buffer.pop(), Some([0; FRAME_SAMPLES]));
    assert_eq!(buffer.pop(), Some(frame(13)));
}

#[test]
fn target_changes_at_most_once_per_second_and_recovers() {
    let mut buffer = JitterBuffer::new();
    insert(&mut buffer, 0);
    buffer.insert(1, frame(1), Duration::from_secs(1));
    assert_eq!(buffer.target_frames(), 11);
    buffer.insert(2, frame(2), Duration::from_secs(1));
    assert_eq!(buffer.target_frames(), 11);
    buffer.insert(3, frame(3), Duration::from_secs(2));
    assert_eq!(buffer.target_frames(), 12);
    for step in 1..=100 {
        buffer.insert(
            3 + step,
            frame(3 + step),
            Duration::from_millis(2_000 + u64::from(step) * 10),
        );
    }
    assert_eq!(buffer.target_frames(), 11);
}

#[test]
fn adaptation_uses_sequence_deltas_and_respects_both_bounds() {
    let mut buffer = JitterBuffer::new();
    for second in 0..=10 {
        buffer.insert(second, frame(second), Duration::from_secs(second.into()));
    }
    assert_eq!(buffer.target_frames(), 16);
    buffer.reset();
    // 序号相差 100 时采集间隔也是一秒，不能把丢帧本身算作抖动。
    for second in 0..=10 {
        insert(&mut buffer, second * 100);
    }
    assert_eq!(buffer.target_frames(), 6);
}

#[test]
fn clock_rollback_restarts_the_adaptation_interval() {
    let mut buffer = JitterBuffer::new();
    buffer.insert(0, frame(0), Duration::from_secs(10));
    buffer.insert(1, frame(1), Duration::from_secs(1));
    assert_eq!(buffer.target_frames(), 10);
    buffer.insert(2, frame(2), Duration::from_secs(2));
    assert_eq!(buffer.target_frames(), 11);
}

#[test]
fn reset_forgets_queued_frames_playback_position_and_jitter() {
    let mut buffer = JitterBuffer::new();
    for sequence in 10..20 {
        insert(&mut buffer, sequence);
    }
    assert_eq!(buffer.pop(), Some(frame(10)));
    buffer.insert(20, frame(20), Duration::from_secs(2));
    assert_eq!(buffer.target_frames(), 11);
    buffer.reset();
    assert_eq!(buffer.target_frames(), 10);
    assert_eq!(buffer.buffered_frames(), 0);
    insert(&mut buffer, 0);
    assert_eq!(buffer.pop(), None);
    assert_eq!(buffer.finish(), [frame(0)]);
}

#[test]
fn maximum_sequence_exhausts_only_the_current_utterance() {
    let mut buffer = JitterBuffer::new();
    for sequence in u32::MAX - 9..=u32::MAX {
        insert(&mut buffer, sequence);
    }
    for sequence in u32::MAX - 9..=u32::MAX {
        assert_eq!(buffer.pop(), Some(frame(sequence)));
    }
    insert(&mut buffer, u32::MAX);
    insert(&mut buffer, 0);
    assert_eq!(buffer.buffered_frames(), 0);
    assert_eq!(buffer.pop(), None);
    buffer.reset();
    insert(&mut buffer, 0);
    assert_eq!(buffer.finish(), [frame(0)]);
}
