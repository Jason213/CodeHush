//! 手机端与 Mac 端服务的端到端测试：内存承载或本机中继，cmux 用内存里的假实现。

use base64::Engine as _;
use std::sync::Arc;
use std::time::Duration;

use ch_channel::{ChannelError, DeviceId, Identity, RelayConnection, memory_pair};
use ch_client::{ClientError, PhoneClient};
use ch_cmux::testing::{FakeCmux, SentInput, idle_agent};
use ch_cmux::{
    CmuxApi, InputState, Lifecycle, PromptState, SessionDirectory, TerminalKey, Transcript,
    TranscriptFormat,
};
use ch_host::{HostService, LaunchCommands, PairedDevices};
use ch_proto::{ErrorCode, Key, Launch, Place, Request, Response, SessionState, Snapshot, Speaker};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);

struct World {
    fake: Arc<FakeCmux>,
    directory: Arc<SessionDirectory<FakeCmux>>,
    host: Arc<HostService<FakeCmux>>,
}

fn dialog() -> InputState {
    InputState {
        agent: true,
        lifecycle: Lifecycle::NeedsInput,
        prompt: PromptState::Dialog,
        blocks_typing: true,
    }
}

async fn world() -> World {
    let fake = Arc::new(FakeCmux::new());
    fake.add_workspace("W1", "接口限流改造");
    fake.add_workspace("W2", "日志排查");
    fake.add_session("W1", "S1", "Claude Code", idle_agent());
    fake.add_session("W1", "S2", "Codex", idle_agent());
    fake.add_session("W2", "S3", "终端", idle_agent());
    let directory = Arc::new(SessionDirectory::new(fake.clone()));
    directory.refresh_all().await;
    let host = HostService::new(
        fake.clone(),
        directory.clone(),
        Identity::generate().unwrap(),
        PairedDevices::in_memory(),
    );
    World {
        fake,
        directory,
        host,
    }
}

impl World {
    /// 用一份新的配对信息配对一台手机。
    async fn pair(&self, phone: &Identity) -> Result<PhoneClient, ClientError> {
        let payload = self.host.issue_pairing("黄小五的 MacBook Pro", None);
        let (a, b) = memory_pair();
        tokio::spawn(self.host.clone().serve(b));
        PhoneClient::pair(a, phone, &payload, "黄小五的 iPhone").await
    }

    async fn resume(
        &self,
        phone: &Identity,
        mac_key: [u8; 32],
    ) -> Result<PhoneClient, ClientError> {
        let (a, b) = memory_pair();
        tokio::spawn(self.host.clone().serve(b));
        PhoneClient::resume(a, phone, mac_key).await
    }

    fn mac_key(&self) -> [u8; 32] {
        self.host.issue_pairing("x", None).mac_public_key
    }
}

async fn first_snapshot(client: &PhoneClient) -> Arc<Snapshot> {
    let mut snapshots = client.snapshots();
    let current = timeout(WAIT, snapshots.wait_for(|snapshot| snapshot.is_some()))
        .await
        .unwrap()
        .unwrap();
    current.clone().unwrap()
}

fn send_text(surface: &str, workspace: &str, text: &str, submit: bool) -> Request {
    Request::SendText {
        surface_id: surface.to_owned(),
        workspace_id: workspace.to_owned(),
        text: text.to_owned(),
        submit,
    }
}

/// 整段送进某个会话的一段文字。
fn pasted(surface: &str, text: &str, submit: bool) -> (String, SentInput) {
    let text = text.to_owned();
    (surface.to_owned(), SentInput::Paste { text, submit })
}

fn error_code(response: Response) -> ErrorCode {
    match response {
        Response::Error { code, .. } => code,
        other => panic!("应返回错误，实际为 {other:?}"),
    }
}

#[tokio::test]
async fn pair_then_get_snapshot() {
    let world = world().await;
    let phone = Identity::generate().unwrap();

    let client = world.pair(&phone).await.unwrap();
    let pushed = first_snapshot(&client).await;
    let Response::Snapshot(requested) = client.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };

    assert_eq!(*pushed, requested);
    assert!(requested.cmux_available && requested.input_allowed);
    assert_eq!(requested.workspaces.len(), 2);
    assert_eq!(requested.workspaces[0].title, "接口限流改造");
    assert_eq!(requested.workspaces[0].sessions.len(), 2);
    assert_eq!(
        requested.workspaces[0].sessions[0].state,
        SessionState::Idle
    );
    assert_eq!(world.host.paired_devices()[0].name, "黄小五的 iPhone");
    assert_eq!(world.host.paired_devices()[0].device_id, phone.device_id);
}

#[tokio::test]
async fn asking_for_the_snapshot_reads_cmux_again() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    first_snapshot(&client).await;

    // cmux 里多了一个会话，但没有任何事件让 Mac 端知道。
    world
        .fake
        .add_session("W2", "S4", "刚打开的终端", idle_agent());
    let Response::Snapshot(requested) = client.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };

    let titles: Vec<_> = requested.workspaces[1]
        .sessions
        .iter()
        .map(|session| session.title.as_str())
        .collect();
    assert_eq!(titles, ["终端", "刚打开的终端"]);
    // 推送的那一份也跟上，手机的列表用的是它。
    let mut snapshots = client.snapshots();
    timeout(
        WAIT,
        snapshots.wait_for(|snapshot| snapshot.as_deref() == Some(&requested)),
    )
    .await
    .expect("应推送新的清单")
    .unwrap();
}

