//! 麦克风系统能力的替身：记下发过的键和播过的帧，可以让它拒绝发键或假装没有驱动。
//!
//! 给本 crate 和手机端的测试用，也给演示主机用(界面流程测试靠它确认音频和按键确实送到了 Mac 端)。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ch_audio::Frame;
use tokio::time::Instant;

use crate::mic::{HostKey, KeyRefusal, MicBackend, MicOutput, TalkShortcut};

type Report = Arc<dyn Fn(bool) + Send + Sync>;

/// 对说话快捷键的一次监听在替身里的样子。
struct Keyboard {
    key: TalkShortcut,
    may_swallow: Box<dyn Fn() -> bool + Send + Sync>,
    on_press: Report,
    /// 用户还按着一次已经拦下的。
    held_down: bool,
}

/// 麦克风系统能力的替身。
#[derive(Default)]
pub struct FakeMic {
    keys: Mutex<Vec<(HostKey, Instant)>>,
    refusal: Mutex<Option<KeyRefusal>>,
    /// 置为真时打开输出会失败，像没有安装驱动一样。
    pub driver_missing: AtomicBool,
    /// 置为真时没法留意有没有应用在读取，像没有安装驱动一样。
    pub input_unwatchable: AtomicBool,
    input: Arc<Mutex<Option<Report>>>,
    keyboard: Arc<Mutex<Option<Keyboard>>>,
    played: Arc<Mutex<Vec<i16>>>,
    /// 输出里“还没播”的样本数，由测试设定。
    pub unread: Arc<AtomicUsize>,
    /// 输出被清空的次数。
    pub cleared: Arc<AtomicUsize>,
    /// 此刻开着的输出个数。
    pub open: Arc<AtomicUsize>,
}

struct FakeOutput {
    played: Arc<Mutex<Vec<i16>>>,
    unread: Arc<AtomicUsize>,
    cleared: Arc<AtomicUsize>,
    open: Arc<AtomicUsize>,
}

impl MicOutput for FakeOutput {
    fn write(&mut self, frame: &Frame) -> bool {
        self.played.lock().unwrap().push(frame[0]);
        true
    }

    fn buffered_samples(&self) -> usize {
        self.unread.load(Ordering::Relaxed)
    }

    fn clear(&mut self) {
        self.cleared.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for FakeOutput {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::Relaxed);
    }
}

impl MicBackend for FakeMic {
    fn open_output(&self) -> Result<Box<dyn MicOutput>, String> {
        if self.driver_missing.load(Ordering::Relaxed) {
            return Err("没有找到轻码虚拟麦克风驱动".to_owned());
        }
        self.open.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(FakeOutput {
            played: self.played.clone(),
            unread: self.unread.clone(),
            cleared: self.cleared.clone(),
            open: self.open.clone(),
        }))
    }

    fn post(&self, key: HostKey) -> Result<(), KeyRefusal> {
        if let Some(refusal) = *self.refusal.lock().unwrap() {
            return Err(refusal);
        }
        self.keys.lock().unwrap().push((key, Instant::now()));
        Ok(())
    }

    fn watch_input(&self, on_change: Box<dyn Fn(bool) + Send + Sync>) -> Option<Box<dyn Send>> {
        if self.input_unwatchable.load(Ordering::Relaxed) {
            return None;
        }
        on_change(false);
        *self.input.lock().unwrap() = Some(on_change.into());
        Some(Box::new(StopInput(self.input.clone())))
    }

    fn watch_shortcut(
        &self,
        key: TalkShortcut,
        may_swallow: Box<dyn Fn() -> bool + Send + Sync>,
        on_press: Box<dyn Fn(bool) + Send + Sync>,
    ) -> Option<Box<dyn Send>> {
        *self.keyboard.lock().unwrap() = Some(Keyboard {
            key,
            may_swallow,
            on_press: on_press.into(),
            held_down: false,
        });
        Some(Box::new(StopKeyboard(self.keyboard.clone())))
    }
}

struct StopInput(Arc<Mutex<Option<Report>>>);

impl Drop for StopInput {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

struct StopKeyboard(Arc<Mutex<Option<Keyboard>>>);

impl Drop for StopKeyboard {
    fn drop(&mut self) {
        // 与真实的监听一样：停止时还按着的那一次先报告，由会话任务还回去。
        if let Some(stopped) = self.0.lock().unwrap().take()
            && stopped.held_down
        {
            (stopped.on_press)(true);
        }
    }
}

impl FakeMic {
    /// 新建一个什么都允许的替身。
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// 发出过的键，按先后。
    pub fn keys(&self) -> Vec<HostKey> {
        self.key_times().into_iter().map(|(key, _)| key).collect()
    }

    /// 发出过的键和各自发出的时刻。
    pub fn key_times(&self) -> Vec<(HostKey, Instant)> {
        self.keys.lock().unwrap().clone()
    }

    /// 写进输出的每一帧的第一个样本，按先后。
    pub fn played(&self) -> Vec<i16> {
        self.played.lock().unwrap().clone()
    }

    /// 此刻监听的说话快捷键：外层为空表示没有在留意，里层为空表示不监听键盘。
    pub fn watched(&self) -> Option<Option<TalkShortcut>> {
        self.input.lock().unwrap().as_ref()?;
        Some(self.keyboard.lock().unwrap().as_ref().map(|now| now.key))
    }

    /// 有应用开始或停止读取“轻码”。
    pub fn set_input_in_use(&self, in_use: bool) {
        let report = self.input.lock().unwrap().clone();
        if let Some(report) = report {
            report(in_use);
        }
    }

    fn swallows(&self) -> bool {
        self.keyboard
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|now| (now.may_swallow)())
    }

    fn report_press(&self, swallowed: bool) {
        let report = self
            .keyboard
            .lock()
            .unwrap()
            .as_ref()
            .map(|now| now.on_press.clone());
        if let Some(report) = report {
            report(swallowed);
        }
    }

    /// 用户在键盘上按了一次说话快捷键，返回这次按键有没有被拦下。
    pub fn press_shortcut(&self) -> bool {
        let swallowed = self.swallows();
        self.report_press(swallowed);
        swallowed
    }

    /// 用户按下说话快捷键不松手，返回有没有被拦下。拦下的要到松开才报告；监听先停的话，停之前报告。
    pub fn hold_shortcut(&self) -> bool {
        let swallowed = self.swallows();
        if let Some(now) = self.keyboard.lock().unwrap().as_mut() {
            now.held_down = swallowed;
        }
        swallowed
    }

    /// 用户按了一次说话快捷键，拦截没有起作用，按键直接到了焦点应用。
    pub fn press_passing(&self) {
        self.report_press(false);
    }

    /// 之后的发键一律以这个原因被拒；传 `None` 恢复。
    pub fn refuse(&self, refusal: Option<KeyRefusal>) {
        *self.refusal.lock().unwrap() = refusal;
    }
}
