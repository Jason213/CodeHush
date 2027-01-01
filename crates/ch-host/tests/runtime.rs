//! Mac 端运行时的测试：本机中继加内存里的假 cmux，手机端用真实的连接层。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ch_channel::PairingPayload;
use ch_client::{Link, NetDialer, PhoneSession, PhoneStore, Via};
use ch_cmux::testing::{FakeCmux, idle_agent};
use ch_cmux::{CmuxLink, SessionDirectory};
use ch_host::{HostRuntime, HostState, HostStore, RelayState};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(10);
const CODE: &str = "test-access-code-0001";

/// 在本机起一个中继，返回它的地址。
async fn relay() -> String {
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(ch_relay::serve(
        ch_relay::RelayConfig::new("127.0.0.1:0".parse().unwrap(), CODE),
        ready_tx,
    ));
    format!("ws://{}", ready_rx.await.unwrap())
}

async fn start(dir: &Path) -> Arc<HostRuntime<FakeCmux>> {
    let fake = Arc::new(FakeCmux::new());
    fake.add_workspace("W1", "接口限流改造");
    fake.add_session("W1", "S1", "Claude Code", idle_agent());
    let directory = Arc::new(SessionDirectory::new(fake.clone()));
    directory.refresh_all().await;
    HostRuntime::start(HostStore::new(dir), fake, directory, None).unwrap()
}

async fn wait_for(runtime: &HostRuntime<FakeCmux>, done: impl Fn(&HostState) -> bool) -> HostState {
    let mut state = runtime.state();
    timeout(WAIT, state.wait_for(|state| done(state)))
        .await
        .expect("等待状态超时")
        .unwrap()
        .clone()
}

/// 启动一次 Mac 端，读到局域网直连的端口后整个停掉，连同它占着的端口。
fn lan_port_of_one_run(dir: &Path) -> Option<u16> {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let port = runtime.block_on(async { start(dir).await.state().borrow().lan_port });
    drop(runtime);
    port
}

#[test]
fn the_lan_port_is_kept_across_restarts_so_a_paired_phone_still_finds_the_mac() {
    let dir = tempfile::tempdir().unwrap();

    let first = lan_port_of_one_run(dir.path());
    let second = lan_port_of_one_run(dir.path());

    assert!(first.is_some());
    assert_eq!(second, first);
}

#[test]
fn another_port_is_taken_and_remembered_when_the_saved_one_is_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let first = lan_port_of_one_run(dir.path()).unwrap();
    // 别的程序占了上次的端口。
    let occupied = std::net::TcpListener::bind(("0.0.0.0", first)).unwrap();

    let second = lan_port_of_one_run(dir.path()).unwrap();
    drop(occupied);
    let third = lan_port_of_one_run(dir.path()).unwrap();

    assert_ne!(second, first);
    assert_eq!(third, second);
}