#[tokio::test]
async fn resume_with_paired_key_succeeds_and_unpaired_is_rejected() {
    let world = world().await;
    let phone = Identity::generate().unwrap();
    drop(world.pair(&phone).await.unwrap());

    let again = world.resume(&phone, world.mac_key()).await.unwrap();
    assert!(matches!(
        again.request(Request::Ping).await.unwrap(),
        Response::Pong
    ));

    let stranger = Identity::generate().unwrap();
    let refused = world
        .resume(&stranger, world.mac_key())
        .await
        .err()
        .unwrap();
    assert!(
        matches!(refused, ClientError::Channel(ChannelError::Rejected)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn same_device_id_with_different_key_is_rejected() {
    let world = world().await;
    let phone = Identity::generate().unwrap();
    drop(world.pair(&phone).await.unwrap());
    // 冒用已配对手机的设备标识，但拿不出它的私钥。
    let mut bytes = Identity::generate().unwrap().to_bytes();
    bytes[..16].copy_from_slice(&phone.device_id.to_bytes());
    let impostor = Identity::from_bytes(&bytes).unwrap();

    let refused = world
        .resume(&impostor, world.mac_key())
        .await
        .err()
        .unwrap();

    assert!(
        matches!(refused, ClientError::Channel(ChannelError::Rejected)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn pairing_token_cannot_be_reused() {
    let world = world().await;
    let payload = world.host.issue_pairing("Mac", None);
    let (a, b) = memory_pair();
    tokio::spawn(world.host.clone().serve(b));
    PhoneClient::pair(a, &Identity::generate().unwrap(), &payload, "第一台")
        .await
        .unwrap();

    let (a, b) = memory_pair();
    tokio::spawn(world.host.clone().serve(b));
    let refused = PhoneClient::pair(a, &Identity::generate().unwrap(), &payload, "第二台")
        .await
        .err()
        .unwrap();

    assert!(
        matches!(refused, ClientError::Channel(ChannelError::Rejected)),
        "{refused:?}"
    );
    assert_eq!(world.host.paired_devices().len(), 1);
}

#[tokio::test]
async fn tampered_pairing_payload_is_detected() {
    let world = world().await;
    let mut payload = world.host.issue_pairing("Mac", None);
    payload.mac_public_key = Identity::generate().unwrap().public_key;
    let (a, b) = memory_pair();
    tokio::spawn(world.host.clone().serve(b));

    let refused = PhoneClient::pair(a, &Identity::generate().unwrap(), &payload, "手机")
        .await
        .err()
        .unwrap();

    assert!(
        matches!(
            refused,
            ClientError::Channel(ChannelError::RemoteKeyMismatch)
        ),
        "{refused:?}"
    );
    assert!(world.host.paired_devices().is_empty());
}

#[tokio::test]
async fn revoked_device_is_disconnected_and_cannot_resume() {
    let world = world().await;
    let phone = Identity::generate().unwrap();
    let client = world.pair(&phone).await.unwrap();
    first_snapshot(&client).await;

    assert!(world.host.revoke(phone.device_id).unwrap());

    timeout(WAIT, client.closed()).await.unwrap();
    let refused = world.resume(&phone, world.mac_key()).await.err().unwrap();
    assert!(
        matches!(refused, ClientError::Channel(ChannelError::Rejected)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn send_text_reaches_only_the_target_session() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let response = client
        .request(send_text("S2", "W1", "只给 Codex", false))
        .await
        .unwrap();

    assert_eq!(response, Response::Done);
    assert_eq!(world.fake.sent(), vec![pasted("S2", "只给 Codex", false)]);
}

#[tokio::test]
async fn text_to_submit_goes_in_as_one_piece() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let response = client
        .request(send_text("S1", "W1", "第一行\n第二行", true))
        .await
        .unwrap();

    // 不另外补一个回车：回车紧跟着文字到达时，Codex 会把它当成文字里的换行，结果是没有提交。
    assert_eq!(response, Response::Done);
    assert_eq!(
        world.fake.sent(),
        vec![pasted("S1", "第一行\n第二行", true)]
    );
}

#[tokio::test]
async fn text_that_arrived_but_was_not_submitted_is_told_apart() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    world.fake.break_submit();

    let submitted = client
        .request(send_text("S1", "W1", "继续", true))
        .await
        .unwrap();
    let typed_only = client
        .request(send_text("S1", "W1", "先放着", false))
        .await
        .unwrap();

    assert_eq!(submitted, Response::Typed);
    // 本来就没要求提交，不算没完成。
    assert_eq!(typed_only, Response::Done);
}

#[tokio::test]
async fn text_is_submitted_after_a_draft_that_is_waiting() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    world.fake.set_input_state(
        "S1",
        InputState {
            prompt: PromptState::Draft,
            blocks_typing: true,
            ..idle_agent()
        },
    );

    let response = client
        .request(send_text("S1", "W1", "再来一句", true))
        .await
        .unwrap();

    assert_eq!(response, Response::Done);
    assert_eq!(world.fake.sent(), vec![pasted("S1", "再来一句", true)]);
}

#[tokio::test]
async fn empty_text_with_submit_sends_only_enter() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    client
        .request(send_text("S1", "W1", "", true))
        .await
        .unwrap();

    assert_eq!(
        world.fake.sent(),
        vec![("S1".to_owned(), SentInput::Key(TerminalKey::Enter))]
    );
}

#[tokio::test]
async fn send_to_closed_session_is_session_not_found() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    world.fake.remove_session("S1");

    let response = client
        .request(send_text("S1", "W1", "迟到的输入", true))
        .await
        .unwrap();

    assert_eq!(error_code(response), ErrorCode::SessionNotFound);
    assert!(world.fake.sent().is_empty());
}

#[tokio::test]
async fn workspace_mismatch_is_session_not_found() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let text = client
        .request(send_text("S1", "W2", "投错工作区", false))
        .await
        .unwrap();
    let key = client
        .request(Request::SendKey {
            surface_id: "S1".into(),
            workspace_id: "W2".into(),
            key: Key::Enter,
        })
        .await
        .unwrap();

    assert_eq!(error_code(text), ErrorCode::SessionNotFound);
    assert_eq!(error_code(key), ErrorCode::SessionNotFound);
    assert!(world.fake.sent().is_empty());
}

#[tokio::test]
async fn input_disabled_blocks_text_and_keys_and_is_pushed() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    first_snapshot(&client).await;
    let mut snapshots = client.snapshots();

    world.host.set_input_allowed(false);

    let pushed = timeout(
        WAIT,
        snapshots.wait_for(|s| s.as_ref().is_some_and(|s| !s.input_allowed)),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert!(!pushed.unwrap().input_allowed);
    let text = client
        .request(send_text("S1", "W1", "不该送达", true))
        .await
        .unwrap();
    let key = client
        .request(Request::SendKey {
            surface_id: "S1".into(),
            workspace_id: "W1".into(),
            key: Key::Escape,
        })
        .await
        .unwrap();
    assert_eq!(error_code(text), ErrorCode::InputDisabled);
    assert_eq!(error_code(key), ErrorCode::InputDisabled);
    assert!(world.fake.sent().is_empty());
}

#[tokio::test]
async fn newline_and_arrow_keys_reach_the_terminal_as_keys() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    // 对话框开着时也要能用：上下键选选项，换行键在输入区里另起一行。
    world.fake.set_input_state("S1", dialog());

    for key in [
        Key::ShiftEnter,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::PageUp,
        Key::PageDown,
        Key::Backspace,
    ] {
        let reply = client
            .request(Request::SendKey {
                surface_id: "S1".into(),
                workspace_id: "W1".into(),
                key,
            })
            .await
            .unwrap();
        assert_eq!(reply, Response::Done);
    }

    assert_eq!(
        world.fake.sent(),
        [
            TerminalKey::ShiftEnter,
            TerminalKey::Up,
            TerminalKey::Down,
            TerminalKey::Left,
            TerminalKey::Right,
            TerminalKey::PageUp,
            TerminalKey::PageDown,
            TerminalKey::Backspace,
        ]
        .map(|key| ("S1".to_owned(), SentInput::Key(key)))
    );
}

#[tokio::test]
async fn text_blocked_by_dialog_but_key_passes() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    world.fake.set_input_state("S1", dialog());

    let text = client
        .request(send_text("S1", "W1", "会打断对话框", true))
        .await
        .unwrap();
    let key = client
        .request(Request::SendKey {
            surface_id: "S1".into(),
            workspace_id: "W1".into(),
            key: Key::Enter,
        })
        .await
        .unwrap();

    assert_eq!(error_code(text), ErrorCode::BlockedByDialog);
    assert_eq!(key, Response::Done);
    // 数字键是用来选对话框选项的，同样不受限制。
    let digit = client
        .request(Request::SendKey {
            surface_id: "S1".into(),
            workspace_id: "W1".into(),
            key: Key::Digit2,
        })
        .await
        .unwrap();
    assert_eq!(digit, Response::Done);
    assert_eq!(
        world.fake.sent(),
        vec![
            ("S1".to_owned(), SentInput::Key(TerminalKey::Enter)),
            ("S1".to_owned(), SentInput::Text("2".to_owned())),
        ]
    );
}

