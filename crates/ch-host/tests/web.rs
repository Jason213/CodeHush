//! 网页版的端到端测试：开关、静态文件、来源检查，以及网页经 WebSocket 配对和看会话。

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ch_channel::{Identity, PairingPayload, WsCarrier};
use ch_client::PhoneClient;
use ch_cmux::testing::{FakeCmux, idle_agent};
use ch_cmux::{PromptState, SessionDirectory};
use ch_host::{Courier, HostRuntime, HostState, HostStore, Parcel, Tunnel, WebProblem, WebState};
use ch_proto::{Request, Response, WebPushTarget};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const WAIT: Duration = Duration::from_secs(5);
const ORIGIN: &str = "https://mac.demo.ts.net:8443";

/// Tailscale 的替身：记下转发到哪个端口，可以指定打不开的原因。
#[derive(Default)]
struct FakeTunnel {
    port: Mutex<Option<u16>>,
    problem: Mutex<Option<WebProblem>>,
    /// 收不回来。
    stuck: AtomicBool,
}

impl FakeTunnel {
    fn port(&self) -> Option<u16> {
        *self.port.lock().unwrap()
    }
}

impl Tunnel for FakeTunnel {
    fn open(&self, port: u16) -> Result<String, WebProblem> {
        if let Some(problem) = *self.problem.lock().unwrap() {
            return Err(problem);
        }
        let mut open = self.port.lock().unwrap();
        if open.is_some_and(|open| open != port) {
            return Err(WebProblem::PortTaken);
        }
        *open = Some(port);
        Ok(ORIGIN.to_owned())
    }

    fn close(&self, port: u16) -> Result<(), WebProblem> {
        if self.stuck.load(Ordering::SeqCst) {
            return Err(WebProblem::Failed);
        }
        self.port.lock().unwrap().take_if(|open| *open == port);
        Ok(())
    }
}

/// 推送服务的替身：记下送到哪些地址，按指定的状态码答复。
struct FakeCourier {
    sent: Mutex<Vec<String>>,
    answer: AtomicU16,
    /// 被别人占着时先不答复。
    gate: tokio::sync::Mutex<()>,
}

impl FakeCourier {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::default(),
            answer: AtomicU16::new(201),
            gate: tokio::sync::Mutex::default(),
        })
    }

    fn count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }
}

impl Courier for FakeCourier {
    fn deliver(&self, parcel: Parcel) -> Option<u16> {
        let answer = self.answer.load(Ordering::SeqCst);
        self.sent.lock().unwrap().push(parcel.endpoint);
        let _open = self.gate.blocking_lock();
        Some(answer)
    }
}

type Host = Arc<HostRuntime<FakeCmux>>;

async fn start(dir: &std::path::Path, tunnel: &Arc<FakeTunnel>) -> Host {
    start_with(dir, tunnel, FakeCourier::new()).await.0
}

async fn start_with(
    dir: &std::path::Path,
    tunnel: &Arc<FakeTunnel>,
    courier: Arc<FakeCourier>,
) -> (Host, Arc<FakeCmux>, Arc<SessionDirectory<FakeCmux>>) {
    let site = dir.join("site");
    std::fs::create_dir_all(site.join("assets")).unwrap();
    std::fs::write(site.join("index.html"), "<title>轻码</title>").unwrap();
    std::fs::write(site.join("nsh.0589b72e43.wasm"), "raw").unwrap();
    std::fs::write(site.join("nsh.0589b72e43.wasm.br"), "packed").unwrap();
    std::fs::write(site.join("nsh-syntaxes.ea0da56d04.bin"), "grammar").unwrap();
    std::fs::write(dir.join("secret.html"), "不该给出去").unwrap();
    let fake = Arc::new(FakeCmux::new());
    fake.add_workspace("W1", "接口限流改造");
    fake.add_session("W1", "S1", "Claude Code", idle_agent());
    let directory = Arc::new(SessionDirectory::new(fake.clone()));
    directory.refresh_all().await;
    let host = HostRuntime::start(
        HostStore::new(dir.join("state")),
        fake.clone(),
        directory.clone(),
        None,
    )
    .unwrap();
    // 没有局域网地址的机器上也要能生成配对文本。
    host.save_settings("书房的 Mac", "ws://127.0.0.1:9", "code")
        .unwrap();
    host.offer_web(site, tunnel.clone(), courier).unwrap();
    (host, fake, directory)
}

