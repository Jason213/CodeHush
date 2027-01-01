//! 对照旧轻码的 MacShortcutInterceptorTests，只输入合成的按键状态。

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use super::{Context, Event, Interceptor, Press, handle};
use crate::keys::{FLAG_COMMAND, FLAG_CONTROL, FLAG_OPTION};
use Event::{Down, Flags, Up};
use Press::{PassedThrough, Swallowed};

const DOWN: Event = Flags(54, FLAG_COMMAND);
const UP: Event = Flags(54, 0);
const PASS: (bool, Option<Press>) = (false, None);
const SWALLOW: (bool, Option<Press>) = (true, None);

/// 构造只匹配右 Command 的判定器，不触及系统权限或键盘。
fn command() -> Interceptor {
    Interceptor::new(54, FLAG_COMMAND)
}

#[test]
fn right_command_reports_swallowed_on_release() {
    let mut tap = command();
    assert_eq!(tap.handle(DOWN, || true), SWALLOW);
    assert_eq!(tap.handle(UP, || false), (true, Some(Swallowed)));
}

#[test]
fn combo_passes_through_without_replay() {
    let mut tap = command();
    assert_eq!(tap.handle(DOWN, || true), SWALLOW);
    assert_eq!(tap.handle(Down(8, FLAG_COMMAND, false), || true), PASS);
    assert_eq!(tap.handle(UP, || true), PASS);
    assert_eq!(tap.handle(DOWN, || true), SWALLOW);
}

/// 用右 Command 当普通修饰键(复制、粘贴)时，不能让待命中的持续收音开始一轮。
#[test]
fn a_combo_that_passes_through_is_not_a_talk_press() {
    let mut tap = command();
    assert_eq!(tap.handle(DOWN, || false), PASS);
    assert_eq!(tap.handle(Down(8, FLAG_COMMAND, false), || false), PASS);
    assert_eq!(tap.handle(Up(8), || false), PASS);
    assert_eq!(tap.handle(UP, || false), PASS);

    // 紧接着单独按一次，照常算数。
    assert_eq!(tap.handle(DOWN, || false), PASS);
    assert_eq!(tap.handle(UP, || false), (false, Some(PassedThrough)));
}

#[test]
fn release_of_an_earlier_key_does_not_make_a_combo() {
    let mut tap = command();
    tap.handle(DOWN, || true);
    assert_eq!(tap.handle(Up(0), || true), PASS);
    assert_eq!(tap.handle(UP, || true), (true, Some(Swallowed)));
}

#[test]
fn disabled_while_holding_reports_pass_through_once() {
    let mut tap = command();
    tap.handle(DOWN, || true);
    assert_eq!(tap.disabled(), Some(PassedThrough));
    assert_eq!(tap.disabled(), None);
    assert_eq!(tap.handle(UP, || true), PASS);
}

#[test]
fn disabled_while_idle_reports_nothing() {
    assert_eq!(command().disabled(), None);
}

/// 单独的修饰键要到松开才知道是不是组合键；普通键没有这个问题，按下就报告。
#[test]
fn pass_through_is_reported_once_it_is_certain() {
    let mut tap = command();
    assert_eq!(tap.handle(DOWN, || false), PASS);
    assert_eq!(tap.handle(UP, || true), (false, Some(PassedThrough)));

    let mut key = Interceptor::new(96, 0);
    assert_eq!(
        key.handle(Down(96, 0, false), || false),
        (false, Some(PassedThrough))
    );
    assert_eq!(key.handle(Up(96), || true), PASS);
}

/// 监听中断时不知道后面有没有组合别的键：宁可少算一次，也不把组合键当成说话。
#[test]
fn an_undecided_pass_through_is_dropped_when_the_watch_is_interrupted() {
    let mut tap = command();
    tap.handle(DOWN, || false);
    assert_eq!(tap.disabled(), None);
    assert_eq!(tap.handle(UP, || true), PASS);
}

#[test]
fn duplicate_down_does_not_ask_again_or_report_twice() {
    let mut tap = command();
    assert_eq!(tap.handle(DOWN, || false), PASS);
    assert_eq!(tap.handle(DOWN, || panic!("重复按下不应重新判断")), PASS);
    assert_eq!(tap.handle(UP, || false), (false, Some(PassedThrough)));
    assert_eq!(tap.handle(UP, || false), PASS);
}

#[test]
fn ordinary_shortcut_swallows_repeats_and_reports_on_key_up() {
    let mut tap = Interceptor::new(96, 0);
    assert_eq!(tap.handle(Down(96, 0, false), || true), SWALLOW);
    assert_eq!(tap.handle(Down(96, 0, true), || false), SWALLOW);
    assert_eq!(tap.handle(Up(96), || true), (true, Some(Swallowed)));
}