#[tokio::test]
async fn oversized_text_is_too_large() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let response = client
        .request(send_text("S1", "W1", &"字".repeat(40_000), false))
        .await
        .unwrap();

    assert_eq!(error_code(response), ErrorCode::TooLarge);
    assert!(world.fake.sent().is_empty());
}

#[tokio::test]
async fn read_terminal_drops_padding_and_long_runs_of_blank_lines() {
    let world = world().await;
    // 全屏界面的一屏：内容在上面，输入框固定在最下面，中间全是空行；带底色的行用空格补满。
    let screen = format!(
        "• 改好了   \n\n\n{}› 输入{}\n  状态栏\n",
        "      \n".repeat(40),
        " ".repeat(80)
    );
    world.fake.set_text("S1", &screen);
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let response = client
        .request(Request::ReadTerminal {
            surface_id: "S1".to_owned(),
            lines: 200,
        })
        .await
        .unwrap();

    assert_eq!(
        response,
        Response::Terminal {
            surface_id: "S1".to_owned(),
            text: "• 改好了\n\n\n› 输入\n  状态栏\n".to_owned(),
            more: false,
        }
    );
}

#[tokio::test]
async fn read_terminal_shows_a_picture_as_one_line() {
    let world = world().await;
    // 终端里的图片由占位字符排成一格一格，每格后面跟着表示行列的组合符。
    let row = |line: char| {
        let cells: String = ['\u{0305}', '\u{030d}']
            .iter()
            .map(|column| format!("\u{10eeee}{line}{column}"))
            .collect();
        format!("  │{cells}│\n")
    };
    let picture = [row('\u{0305}'), row('\u{030d}'), row('\u{030e}')].concat();
    world.fake.set_text(
        "S1",
        &format!("看图\n  ╭──╮\n{picture}  ╰──╯\né 保留\n{picture}"),
    );
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let response = client
        .request(Request::ReadTerminal {
            surface_id: "S1".to_owned(),
            lines: 200,
        })
        .await
        .unwrap();

    let Response::Terminal { text, .. } = response else {
        panic!("应答类型不对");
    };
    assert_eq!(text, "看图\n  ╭──╮\n[图片]\n  ╰──╯\né 保留\n[图片]\n");
}

#[tokio::test]
async fn read_terminal_returns_text_of_that_session() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    world.fake.set_text("S1", "❯ cat\n你好");
    world.fake.set_text("S2", "别的会话");

    let response = client
        .request(Request::ReadTerminal {
            surface_id: "S1".into(),
            lines: 50,
        })
        .await
        .unwrap();
    let missing = client
        .request(Request::ReadTerminal {
            surface_id: "nope".into(),
            lines: 50,
        })
        .await
        .unwrap();

    assert_eq!(
        response,
        Response::Terminal {
            surface_id: "S1".into(),
            text: "❯ cat\n你好".into(),
            more: false,
        }
    );
    assert_eq!(error_code(missing), ErrorCode::SessionNotFound);
}

