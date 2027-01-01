//! 麦克风模式在这台 Mac 上要用的系统能力：虚拟麦克风的输出，和向焦点窗口发键。

use ch_host::{HostKey, KeyRefusal, MicBackend, MicOutput, TalkShortcut};
use ch_macos::keys::{self, KeyError, MacKey};
use ch_macos::record::{ShortcutRecording, Step};
use ch_macos::shortcut::{Press, ShortcutWatch, WatchError};
use ch_macos::sink::{self, InputWatch, SinkError, VirtualMicSink};

use crate::{shortcut, state};

/// 真实的系统能力：轻码虚拟麦克风驱动和 CoreGraphics 按键。
pub(crate) struct MacMic;

struct Output(VirtualMicSink);

impl MicOutput for Output {
    fn write(&mut self, frame: &[i16; 480]) -> bool {
        self.0.write(frame)
    }

    fn buffered_samples(&self) -> usize {
        self.0.buffered_samples()
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

impl MicBackend for MacMic {
    fn open_output(&self) -> Result<Box<dyn MicOutput>, String> {
        let mut output = VirtualMicSink::open().map_err(|error| error.to_string())?;
        output.start().map_err(|error| error.to_string())?;
        Ok(Box::new(Output(output)))
    }

    fn post(&self, key: HostKey) -> Result<(), KeyRefusal> {
        let key = match key {
            HostKey::Talk(key) => MacKey::Combo(shortcut::to_combo(key)),
            HostKey::Return => MacKey::Return,
            HostKey::ShiftReturn => MacKey::ShiftReturn,
            HostKey::Backspace => MacKey::Backspace,
            HostKey::Digit(digit) => MacKey::Digit(digit),
        };
        keys::post(key).map_err(|error| match error {
            KeyError::ScreenLocked => KeyRefusal::ScreenLocked,
            KeyError::NeedsAccessibility => KeyRefusal::NeedsAccessibility,
            KeyError::EventCreationFailed => KeyRefusal::Failed,
        })
    }

    fn watch_input(&self, on_change: Box<dyn Fn(bool) + Send + Sync>) -> Option<Box<dyn Send>> {
        InputWatch::start(on_change)
            .ok()
            .map(|watch| Box::new(watch) as Box<dyn Send>)
    }

    fn watch_shortcut(
        &self,
        key: TalkShortcut,
        may_swallow: Box<dyn Fn() -> bool + Send + Sync>,
        on_press: Box<dyn Fn(bool) + Send + Sync>,
    ) -> Option<Box<dyn Send>> {
        ShortcutWatch::start(shortcut::to_combo(key), may_swallow, move |press| {
            on_press(press == Press::Swallowed);
        })
        .ok()
        .map(|watch| Box::new(watch) as Box<dyn Send>)
    }
}

/// 开始录制说话快捷键，丢弃返回值时停止。录制期间的按键不会传给其他应用。`on_step` 在录制线程上调用，不得阻塞。
///
/// 联调时(见 [`state::scratch_dir`])不装真实的监听，免得拦下正在用这台 Mac 的人的按键；这时什么都录不到。
///
/// # 错误
/// 没有辅助功能权限，或系统没有建立监听时返回原因。
pub(crate) fn record_shortcut(
    on_step: impl Fn(Step) + Send + 'static,
) -> Result<Box<dyn Send>, WatchError> {
    if state::scratch_dir().is_some() {
        return Ok(Box::new(on_step));
    }
    Ok(Box::new(ShortcutRecording::start(on_step)?))
}

/// 轻码虚拟麦克风驱动是否装好了。
pub(crate) fn driver_ready() -> bool {
    !matches!(sink::input_in_use(), Err(SinkError::DriverMissing))
}

/// 本应用是否已获得辅助功能权限。
pub(crate) fn accessibility_ready() -> bool {
    keys::accessibility_trusted(false)
}

/// 让系统弹出辅助功能的授权引导。
pub(crate) fn ask_for_accessibility() {
    keys::accessibility_trusted(true);
}
