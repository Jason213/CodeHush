//! 手机上的麦克风采集。iOS 走 Objective-C 桥接，Android 经 JNI 驱动 `AudioRecord`；
//! 电脑上的调试窗口和 iOS 模拟器没有可用的手机麦克风，用一段测试音代替，界面流程才能走通。

use ch_client::Capture;

/// 这个平台上的麦克风。
pub(crate) fn capture() -> Box<dyn Capture> {
    Box::new(platform::Microphone::default())
}

/// 是否还没有问过用户要不要给麦克风权限。不会弹出授权框。
pub(crate) fn permission_undecided() -> bool {
    platform::permission() == 0
}

/// 用户是否拒绝过麦克风权限。这时再问系统也不会弹出授权框，只能去系统设置里打开。
pub(crate) fn permission_denied() -> bool {
    platform::permission() == 2
}

/// 让系统弹出麦克风的授权框。用户答复之后要重新按“按住说话”。
pub(crate) fn request_permission() {
    platform::request_permission();
}

#[cfg(all(target_os = "ios", not(target_abi = "sim")))]
mod platform {
    use std::ffi::c_void;
    use std::sync::Mutex;

    use ch_client::{Capture, CaptureError, Frame, FrameSink};

    unsafe extern "C" {
        fn ch_mic_permission() -> i32;
        fn ch_mic_request_permission();
        fn ch_mic_start(
            callback: extern "C" fn(*const i16, *mut c_void),
            context: *mut c_void,
        ) -> bool;
        fn ch_mic_stop();
    }

    /// 桥接层的回调没有地方带 Rust 的闭包，放在这里。同一时间只有一处在采集。
    static SINK: Mutex<Option<FrameSink>> = Mutex::new(None);

    fn sink() -> std::sync::MutexGuard<'static, Option<FrameSink>> {
        SINK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    extern "C" fn on_frame(samples: *const i16, _context: *mut c_void) {
        // SAFETY: 桥接层每次交来的都是 480 个样本，调用期间有效；这里复制一份。
        let frame: Frame = unsafe { samples.cast::<Frame>().read_unaligned() };
        if let Some(sink) = sink().as_mut() {
            sink(frame);
        }
    }

    #[derive(Default)]
    pub(super) struct Microphone;

    impl Capture for Microphone {
        fn start(&mut self, on_audio: FrameSink) -> Result<(), CaptureError> {
            if permission() != 1 {
                return Err(CaptureError::PermissionDenied);
            }
            *sink() = Some(on_audio);
            // SAFETY: 回调是进程内始终有效的函数；上下文不使用。
            if unsafe { ch_mic_start(on_frame, std::ptr::null_mut()) } {
                Ok(())
            } else {
                *sink() = None;
                Err(CaptureError::Failed)
            }
        }

        fn stop(&mut self) {
            // SAFETY: 没有参数；没有在采集时桥接层什么都不做。
            unsafe { ch_mic_stop() };
            *sink() = None;
        }
    }

    /// 麦克风权限：0 还没有问过，1 已允许，2 已拒绝。
    pub(super) fn permission() -> i32 {
        // SAFETY: 没有参数。
        unsafe { ch_mic_permission() }
    }

    pub(super) fn request_permission() {
        // SAFETY: 没有参数；授权框由系统在主线程弹出。
        unsafe { ch_mic_request_permission() };
    }
}

#[cfg(target_os = "android")]
mod platform {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::time::Duration;

    use ch_client::{Capture, CaptureError, FRAME_SAMPLES, FrameSink};
    use nsh::jni::JNIEnv;
    use nsh::jni::errors::Result;
    use nsh::jni::objects::{JObject, JValue};
    use nsh::permissions;
    use nsh_core::prelude::*;

    const RECORD_AUDIO: &str = "android.permission.RECORD_AUDIO";
    /// `MediaRecorder.AudioSource.VOICE_RECOGNITION`：不做系统的降噪和增益，交给轻声处理。
    const SOURCE_VOICE_RECOGNITION: i32 = 6;
    /// `AudioFormat.CHANNEL_IN_MONO` 与 `ENCODING_PCM_16BIT`。
    const CHANNEL_IN_MONO: i32 = 16;
    const ENCODING_PCM_16BIT: i32 = 2;
    const SAMPLE_RATE: i32 = 48_000;
    /// `AudioRecord.STATE_INITIALIZED`。
    const STATE_INITIALIZED: i32 = 1;
    /// `AudioRecord.READ_NON_BLOCKING`：有多少读多少，立即返回。
    const READ_NON_BLOCKING: i32 = 1;