#[test]
fn a_phone_paired_over_lan_comes_back_by_itself_after_the_mac_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    // 手机一直开着；Mac 端每次启动各用一个运行时，停掉时连同它监听的端口一起放开。
    let phone_side = tokio::runtime::Runtime::new().unwrap();
    let phone = phone_side.block_on(async {
        PhoneSession::start(
            PhoneStore::new(phone_dir.path()),
            NetDialer,
            "黄小五的 iPhone",
        )
        .unwrap()
    });
    let mut phone_state = phone.state();
    let mut wait_phone = |wanted: fn(Link) -> bool, what: &str| {
        phone_side.block_on(async {
            timeout(WAIT, phone_state.wait_for(|state| wanted(state.link)))
                .await
                .expect(what)
                .unwrap()
                .via
        })
    };

    let first = tokio::runtime::Runtime::new().unwrap();
    let pairing = first.block_on(async {
        let runtime = start(dir.path()).await;
        // 中继指向一个没有服务的端口：从头到尾只有直连这条路走得通。
        runtime
            .save_settings("书房的 Mac", "ws://127.0.0.1:9", CODE)
            .unwrap();
        let port = wait_for(&runtime, |state| state.lan_port.is_some())
            .await
            .lan_port
            .unwrap();
        // 测试机不一定有局域网地址，把配对文本里的地址换成本机回环上的同一个端口。
        let mut payload = PairingPayload::decode(&runtime.issue_pairing().unwrap()).unwrap();
        payload.lan = vec![format!("127.0.0.1:{port}")];
        payload.encode()
    });
    phone_side.block_on(phone.pair(&pairing, CODE)).unwrap();
    assert_eq!(
        wait_phone(|link| link == Link::Online, "手机应经直连连上"),
        Some(Via::Lan)
    );

    // Mac 端停掉再启动，数据目录不变。
    drop(first);
    wait_phone(
        |link| link != Link::Online,
        "Mac 端停掉后手机应发现连接断了",
    );
    let second = tokio::runtime::Runtime::new().unwrap();
    second.block_on(async {
        let runtime = start(dir.path()).await;
        wait_for(&runtime, |state| {
            state.devices.iter().any(|device| device.online)
        })
        .await;
    });

    assert_eq!(
        wait_phone(|link| link == Link::Online, "手机应不用重新配对就连回来"),
        Some(Via::Lan)
    );
}

#[tokio::test]
async fn keeping_the_mac_awake_is_off_until_chosen_and_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let first = start(dir.path()).await;
    assert!(!first.state().borrow().settings.keep_awake);

    first.set_keep_awake(true).unwrap();

    assert!(first.state().borrow().settings.keep_awake);
    let second = start(dir.path()).await;
    assert!(second.state().borrow().settings.keep_awake);
}

#[tokio::test]
async fn relay_is_not_configured_until_settings_are_saved() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = start(dir.path()).await;

    let state = wait_for(&runtime, |state| state.relay == RelayState::NotConfigured).await;
    assert_eq!(state.cmux, CmuxLink::Connected);
    assert!(state.settings.input_allowed);

    runtime
        .save_settings("书房的 Mac", &relay().await, CODE)
        .unwrap();

    wait_for(&runtime, |state| state.relay == RelayState::Online).await;
    assert!(runtime.issue_pairing().is_some());
}

#[tokio::test]
async fn paired_phone_shows_online_follows_switch_and_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let runtime = start(dir.path()).await;
    runtime
        .save_settings("书房的 Mac", &relay().await, CODE)
        .unwrap();
    wait_for(&runtime, |state| state.relay == RelayState::Online).await;
    let phone = PhoneSession::start(
        PhoneStore::new(phone_dir.path()),
        NetDialer,
        "黄小五的 iPhone",
    )
    .unwrap();
    let mut phone_state = phone.state();

    // 去掉配对文本里的局域网地址：这条测试要确定地走中继，不随测试机的网卡变。
    let mut payload = PairingPayload::decode(&runtime.issue_pairing().unwrap()).unwrap();
    payload.lan.clear();
    phone.pair(&payload.encode(), CODE).await.unwrap();
    let online = timeout(
        WAIT,
        phone_state.wait_for(|state| state.link == Link::Online),
    )
    .await
    .expect("手机应经中继连上")
    .unwrap()
    .via;
    assert_eq!(online, Some(Via::Relay));

    let state = wait_for(&runtime, |state| {
        state.devices.iter().any(|device| device.online)
    })
    .await;
    assert_eq!(state.devices.len(), 1);
    assert_eq!(state.devices[0].name, "黄小五的 iPhone");

    runtime.set_input_allowed(false).unwrap();

    timeout(
        WAIT,
        phone_state.wait_for(|state| {
            state
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| !snapshot.input_allowed)
        }),
    )
    .await
    .expect("手机应收到输入已关闭")
    .unwrap();

    runtime.revoke(state.devices[0].device_id).unwrap();

    wait_for(&runtime, |state| state.devices.is_empty()).await;
    timeout(
        WAIT,
        phone_state.wait_for(|state| state.link == Link::Unpaired),
    )
    .await
    .expect("被撤销的手机应回到未配对")
    .unwrap();
}

