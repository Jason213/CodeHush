//! 把 `ch-host` 的运行时状态变成界面信号，并提供界面要用的读写函数。

use std::sync::{Arc, OnceLock};

use ch_channel::DeviceId;
use ch_cmux::{RpcClient, SessionDirectory, SocketCmux, run_event_loop};
use ch_host::{
    HostRuntime, HostState, HostStore, HttpCourier, LaunchCommands, Tailscale, TalkShortcut,
    ThisMac, Tunnel,
};
use nsh_core::prelude::*;

type Host = Arc<HostRuntime<SocketCmux>>;

/// 进程里唯一的运行时。连接任务跑在下面的线程里，界面线程只调用它的方法。
static HOST: OnceLock<Host> = OnceLock::new();

/// 网络任务用的线程。nsh 的 `background` 只能在任务里调用，组件渲染时没有运行时可用，所以自己建一个。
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

#[derive(Clone, PartialEq, Default)]
struct Ui {
    /// 运行时的状态，启动完成前为空。
    host: Option<HostState>,
    /// 无法启动的原因，出现时界面只显示它。
    fatal: Option<String>,
}

fn ui() -> Signal<Ui> {
    global::<Ui>()
}

/// 这台 Mac 在系统设置里的“电脑名称”，取不到时用“Mac”。
fn computer_name() -> String {
    std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Mac".to_owned())
}

/// 联调时用环境变量指定的临时数据目录，不动正式的配对和设置。平时为空。
pub(crate) fn scratch_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("CH_MAC_DATA_DIR").map(std::path::PathBuf::from)
}

/// 打包进应用的网页版在哪里，由 `scripts/build_web.sh` 生成。没有带上时为空。
///
/// 用 `nsh run` 调试时应用包里没有它，要用环境变量指定。
fn site_dir() -> Option<std::path::PathBuf> {
    let packed = || {
        let program = std::env::current_exe().ok()?;
        Some(program.parent()?.parent()?.join("Resources/nsh/assets/web"))
    };
    std::env::var_os("CH_MAC_WEB_DIR")
        .map(std::path::PathBuf::from)
        .or_else(packed)
        .filter(|dir| dir.join("index.html").is_file())
}

/// 启动运行时并把它的状态接到信号上。由根组件调用一次，重复调用无效。
///
/// 每次有新的状态到达时调用 `on_state`，包括第一份。
pub(crate) fn start(mut on_state: impl FnMut(&HostState) + 'static) {
    let ui = ui();
    let fail = move |message: &str| ui.update(|ui| ui.fatal = Some(message.to_owned()));
    let Some(dir) = scratch_dir().or_else(data_dir) else {
        return fail("无法打开应用的数据目录");
    };
    // 根组件被重新创建时沿用已有的运行时，不再起第二组连接任务。
    let existing = HOST.get().cloned();
    let Some(runtime) = runtime() else {
        return fail("无法启动网络线程");
    };
    let task = runtime.spawn(async move {
        if let Some(host) = existing {
            return Ok(host);
        }
        let socket = RpcClient::default_socket_path();
        let api = Arc::new(SocketCmux::new(RpcClient::new(&socket)));
        let directory = Arc::new(SessionDirectory::new(api.clone()));
        tokio::spawn(run_event_loop(directory.clone(), socket));
        let host = HostRuntime::start(
            HostStore::new(dir),
            api,
            directory,
            Some(Arc::new(crate::mic::MacMic)),
        )?;
        if let Some(site) = site_dir() {
            // 联调时不动用户的 Tailscale 设置，网址只在这台 Mac 上打得开。
            let tunnel: Arc<dyn Tunnel> = match scratch_dir() {
                Some(_) => Arc::new(ThisMac),
                None => Arc::new(Tailscale),
            };
            // 出错时只是没有网页版，不影响其他功能。
            let _ = host.offer_web(site, tunnel, Arc::new(HttpCourier));
        }
        // 第一次启动时用系统里的电脑名称，之后以用户填写的为准。
        let settings = host.state().borrow().settings.clone();
        if settings.mac_name.is_empty() {
            host.save_settings(&computer_name(), &settings.relay, &settings.access_code)?;
        }
        std::io::Result::Ok(host)
    });
    spawn(async move {
        let host = match task.await {
            Ok(Ok(host)) => host,
            _ => return fail("无法读取本机保存的配对信息和设置"),
        };
        let host = HOST.get_or_init(|| host).clone();
        let mut states = host.state();
        loop {
            let latest = states.borrow_and_update().clone();
            on_state(&latest);
            if ui.with_untracked(|ui| ui.host.as_ref() != Some(&latest)) {
                ui.update(|ui| ui.host = Some(latest));
            }
            if states.changed().await.is_err() {
                break;
            }
        }
    });
}