#[tokio::test]
async fn read_terminal_says_whether_earlier_lines_are_left() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let output: Vec<String> = (1..=3000).map(|n| n.to_string()).collect();
    world.fake.set_text("S1", &output.join("\n"));
    let read = async |lines: u32| {
        let request = Request::ReadTerminal {
            surface_id: "S1".to_owned(),
            lines,
        };
        match client.request(request).await.unwrap() {
            Response::Terminal { text, more, .. } => {
                (text.split('\n').next().unwrap().to_owned(), more)
            }
            other => panic!("应返回终端文字，实际为 {other:?}"),
        }
    };

    assert_eq!(read(200).await, ("2801".to_owned(), true));
    // 一次最多 2000 行。到了上限也照实说上面还有：手机靠它知道这只是最近的一段，会随新的输出往下挪。
    assert_eq!(read(2000).await, ("1001".to_owned(), true));
    assert_eq!(read(u32::MAX).await, ("1001".to_owned(), true));

    world.fake.set_text("S1", &output[..60].join("\n"));
    assert_eq!(read(200).await, ("1".to_owned(), false));
}

#[tokio::test]
async fn snapshot_event_pushed_when_session_starts_waiting() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let before = first_snapshot(&client).await;
    assert!(PhoneClient::pending(&before).is_empty());
    let mut snapshots = client.snapshots();

    world.fake.set_input_state("S2", dialog());
    world.directory.refresh_surface("S2").await;

    let after = timeout(
        WAIT,
        snapshots.wait_for(|s| {
            s.as_ref()
                .is_some_and(|s| !PhoneClient::pending(s).is_empty())
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .clone()
    .unwrap();
    let pending = PhoneClient::pending(&after);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].surface_id, "S2");
    assert_eq!(pending[0].title, "Codex");
}

#[tokio::test]
async fn a_codex_question_waits_for_the_user_and_plain_text_can_be_sent() {
    let world = world().await;
    let rollout = tempfile::NamedTempFile::new().unwrap();
    let question = serde_json::json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {
        "type": "AgentMessage", "id": "call_1", "content": [], "questions": [{"title": "先改哪一边？"}],
    }}});
    std::fs::write(rollout.path(), format!("{question}\n")).unwrap();
    world.fake.set_transcript(
        "S2",
        Transcript {
            path: rollout.path().to_owned(),
            format: TranscriptFormat::Codex,
        },
    );
    // Codex 提问以后接着工作，输入区空着，cmux 看不出有提问。
    let working = InputState {
        lifecycle: Lifecycle::Running,
        ..idle_agent()
    };
    world.fake.set_input_state("S2", working);
    world.directory.refresh_all().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let snapshot = first_snapshot(&client).await;
    let pending = PhoneClient::pending(&snapshot);
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (pending[0].surface_id.as_str(), pending[0].question),
        ("S2", true)
    );
    let sent = client
        .request(send_text("S2", "W1", "先改接口", true))
        .await
        .unwrap();
    assert_eq!(sent, Response::Done);

    // 屏幕上另外弹出了确认框：要先用按键答复它，不能当成直接打字就行。
    world.fake.set_input_state("S2", dialog());
    world.directory.refresh_surface("S2").await;
    let Response::Snapshot(snapshot) = client.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回会话清单");
    };
    let pending = PhoneClient::pending(&snapshot);
    assert_eq!(
        (pending[0].surface_id.as_str(), pending[0].question),
        ("S2", false)
    );
}

#[tokio::test]
async fn cmux_unavailable_is_reported() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    first_snapshot(&client).await;
    let mut snapshots = client.snapshots();

    world.fake.set_running(false);
    world.directory.refresh_all().await;

    let pushed = timeout(
        WAIT,
        snapshots.wait_for(|s| s.as_ref().is_some_and(|s| !s.cmux_available)),
    )
    .await
    .unwrap()
    .unwrap()
    .clone()
    .unwrap();
    assert!(pushed.workspaces.is_empty());
    let read = client
        .request(Request::ReadTerminal {
            surface_id: "S1".into(),
            lines: 10,
        })
        .await
        .unwrap();
    let send = client
        .request(send_text("S1", "W1", "x", false))
        .await
        .unwrap();
    assert_eq!(error_code(read), ErrorCode::CmuxUnavailable);
    assert_eq!(error_code(send), ErrorCode::CmuxUnavailable);
}

