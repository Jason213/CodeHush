//! 原生环形缓冲的单元测试。环本身在 `native/ring.c` 里，由输出单元使用；这里只为测试建一个不依赖音频设备的环。

#![cfg(test)]

use std::ptr::NonNull;

#[repr(C)]
struct RawRing {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn ch_ring_new() -> *mut RawRing;
    fn ch_ring_delete(ring: *mut RawRing);
    fn ch_ring_write(ring: *mut RawRing, samples: *const i16, count: u32) -> u32;
    fn ch_ring_read(ring: *mut RawRing, output: *mut i16, count: u32) -> u32;
    fn ch_ring_buffered(ring: *const RawRing) -> u32;
    fn ch_ring_clear(ring: *mut RawRing);
}

const CAPACITY: usize = 48_000;

struct Ring(NonNull<RawRing>);

// SAFETY: 环的状态都是原子量；测试里一个线程写、一个线程读。
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

impl Ring {
    fn new() -> Self {
        // SAFETY: 没有参数；空指针在下一行被拒绝。
        Self(NonNull::new(unsafe { ch_ring_new() }).expect("分配环形缓冲"))
    }

    fn write(&self, samples: &[i16]) -> usize {
        // SAFETY: 指针和长度来自同一个切片。
        unsafe { ch_ring_write(self.0.as_ptr(), samples.as_ptr(), samples.len() as u32) as usize }
    }

    fn read(&self, count: usize) -> Vec<i16> {
        let mut output = vec![0; count];
        // SAFETY: 输出缓冲有 count 个位置。
        let taken = unsafe { ch_ring_read(self.0.as_ptr(), output.as_mut_ptr(), count as u32) };
        output.truncate(taken as usize);
        output
    }

    fn buffered(&self) -> usize {
        // SAFETY: 只读原子量。
        unsafe { ch_ring_buffered(self.0.as_ptr()) as usize }
    }

    fn clear(&self) {
        // SAFETY: 测试里调用时没有读出方在运行。
        unsafe { ch_ring_clear(self.0.as_ptr()) }
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // SAFETY: 只在这里释放一次。
        unsafe { ch_ring_delete(self.0.as_ptr()) }
    }
}

/// 从 start 起连续的样本，值就是它的序号(对 i16 取模)。
fn ramp(start: usize, count: usize) -> Vec<i16> {
    (start..start + count).map(|value| value as i16).collect()
}

#[test]
fn samples_come_out_in_the_order_they_went_in() {
    let ring = Ring::new();

    assert_eq!(ring.write(&ramp(0, 480)), 480);
    assert_eq!(ring.write(&ramp(480, 480)), 480);

    assert_eq!(ring.buffered(), 960);
    assert_eq!(ring.read(512), ramp(0, 512));
    assert_eq!(ring.read(512), ramp(512, 448), "读不够时只返回已有的样本");
    assert_eq!(ring.read(512), Vec::<i16>::new());
    assert_eq!(ring.buffered(), 0);
}

#[test]
fn a_full_ring_keeps_the_newest_second_and_drops_the_oldest() {
    let ring = Ring::new();
    for frame in 0..101 {
        assert_eq!(ring.write(&ramp(frame * 480, 480)), 480, "第 {frame} 帧");
    }

    // 写了 1.01 秒：最旧的 10 毫秒作废，待播量不超过 1 秒。
    assert_eq!(ring.buffered(), CAPACITY);
    assert_eq!(ring.read(480), ramp(480, 480));
    assert_eq!(ring.buffered(), CAPACITY - 480);
}

#[test]
fn one_write_larger_than_the_capacity_keeps_its_tail() {
    let ring = Ring::new();

    assert_eq!(ring.write(&ramp(0, CAPACITY + 1000)), CAPACITY + 1000);

    assert_eq!(ring.buffered(), CAPACITY);
    assert_eq!(ring.read(4), ramp(1000, 4));
}

#[test]
fn a_reader_that_never_reads_makes_writes_fail_instead_of_corrupting() {
    let ring = Ring::new();
    let mut accepted = 0;
    while ring.write(&ramp(accepted, 480)) == 480 {
        accepted += 480;
        assert!(accepted <= 65_536, "槽位用尽后必须拒绝写入");
    }

    // 读出方回来以后仍然拿到最新的一秒，而且是连续的。
    let first = ring.read(480);
    assert_eq!(first, ramp(accepted - CAPACITY, 480));
    assert_eq!(ring.write(&ramp(accepted, 480)), 480, "读过之后可以继续写");
}

#[test]
fn clearing_drops_everything_pending() {
    let ring = Ring::new();
    ring.write(&ramp(0, 2000));

    ring.clear();

    assert_eq!(ring.buffered(), 0);
    assert_eq!(ring.read(480), Vec::<i16>::new());
    ring.write(&ramp(7, 3));
    assert_eq!(ring.read(480), ramp(7, 3));
}

#[test]
fn a_concurrent_reader_only_ever_sees_increasing_samples() {
    let ring = std::sync::Arc::new(Ring::new());
    let writer = {
        let ring = ring.clone();
        std::thread::spawn(move || {
            // 样本值是 0..30000 的循环计数，读出方据此判断有没有倒退或重复。
            let mut next = 0usize;
            for _ in 0..4000 {
                let frame: Vec<i16> = (next..next + 480)
                    .map(|value| (value % 30_000) as i16)
                    .collect();
                if ring.write(&frame) == 480 {
                    next += 480;
                }
            }
        })
    };
    let mut last: Option<i16> = None;
    let mut seen = 0usize;
    while !writer.is_finished() || ring.buffered() > 0 {
        for sample in ring.read(512) {
            if let Some(previous) = last {
                let step = (i32::from(sample) - i32::from(previous)).rem_euclid(30_000);
                assert!(step >= 1, "样本没有前进：{previous} 之后是 {sample}");
            }
            last = Some(sample);
            seen += 1;
        }
    }
    writer.join().unwrap();
    assert!(seen > 0);
}
