//! 命令行“手机”，联调用：经中继连接 `hostd`，查看会话并向指定会话输入。
//!
//! 用法(访问码放在环境变量 `CH_RELAY_ACCESS_CODE` 里)：
//! - `phonectl --state <目录> pair <配对文本>`
//! - `phonectl --state <目录> list`
//! - `phonectl --state <目录> read <surface> [行数]`
//! - `phonectl --state <目录> send <surface> <文字>`
//! - `phonectl --state <目录> key <surface> <enter|escape>`
//! - `phonectl --state <目录> watch`

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ch_channel::{DeviceId, Identity, PairingPayload, RelayConnection};
use ch_client::PhoneClient;
use ch_proto::{Key, Request, Response, SessionState, Snapshot};
use serde::{Deserialize, Serialize};

type Failure = Box<dyn std::error::Error>;

const WAIT: Duration = Duration::from_secs(10);

/// 配对成功后保存的 Mac 信息。
#[derive(Serialize, Deserialize)]
struct SavedMac {
    mac_id: DeviceId,
    mac_name: String,
    mac_public_key: [u8; 32],
    relay: String,
}

fn state_label(state: SessionState) -> &'static str {
    match state {
        SessionState::Running => "运行中",
        SessionState::Idle => "空闲",
        SessionState::WaitingForUser => "等待确认",
        SessionState::Unknown => "未知",
    }
}

fn print_snapshot(snapshot: &Snapshot) {
    if !snapshot.cmux_available {
        println!("cmux 未运行");
        return;
    }
    println!(
        "待你确认 {}　输入{}",
        PhoneClient::pending(snapshot).len(),
        if snapshot.input_allowed {
            "已允许"
        } else {
            "已被 Mac 关闭"
        }
    );
    for workspace in &snapshot.workspaces {
        println!("{}", workspace.title);
        for session in &workspace.sessions {
            let kind = if session.is_agent { "agent" } else { "终端" };
            println!(
                "  [{}] {} ({kind})  {}",
                state_label(session.state),
                session.title,
                session.surface_id
            );
        }
    }
}

async fn first_snapshot(client: &PhoneClient) -> Result<Arc<Snapshot>, Failure> {
    let mut snapshots = client.snapshots();
    let current =
        tokio::time::timeout(WAIT, snapshots.wait_for(|snapshot| snapshot.is_some())).await??;
    current.clone().ok_or_else(|| "没有收到快照".into())
}

/// 在快照里找到会话所属的工作区，发送时一并带上，防止投错。
fn workspace_of(snapshot: &Snapshot, surface_id: &str) -> Result<String, Failure> {
    snapshot
        .workspaces
        .iter()
        .flat_map(|workspace| &workspace.sessions)
        .find(|session| session.surface_id == surface_id)
        .map(|session| session.workspace_id.clone())
        .ok_or_else(|| "列表里没有这个会话".into())
}

fn report(response: Response) -> Result<(), Failure> {
    match response {
        Response::Done => {
            println!("已完成");
            Ok(())
        }
        Response::Typed => {
            println!("已输入，没有提交");
            Ok(())
        }
        Response::Terminal { text, .. } => {
            println!("{text}");
            Ok(())
        }
        Response::Error { code, message } => Err(format!("{message}({code:?})").into()),
        other => Err(format!("意外的应答：{other:?}").into()),
    }
}

async fn run(
    state: &Path,
    relay_override: Option<String>,
    command: &[String],
) -> Result<(), Failure> {
    let code =
        std::env::var("CH_RELAY_ACCESS_CODE").map_err(|_| "请设置环境变量 CH_RELAY_ACCESS_CODE")?;
    let identity = Identity::load_or_create(&state.join("identity.bin"))?;
    let saved_path = state.join("mac.json");
    let name = command.first().map(String::as_str).unwrap_or_default();

    if name == "pair" {
        let payload = PairingPayload::decode(command.get(1).ok_or("缺少配对文本")?)?;
        let relay = relay_override
            .or_else(|| payload.relay.clone())
            .ok_or("配对文本里没有中继地址，请用 --relay 指定")?;
        let link = RelayConnection::connect(&relay, &code, identity.device_id).await?;
        let pairing = PhoneClient::pair(
            link.carrier_to(payload.mac_id),
            &identity,
            &payload,
            "phonectl",
        );
        let client = tokio::time::timeout(WAIT, pairing).await??;
        let saved = SavedMac {
            mac_id: payload.mac_id,
            mac_name: payload.mac_name.clone(),
            mac_public_key: payload.mac_public_key,
            relay,
        };
        std::fs::write(&saved_path, serde_json::to_vec_pretty(&saved)?)?;
        println!("已配对：{}", payload.mac_name);
        print_snapshot(&*first_snapshot(&client).await?);
        return Ok(());
    }

    let saved: SavedMac = serde_json::from_slice(
        &std::fs::read(&saved_path).map_err(|_| "尚未配对，请先执行 pair")?,
    )?;
    let relay = relay_override.unwrap_or(saved.relay);
    let link = RelayConnection::connect(&relay, &code, identity.device_id).await?;
    let resuming = PhoneClient::resume(
        link.carrier_to(saved.mac_id),
        &identity,
        saved.mac_public_key,
    );
    let client = tokio::time::timeout(WAIT, resuming).await??;
    let snapshot = first_snapshot(&client).await?;
    let surface = || command.get(1).cloned().ok_or("缺少 surface 标识");

    match name {
        "list" => print_snapshot(&snapshot),
        "read" => {
            let lines = command
                .get(2)
                .and_then(|text| text.parse().ok())
                .unwrap_or(40);
            report(
                client
                    .request(Request::ReadTerminal {
                        surface_id: surface()?,
                        lines,
                    })
                    .await?,
            )?;
        }
        "send" => {
            let surface_id = surface()?;
            let request = Request::SendText {
                workspace_id: workspace_of(&snapshot, &surface_id)?,
                surface_id,
                text: command.get(2).cloned().ok_or("缺少要发送的文字")?,
                submit: true,
            };
            report(client.request(request).await?)?;
        }
        "key" => {
            let surface_id = surface()?;
            let key = match command.get(2).map(String::as_str) {
                Some("enter") => Key::Enter,
                Some("escape") => Key::Escape,
                _ => return Err("按键只能是 enter 或 escape".into()),
            };
            let request = Request::SendKey {
                workspace_id: workspace_of(&snapshot, &surface_id)?,
                surface_id,
                key,
            };
            report(client.request(request).await?)?;
        }
        "watch" => {
            let mut snapshots = client.snapshots();
            print_snapshot(&snapshot);
            while snapshots.changed().await.is_ok() {
                let Some(current) = snapshots.borrow_and_update().clone() else {
                    continue;
                };
                println!("---");
                print_snapshot(&current);
            }
        }
        _ => return Err("未知命令，可用：pair、list、read、send、key、watch".into()),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let mut state = None;
    let mut relay = None;
    let mut command = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--state" => state = args.next(),
            "--relay" => relay = args.next(),
            _ => command.push(arg),
        }
    }
    let Some(state) = state else {
        eprintln!("缺少 --state <目录>");
        return std::process::ExitCode::from(2);
    };
    match run(Path::new(&state), relay, &command).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