#[tokio::test]
async fn whole_stack_over_local_relay() {
    const CODE: &str = "test-access-code-0001";
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(ch_relay::serve(
        ch_relay::RelayConfig::new("127.0.0.1:0".parse().unwrap(), CODE),
        ready_tx,
    ));
    let url = format!("ws://{}", ready_rx.await.unwrap());
    let world = world().await;
    let mac_link = RelayConnection::connect(&url, CODE, world.host.device_id())
        .await
        .unwrap();
    let host = world.host.clone();
    tokio::spawn(async move {
        while let Ok((_, carrier)) = mac_link.accept().await {
            tokio::spawn(host.clone().serve(carrier));
        }
    });
    let phone = Identity::generate().unwrap();
    let phone_link = RelayConnection::connect(&url, CODE, phone.device_id)
        .await
        .unwrap();
    let payload = world
        .host
        .issue_pairing("黄小五的 MacBook Pro", Some(url.clone()));

    let client = timeout(
        WAIT,
        PhoneClient::pair(
            phone_link.carrier_to(payload.mac_id),
            &phone,
            &payload,
            "黄小五的 iPhone",
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let snapshot = first_snapshot(&client).await;
    let response = client
        .request(send_text("S3", "W2", "经过中继", true))
        .await
        .unwrap();

    assert_eq!(snapshot.workspaces.len(), 2);
    assert_eq!(response, Response::Done);
    assert_eq!(world.fake.sent()[0], pasted("S3", "经过中继", true));

    // 向一个不存在的设备发起连接，应很快得到“对端不在线”，而不是一直等待。
    let nobody = DeviceId::random();
    let offline = timeout(
        WAIT,
        PhoneClient::resume(
            phone_link.carrier_to(nobody),
            &phone,
            payload.mac_public_key,
        ),
    )
    .await
    .unwrap()
    .err()
    .unwrap();
    assert!(
        matches!(
            offline,
            ClientError::Channel(ChannelError::Carrier(ch_channel::CarrierError::PeerOffline))
        ),
        "{offline:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn stalled_handshake_is_dropped() {
    let world = world().await;
    // 对端连上后一个字节都不发。
    let (_silent_phone, carrier) = memory_pair();

    let served = timeout(Duration::from_secs(60), world.host.clone().serve(carrier)).await;

    assert!(served.is_ok(), "握手迟迟不来时服务应自行结束");
}

#[tokio::test]
async fn connected_list_follows_phone_connections() {
    let world = world().await;
    let phone = Identity::generate().unwrap();
    let mut connected = world.host.connected();

    let client = world.pair(&phone).await.unwrap();
    timeout(
        WAIT,
        connected.wait_for(|list| list.contains(&phone.device_id)),
    )
    .await
    .expect("配对后应出现在在线清单里")
    .unwrap();
    drop(client);

    timeout(WAIT, connected.wait_for(|list| list.is_empty()))
        .await
        .expect("断开后应从在线清单里消失")
        .unwrap();
}

#[tokio::test]
async fn conversation_is_read_from_the_transcript_file() {
    use std::io::Write;

    let world = world().await;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    writeln!(
        file,
        "{}",
        serde_json::json!({"type": "user", "message": {"role": "user", "content": "把限流阈值改成按账号配置"}})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "text", "text": "好的。"},
            {"type": "tool_use", "name": "Edit", "input": {"file_path": "/src/rate_limit.php"}},
        ]}})
    )
    .unwrap();
    let claude = |path: &std::path::Path| Transcript {
        path: path.to_owned(),
        format: TranscriptFormat::ClaudeCode,
    };
    world.fake.set_transcript("S1", claude(file.path()));
    // 记录文件已经不在了：当作没有对话可显示，而不是报错。
    world
        .fake
        .set_transcript("S3", claude("/不存在/的/记录.jsonl".as_ref()));
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let read = |surface: &str| {
        client.request(Request::ReadConversation {
            surface_id: surface.to_owned(),
            before: None,
        })
    };

    let with = read("S1").await.unwrap();
    let without = read("S2").await.unwrap();
    let vanished = read("S3").await.unwrap();
    let missing = read("不存在").await.unwrap();

    let Response::Conversation {
        available,
        items,
        next_before,
        ..
    } = with
    else {
        panic!("应答类型不对");
    };
    assert!(available);
    assert_eq!(
        items
            .iter()
            .map(|item| (item.speaker, item.text.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (Speaker::User, "把限流阈值改成按账号配置"),
            (Speaker::Assistant, "好的。"),
            (Speaker::Tool, "编辑 rate_limit.php"),
        ]
    );
    assert_eq!(next_before, None);
    let unavailable = |surface: &str| Response::Conversation {
        surface_id: surface.to_owned(),
        available: false,
        items: Vec::new(),
        next_before: None,
    };
    assert_eq!(without, unavailable("S2"));
    assert_eq!(vanished, unavailable("S3"));
    assert_eq!(error_code(missing), ErrorCode::SessionNotFound);
}

#[tokio::test]
async fn an_image_in_the_conversation_is_read_when_the_phone_asks_for_it() {
    use std::io::Write;

    let world = world().await;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    // 允许的最大的一张要能真的走完加密通道，不只是没被拒绝。
    let largest = "A".repeat(900_000);
    let huge = "A".repeat(1_000_000);
    for data in ["iVBORw0KGgo=", largest.as_str(), huge.as_str()] {
        writeln!(
            file,
            "{}",
            serde_json::json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": "看这张图"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": data}},
            ]}})
        )
        .unwrap();
    }
    world.fake.set_transcript(
        "S1",
        Transcript {
            path: file.path().to_owned(),
            format: TranscriptFormat::ClaudeCode,
        },
    );
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let page = client
        .request(Request::ReadConversation {
            surface_id: "S1".to_owned(),
            before: None,
        })
        .await
        .unwrap();
    let Response::Conversation { items, .. } = page else {
        panic!("应答类型不对");
    };
    let read = |surface: &str, image: &str| {
        client.request(Request::ReadImage {
            surface_id: surface.to_owned(),
            image: image.to_owned(),
        })
    };

    assert_eq!(
        read("S1", &items[0].images[0]).await.unwrap(),
        Response::Image {
            mime: "image/png".to_owned(),
            data: "iVBORw0KGgo=".to_owned(),
        }
    );
    let Response::Image { data, .. } = read("S1", &items[1].images[0]).await.unwrap() else {
        panic!("应答类型不对");
    };
    assert_eq!(data, largest);
    // 一条信息装不下的图，和已经读不到的图，都要说明原因。
    let too_large = read("S1", &items[2].images[0]).await.unwrap();
    assert_eq!(error_code(too_large), ErrorCode::TooLarge);
    let gone = read("S1", "999999999:0").await.unwrap();
    assert_eq!(error_code(gone), ErrorCode::BadRequest);
    let closed = read("不存在", &items[0].images[0]).await.unwrap();
    assert_eq!(error_code(closed), ErrorCode::SessionNotFound);
}

