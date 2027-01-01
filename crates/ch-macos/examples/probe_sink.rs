//! 探针：向轻码虚拟麦克风的隐藏输出设备写 1 秒声音，核对输出回调确实在按时取样本。
//!
//! 有应用正在读取“轻码”时只写静音，不打扰它；否则写 -20 dBFS 的 440 Hz 测试音。
//! 不读取任何输入设备，不需要麦克风权限。

#[cfg(target_os = "macos")]
fn main() -> Result<(), ch_macos::sink::SinkError> {
    use ch_macos::sink::{VirtualMicSink, input_in_use};
    use std::time::{Duration, Instant};

    const FRAME: usize = 480;
    const FRAMES: u32 = 100;
    let in_use = input_in_use()?;
    println!("“轻码”正被其他应用读取：{in_use}");
    let amplitude = if in_use {
        0.0
    } else {
        f64::from(i16::MAX) * 0.1
    };
    let step = std::f64::consts::TAU * 440.0 / 48_000.0;

    let mut sink = VirtualMicSink::open()?;
    let mut phase = 0.0_f64;
    let mut next = || {
        let mut frame = [0_i16; FRAME];
        for sample in &mut frame {
            *sample = (phase.sin() * amplitude).round() as i16;
            phase = (phase + step) % std::f64::consts::TAU;
        }
        frame
    };
    // 先垫 100 毫秒再开始，免得一开头就断流。
    let mut accepted = 0;
    for _ in 0..10 {
        accepted += u32::from(sink.write(&next()));
    }
    sink.start()?;
    let started = Instant::now();
    for index in 1..=(FRAMES - 10) {
        std::thread::sleep(
            (started + Duration::from_millis(10) * index).saturating_duration_since(Instant::now()),
        );
        accepted += u32::from(sink.write(&next()));
    }
    std::thread::sleep(Duration::from_millis(120));
    let buffered = sink.buffered_samples();
    let (callbacks, underruns) = sink.counters();
    let elapsed = started.elapsed();
    sink.stop();
    println!(
        "写入 {accepted}/{FRAMES} 帧，用时 {} 毫秒",
        elapsed.as_millis()
    );
    println!("回调 {callbacks} 次，其中取不够样本 {underruns} 次，结束时待播 {buffered} 个样本");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {}
