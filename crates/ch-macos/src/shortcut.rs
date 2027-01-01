//! Mac 上物理说话快捷键的监听与拦截。

use std::{
    cell::RefCell,
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use crate::keys::{self, Combo, own_flag};

#[cfg(test)]
mod tests;

/// 一次物理说话快捷键的处理结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// 已经交给系统，应用不应再补发。单独的修饰键松开时才报告，期间按了别的键就是组合键，不报告。
    PassedThrough,
    /// 按下和松开都已拦截，应用需要在尾音播放完后补发。
    Swallowed,
}

/// 系统报告的一次按键变化。
#[derive(Clone, Copy)]
pub(crate) enum Event {
    /// 键码为它的修饰键变了，现在按着的修饰键是后者。
    Flags(u16, u64),
    /// 按下普通键：键码、按着的修饰键、是否自动重复。
    Down(u16, u64, bool),
    /// 松开普通键。
    Up(u16),
}

#[derive(Clone, Copy)]
enum State {
    Idle,
    // 已经报告放行或已转为组合键，都要等本键松开，期间不再报告。
    Passing,
    // 修饰键已经放行，要等松开才知道它是单独按的，还是组合键的一部分。
    PassingModifier,
    HoldingModifier,
    HoldingKey,
}

/// 一次监听固定一个快捷键。输入只含键码、通用修饰位和重复标志。
struct Interceptor {
    key: u16,
    modifiers: u64,
    state: State,
}

impl Interceptor {
    /// 以指定键码和修饰位建立空闲的判定器，换键时整个更换。
    fn new(key: u16, modifiers: u64) -> Self {
        Self {
            key,
            modifiers,
            state: State::Idle,
        }
    }

    /// 返回是否吞掉本事件和要报告的按压结果。只在首次匹配按下时查询拦截策略。
    fn handle(
        &mut self,
        event: Event,
        may_swallow: impl FnOnce() -> bool,
    ) -> (bool, Option<Press>) {
        let released = match event {
            Event::Flags(code, flags) => {
                code == self.key && own_flag(code).is_some_and(|own| flags & own == 0)
            }
            Event::Up(code) => code == self.key,
            Event::Down(..) => false,
        };
        match self.state {
            State::Idle => {
                let matches = match event {
                    Event::Flags(code, flags) => {
                        code == self.key && self.modifiers != 0 && flags == self.modifiers
                    }
                    Event::Down(code, flags, false) => code == self.key && flags == self.modifiers,
                    _ => false,
                };
                if !matches {
                    return (false, None);
                }
                let modifier = matches!(event, Event::Flags(..));
                if !may_swallow() {
                    if modifier {
                        self.state = State::PassingModifier;
                        return (false, None);
                    }
                    self.state = State::Passing;
                    return (false, Some(Press::PassedThrough));
                }
                self.state = if modifier {
                    State::HoldingModifier
                } else {
                    State::HoldingKey
                };
                (true, None)
            }
            State::Passing => {
                if released {
                    self.state = State::Idle;
                }
                (false, None)
            }
            State::PassingModifier => {
                if released {
                    self.state = State::Idle;
                    return (false, Some(Press::PassedThrough));
                }
                if matches!(event, Event::Down(_, _, false)) {
                    self.state = State::Passing;
                }
                (false, None)
            }
            State::HoldingModifier => {
                if released {
                    self.state = State::Idle;
                    return (true, Some(Press::Swallowed));
                }
                // 只有另一键新按下才算组合键，之前按住的键松开或自动重复不算。
                if matches!(event, Event::Down(_, _, false)) {
                    self.state = State::Passing;
                }
                (
                    matches!(event, Event::Flags(code, _) if code == self.key),
                    None,
                )
            }
            State::HoldingKey => match event {
                Event::Up(code) if code == self.key => {
                    self.state = State::Idle;
                    (true, Some(Press::Swallowed))
                }
                Event::Down(code, ..) if code == self.key => (true, None),
                _ => (false, None),
            },
        }
    }