/// 无法启动的原因。在绑定里调用会被跟踪，下同。
pub(crate) fn fatal() -> Option<String> {
    ui().with(|ui| ui.fatal.clone())
}

/// 运行时的状态，启动完成前为空。
pub(crate) fn host() -> Option<HostState> {
    ui().with(|ui| ui.host.clone())
}

/// 运行时的状态，不建立跟踪。用于事件处理和只读一次的初始值。
pub(crate) fn host_untracked() -> Option<HostState> {
    ui().with_untracked(|ui| ui.host.clone())
}

fn ready() -> Result<&'static Host, String> {
    HOST.get().ok_or_else(|| "尚未就绪".to_owned())
}

/// 打开或关闭网页版。失败时给出可以直接显示的原因。
pub(crate) fn set_web_enabled(enabled: bool) -> Result<(), String> {
    ready()?
        .set_web_enabled(enabled)
        .map_err(|_| "开关已生效，但无法保存，下次启动会恢复原来的值".to_owned())
}

/// 打开或关闭“允许手机输入和答复”。失败时给出可以直接显示的原因。
pub(crate) fn set_input_allowed(allowed: bool) -> Result<(), String> {
    ready()?
        .set_input_allowed(allowed)
        .map_err(|_| "开关已生效，但无法保存，下次启动会恢复原来的值".to_owned())
}

/// 打开或关闭“不让这台 Mac 休眠”。失败时给出可以直接显示的原因。
pub(crate) fn set_keep_awake(awake: bool) -> Result<(), String> {
    ready()?
        .set_keep_awake(awake)
        .map_err(|_| "开关已生效，但无法保存，下次启动会恢复原来的值".to_owned())
}

/// 保存这台 Mac 在手机上显示的名称。失败时给出可以直接显示的原因。
pub(crate) fn save_mac_name(mac_name: &str) -> Result<(), String> {
    let host = ready()?;
    let settings = host.state().borrow().settings.clone();
    host.save_settings(mac_name, &settings.relay, &settings.access_code)
        .map_err(|_| "设置已生效，但无法保存，下次启动会恢复原来的值".to_owned())
}

/// 设置麦克风模式的说话快捷键，空表示不发送。失败时给出可以直接显示的原因。
pub(crate) fn set_talk_shortcut(shortcut: Option<TalkShortcut>) -> Result<(), String> {
    ready()?
        .set_talk_shortcut(shortcut)
        .map_err(|_| "选择已生效，但无法保存，下次启动会恢复原来的值".to_owned())
}

/// 保存手机新建会话时启动其中一种 agent 的命令，另一种不变。
///
/// 返回去掉首尾空白以后实际保存的内容，失败时给出可以直接显示的原因。
pub(crate) fn save_launch_command(
    typed: &str,
    part: fn(&mut LaunchCommands) -> &mut String,
) -> Result<String, String> {
    let host = ready()?;
    // 从运行时取另一种命令：界面上的那份晚一步才更新，接连保存两种时，后一次会把前一次改回去。
    let mut commands = host.state().borrow().settings.commands.clone();
    *part(&mut commands) = typed.to_owned();
    let mut commands = LaunchCommands::new(&commands.claude_code, &commands.codex);
    host.set_launch_commands(commands.clone())
        .map_err(|_| "命令已生效，但无法保存，下次启动会恢复原来的值".to_owned())?;
    Ok(std::mem::take(part(&mut commands)))
}

/// 生成一份配对文本。没有任何可以连接的地址，或尚未就绪时返回空。
pub(crate) fn issue_pairing() -> Option<String> {
    HOST.get()?.issue_pairing()
}

/// 撤销一台手机的配对。失败时给出可以直接显示的原因。
pub(crate) fn revoke(device_id: DeviceId) -> Result<(), String> {
    ready()?
        .revoke(device_id)
        .map_err(|_| "无法更新配对清单".to_owned())
}