async fn wait_web(host: &Host, wanted: impl Fn(&WebState) -> bool) -> WebState {
    let mut state = host.state();
    let found = timeout(
        WAIT,
        state.wait_for(|state: &HostState| state.web.as_ref().is_some_and(&wanted)),
    )
    .await
    .expect("网页版的状态没有变成想要的")
    .unwrap();
    found.web.clone().unwrap()
}

#[tokio::test]
async fn the_old_forward_is_taken_back_before_moving_to_another_port() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let host = start(dir.path(), &tunnel).await;
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    let old = tunnel.port();

    // 前一个还占着端口，再启动的只能换一个；这时旧的转发收不回来，不能就此忘掉它。
    tunnel.stuck.store(true, Ordering::SeqCst);
    let moved = start(dir.path(), &tunnel).await;
    wait_web(&moved, |web| matches!(web, WebState::Unavailable(_))).await;
    assert_eq!(tunnel.port(), old);

    tunnel.stuck.store(false, Ordering::SeqCst);
    let mut state = moved.state();
    timeout(
        Duration::from_secs(20),
        state.wait_for(|state| matches!(state.web, Some(WebState::On(_)))),
    )
    .await
    .expect("应收回旧的，换成新的")
    .unwrap();
    assert!(tunnel.port().is_some() && tunnel.port() != old);
}