#[tokio::test]
async fn settings_and_input_switch_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let runtime = start(dir.path()).await;
        // 指向一个没有服务的端口：只验证保存，不需要真的连上。
        runtime
            .save_settings(" 书房的 Mac ", "ws://127.0.0.1:9", CODE)
            .unwrap();
        runtime.set_input_allowed(false).unwrap();
    }

    let runtime = start(dir.path()).await;

    let state = runtime.state().borrow().clone();
    assert_eq!(state.settings.mac_name, "书房的 Mac");
    assert_eq!(state.settings.relay, "ws://127.0.0.1:9");
    assert_eq!(state.settings.access_code, CODE);
    assert!(!state.settings.input_allowed);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("settings.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn wrong_access_code_is_unreachable_until_corrected() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = start(dir.path()).await;
    let url = relay().await;

    runtime
        .save_settings("Mac", &url, "wrong-access-code-0000")
        .unwrap();
    wait_for(&runtime, |state| state.relay == RelayState::Unreachable).await;

    runtime.save_settings("Mac", &url, CODE).unwrap();
    wait_for(&runtime, |state| state.relay == RelayState::Online).await;
}

#[tokio::test]
async fn phone_pairs_and_connects_over_lan_when_the_relay_is_unreachable() {
    let dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let runtime = start(dir.path()).await;
    // 中继指向一个没有服务的端口：只有局域网这条路走得通。
    runtime
        .save_settings("书房的 Mac", "ws://127.0.0.1:9", CODE)
        .unwrap();
    let port = wait_for(&runtime, |state| state.lan_port.is_some())
        .await
        .lan_port
        .unwrap();
    // 测试机不一定有局域网地址，把配对文本里的地址换成本机回环上的同一个端口。
    let mut payload = PairingPayload::decode(&runtime.issue_pairing().unwrap()).unwrap();
    payload.lan = vec![format!("127.0.0.1:{port}")];
    let phone = PhoneSession::start(
        PhoneStore::new(phone_dir.path()),
        NetDialer,
        "黄小五的 iPhone",
    )
    .unwrap();

    phone.pair(&payload.encode(), CODE).await.unwrap();

    let mut phone_state = phone.state();
    let state = timeout(
        WAIT,
        phone_state.wait_for(|state| state.link == Link::Online),
    )
    .await
    .expect("手机应经局域网连上")
    .unwrap()
    .clone();
    assert_eq!(state.via, Some(Via::Lan));
    wait_for(&runtime, |state| {
        state.devices.iter().any(|device| device.online)
    })
    .await;
}

#[tokio::test]
async fn pairing_the_same_phone_again_counts_as_another_used_text() {
    let dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let runtime = start(dir.path()).await;
    runtime
        .save_settings("书房的 Mac", "ws://127.0.0.1:9", CODE)
        .unwrap();
    let port = wait_for(&runtime, |state| state.lan_port.is_some())
        .await
        .lan_port
        .unwrap();
    let phone = PhoneSession::start(
        PhoneStore::new(phone_dir.path()),
        NetDialer,
        "黄小五的 iPhone",
    )
    .unwrap();
    for used in 1..=2 {
        let mut payload = PairingPayload::decode(&runtime.issue_pairing().unwrap()).unwrap();
        payload.lan = vec![format!("127.0.0.1:{port}")];
        phone.pair(&payload.encode(), CODE).await.unwrap();

        let state = wait_for(&runtime, |state| {
            state.pairings == used && state.devices.iter().any(|device| device.online)
        })
        .await;
        assert_eq!(state.devices.len(), 1);
        phone.unpair();
        wait_for(&runtime, |state| !state.devices[0].online).await;
    }

    let device = runtime.state().borrow().devices[0].device_id;
    runtime.revoke(device).unwrap();
    let state = wait_for(&runtime, |state| state.devices.is_empty()).await;
    assert_eq!(state.pairings, 2, "撤销配对不影响它");
}

