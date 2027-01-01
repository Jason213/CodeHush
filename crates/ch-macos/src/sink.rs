//! 轻码虚拟麦克风：把 PCM 写进驱动的隐藏输出设备，其他应用从“轻码”这个输入设备读到。
//!
//! 驱动是 `CodeHushVirtualMic.driver`，随 Mac 安装包一起安装，两个设备的 UID 由驱动名派生。

use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_void},
    ptr::NonNull,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

/// 其他应用选择的输入设备“轻码”。
const INPUT_UID: &CStr = c"CodeHushVirtualMic_UID";
/// 本应用写入的隐藏输出设备，与输入设备共用同一个回环缓冲。
const WRITER_UID: &CStr = c"CodeHushVirtualMic_2_UID";
/// 原生代码用这个返回值表示系统里没有该设备。
const NO_DEVICE: i32 = 1;

#[repr(C)]
struct RawSink {
    _opaque: [u8; 0],
}

type Listener = extern "C" fn(u32, u32, *const c_void, *mut c_void) -> i32;

unsafe extern "C" {
    fn ch_sink_open(device_uid: *const c_char, out: *mut *mut RawSink, stage: *mut i32) -> i32;
    fn ch_sink_start(sink: *mut RawSink) -> i32;
    fn ch_sink_stop(sink: *mut RawSink);
    fn ch_sink_write(sink: *mut RawSink, samples: *const i16, count: u32) -> u32;
    fn ch_sink_buffered(sink: *const RawSink) -> u32;
    fn ch_sink_clear(sink: *mut RawSink);
    fn ch_sink_counters(sink: *const RawSink, callbacks: *mut u64, underruns: *mut u64);
    fn ch_sink_close(sink: *mut RawSink);
    fn ch_device_in_use(device_uid: *const c_char, in_use: *mut i32) -> i32;
    fn ch_input_running(device: u32, in_use: *mut i32) -> i32;
    fn ch_input_listen(
        uid: *const c_char,
        listener: Listener,
        token: usize,
        device: *mut u32,
    ) -> i32;
    fn ch_input_unlisten(device: u32, listener: Listener, token: usize);
}

/// 虚拟麦克风不可用的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SinkError {
    /// 系统里没有驱动发布的设备：驱动没有安装，或没有加载。
    #[error("没有找到轻码虚拟麦克风驱动")]
    DriverMissing,
    /// 系统未能建立占用通知的处理线程。
    #[error("无法启动麦克风占用监听")]
    WatchThread,
    /// CoreAudio 返回了错误。`stage` 是出错的步骤，`status` 是系统的状态码。
    #[error("音频输出出错(步骤 {stage}，状态 {status})")]
    CoreAudio {
        /// 出错的步骤，从 1 起；启动失败记为 10。
        stage: i32,
        /// CoreAudio 的状态码。
        status: i32,
    },
}

/// 指向虚拟麦克风隐藏输出设备的输出单元。丢弃时停止并释放。
pub struct VirtualMicSink {
    raw: NonNull<RawSink>,
}

// SAFETY: 句柄可以在线程之间移动；与实时回调共享的状态都是原子量，其余状态只经 `&mut self` 访问。
unsafe impl Send for VirtualMicSink {}

impl VirtualMicSink {
    /// 打开输出单元，尚未开始播放。
    ///
    /// # 错误
    /// 驱动不存在时返回 [`SinkError::DriverMissing`]，CoreAudio 出错时返回 [`SinkError::CoreAudio`]。
    pub fn open() -> Result<Self, SinkError> {
        let mut raw = std::ptr::null_mut();
        let mut stage = 0;
        // SAFETY: UID 是以空字符结尾的常量；两个输出参数指向本函数里的局部变量。
        let status = unsafe { ch_sink_open(WRITER_UID.as_ptr(), &mut raw, &mut stage) };
        match (status, NonNull::new(raw)) {
            (0, Some(raw)) => Ok(Self { raw }),
            (NO_DEVICE, _) => Err(SinkError::DriverMissing),
            _ => Err(SinkError::CoreAudio { stage, status }),
        }
    }