/// 直接向本机端口发一个 GET，返回整个应答。
async fn get(port: u16, path: &str, extra: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{extra}\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

async fn open_link(
    port: u16,
    origin: &str,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, u16> {
    let mut request = format!("ws://127.0.0.1:{port}/link")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", origin.parse().unwrap());
    match tokio_tungstenite::connect_async(request).await {
        Ok((socket, _)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(answer)) => Err(answer.status().as_u16()),
        Err(error) => panic!("{error}"),
    }
}

#[tokio::test]
async fn the_web_version_is_off_until_switched_on_and_stays_on_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let host = start(dir.path(), &tunnel).await;
    wait_web(&host, |web| *web == WebState::Off).await;
    assert_eq!(tunnel.port(), None);

    host.set_web_enabled(true).unwrap();
    let on = wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    assert_eq!(on, WebState::On(format!("{ORIGIN}/")));
    assert!(tunnel.port().is_some());

    let restarted = start(dir.path(), &tunnel).await;
    wait_web(&restarted, |web| matches!(web, WebState::On(_))).await;
}

#[tokio::test]
async fn a_forward_left_behind_is_taken_back_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let host = start(dir.path(), &tunnel).await;
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    tunnel.stuck.store(true, Ordering::SeqCst);
    host.set_web_enabled(false).unwrap();
    wait_web(&host, |web| *web == WebState::Off).await;
    assert!(tunnel.port().is_some());

    tunnel.stuck.store(false, Ordering::SeqCst);
    let _restarted = start(dir.path(), &tunnel).await;
    timeout(WAIT, async {
        while tunnel.port().is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("应收回");
}

#[tokio::test]
async fn the_page_and_its_files_are_served_from_this_machine_only() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let host = start(dir.path(), &tunnel).await;
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    let port = tunnel.port().unwrap();

    let page = get(port, "/", "").await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("no-cache") && page.ends_with("<title>轻码</title>"));

    let packed = get(
        port,
        "/nsh.0589b72e43.wasm",
        "Accept-Encoding: gzip, br\r\n",
    )
    .await;
    assert!(packed.contains("content-encoding: br") && packed.ends_with("packed"));
    assert!(packed.contains("immutable") && packed.contains("application/wasm"));
    // 代码高亮用的语法文件没有专门的类型。
    let grammar = get(port, "/nsh-syntaxes.ea0da56d04.bin", "").await;
    assert!(grammar.starts_with("HTTP/1.1 200") && grammar.contains("application/octet-stream"));
    let raw = get(port, "/nsh.0589b72e43.wasm", "").await;
    assert!(!raw.contains("content-encoding") && raw.ends_with("raw"));

    for path in [
        "/missing.js",
        "/../secret.html",
        "/assets/../../secret.html",
    ] {
        assert!(
            get(port, path, "").await.starts_with("HTTP/1.1 404"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_page_pairs_and_reads_the_sessions_until_the_web_version_is_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let host = start(dir.path(), &tunnel).await;
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    let port = tunnel.port().unwrap();

    assert_eq!(
        open_link(port, "https://somewhere.example").await.err(),
        Some(403),
        "别的网站打开的网页不能连"
    );

    let payload = PairingPayload::decode(&host.issue_pairing().unwrap()).unwrap();
    let carrier = WsCarrier::new(open_link(port, ORIGIN).await.unwrap());
    let page = PhoneClient::pair(
        carrier,
        &Identity::generate().unwrap(),
        &payload,
        "iPhone 网页版",
    )
    .await
    .unwrap();
    let Response::Snapshot(snapshot) = page.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应得到会话清单");
    };
    assert_eq!(snapshot.workspaces[0].sessions[0].title, "Claude Code");
    assert_eq!(host.state().borrow().devices[0].name, "iPhone 网页版");

    host.set_web_enabled(false).unwrap();
    timeout(WAIT, page.closed())
        .await
        .expect("关掉后网页应断开");
    wait_web(&host, |web| *web == WebState::Off).await;
    assert_eq!(tunnel.port(), None);
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn it_comes_up_by_itself_once_the_problem_is_fixed() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    *tunnel.problem.lock().unwrap() = Some(WebProblem::NoHttps);
    let host = start(dir.path(), &tunnel).await;

    host.set_web_enabled(true).unwrap();
    let off = wait_web(&host, |web| matches!(web, WebState::Unavailable(_))).await;
    assert_eq!(off, WebState::Unavailable(WebProblem::NoHttps));

    *tunnel.problem.lock().unwrap() = None;
    let mut state = host.state();
    timeout(
        Duration::from_secs(60),
        state.wait_for(|state| matches!(state.web, Some(WebState::On(_)))),
    )
    .await
    .expect("应自己再试")
    .unwrap();
}

/// 配对一个网页，登记推送地址，然后收起来。
async fn hidden_page(host: &Host, port: u16, address: &str) -> PhoneClient {
    let payload = PairingPayload::decode(&host.issue_pairing().unwrap()).unwrap();
    let carrier = WsCarrier::new(open_link(port, ORIGIN).await.unwrap());
    let page = PhoneClient::pair(carrier, &Identity::generate().unwrap(), &payload, "网页")
        .await
        .unwrap();
    register(&page, address).await;
    say(&page, Request::WebVisible { visible: false }).await;
    page
}

async fn say(page: &PhoneClient, request: Request) {
    assert_eq!(page.request(request).await.unwrap(), Response::Done);
}

async fn register(page: &PhoneClient, address: &str) {
    let Response::WebPushKey { key } = page.request(Request::GetWebPushKey).await.unwrap() else {
        panic!("应得到公钥");
    };
    // 这里只看有没有推送，内容能不能解开另有测试；浏览器的公钥也是同一种格式，借用一下。
    let target = WebPushTarget {
        endpoint: address.into(),
        p256dh: key,
        auth: "BwcHBwcHBwcHBwcHBwcHBw".into(),
    };
    say(page, Request::SetWebPush { target }).await;
}

/// 让唯一的会话开始或不再等用户。
async fn waits(fake: &FakeCmux, directory: &SessionDirectory<FakeCmux>, on: bool) {
    let mut state = idle_agent();
    if on {
        state.prompt = PromptState::Dialog;
    }
    fake.set_input_state("S1", state);
    directory.refresh_all().await;
    // 提醒的任务看过这一次再往下走，不然两次变化会并成一次。
    tokio::time::sleep(Duration::from_millis(50)).await;
}

async fn pushed(courier: &FakeCourier, wanted: usize) {
    timeout(WAIT, async {
        while courier.count() < wanted {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("应推送");
}

/// 该推送的话，过这么久一定已经推送了。
const LONG_ENOUGH: Duration = Duration::from_millis(2500);

#[tokio::test]
async fn a_hidden_page_is_pushed_once_when_a_session_starts_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let courier = FakeCourier::new();
    let (host, fake, directory) = start_with(dir.path(), &tunnel, courier.clone()).await;
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    let page = hidden_page(&host, tunnel.port().unwrap(), "https://push.demo/a").await;
    let waits = async |on| waits(&fake, &directory, on).await;

    // 显示着时不推送，收起来以后也不补：用户已经看到了。
    say(&page, Request::WebVisible { visible: true }).await;
    waits(true).await;
    say(&page, Request::WebVisible { visible: false }).await;
    tokio::time::sleep(LONG_ENOUGH).await;
    assert_eq!(courier.count(), 0);

    // 收起来以后才开始等的，推送一次。
    waits(false).await;
    waits(true).await;
    pushed(&courier, 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(courier.count(), 1);

    // 推送服务说地址没用了：以后不再推送。
    courier.answer.store(410, Ordering::SeqCst);
    waits(false).await;
    waits(true).await;
    pushed(&courier, 2).await;
    waits(false).await;
    waits(true).await;
    tokio::time::sleep(LONG_ENOUGH).await;
    assert_eq!(courier.count(), 2);
}

#[tokio::test]
async fn nothing_is_pushed_while_the_web_version_is_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let courier = FakeCourier::new();
    let (host, fake, directory) = start_with(dir.path(), &tunnel, courier.clone()).await;
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    let _page = hidden_page(&host, tunnel.port().unwrap(), "https://push.demo/a").await;

    host.set_web_enabled(false).unwrap();
    wait_web(&host, |web| *web == WebState::Off).await;
    waits(&fake, &directory, true).await;
    tokio::time::sleep(LONG_ENOUGH).await;
    assert_eq!(courier.count(), 0);

    // 重新打开不补发关着的时候开始等的，之后的照常推送。
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    tokio::time::sleep(LONG_ENOUGH).await;
    assert_eq!(courier.count(), 0);
    waits(&fake, &directory, false).await;
    waits(&fake, &directory, true).await;
    pushed(&courier, 1).await;
}

#[tokio::test]
async fn changes_made_while_a_push_is_on_its_way_are_respected() {
    let dir = tempfile::tempdir().unwrap();
    let tunnel = Arc::new(FakeTunnel::default());
    let courier = FakeCourier::new();
    let (host, fake, directory) = start_with(dir.path(), &tunnel, courier.clone()).await;
    host.set_web_enabled(true).unwrap();
    wait_web(&host, |web| matches!(web, WebState::On(_))).await;
    let port = tunnel.port().unwrap();
    let first = hidden_page(&host, port, "https://push.demo/old").await;
    let _second = hidden_page(&host, port, "https://push.demo/revoked").await;

    // 第一台的还没有答复，这时撤销第二台，第一台也换了地址。
    let gate = courier.gate.lock().await;
    courier.answer.store(410, Ordering::SeqCst);
    waits(&fake, &directory, true).await;
    pushed(&courier, 1).await;
    let revoked = host.state().borrow().devices[1].device_id;
    host.revoke(revoked).unwrap();
    register(&first, "https://push.demo/new").await;
    drop(gate);

    // 撤销了的不再推送；旧地址作废，不连累新地址。
    courier.answer.store(201, Ordering::SeqCst);
    waits(&fake, &directory, false).await;
    waits(&fake, &directory, true).await;
    tokio::time::sleep(LONG_ENOUGH).await;
    let sent = courier.sent.lock().unwrap().clone();
    assert_eq!(sent[0], "https://push.demo/old");
    assert!(sent.len() > 1 && sent[1..].iter().all(|to| to == "https://push.demo/new"));
}