    #[derive(Default)]
    pub(super) struct Microphone {
        running: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    /// 系统是否把这次录音静音了：来电，或别的应用优先占用了麦克风。这时读到的全是 0，读取本身不报错。
    ///
    /// Android 10 之前没有这个接口，抛出的异常清掉后按没有静音处理。
    fn silenced(env: &mut JNIEnv<'_>, recorder: &JObject<'_>) -> bool {
        let answer = env
            .call_method(
                recorder,
                "getActiveRecordingConfiguration",
                "()Landroid/media/AudioRecordingConfiguration;",
                &[],
            )
            .and_then(|value| value.l())
            .and_then(|now| {
                if now.is_null() {
                    return Ok(false);
                }
                let silenced = env.call_method(&now, "isClientSilenced", "()Z", &[])?.z();
                // 录音线程会跑很久，每次查询的临时引用要随手放掉。
                let _ = env.delete_local_ref(now);
                silenced
            });
        if answer.is_err() {
            let _ = env.exception_clear();
        }
        answer.unwrap_or(false)
    }

    /// 开始录音并一直读到 `running` 变成假，每凑满一帧交给 `sink`。`ready` 报告有没有录起来。
    fn pump(
        env: &mut JNIEnv<'_>,
        recorder: &JObject<'_>,
        running: &AtomicBool,
        sink: &mut FrameSink,
        ready: &mpsc::Sender<bool>,
    ) -> Result<()> {
        if env.call_method(recorder, "getState", "()I", &[])?.i()? != STATE_INITIALIZED {
            let _ = ready.send(false);
            return Ok(());
        }
        env.call_method(recorder, "startRecording", "()V", &[])?;
        let _ = ready.send(true);

        let buffer = env.new_short_array(FRAME_SAMPLES as i32)?;
        let mut frame = [0i16; FRAME_SAMPLES];
        let mut filled = 0;
        let mut frames = 0_u32;
        while running.load(Ordering::Relaxed) {
            // 不阻塞地读：系统不出数据时也能按时看到停止标志，停止之后录音一定会被释放。
            let wanted = (FRAME_SAMPLES - filled) as i32;
            let read = env
                .call_method(
                    recorder,
                    "read",
                    "([SIII)I",
                    &[
                        JValue::Object(&buffer),
                        JValue::Int(0),
                        JValue::Int(wanted),
                        JValue::Int(READ_NON_BLOCKING),
                    ],
                )?
                .i()?;
            if read < 0 {
                break;
            }
            if read == 0 {
                std::thread::sleep(Duration::from_millis(4));
                continue;
            }
            let read = read as usize;
            env.get_short_array_region(&buffer, 0, &mut frame[filled..filled + read])?;
            filled += read;
            if filled == FRAME_SAMPLES {
                sink(frame);
                filled = 0;
                frames = frames.wrapping_add(1);
                // 每半秒看一次。被静音就不再送帧，上层等不到新帧会按系统中断处理。
                if frames.is_multiple_of(50) && silenced(env, recorder) {
                    break;
                }
            }
        }
        Ok(())
    }

