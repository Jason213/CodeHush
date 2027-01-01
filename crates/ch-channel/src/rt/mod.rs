//! 计时和后台任务。原生平台上就是 tokio 的那几个；浏览器里没有 tokio 的运行时，换成用法相同的实现。
//!
//! 这里和 `ch-client` 的代码都从这里取，不直接用 `tokio::time`、`tokio::spawn`，才能在浏览器里跑。

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;
#[cfg(target_arch = "wasm32")]
pub use web::*;