    /// 监听要停了。已经拦下、还没松开的那一次按键不会再经过这里，现在就报告，由应用补发。
    fn abandon(&mut self) -> Option<Press> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::HoldingModifier | State::HoldingKey => Some(Press::Swallowed),
            State::Idle | State::Passing | State::PassingModifier => None,
        }
    }

    /// 系统禁用监听时可能已放行按下事件。改为报告放行，避免恢复后再补发一次。
    ///
    /// 已经放行、还没分清是不是组合键的那一次不再报告：后面的按键可能看不到了。
    fn disabled(&mut self) -> Option<Press> {
        match self.state {
            State::HoldingModifier | State::HoldingKey => {
                self.state = State::Passing;
                Some(Press::PassedThrough)
            }
            State::PassingModifier => {
                self.state = State::Passing;
                None
            }
            State::Idle | State::Passing => None,
        }
    }
}

/// 无法启动物理快捷键监听的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WatchError {
    /// 没有辅助功能权限。调用方可在界面上提供授权入口。
    #[error("没有辅助功能权限")]
    NeedsAccessibility,
    /// 无法创建线程、事件监听或运行循环事件源。
    #[error("无法启动说话快捷键监听")]
    Failed,
}

unsafe extern "C" {
    fn ch_shortcut_run(
        context: *const c_void,
        key: u16,
        ready: extern "C" fn(*const c_void, *mut c_void) -> bool,
        handle: extern "C" fn(*const c_void, u32, u16, u64, bool, bool) -> bool,
    );
    fn ch_shortcut_stop(run_loop: *mut c_void);
}

/// 只用于请求停止的运行循环引用。C 端在交出引用前保留它，停止时释放。
pub(crate) struct RunLoop(pub(crate) NonNull<c_void>);

// SAFETY: 引用有独立的持有计数，仅用于可跨线程的排队与唤醒，不从其他线程访问事件源。
unsafe impl Send for RunLoop {}