    /// 在专用线程里录音。不论怎么结束，录音都停止并释放一次。
    fn record(
        env: &mut JNIEnv<'_>,
        running: &AtomicBool,
        sink: &mut FrameSink,
        ready: &mpsc::Sender<bool>,
    ) -> Result<()> {
        let class = "android/media/AudioRecord";
        let format = [
            JValue::Int(SAMPLE_RATE),
            JValue::Int(CHANNEL_IN_MONO),
            JValue::Int(ENCODING_PCM_16BIT),
        ];
        let minimum = env
            .call_static_method(class, "getMinBufferSize", "(III)I", &format)?
            .i()?;
        if minimum <= 0 {
            let _ = ready.send(false);
            return Ok(());
        }
        // 缓冲取“系统的最小值”和“四帧”里较大的，单位是字节。
        let bytes = minimum.max(FRAME_SAMPLES as i32 * 2 * 4);
        let recorder = env.new_object(
            class,
            "(IIIII)V",
            &[
                JValue::Int(SOURCE_VOICE_RECOGNITION),
                JValue::Int(SAMPLE_RATE),
                JValue::Int(CHANNEL_IN_MONO),
                JValue::Int(ENCODING_PCM_16BIT),
                JValue::Int(bytes),
            ],
        )?;
        let outcome = pump(env, &recorder, running, sink, ready);
        // 出错时 Java 一侧可能留着异常，先清掉才能继续调用；没在录音时 stop 会抛异常，同样清掉。
        let _ = env.exception_clear();
        let _ = env.call_method(&recorder, "stop", "()V", &[]);
        let _ = env.exception_clear();
        let _ = env.call_method(&recorder, "release", "()V", &[]);
        let _ = env.exception_clear();
        outcome
    }

    impl Capture for Microphone {
        fn start(&mut self, mut sink: FrameSink) -> std::result::Result<(), CaptureError> {
            if permission() != 1 {
                return Err(CaptureError::PermissionDenied);
            }
            // 上一次的录音线程一定先退出，不会有两处同时在录。
            self.stop();
            let running = Arc::new(AtomicBool::new(true));
            self.running = running.clone();
            let (ready, started) = mpsc::channel();
            self.thread = Some(std::thread::spawn(move || {
                let outcome = nsh::with_env(|env| {
                    let outcome = record(env, &running, &mut sink, &ready);
                    // 录音被系统拒绝时 Java 抛出异常：清掉它，不让异常正文进日志。
                    let _ = env.exception_clear();
                    outcome
                });
                if outcome.is_err() {
                    let _ = ready.send(false);
                }
            }));
            match started.recv_timeout(Duration::from_secs(2)) {
                Ok(true) => Ok(()),
                _ => {
                    self.stop();
                    Err(CaptureError::Failed)
                }
            }
        }

        fn stop(&mut self) {
            self.running.store(false, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                // 读取不阻塞，线程几毫秒内就会看到停止标志并释放录音。
                let _ = thread.join();
            }
        }
    }

    /// 麦克风权限：0 还没有问过，1 已允许，2 已拒绝。
    pub(super) fn permission() -> i32 {
        match permissions::state(RECORD_AUDIO) {
            Ok(permissions::Permission::Granted) => 1,
            Ok(permissions::Permission::Default) => 0,
            _ => 2,
        }
    }

    pub(super) fn request_permission() {
        spawn(async {
            let _ = permissions::request(&[RECORD_AUDIO]).await;
        });
    }
}

#[cfg(not(any(target_os = "android", all(target_os = "ios", not(target_abi = "sim")))))]
mod platform {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use ch_client::{Capture, CaptureError, FRAME_SAMPLES, FrameSink};

    /// 测试音：每 10 毫秒一帧 440 Hz 的正弦波，幅度约 -20 dBFS。
    #[derive(Default)]
    pub(super) struct Microphone {
        running: Arc<AtomicBool>,
    }

    impl Capture for Microphone {
        fn start(&mut self, mut sink: FrameSink) -> Result<(), CaptureError> {
            let running = Arc::new(AtomicBool::new(true));
            self.running = running.clone();
            std::thread::spawn(move || {
                let step = std::f32::consts::TAU * 440.0 / 48_000.0;
                let (mut phase, mut sent) = (0.0_f32, 0_u32);
                let started = Instant::now();
                while running.load(Ordering::Relaxed) {
                    let mut frame = [0i16; FRAME_SAMPLES];
                    for sample in &mut frame {
                        *sample = (phase.sin() * 3276.0) as i16;
                        phase = (phase + step) % std::f32::consts::TAU;
                    }
                    sink(frame);
                    sent += 1;
                    let next = started + Duration::from_millis(10) * sent;
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            });
            Ok(())
        }

        fn stop(&mut self) {
            self.running.store(false, Ordering::Relaxed);
        }
    }

    /// 测试音不需要权限：始终是“已允许”。
    pub(super) fn permission() -> i32 {
        1
    }

    pub(super) fn request_permission() {}
}