/// 录成两个修饰键一起按时，松开后按的那个就算完成，另一个可以还按着。
#[test]
fn modifiers_pressed_together_end_when_the_last_one_is_released() {
    let both = FLAG_CONTROL | FLAG_OPTION;
    let mut tap = Interceptor::new(58, both);
    assert_eq!(tap.handle(Flags(59, FLAG_CONTROL), || true), PASS);
    assert_eq!(tap.handle(Flags(58, both), || true), SWALLOW);
    assert_eq!(
        tap.handle(Flags(58, FLAG_CONTROL), || true),
        (true, Some(Swallowed))
    );
}

#[test]
fn unrelated_keys_are_untouched() {
    let mut tap = command();
    for event in [
        Down(0, 0, false),
        Flags(55, FLAG_COMMAND),
        Flags(54, FLAG_COMMAND | FLAG_CONTROL),
        UP,
    ] {
        assert_eq!(tap.handle(event, || panic!("不匹配时不应判断")), PASS);
    }
}

#[test]
fn right_control_ignores_repeats_and_decides_once_per_press() {
    let mut tap = Interceptor::new(62, FLAG_CONTROL);
    let mut calls = 0;
    let mut allow = || {
        calls += 1;
        true
    };
    assert_eq!(tap.handle(Flags(62, FLAG_CONTROL), &mut allow), SWALLOW);
    assert_eq!(tap.handle(Flags(62, FLAG_CONTROL), &mut allow), SWALLOW);
    assert_eq!(tap.handle(Down(8, FLAG_CONTROL, true), &mut allow), PASS);
    assert_eq!(
        tap.handle(Flags(62, 0), &mut allow),
        (true, Some(Swallowed))
    );
    assert_eq!(calls, 1);
}

#[test]
fn disabled_after_combo_does_not_report_a_shortcut() {
    let mut tap = command();
    tap.handle(DOWN, || true);
    tap.handle(Down(8, FLAG_COMMAND, false), || true);
    assert_eq!(tap.disabled(), None);
    assert_eq!(tap.handle(UP, || true), PASS);
}

#[test]
fn listen_only_always_passes_and_a_stopped_watch_ignores_new_events() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };

    let (events, received) = mpsc::channel();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let context = super::Context {
        ready: mpsc::sync_channel(1).0,
        stopped: Arc::new(AtomicBool::new(false)),
        interceptor: std::cell::RefCell::new(command()),
        may_swallow: Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            true
        }),
        on_press: Box::new(move |press| {
            let _ = events.send(press);
        }),
    };
    // 仅向 Rust 适配层送入合成参数，不创建系统事件或安装监听。
    let flags = |value, can_swallow| {
        super::handle(
            std::ptr::from_ref(&context).cast(),
            1,
            54,
            value,
            false,
            can_swallow,
        )
    };
    assert!(!flags(FLAG_COMMAND, false));
    assert!(!flags(0, false));
    assert_eq!(received.try_recv(), Ok(PassedThrough));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(flags(FLAG_COMMAND, true));
    context.stopped.store(true, Ordering::Release);
    assert!(!flags(0, true));
    assert!(!flags(FLAG_COMMAND, true));
    assert!(received.try_recv().is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn stopping_while_a_swallowed_key_is_down_gives_it_back_once() {
    let mut tap = command();
    tap.handle(DOWN, || true);
    assert_eq!(tap.abandon(), Some(Swallowed));
    assert_eq!(tap.abandon(), None);

    let mut key = Interceptor::new(96, 0);
    key.handle(Down(96, 0, false), || true);
    assert_eq!(key.abandon(), Some(Swallowed));
}

#[test]
fn stopping_gives_nothing_back_when_the_app_already_got_the_key() {
    let mut idle = command();
    assert_eq!(idle.abandon(), None);

    let mut passing = command();
    passing.handle(DOWN, || false);
    assert_eq!(passing.abandon(), None);

    let mut combo = command();
    combo.handle(DOWN, || true);
    combo.handle(Down(8, FLAG_COMMAND, false), || true);
    assert_eq!(combo.abandon(), None);
}

#[test]
fn a_stop_arriving_mid_decision_does_not_split_the_press() {
    let stopped = Arc::new(AtomicBool::new(false));
    let stopping = stopped.clone();
    let reported = Arc::new(Mutex::new(Vec::new()));
    let log = reported.clone();
    let context = Context {
        ready: mpsc::sync_channel(1).0,
        stopped,
        interceptor: RefCell::new(command()),
        // 正在判定这次按下时，另一个线程要求停止。
        may_swallow: Box::new(move || {
            stopping.store(true, Ordering::Release);
            true
        }),
        on_press: Box::new(move |press| log.lock().unwrap().push(press)),
    };

    let swallowed = handle(
        std::ptr::from_ref(&context).cast(),
        1,
        54,
        FLAG_COMMAND,
        false,
        true,
    );

    // 要么拦下并由应用补发，要么放行而不补发，不能既放行又补发。
    assert!(swallowed);
    assert_eq!(context.interceptor.into_inner().abandon(), Some(Swallowed));
    assert!(reported.lock().unwrap().is_empty());
}