#[tokio::test]
async fn a_large_picture_codex_made_arrives_smaller() {
    let mut seed = 1u32;
    let picture = image::RgbImage::from_fn(900, 600, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [r, g, b, _] = seed.to_be_bytes();
        image::Rgb([r, g, b])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    assert!(png.len() > 1_048_576, "原图要大到一条信息装不下");
    let line = serde_json::json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {
        "type": "Extension", "kind": "image_gen.generation", "id": "i1", "result": png,
    }}});
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), format!("{line}\n")).unwrap();
    let world = world().await;
    world.fake.set_transcript(
        "S1",
        Transcript {
            path: file.path().to_owned(),
            format: TranscriptFormat::Codex,
        },
    );
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let page = client
        .request(Request::ReadConversation {
            surface_id: "S1".to_owned(),
            before: None,
        })
        .await
        .unwrap();
    let Response::Conversation { items, .. } = page else {
        panic!("应答类型不对");
    };

    let read = client
        .request(Request::ReadImage {
            surface_id: "S1".to_owned(),
            image: items[0].images[0].clone(),
        })
        .await
        .unwrap();

    let Response::Image { mime, data } = read else {
        panic!("应答类型不对");
    };
    assert_eq!(mime, "image/jpeg");
    assert!(!data.is_empty() && data.len() < png.len());
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_goes_silent_is_dropped_from_the_connected_list() {
    let world = world().await;
    let phone = Identity::generate().unwrap();
    let mut connected = world.host.connected();
    // 这个客户端不发心跳：像被系统冻结或已经崩溃、连接却还挂着的手机。
    let client = world.pair(&phone).await.unwrap();
    timeout(
        WAIT,
        connected.wait_for(|list| list.contains(&phone.device_id)),
    )
    .await
    .expect("配对后应出现在在线清单里")
    .unwrap();

    tokio::time::sleep(Duration::from_secs(50)).await;

    assert!(
        connected.borrow().is_empty(),
        "长时间没有任何信息的手机不应再算在线"
    );
    drop(client);
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_keeps_pinging_stays_connected() {
    let world = world().await;
    let phone = Identity::generate().unwrap();
    let client = world.pair(&phone).await.unwrap();

    for _ in 0..8 {
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert_eq!(client.request(Request::Ping).await.unwrap(), Response::Pong);
    }

    assert!(world.host.connected().borrow().contains(&phone.device_id));
}

#[tokio::test]
async fn lan_addresses_go_into_the_pairing_text_and_to_connected_phones() {
    let world = world().await;
    world
        .host
        .set_lan_endpoints(vec!["192.168.1.20:51234".to_owned()]);

    assert_eq!(
        world.host.issue_pairing("Mac", None).lan,
        ["192.168.1.20:51234"]
    );
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let mut endpoints = client.endpoints();
    timeout(
        WAIT,
        endpoints.wait_for(|lan| *lan == ["192.168.1.20:51234"]),
    )
    .await
    .expect("手机应收到 Mac 的局域网地址")
    .unwrap();

    // 地址变了(例如换了网络)，已经连着的手机也要知道。
    world
        .host
        .set_lan_endpoints(vec!["10.0.0.7:51234".to_owned()]);

    timeout(WAIT, endpoints.wait_for(|lan| *lan == ["10.0.0.7:51234"]))
        .await
        .expect("地址变化应推送给手机")
        .unwrap();
}

#[tokio::test]
async fn a_session_created_in_a_workspace_can_be_read_right_away() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let created = client
        .request(Request::CreateSession {
            place: Place::Workspace {
                workspace_id: "W2".to_owned(),
            },
            launch: Launch::Codex,
        })
        .await
        .unwrap();

    let Response::Created {
        workspace_id,
        surface_id,
    } = created
    else {
        panic!("应答类型不对：{created:?}");
    };
    assert_eq!(workspace_id, "W2");
    // 假 cmux 没有事件流：应答之前必须已经把新会话读进目录，否则这里会说会话不存在。
    let screen = client
        .request(Request::ReadTerminal {
            surface_id: surface_id.clone(),
            lines: 50,
        })
        .await
        .unwrap();
    assert_eq!(
        screen,
        Response::Terminal {
            surface_id: surface_id.clone(),
            text: "codex".to_owned(),
            more: false,
        }
    );
    let snapshot = world.directory.snapshot();
    let sessions: Vec<&str> = snapshot.workspaces[1]
        .sessions
        .iter()
        .map(|session| session.surface_id.as_str())
        .collect();
    assert_eq!(sessions, ["S3", surface_id.as_str()]);
}

#[tokio::test]
async fn a_new_workspace_is_created_in_the_chosen_directory() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let directory = dir.path().to_string_lossy().into_owned();

    let created = client
        .request(Request::CreateSession {
            place: Place::NewWorkspace {
                directory: directory.clone(),
                title: "  导出改造 ".to_owned(),
            },
            launch: Launch::ClaudeCode,
        })
        .await
        .unwrap();

    let Response::Created {
        workspace_id,
        surface_id,
    } = created
    else {
        panic!("应答类型不对：{created:?}");
    };
    let Response::Snapshot(snapshot) = client.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };
    let workspace = snapshot
        .workspaces
        .iter()
        .find(|workspace| workspace.id == workspace_id)
        .expect("快照里应有新工作区");
    assert_eq!(workspace.title, "导出改造");
    assert_eq!(workspace.directory, directory);
    assert_eq!(workspace.sessions.len(), 1);
    assert_eq!(workspace.sessions[0].surface_id, surface_id);
    // 启动项由 Mac 端换成命令，末尾带回车；手机不能自己指定命令。
    assert_eq!(
        world.fake.read_text(&surface_id, 10).await.unwrap(),
        "claude\r"
    );
}