/// 一条在独立线程上运行的键盘监听。丢弃时停止并等线程退出。
pub(crate) struct Tap {
    run_loop: RunLoop,
    stopped: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Tap {
    /// 在名为 `name` 的新线程上运行 `run`，等它交出运行循环后返回。`run` 要在监听结束后才返回，
    /// 并在监听建立时把运行循环发给第一个参数；第二个参数为真时应当尽快停下。
    ///
    /// # 错误
    /// 没有辅助功能权限，或线程、监听没有建立起来时返回原因。
    pub(crate) fn start(
        name: &str,
        run: impl FnOnce(mpsc::SyncSender<RunLoop>, Arc<AtomicBool>) + Send + 'static,
    ) -> Result<Self, WatchError> {
        if !keys::accessibility_trusted(false) {
            return Err(WatchError::NeedsAccessibility);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let stop_flag = stopped.clone();
        let worker = thread::Builder::new()
            .name(name.into())
            .spawn(move || run(sender, stop_flag))
            .map_err(|_| WatchError::Failed)?;
        match receiver.recv() {
            Ok(run_loop) => Ok(Self {
                run_loop,
                stopped,
                worker: Some(worker),
            }),
            Err(_) => {
                let _ = worker.join();
                Err(WatchError::Failed)
            }
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // SAFETY: 只有当前句柄拥有 ready 交出的引用，由停止函数消费一次。
        unsafe { ch_shortcut_stop(self.run_loop.0.as_ptr()) };
        crate::join_watcher(self.worker.take());
    }
}

/// 由监听线程独占。回调不会借用 ShortcutWatch 本身，允许回调内释放句柄。
struct Context {
    ready: mpsc::SyncSender<RunLoop>,
    stopped: Arc<AtomicBool>,
    interceptor: RefCell<Interceptor>,
    may_swallow: Box<dyn Fn() -> bool>,
    on_press: Box<dyn Fn(Press)>,
}

/// 事件源安装成功后向启动方转交运行循环。接收端已离开时返回假，由 C 端收回引用。
extern "C" fn ready(context: *const c_void, run_loop: *mut c_void) -> bool {
    // SAFETY: 仅在 ch_shortcut_run 内同步调用，context 位于本线程的调用栈上。
    let context = unsafe { &*context.cast::<Context>() };
    NonNull::new(run_loop).is_some_and(|ptr| context.ready.send(RunLoop(ptr)).is_ok())
}

/// 处理 C 端筛选后的物理事件。只读监听和停止后的事件一律放行。
///
/// 是否已经停止只在进来时看一次：判定、报告和返回值要一致。中途停止时如果改口放行，
/// 按键已经到了焦点应用，监听线程收尾时却还会报告它被拦下，应用就会多补发一次。
extern "C" fn handle(
    context: *const c_void,
    kind: u32,
    code: u16,
    flags: u64,
    repeat: bool,
    can_swallow: bool,
) -> bool {
    // SAFETY: C 只在注册的运行循环中调用，退出循环后先移除事件源再返回 Rust。
    let context = unsafe { &*context.cast::<Context>() };
    // 应用回调不能把 panic 带过 C 边界。失败时放行，避免阻断实体键盘输入。
    catch_unwind(AssertUnwindSafe(|| {
        if context.stopped.load(Ordering::Acquire) {
            return false;
        }
        let Ok(mut interceptor) = context.interceptor.try_borrow_mut() else {
            return false;
        };
        // 与 native/keys.c 中的 CH_DISABLED、CH_FLAGS、CH_DOWN、CH_UP 一一对应。
        let allow = || can_swallow && (context.may_swallow)();
        let (swallow, press) = match kind {
            0 => (false, interceptor.disabled()),
            1 => interceptor.handle(Event::Flags(code, flags), allow),
            2 => interceptor.handle(Event::Down(code, flags, repeat), allow),
            3 => interceptor.handle(Event::Up(code), allow),
            _ => return false,
        };
        drop(interceptor);
        if let Some(press) = press {
            (context.on_press)(press);
        }
        can_swallow && swallow
    }))
    .unwrap_or(false)
}

/// 一条物理说话快捷键监听。丢弃时停止；用户这时还按着一次已经拦下的，丢弃返回之前报告它。
/// 丢弃返回之后不再调用应用回调。
pub struct ShortcutWatch {
    _tap: Tap,
}

impl ShortcutWatch {
    /// 在独立线程监听 key。只有能拦截且首次匹配按下时才调用
    /// may_swallow。放行时立即调用 on_press，拦截时等松开再报告。两个回调均不得阻塞。
    ///
    /// # 错误
    /// 没有辅助功能权限时返回 [WatchError::NeedsAccessibility]，不弹授权框。
    /// 连只读监听也无法建立时返回 [WatchError::Failed]。
    pub fn start(
        key: Combo,
        may_swallow: impl Fn() -> bool + Send + Sync + 'static,
        on_press: impl Fn(Press) + Send + Sync + 'static,
    ) -> Result<Self, WatchError> {
        let interceptor = Interceptor::new(key.key_code, key.modifiers);
        let tap = Tap::start("ch-shortcut", move |ready_sender, stopped| {
            let context = Context {
                ready: ready_sender,
                stopped,
                interceptor: RefCell::new(interceptor),
                may_swallow: Box::new(may_swallow),
                on_press: Box::new(on_press),
            };
            // SAFETY: context 在运行循环返回前一直存活，只允许本线程上的两个回调访问。
            unsafe {
                ch_shortcut_run(
                    std::ptr::from_ref(&context).cast(),
                    key.key_code,
                    ready,
                    handle,
                );
            }
            if let Some(press) = context.interceptor.into_inner().abandon() {
                (context.on_press)(press);
            }
        })?;
        Ok(Self { _tap: tap })
    }
}
