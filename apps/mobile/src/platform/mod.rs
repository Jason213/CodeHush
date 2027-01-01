//! 手机应用和网页版不一样的地方：怎么连 Mac、东西存在哪、后台任务怎么跑，以及有没有麦克风模式。
//! 页面代码只从这里取，不写平台判断。

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::*;
#[cfg(target_arch = "wasm32")]
pub(crate) use web::*;