fn close(surface: &str, workspace: &str) -> Request {
    Request::CloseSession {
        surface_id: surface.to_owned(),
        workspace_id: workspace.to_owned(),
    }
}

fn rename(surface: &str, workspace: &str, title: &str) -> Request {
    Request::RenameSession {
        surface_id: surface.to_owned(),
        workspace_id: workspace.to_owned(),
        title: title.to_owned(),
    }
}

fn rename_workspace(workspace: &str, title: &str) -> Request {
    Request::RenameWorkspace {
        workspace_id: workspace.to_owned(),
        title: title.to_owned(),
    }
}

/// 手机此刻看到的工作区和里面的会话标题。
async fn listed(client: &PhoneClient) -> Vec<(String, Vec<String>)> {
    let Response::Snapshot(snapshot) = client.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };
    assert!(snapshot.manage_supported);
    let titles = |sessions: Vec<ch_proto::Session>| sessions.into_iter().map(|s| s.title).collect();
    snapshot
        .workspaces
        .into_iter()
        .map(|workspace| (workspace.title, titles(workspace.sessions)))
        .collect()
}

#[tokio::test]
async fn a_phone_can_close_sessions_and_the_last_one_takes_its_workspace_along() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let named = |workspace: &str, sessions: &[&str]| {
        let sessions = sessions.iter().map(|title| title.to_string()).collect();
        (workspace.to_owned(), sessions)
    };

    // 应答到达时清单已经跟上，不用等下一次推送。
    let first = client.request(close("S1", "W1")).await.unwrap();
    assert_eq!(first, Response::Done);
    assert_eq!(
        listed(&client).await,
        [
            named("接口限流改造", &["Codex"]),
            named("日志排查", &["终端"])
        ]
    );

    let last = client.request(close("S2", "W1")).await.unwrap();
    assert_eq!(last, Response::Done);
    assert_eq!(listed(&client).await, [named("日志排查", &["终端"])]);

    let again = client.request(close("S2", "W1")).await.unwrap();
    assert_eq!(error_code(again), ErrorCode::SessionNotFound);
    // 手机看到的是旧的清单、会话已经挪到别的工作区时也不能关。
    let elsewhere = client.request(close("S3", "W1")).await.unwrap();
    assert_eq!(error_code(elsewhere), ErrorCode::SessionNotFound);
}

#[tokio::test]
async fn a_phone_can_rename_sessions_and_workspaces() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    for request in [
        rename("S3", "W2", "  看今天的日志 "),
        rename_workspace("W2", "线上排查"),
    ] {
        assert_eq!(client.request(request).await.unwrap(), Response::Done);
    }
    assert_eq!(
        listed(&client).await[1],
        ("线上排查".to_owned(), vec!["看今天的日志".to_owned()])
    );

    // 清空就是不要自己起的名字了。
    for request in [rename("S3", "W2", " "), rename_workspace("W2", "")] {
        assert_eq!(client.request(request).await.unwrap(), Response::Done);
    }
    assert_eq!(
        listed(&client).await[1],
        ("Terminal".to_owned(), vec!["Terminal".to_owned()])
    );
}

#[tokio::test]
async fn closing_and_renaming_need_the_same_permission_as_typing() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let before = listed(&client).await;
    world.host.set_input_allowed(false);

    for request in [
        close("S1", "W1"),
        rename("S1", "W1", "x"),
        rename_workspace("W1", "x"),
    ] {
        let refused = client.request(request).await.unwrap();
        assert_eq!(error_code(refused), ErrorCode::InputDisabled);
    }

    assert_eq!(listed(&client).await, before);
}

#[tokio::test]
async fn a_phone_is_told_when_cmux_refuses_to_be_connected() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    first_snapshot(&client).await;
    world.fake.set_refusing(true);
    world.directory.refresh_all().await;

    let Response::Snapshot(snapshot) = client.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };
    assert!(!snapshot.cmux_available && snapshot.cmux_refused);

    let read = Request::ReadTerminal {
        surface_id: "S1".into(),
        lines: 10,
    };
    assert_eq!(
        client.request(read).await.unwrap(),
        Response::Error {
            code: ErrorCode::CmuxUnavailable,
            message: "cmux 没有允许轻码连接".to_owned(),
        }
    );
}

/// 建出这些文件夹，返回它们所在目录的路径。
fn folders_at(root: &std::path::Path, names: &[&str]) -> String {
    for name in names {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    root.to_string_lossy().into_owned()
}

async fn list_folders(client: &PhoneClient, path: Option<&str>) -> Response {
    let path = path.map(str::to_owned);
    client.request(Request::ListFolders { path }).await.unwrap()
}

#[tokio::test]
async fn a_phone_can_look_through_the_folders_on_the_mac() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let work = folders_at(
        dir.path(),
        &["login", "Billing", "导出", ".git", "login/src"],
    );
    std::fs::write(dir.path().join("notes.txt"), "不是文件夹").unwrap();
    std::os::unix::fs::symlink(dir.path().join("login"), dir.path().join("current")).unwrap();

    let listed = list_folders(&client, Some(&work)).await;

    let Response::Folders {
        path, names, more, ..
    } = listed
    else {
        panic!("应答类型不对：{listed:?}");
    };
    assert_eq!(path, work);
    // 只有文件夹，不分大小写排序；隐藏的不列，指向文件夹的链接算文件夹。
    assert_eq!(names, ["Billing", "current", "login", "导出"]);
    assert!(!more);
    let Response::Snapshot(snapshot) = client.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };
    assert!(snapshot.folders_supported);
}

#[tokio::test]
async fn looking_through_folders_needs_the_input_switch_and_an_existing_absolute_path() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let work = folders_at(dir.path(), &["login"]);
    let refused = async |path: &str| match list_folders(&client, Some(path)).await {
        Response::Error { code, .. } => code,
        other => panic!("应当拒绝：{other:?}"),
    };

    assert_eq!(
        refused(&format!("{work}/gone")).await,
        ErrorCode::BadRequest
    );
    assert_eq!(refused("login").await, ErrorCode::BadRequest);
    world.host.set_input_allowed(false);
    assert_eq!(refused(&work).await, ErrorCode::InputDisabled);
}