    /// 开始播放；缓冲里没有样本时输出静音。已经在播放时什么都不做。
    ///
    /// # 错误
    /// CoreAudio 拒绝启动时返回 [`SinkError::CoreAudio`]。
    pub fn start(&mut self) -> Result<(), SinkError> {
        // SAFETY: 句柄在 `self` 存活期间有效。
        match unsafe { ch_sink_start(self.raw.as_ptr()) } {
            0 => Ok(()),
            status => Err(SinkError::CoreAudio { stage: 10, status }),
        }
    }

    /// 停止播放并丢掉还没播的样本。
    pub fn stop(&mut self) {
        // SAFETY: 句柄在 `self` 存活期间有效。
        unsafe { ch_sink_stop(self.raw.as_ptr()) };
        self.clear();
    }

    /// 丢掉还没播的样本，播放不停。新一轮说话开始前用它隔离上一轮的残留。
    pub fn clear(&mut self) {
        // SAFETY: 句柄有效；`&mut self` 保证调用方就是唯一的写入方。
        unsafe { ch_sink_clear(self.raw.as_ptr()) };
    }

    /// 写入 48 kHz 单声道样本。缓冲(1 秒)放不下时整批丢弃并返回 `false`。
    pub fn write(&mut self, samples: &[i16]) -> bool {
        let Ok(count) = u32::try_from(samples.len()) else {
            return false;
        };
        // SAFETY: 指针和长度来自同一个切片；`&mut self` 保证只有一个写入方。
        count == 0 || unsafe { ch_sink_write(self.raw.as_ptr(), samples.as_ptr(), count) } == count
    }

    /// 已写入但还没有被输出设备读走的样本数。
    pub fn buffered_samples(&self) -> usize {
        // SAFETY: 句柄有效，只读原子量。
        unsafe { ch_sink_buffered(self.raw.as_ptr()) as usize }
    }

    /// 输出回调被调用的次数，以及其中取不够样本的次数。用于诊断。
    pub fn counters(&self) -> (u64, u64) {
        let (mut callbacks, mut underruns) = (0, 0);
        // SAFETY: 句柄有效；两个输出参数指向局部变量。
        unsafe { ch_sink_counters(self.raw.as_ptr(), &mut callbacks, &mut underruns) };
        (callbacks, underruns)
    }
}

impl Drop for VirtualMicSink {
    fn drop(&mut self) {
        // SAFETY: 句柄只在这里释放一次。
        unsafe { ch_sink_close(self.raw.as_ptr()) };
    }
}

/// 是否有应用正在读取“轻码”输入设备。本应用写入的是另一个设备，不会让它变成“在用”。
///
/// # 错误
/// 驱动不存在或 CoreAudio 出错时返回对应的 [`SinkError`]。
pub fn input_in_use() -> Result<bool, SinkError> {
    let mut in_use = 0;
    // SAFETY: UID 是以空字符结尾的常量；输出参数指向局部变量。
    match unsafe { ch_device_in_use(INPUT_UID.as_ptr(), &mut in_use) } {
        0 => Ok(in_use != 0),
        NO_DEVICE => Err(SinkError::DriverMissing),
        status => Err(SinkError::CoreAudio { stage: 0, status }),
    }
}

#[cfg(test)]
mod tests;

// CoreAudio 可能在移除后送来已经排队的通知。上下文只传编号，不把 Rust 对象地址交给系统。
static NEXT_TOKEN: AtomicUsize = AtomicUsize::new(1);
static LISTENERS: LazyLock<Mutex<HashMap<usize, mpsc::SyncSender<()>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 只唤醒本次注册的线程。已有待处理的通知时，下一次读取会拿到最新状态。
fn notify(token: usize) {
    let listeners = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(sender) = listeners.get(&token) {
        let _ = sender.try_send(());
    }
}