#[tokio::test]
async fn pairing_needs_a_relay_or_a_lan_address() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = start(dir.path()).await;
    wait_for(&runtime, |state| state.lan_port.is_some()).await;
    // 探测本机局域网地址是异步的，给它一点时间。
    tokio::time::sleep(Duration::from_millis(300)).await;

    let has_lan = !runtime.state().borrow().lan.is_empty();

    // 没有配置中继时，有局域网地址才生成得出配对文本。
    assert_eq!(runtime.issue_pairing().is_some(), has_lan);
}

#[tokio::test]
async fn the_talk_shortcut_defaults_to_right_command_and_survives_a_restart() {
    use ch_host::TalkShortcut;
    let dir = tempfile::tempdir().unwrap();
    let first = start(dir.path()).await;
    assert_eq!(
        first.state().borrow().settings.talk_shortcut,
        Some(TalkShortcut::RIGHT_COMMAND)
    );

    // “不发送”也是一种选择，重启后不能回到默认值。
    first.set_talk_shortcut(None).unwrap();
    drop(first);
    let second = start(dir.path()).await;

    assert_eq!(second.state().borrow().settings.talk_shortcut, None);
    second
        .set_talk_shortcut(Some(TalkShortcut::RIGHT_CONTROL))
        .unwrap();
    assert_eq!(
        second.state().borrow().settings.talk_shortcut,
        Some(TalkShortcut::RIGHT_CONTROL)
    );
}

#[test]
fn a_recorded_shortcut_and_the_two_from_before_recording_are_read_back() {
    use ch_host::{HostSettings, TalkShortcut};
    let dir = tempfile::tempdir().unwrap();
    let store = HostStore::new(dir.path());
    // ⌃⌥空格。
    let recorded = TalkShortcut {
        key_code: 49,
        modifiers: 0x000C_0000,
    };
    store
        .save_settings(&HostSettings {
            talk_shortcut: Some(recorded),
            ..HostSettings::default()
        })
        .unwrap();
    assert_eq!(store.load_settings().unwrap().talk_shortcut, Some(recorded));

    // 能录制之前只有两个固定的选项，存的是名称。读不懂的话，升级后应用就起不来了。
    for (saved, expected) in [
        (r#""rightCommand""#, Some(TalkShortcut::RIGHT_COMMAND)),
        (r#""rightControl""#, Some(TalkShortcut::RIGHT_CONTROL)),
        ("null", None),
    ] {
        let text = format!(r#"{{"macName":"书房","talkShortcut":{saved}}}"#);
        std::fs::write(dir.path().join("settings.json"), text).unwrap();
        let settings = store.load_settings().unwrap();
        assert_eq!(settings.talk_shortcut, expected);
        assert_eq!(settings.mac_name, "书房");
    }
}

#[tokio::test]
async fn launch_commands_are_kept_on_one_line_and_survive_a_restart() {
    use ch_host::LaunchCommands;
    let dir = tempfile::tempdir().unwrap();
    // 旧版本保存的设置里没有这一项。
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{"macName":"书房的 Mac"}"#,
    )
    .unwrap();
    let first = start(dir.path()).await;
    assert_eq!(
        first.state().borrow().settings.commands,
        LaunchCommands::default()
    );

    // 换行在终端里就是回车，后半句会被当成另一条命令执行。
    first
        .set_launch_commands(LaunchCommands::new("  cc\n", "codex\r\n--no-daemon"))
        .unwrap();
    drop(first);
    let second = start(dir.path()).await;

    let settings = second.state().borrow().settings.clone();
    assert_eq!(settings.commands.claude_code, "cc");
    assert_eq!(settings.commands.codex, "codex --no-daemon");
    assert_eq!(settings.mac_name, "书房的 Mac");
}