#[tokio::test]
async fn without_a_path_the_list_starts_where_most_projects_are_and_recalls_the_recent_ones() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let work = folders_at(&dir.path().join("work"), &["login", "export", "billing"]);
    let other = folders_at(&dir.path().join("other"), &["blog"]);
    world.host.recall_folders(dir.path().join("recent.json"));
    for directory in [
        format!("{work}/login"),
        format!("{other}/blog"),
        format!("{work}/export/"),
        format!("{work}/login"),
    ] {
        let place = Place::NewWorkspace {
            directory,
            title: String::new(),
        };
        let launch = Launch::Terminal;
        let created = client
            .request(Request::CreateSession { place, launch })
            .await;
        assert!(
            matches!(created, Ok(Response::Created { .. })),
            "{created:?}"
        );
    }
    std::fs::remove_dir(dir.path().join("other/blog")).unwrap();

    let listed = list_folders(&client, None).await;

    let Response::Folders {
        path,
        names,
        recent,
        home,
        ..
    } = listed
    else {
        panic!("应答类型不对：{listed:?}");
    };
    assert_eq!(path, work);
    assert_eq!(names, ["billing", "export", "login"]);
    // 最近的在前，同一个只留一次，已经不在的不给。
    assert_eq!(recent, [format!("{work}/login"), format!("{work}/export")]);
    assert_eq!(Some(home.as_str()), std::env::var("HOME").ok().as_deref());

    // 重新启动以后还记得。
    let saved = std::fs::read_to_string(dir.path().join("recent.json")).unwrap();
    assert!(saved.contains("work/login"), "{saved}");
}

#[tokio::test]
async fn a_new_session_runs_the_command_set_on_the_mac_and_the_usual_one_when_left_empty() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let typed = async |launch| {
        let created = client
            .request(Request::CreateSession {
                place: Place::Workspace {
                    workspace_id: "W1".to_owned(),
                },
                launch,
            })
            .await
            .unwrap();
        let Response::Created { surface_id, .. } = created else {
            panic!("应答类型不对：{created:?}");
        };
        world.fake.read_text(&surface_id, 10).await.unwrap()
    };

    world
        .host
        .set_launch_commands(LaunchCommands::new("~/bin/my-claude --model opus", ""));
    assert_eq!(
        typed(Launch::ClaudeCode).await,
        "~/bin/my-claude --model opus\r"
    );
    assert_eq!(typed(Launch::Codex).await, "codex\r");
    assert_eq!(typed(Launch::Terminal).await, "");

    // 改完马上生效，不用重新连接。
    world
        .host
        .set_launch_commands(LaunchCommands::new("", "codex --no-daemon"));
    assert_eq!(typed(Launch::ClaudeCode).await, "claude\r");
    assert_eq!(typed(Launch::Codex).await, "codex --no-daemon\r");
}

#[tokio::test]
async fn a_new_workspace_that_cmux_lists_a_moment_later_can_still_be_read_right_away() {
    let world = world().await;
    // 真实的 cmux 在新建后几十毫秒才把工作区列进清单。
    world.fake.set_listing_lag(2);
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();

    let created = client
        .request(Request::CreateSession {
            place: Place::NewWorkspace {
                directory: dir.path().to_string_lossy().into_owned(),
                title: String::new(),
            },
            launch: Launch::Terminal,
        })
        .await
        .unwrap();

    let Response::Created { surface_id, .. } = created else {
        panic!("应答类型不对：{created:?}");
    };
    let screen = client
        .request(Request::ReadTerminal {
            surface_id,
            lines: 50,
        })
        .await
        .unwrap();
    assert!(matches!(screen, Response::Terminal { .. }), "{screen:?}");
}

#[tokio::test]
async fn creating_is_refused_for_a_closed_workspace_a_missing_directory_or_when_input_is_off() {
    let world = world().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();
    let create = |place: Place| {
        client.request(Request::CreateSession {
            place,
            launch: Launch::Terminal,
        })
    };
    let in_workspace = |id: &str| Place::Workspace {
        workspace_id: id.to_owned(),
    };
    let in_directory = |directory: &str| Place::NewWorkspace {
        directory: directory.to_owned(),
        title: String::new(),
    };

    let closed = create(in_workspace("W9")).await.unwrap();
    let missing = create(in_directory("/不存在/的/目录")).await.unwrap();
    let relative = create(in_directory("src")).await.unwrap();
    world.host.set_input_allowed(false);
    let off = create(in_workspace("W1")).await.unwrap();

    assert_eq!(error_code(closed), ErrorCode::SessionNotFound);
    assert_eq!(error_code(missing), ErrorCode::BadRequest);
    assert_eq!(error_code(relative), ErrorCode::BadRequest);
    assert_eq!(error_code(off), ErrorCode::InputDisabled);
    // 什么都没有建出来。
    assert_eq!(world.fake.workspaces().await.unwrap().len(), 2);
    assert_eq!(world.fake.surfaces("W1").await.unwrap().len(), 2);
}

#[tokio::test]
async fn the_snapshot_tells_where_each_workspace_is() {
    let world = world().await;
    world.fake.set_directory("W2", "/work/logs");
    world.directory.refresh_all().await;
    let client = world.pair(&Identity::generate().unwrap()).await.unwrap();

    let snapshot = first_snapshot(&client).await;

    let directories: Vec<&str> = snapshot
        .workspaces
        .iter()
        .map(|workspace| workspace.directory.as_str())
        .collect();
    assert_eq!(directories, ["", "/work/logs"]);
}
