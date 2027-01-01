//! 网页版：在浏览器里运行，由 Mac 上的轻码提供网页。

mod alerts;
mod camera;
mod link;
mod place;
mod random;

use std::future::Future;

use ch_channel::rt::{self, JoinHandle, JoinSet};
use ch_client::PhoneStore;
use wasm_bindgen::prelude::*;

pub(crate) use alerts::{alert_settings, follow, home_notices};
pub(crate) use camera::scan;
pub(crate) use link::PageDialer as Dialer;

/// 是不是网页版。网页版只有会话，没有麦克风模式和介绍两种用法的引导。
pub(crate) const WEB: bool = true;

#[wasm_bindgen(inline_js = r#"
export function device() {
  // iPad 默认自称 Mac，用触摸点数认出来。
  const agent = navigator.userAgent;
  if (/iPhone/.test(agent)) return 'iPhone';
  if (/iPad/.test(agent) || (/Macintosh/.test(agent) && navigator.maxTouchPoints > 1)) return 'iPad';
  return /Android/.test(agent) ? 'Android' : '';
}
export function in_browser_tab() { return navigator.standalone === false; }
"#)]
extern "C" {
    fn device() -> String;
    fn in_browser_tab() -> bool;
}

/// 在页面的事件循环里运行一个任务。
pub(crate) fn run<F>(future: F) -> Option<JoinHandle<F::Output>>
where
    F: Future + 'static,
    F::Output: 'static,
{
    Some(rt::spawn(future))
}

/// 与 [`run`] 相同，只是丢弃返回值就中止任务。
pub(crate) fn run_until_dropped<F>(future: F) -> Option<JoinSet<F::Output>>
where
    F: Future + 'static,
    F::Output: 'static,
{
    let mut tasks = JoinSet::new();
    tasks.spawn(future);
    Some(tasks)
}

/// 本机存储，在浏览器的本地存储里。
pub(crate) fn store() -> Option<PhoneStore> {
    Some(PhoneStore::in_place(place::Browser))
}

/// 本机在 Mac 的已配对设备列表里显示的名称。Mac 端按它选图标，改写法时同时改 `apps/mac/src/phones.rs`。
pub(crate) fn device_name() -> &'static str {
    match device().as_str() {
        "iPhone" => "iPhone 网页版",
        "iPad" => "iPad 网页版",
        "Android" => "Android 网页版",
        _ => "浏览器网页版",
    }
}

/// 是不是应该先添加到主屏幕再配对。
///
/// iPhone 上从主屏幕打开的网页和浏览器里的各存各的，先在浏览器里配对，添加以后还得再配一次；
/// 图标角标和锁屏提醒也只有从主屏幕打开的才有。
pub(crate) fn install_first() -> bool {
    matches!(device().as_str(), "iPhone" | "iPad") && in_browser_tab()
}

/// 键盘打开时，页面底部除了键盘还要让出多少。
///
/// iOS 26 起键盘上方浮着一条工具栏，盖住网页却不算在键盘高度里，实测要让 52。
pub(crate) fn above_keyboard() -> f32 {
    if matches!(device().as_str(), "iPhone" | "iPad") {
        52.0
    } else {
        0.0
    }
}
