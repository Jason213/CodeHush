//! 无界面的 Mac 端服务，联调用：连接本机 cmux，经中继服务已配对的手机。
//!
//! 用法：
//! `CH_RELAY_ACCESS_CODE=<访问码> cargo run -p ch-host --example hostd -- --relay ws://127.0.0.1:38543 --state <目录> [--name <名称>] [--socket <cmux 接口路径>]`
//!
//! 启动后打印一份配对文本(5 分钟内有效，只能用一次)，交给 `phonectl pair`。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ch_channel::{Identity, RelayConnection};
use ch_cmux::{RpcClient, SessionDirectory, SocketCmux, run_event_loop};
use ch_host::{HostService, PairedDevices};

/// 取命令行里某个选项后面的值。
fn option(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == name {
            return args.next();
        }
    }
    None
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let relay = option("--relay").ok_or("缺少 --relay")?;
    let state = PathBuf::from(option("--state").ok_or("缺少 --state")?);
    let name = option("--name").unwrap_or_else(|| "Mac".to_owned());
    let socket = option("--socket")
        .map(PathBuf::from)
        .unwrap_or_else(RpcClient::default_socket_path);
    // 访问码走环境变量，不出现在进程列表和命令历史里。
    let code =
        std::env::var("CH_RELAY_ACCESS_CODE").map_err(|_| "请设置环境变量 CH_RELAY_ACCESS_CODE")?;

    let identity = Identity::load_or_create(&state.join("identity.bin"))?;
    let devices = PairedDevices::load(state.join("devices.json"))?;
    let api = Arc::new(SocketCmux::new(RpcClient::new(&socket)));
    let directory = Arc::new(SessionDirectory::new(api.clone()));
    tokio::spawn(run_event_loop(directory.clone(), socket));
    let host = HostService::new(api, directory, identity, devices);

    println!(
        "{}",
        host.issue_pairing(&name, Some(relay.clone())).encode()
    );
    loop {
        match RelayConnection::connect(&relay, &code, host.device_id()).await {
            Ok(link) => {
                eprintln!("已连接中继");
                while let Ok((_, carrier)) = link.accept().await {
                    tokio::spawn(host.clone().serve(carrier));
                }
                eprintln!("与中继的连接已断开，3 秒后重连");
            }
            Err(error) => eprintln!("{error}，3 秒后重试"),
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}
