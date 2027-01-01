//! iOS、Android，以及电脑上的调试窗口。

use std::{future::Future, sync::OnceLock};

use ch_channel::rt::{JoinHandle, JoinSet};
use ch_client::PhoneStore;
use nsh_core::prelude::*;

pub(crate) use ch_client::NetDialer as Dialer;

/// 是不是网页版。网页版只有会话，没有麦克风模式和介绍两种用法的引导。
pub(crate) const WEB: bool = false;

/// 网络任务用的运行时。nsh 的 `background` 只能在任务里调用，组件渲染时没有运行时可用，所以自己建一个。
static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();

fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("ch-net")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
}

/// 在网络线程上运行一个任务。线程起不来时返回空。
pub(crate) fn run<F>(future: F) -> Option<JoinHandle<F::Output>>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().map(|runtime| runtime.spawn(future))
}

/// 与 [`run`] 相同，只是丢弃返回值就中止任务。
pub(crate) fn run_until_dropped<F>(future: F) -> Option<JoinSet<F::Output>>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let runtime = runtime()?;
    // 单独的任务丢弃后还会在后台跑完，`JoinSet` 丢弃时会中止里面的任务。
    let mut tasks = JoinSet::new();
    tasks.spawn_on(future, runtime.handle());
    Some(tasks)
}

/// 本机存储。没有应用的数据目录时返回空。
pub(crate) fn store() -> Option<PhoneStore> {
    // 联调时用环境变量指向一个临时数据目录：无界面的测试引擎没有应用自己的数据目录。
    std::env::var_os("CH_MOBILE_DATA_DIR")
        .map(std::path::PathBuf::from)
        .or_else(data_dir)
        .map(PhoneStore::new)
}

/// 本机在 Mac 的已配对设备列表里显示的名称。Mac 端按它选图标，改写法时同时改 `apps/mac/src/phones.rs`。
pub(crate) fn device_name() -> &'static str {
    if cfg!(target_os = "ios") {
        "iPhone"
    } else if cfg!(target_os = "android") {
        "Android 手机"
    } else {
        "调试窗口"
    }
}

/// 是不是应该先添加到主屏幕再配对。只有网页版会遇到。
pub(crate) fn install_first() -> bool {
    false
}

/// 键盘打开时，页面底部除了键盘还要让出多少。系统给的键盘高度已经包含了全部，不用再让。
pub(crate) fn above_keyboard() -> f32 {
    0.0
}

/// 跟着网页的动静。只有网页版需要。
pub(crate) fn follow() {}

/// 会话列表最上面的提示。只有网页版有。
pub(crate) fn home_notices() -> impl IntoElement {
    view()
}

/// 设置里的“提醒”。只有网页版有：手机应用一配对就申请通知权限。
pub(crate) fn alert_settings() -> impl IntoElement {
    view()
}