/// 系统只负责通知属性可能变化，不在其回调栈上读取属性或调用应用代码。
extern "C" fn changed(_: u32, _: u32, _: *const c_void, token: *mut c_void) -> i32 {
    notify(token as usize);
    0
}

/// 一次已成功的注册。首次读取或启动线程失败时也必须移除。
struct Registration {
    device: u32,
    token: usize,
}

impl Registration {
    /// 读取此次监听绑定的设备，属性查询失败时保留原始状态码。
    fn running(&self) -> Result<bool, SinkError> {
        let mut value = 0;
        // SAFETY: device 是注册时取得的设备编号，输出位置在调用期间有效。
        match unsafe { ch_input_running(self.device, &mut value) } {
            0 => Ok(value != 0),
            status => Err(SinkError::CoreAudio { stage: 0, status }),
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: 三个参数与注册时一致。编号不指向内存，迟到的回调也不会解引用它。
        unsafe { ch_input_unlisten(self.device, changed, self.token) };
    }
}

/// 监听是否有应用读取“轻码”的可见输入。丢弃句柄后停止，不再报告变化。
pub struct InputWatch {
    token: usize,
    worker: Option<thread::JoinHandle<()>>,
}

impl InputWatch {
    /// 在专用线程上先调用一次 on_change 报告当前占用状态，之后仅在状态变化时调用。
    /// 输入设备按 UID 匹配，写入隐藏输出端不会触发本监听。
    ///
    /// # 错误
    /// 找不到驱动、注册通知或首次读取失败、无法启动监听线程时返回对应的 [SinkError]。
    pub fn start(on_change: impl Fn(bool) + Send + Sync + 'static) -> Result<Self, SinkError> {
        Self::listen(on_change, |uid, token| {
            let mut device = 0;
            // SAFETY: uid 是以空字符结尾的常量，回调为静态函数，device 只在这里写入。
            match unsafe { ch_input_listen(uid.as_ptr(), changed, token, &mut device) } {
                0 => {
                    let registration = Registration { device, token };
                    Ok(move || registration.running())
                }
                NO_DEVICE => Err(SinkError::DriverMissing),
                status => Err(SinkError::CoreAudio { stage: 0, status }),
            }
        })
    }

    /// register 按输入 UID 和唯一编号注册并返回持有注册的读取函数。先订阅再读，
    /// 保证初值读取期间发生的变化仍能唤醒线程。任何启动错误都由句柄收回注册。
    fn listen<R>(
        on_change: impl Fn(bool) + Send + Sync + 'static,
        register: impl FnOnce(&CStr, usize) -> Result<R, SinkError>,
    ) -> Result<Self, SinkError>
    where
        R: Fn() -> Result<bool, SinkError> + Send + 'static,
    {
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        let mut watch = Self {
            token,
            worker: None,
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        LISTENERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token, sender);
        let read = register(INPUT_UID, token)?;
        let mut last = read()?;
        watch.worker = Some(
            thread::Builder::new()
                .name("ch-input".into())
                .spawn(move || {
                    on_change(last);
                    while receiver.recv().is_ok() {
                        // 回调也可能丢弃自己的句柄。已排队的唤醒不能越过停止边界。
                        if !LISTENERS
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains_key(&token)
                        {
                            break;
                        }
                        if let Ok(current) = read()
                            && current != last
                        {
                            last = current;
                            on_change(current);
                        }
                    }
                })
                .map_err(|_| SinkError::WatchThread)?,
        );
        Ok(watch)
    }
}

impl Drop for InputWatch {
    fn drop(&mut self) {
        // 移除唯一的发送端以唤醒等待中的线程，等待退出时不能持有注册表锁。
        LISTENERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.token);
        crate::join_watcher(self.worker.take());
    }
}
