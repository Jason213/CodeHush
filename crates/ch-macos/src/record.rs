//! 录制说话快捷键：录制期间键盘输入都交给这里，不会触发听写软件或别的应用。

use std::cell::RefCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use crate::keys::{Combo, FLAG_FN, carries_fn, own_flag};
use crate::shortcut::{Event, RunLoop, Tap, WatchError};

#[cfg(test)]
mod tests;

/// 单按时表示放弃录制的键：退格、Esc、向前删除。
const CANCEL_KEYS: [u16; 3] = [51, 53, 117];

/// 录制的进展。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 按下了这些键，还没有全部松开。
    Pressed(Combo),
    /// 全部松开，录完了。
    Recorded(Combo),
    /// 单按 Esc、退格或向前删除，放弃这次录制。
    Cancelled,
}

/// 从按键变化里认出要录的键。按下普通键就定下来；只按修饰键时，取最后按下的那个和当时按着的全部修饰键。
#[derive(Default)]
struct Recorder {
    chosen: Option<Combo>,
    /// 已经按过普通键，后面的按键不再改变结果。
    settled: bool,
    cancelled: bool,
    /// 录制中按下、还没松开的普通键。
    down: Vec<u16>,
    /// 还按着的修饰键。
    held: u64,
}

impl Recorder {
    fn handle(&mut self, event: Event) -> Option<Step> {
        match event {
            Event::Flags(code, flags) => {
                self.held = flags;
                let pressed = own_flag(code).is_some_and(|own| flags & own != 0);
                if pressed && !self.settled {
                    return Some(self.choose(code, flags));
                }
            }
            Event::Down(code, flags, false) => {
                self.down.push(code);
                if self.settled {
                    return None;
                }
                self.settled = true;
                let modified = flags != if carries_fn(code) { FLAG_FN } else { 0 };
                if !modified && CANCEL_KEYS.contains(&code) {
                    self.cancelled = true;
                    return None;
                }
                return Some(self.choose(code, flags));
            }
            Event::Up(code) if self.down.contains(&code) => self.down.retain(|key| *key != code),
            Event::Down(..) | Event::Up(_) => return None,
        }
        if self.held != 0 || !self.down.is_empty() {
            return None;
        }
        if self.cancelled {
            return Some(Step::Cancelled);
        }
        self.chosen.map(Step::Recorded)
    }

    fn choose(&mut self, key_code: u16, modifiers: u64) -> Step {
        let combo = Combo {
            key_code,
            modifiers,
        };
        self.chosen = Some(combo);
        Step::Pressed(combo)
    }
}

unsafe extern "C" {
    fn ch_record_run(
        context: *const c_void,
        ready: extern "C" fn(*const c_void, *mut c_void) -> bool,
        handle: extern "C" fn(*const c_void, u32, u16, u64, bool) -> bool,
    );
}

/// 由录制线程独占。
struct Context {
    ready: mpsc::SyncSender<RunLoop>,
    stopped: Arc<AtomicBool>,
    recorder: RefCell<Recorder>,
    on_step: Box<dyn Fn(Step)>,
}

extern "C" fn ready(context: *const c_void, run_loop: *mut c_void) -> bool {
    // SAFETY: 仅在 ch_record_run 内同步调用，context 位于本线程的调用栈上。
    let context = unsafe { &*context.cast::<Context>() };
    NonNull::new(run_loop).is_some_and(|ptr| context.ready.send(RunLoop(ptr)).is_ok())
}

/// 处理一次按键。返回假表示录制到此为止，由 C 端停止监听。
extern "C" fn handle(
    context: *const c_void,
    kind: u32,
    code: u16,
    flags: u64,
    repeat: bool,
) -> bool {
    // SAFETY: C 只在注册的运行循环中调用，退出循环后先移除事件源再返回 Rust。
    let context = unsafe { &*context.cast::<Context>() };
    // 应用回调不能把 panic 带过 C 边界。失败时结束录制，把键盘还给用户。
    catch_unwind(AssertUnwindSafe(|| {
        if context.stopped.load(Ordering::Acquire) {
            return false;
        }
        // 与 native/keys.c 中的 CH_FLAGS、CH_DOWN、CH_UP 一一对应。
        let event = match kind {
            1 => Event::Flags(code, flags),
            2 => Event::Down(code, flags, repeat),
            _ => Event::Up(code),
        };
        let step = context.recorder.borrow_mut().handle(event);
        if let Some(step) = step {
            (context.on_step)(step);
        }
        !matches!(step, Some(Step::Recorded(_) | Step::Cancelled))
    }))
    .unwrap_or(false)
}

/// 正在进行的一次录制。录完或取消后自己停止监听；提前丢弃就是放弃录制，返回之前键盘已经恢复正常。
pub struct ShortcutRecording {
    _tap: Tap,
}

impl ShortcutRecording {
    /// 开始录制。在此期间所有键盘输入都被拦下，其他应用收不到；轻码自己替手机发出的按键除外。
    ///
    /// `on_step` 在录制线程上调用，不得阻塞。报告 [`Step::Recorded`] 或 [`Step::Cancelled`] 之后不再调用，并被丢弃。
    ///
    /// # 错误
    /// 没有辅助功能权限时返回 [`WatchError::NeedsAccessibility`]，不弹授权框；
    /// 无法建立监听时返回 [`WatchError::Failed`]。
    pub fn start(on_step: impl Fn(Step) + Send + 'static) -> Result<Self, WatchError> {
        let tap = Tap::start("ch-record", move |ready_sender, stopped| {
            let context = Context {
                ready: ready_sender,
                stopped,
                recorder: RefCell::default(),
                on_step: Box::new(on_step),
            };
            // SAFETY: context 在运行循环返回前一直存活，只允许本线程上的两个回调访问。
            unsafe { ch_record_run(std::ptr::from_ref(&context).cast(), ready, handle) };
        })?;
        Ok(Self { _tap: tap })
    }
}
