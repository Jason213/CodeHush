//! 轻码在 macOS 上的原生能力：写入虚拟麦克风、向焦点窗口发键、权限检查、阻止休眠。
//!
//! 只在 macOS 上有内容；原生部分是 `native/` 下的 C 代码，这里是它的安全封装。
#![cfg(target_os = "macos")]

pub mod keys;
pub mod power;
pub mod record;
mod ring;
pub mod shortcut;
pub mod sink;

/// 从外部停止时等监听线程退出。若回调自己丢弃句柄，线程会在回调返回后完成清理。
fn join_watcher(worker: Option<std::thread::JoinHandle<()>>) {
    if let Some(worker) = worker
        && worker.thread().id() != std::thread::current().id()
    {
        let _ = worker.join();
    }
}
