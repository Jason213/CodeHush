//! 屏幕常亮：持续收音只在应用位于前台时进行，屏幕一锁就中断，所以开着的时候不让屏幕自动熄灭。

/// 打开或关闭屏幕常亮。
#[cfg(target_os = "ios")]
pub(crate) fn keep(on: bool) {
    unsafe extern "C" {
        fn ch_keep_awake(on: bool);
    }
    // SAFETY: 桥接层只接收布尔值，设置操作转交主队列。
    unsafe { ch_keep_awake(on) };
}

/// 打开或关闭屏幕常亮。
#[cfg(target_os = "android")]
pub(crate) fn keep(on: bool) {
    if let Err(kind) = crate::android::keep_screen_on(on) {
        log::warn!(target: "codehush", "keep awake on={on}: {kind}");
    }
}

/// 电脑上的调试窗口不需要。
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) fn keep(_on: bool) {}
