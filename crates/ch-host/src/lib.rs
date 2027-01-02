//! Mac 端服务：接受手机的加密连接，把请求接到 cmux，并在会话变化时推送快照。

mod folders;
mod launch;
mod mic;
mod picture;
mod push;
mod runtime;
mod site;
mod store;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tunnel;

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use ch_channel::{
    Auth, AuthDecision, Carrier, DeviceId, Identity, PairingPayload, PairingTokenBook, PeerHello,
    SecureChannel,
};
use ch_cmux::{
    CmuxApi, CmuxError, CmuxLink, DirectorySnapshot, PromptState, SessionDirectory, SessionEntry,
    TerminalKey,
};
use ch_proto::{
    AgentKind, ClientFrame, ConversationItem, ErrorCode, Event, Key, MAX_TERMINAL_LINES, Place,
    Request, Response, ServerFrame, Session, SessionState, Snapshot, Speaker, Workspace, decode,
    decode_audio, encode,
};
use tokio::sync::{Notify, broadcast, mpsc, watch};

use folders::RecentFolders;
use mic::{MicHub, MicRequest, Reply};
use push::Look;

pub use launch::LaunchCommands;
pub use mic::{HostKey, KeyRefusal, MicBackend, MicHolder, MicOutput, TalkShortcut};
pub use push::{Courier, HttpCourier, Parcel};
pub use runtime::{
    DeviceStatus, HostRuntime, HostSettings, HostState, HostStore, RelayState, WebState,
};
pub use store::{PairedDevice, PairedDevices};
pub use tunnel::{Tailscale, ThisMac, Tunnel, WebProblem};

/// 手机一次可以输入的文字上限。
const MAX_INPUT_BYTES: usize = 100_000;
/// 一次返回的终端文字上限，超过时只保留末尾。留出余量给信息的其他字段。
const MAX_TERMINAL_BYTES: usize = 900_000;
/// 握手必须在这段时间内完成。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 手机超过这么久没有发来任何信息就当作已经断开。手机在线时每 15 秒探测一次连接；
/// 经中继连接时手机异常断开不会通知到这一端，只能靠这个发现。
const IDLE_LIMIT: Duration = Duration::from_secs(45);
/// 新建、关闭或改名之后最多等多久让会话清单跟上，以及每隔多久再读一次。
/// 实测 cmux 的清单比新建的应答晚几十毫秒。
const LISTED_LIMIT: Duration = Duration::from_secs(2);
const LISTED_STEP: Duration = Duration::from_millis(50);
/// 屏幕文字里连续的空行最多留几行。
const MAX_BLANK_LINES: usize = 2;

/// 终端里的图片(kitty 协议)用这个占位字符排成一格一格，cmux 给的文字里只有它，没有图片本身。
const PICTURE_CELL: char = '\u{10eeee}';

/// 整理读到的屏幕文字：去掉行尾的空白，连续的空行只留两行，一张图片(或并排的几张)收成一行“[图片]”。
///
/// 全屏界面(如 Codex)把输入框固定在最下面，内容少的时候中间是几十行空行，带底色的行还用空格补到整行宽。
/// 原样显示在手机上，滚到底只看得到一片空白。
fn compact_screen(text: &str) -> String {
    let mut blank = 0;
    let mut in_picture = false;
    let lines: Vec<&str> = text
        .split('\n')
        .map(str::trim_end)
        .filter_map(|line| {
            let continued = in_picture;
            in_picture = line.contains(PICTURE_CELL);
            if in_picture {
                blank = 0;
                return (!continued).then_some("[图片]");
            }
            blank = if line.is_empty() { blank + 1 } else { 0 };
            (blank <= MAX_BLANK_LINES).then_some(line)
        })
        .collect();
    lines.join("\n")
}

/// Mac 端服务。
pub struct HostService<C: CmuxApi> {
    api: Arc<C>,
    directory: Arc<SessionDirectory<C>>,
    identity: Identity,
    devices: Mutex<PairedDevices>,
    tokens: PairingTokenBook,
    /// 启动以来有几份配对文本已经用掉。
    pairings: AtomicU64,
    input_allowed: watch::Sender<bool>,
    revoked: broadcast::Sender<DeviceId>,
    connected: watch::Sender<Vec<DeviceId>>,
    lan: watch::Sender<Vec<String>>,
    /// 麦克风会话。应用没有提供系统能力时为空，手机会被告知这台 Mac 没有麦克风功能。
    mic: OnceLock<MicHub>,
    /// 配对已被撤销的手机，麦克风会话在每次发键前核对。
    barred: mic::Barred,
    talk_shortcut: watch::Sender<Option<TalkShortcut>>,
    /// 新建会话时启动各种 agent 的命令。
    commands: Mutex<LaunchCommands>,
    /// 新建工作区时用过的目录。
    recent: Mutex<RecentFolders>,
    /// 给每条连接编号：麦克风的持有者是一条连接，不是一台设备。
    next_conn: AtomicU64,
    /// 网页版登记推送要用的公钥，没有打开过网页版时为空。
    push_key: OnceLock<String>,
    /// 说过自己有没有显示着的网页，各自最近的情况。
    looks: Mutex<HashMap<DeviceId, Look>>,
    /// 上面的情况或推送地址变了。
    looked: Notify,
}

/// 连接结束时通知麦克风会话收尾，并记下这个网页不再显示着。
struct Leaving<C: CmuxApi> {
    service: Arc<HostService<C>>,
    device_id: DeviceId,
    mic: Option<MicHub>,
    conn: u64,
    /// 结束的原因是配对被撤销：这时不替它补发结束的按键。
    revoked: bool,
}

impl<C: CmuxApi> Drop for Leaving<C> {
    fn drop(&mut self) {
        self.service.gone(self.device_id, self.conn);
        if let Some(mic) = &self.mic {
            mic.gone(self.conn, self.revoked);
        }
    }
}

/// 麦克风会话的请求交给会话任务处理，其余的返回空。
fn mic_request(request: &Request) -> Option<MicRequest> {
    match request {
        Request::MicStart => Some(MicRequest::Start),
        Request::MicStop => Some(MicRequest::Stop),
        Request::MicTalk { phase } => Some(MicRequest::Talk(*phase)),
        Request::MicMode { continuous } => Some(MicRequest::Mode(*continuous)),
        _ => None,
    }
}

/// 一条已通过握手的连接。丢弃时把这台手机从在线清单里去掉一次。
struct Online {
    connected: watch::Sender<Vec<DeviceId>>,
    device_id: DeviceId,
}

impl Drop for Online {
    fn drop(&mut self) {
        self.connected.send_modify(|list| {
            if let Some(index) = list.iter().position(|id| *id == self.device_id) {
                list.swap_remove(index);
            }
        });
    }
}

fn error(code: ErrorCode, message: &str) -> Response {
    Response::Error {
        code,
        message: message.to_owned(),
    }
}

/// 把 cmux 的错误转成给手机的应答，不带 cmux 的原始说明。
fn cmux_failure(failure: CmuxError) -> Response {
    match failure {
        CmuxError::Rpc { code, .. } if code == "not_found" => {
            error(ErrorCode::SessionNotFound, "会话已关闭")
        }
        CmuxError::Rpc { .. } | CmuxError::Protocol(_) => {
            error(ErrorCode::Internal, "cmux 返回了错误")
        }
        CmuxError::Refused => unavailable(CmuxLink::Refused),
        CmuxError::NotRunning | CmuxError::Timeout | CmuxError::Io(_) => {
            unavailable(CmuxLink::NotRunning)
        }
    }
}

/// 没有连上 cmux 时给手机的应答。
fn unavailable(link: CmuxLink) -> Response {
    let message = match link {
        CmuxLink::Refused => "cmux 没有允许轻码连接",
        CmuxLink::NotRunning | CmuxLink::Connected => "cmux 未运行",
    };
    error(ErrorCode::CmuxUnavailable, message)
}

/// 只保留文字的末尾，使字节数不超过上限，并且不切断字符。
fn tail_within(text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// 把手机给的目录换成这台 Mac 上的路径：`~` 开头的接到主目录后面。
fn local_directory(directory: &str) -> PathBuf {
    match directory.strip_prefix('~') {
        Some("") => folders::home(),
        Some(rest) if rest.starts_with('/') => folders::home().join(&rest[1..]),
        _ => PathBuf::from(directory),
    }
}

fn to_proto(snapshot: &DirectorySnapshot, input_allowed: bool, mic_supported: bool) -> Snapshot {
    Snapshot {
        revision: snapshot.revision,
        cmux_available: snapshot.available(),
        cmux_refused: snapshot.link == CmuxLink::Refused,
        input_allowed,
        mic_supported,
        folders_supported: true,
        manage_supported: true,
        workspaces: snapshot
            .workspaces
            .iter()
            .map(|workspace| Workspace {
                id: workspace.id.clone(),
                title: workspace.title.clone(),
                directory: workspace.directory.clone(),
                sessions: workspace
                    .sessions
                    .iter()
                    .map(|session| Session {
                        surface_id: session.surface_id.clone(),
                        workspace_id: session.workspace_id.clone(),
                        title: session.title.clone(),
                        is_agent: session.runs_agent(),
                        agent: session.agent.map(|agent| match agent {
                            ch_cmux::AgentKind::ClaudeCode => AgentKind::ClaudeCode,
                            ch_cmux::AgentKind::Codex => AgentKind::Codex,
                            ch_cmux::AgentKind::Other => AgentKind::Other,
                        }),
                        state: match session.state {
                            _ if session.question => SessionState::WaitingForUser,
                            ch_cmux::SessionState::Running => SessionState::Running,
                            ch_cmux::SessionState::Idle => SessionState::Idle,
                            ch_cmux::SessionState::WaitingForUser => SessionState::WaitingForUser,
                            ch_cmux::SessionState::Unknown => SessionState::Unknown,
                        },
                        // 屏幕上还有确认框时，得先用按键答复它。
                        question: session.question
                            && session.state != ch_cmux::SessionState::WaitingForUser,
                    })
                    .collect(),
            })
            .collect(),
    }
}

impl<C: CmuxApi> HostService<C> {
    /// 创建服务。手机输入默认允许。
    pub fn new(
        api: Arc<C>,
        directory: Arc<SessionDirectory<C>>,
        identity: Identity,
        devices: PairedDevices,
    ) -> Arc<Self> {
        Arc::new(Self {
            api,
            directory,
            identity,
            devices: Mutex::new(devices),
            tokens: PairingTokenBook::new(),
            pairings: AtomicU64::new(0),
            input_allowed: watch::channel(true).0,
            revoked: broadcast::channel(16).0,
            connected: watch::channel(Vec::new()).0,
            lan: watch::channel(Vec::new()).0,
            mic: OnceLock::new(),
            barred: mic::Barred::default(),
            talk_shortcut: watch::channel(Some(TalkShortcut::RIGHT_COMMAND)).0,
            commands: Mutex::default(),
            recent: Mutex::default(),
            next_conn: AtomicU64::new(1),
            push_key: OnceLock::new(),
            looks: Mutex::default(),
            looked: Notify::new(),
        })
    }

    /// 启用麦克风功能：`backend` 提供虚拟麦克风的输出和发键。只有第一次调用生效。必须在 tokio 运行时里调用。
    pub fn enable_mic(&self, backend: Arc<dyn MicBackend>) {
        self.mic.get_or_init(|| {
            MicHub::start(
                backend,
                self.input_allowed.subscribe(),
                self.talk_shortcut.subscribe(),
                self.barred.clone(),
            )
        });
    }

    /// 设置说话快捷键，`None` 表示不发送。正在进行的一轮说话仍用它开始时的那个。
    pub fn set_talk_shortcut(&self, shortcut: Option<TalkShortcut>) {
        self.talk_shortcut.send_replace(shortcut);
    }

    /// 设置新建会话时启动各种 agent 的命令，对之后新建的会话生效。
    pub fn set_launch_commands(&self, commands: LaunchCommands) {
        *self.commands() = commands;
    }

    fn commands(&self) -> MutexGuard<'_, LaunchCommands> {
        self.commands
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 从 `path` 这个文件读取新建工作区时用过的目录，之后有变化也写回去。没有调用时只记在内存里。
    pub fn recall_folders(&self, path: PathBuf) {
        *self.recent() = RecentFolders::load(path);
    }

    fn recent(&self) -> MutexGuard<'_, RecentFolders> {
        self.recent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 列出一个文件夹里的文件夹；没有给路径时自己选一处，并附上用过的目录。
    async fn list_folders(&self, path: Option<String>) -> Response {
        if !self.input_allowed() {
            return error(ErrorCode::InputDisabled, "Mac 已关闭手机输入");
        }
        let home = folders::home();
        let (path, listed, recent) = match path {
            Some(path) => {
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return error(ErrorCode::BadRequest, "Mac 上没有这个文件夹");
                }
                let listed = folders::read(path.clone()).await;
                (path, listed, Vec::new())
            }
            None => {
                let recent = self.recent().list().to_vec();
                let open = self.directory.snapshot();
                let open = open.workspaces.iter().map(|open| open.directory.clone());
                let used: Vec<String> = recent.iter().cloned().chain(open).collect();
                let start = folders::start(&used, &home);
                let recent = folders::present(recent).await;
                match folders::read(start.clone()).await {
                    Ok(listed) => (start, Ok(listed), recent),
                    // 选的那一处读不出来，换成主目录；用过的目录照样给。
                    Err(_) => {
                        let listed = folders::read(home.clone()).await.unwrap_or_default();
                        (home.clone(), Ok(listed), recent)
                    }
                }
            }
        };
        match listed {
            Ok((names, more)) => Response::Folders {
                path: path.to_string_lossy().into_owned(),
                names,
                more,
                home: home.to_string_lossy().into_owned(),
                recent,
            },
            Err(failure) => match failure.kind() {
                io::ErrorKind::PermissionDenied => error(
                    ErrorCode::BadRequest,
                    "Mac 不允许轻码读取这个文件夹。可以在 Mac 的“系统设置 > 隐私与安全性 > 文件与文件夹”里允许，或直接输入路径",
                ),
                io::ErrorKind::TimedOut => error(
                    ErrorCode::BadRequest,
                    "Mac 还没有读出这个文件夹，可能正在 Mac 上等你允许。也可以直接输入路径",
                ),
                _ => error(ErrorCode::BadRequest, "Mac 上没有这个文件夹"),
            },
        }
    }

    /// 订阅此刻持有麦克风的手机。没有启用麦克风功能时为空。
    pub fn mic_holder(&self) -> Option<watch::Receiver<Option<MicHolder>>> {
        self.mic.get().map(MicHub::holder)
    }

    fn devices(&self) -> MutexGuard<'_, PairedDevices> {
        self.devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 本机的设备标识，手机经中继连接时以它为目标。
    pub fn device_id(&self) -> DeviceId {
        self.identity.device_id
    }

    /// 打开或关闭“允许手机输入和答复”。变化会立即推送给已连接的手机。
    pub fn set_input_allowed(&self, allowed: bool) {
        self.input_allowed.send_if_modified(|current| {
            let changed = *current != allowed;
            *current = allowed;
            changed
        });
    }

    /// 当前是否允许手机输入和答复。
    pub fn input_allowed(&self) -> bool {
        *self.input_allowed.borrow()
    }

    /// 生成一份配对信息，其中的令牌 5 分钟内有效、只能用一次。
    pub fn issue_pairing(&self, mac_name: &str, relay: Option<String>) -> PairingPayload {
        PairingPayload {
            version: 1,
            mac_id: self.identity.device_id,
            mac_name: mac_name.to_owned(),
            mac_public_key: self.identity.public_key,
            token: self.tokens.issue(Instant::now()),
            relay,
            lan: self.lan_endpoints(),
        }
    }

    /// 已配对的手机。
    pub fn paired_devices(&self) -> Vec<PairedDevice> {
        self.devices().list().to_vec()
    }

    /// 撤销一台手机的配对，并立即断开它当前的连接。返回它之前是否已配对。
    ///
    /// # 错误
    /// 清单写回文件失败时返回错误，此时它仍是配对的，连接也不断开。
    pub fn revoke(&self, device_id: DeviceId) -> std::io::Result<bool> {
        let removed = self.devices().remove(device_id)?;
        // 先让麦克风会话立刻不再替它发键，再通知它的连接结束。
        self.barred
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(device_id);
        let _ = self.revoked.send(device_id);
        Ok(removed)
    }

    /// 设置这台 Mac 在局域网里可以直连的地址。变化会推送给已连接的手机，并写进之后生成的配对信息。
    pub fn set_lan_endpoints(&self, endpoints: Vec<String>) {
        self.lan.send_if_modified(|current| {
            let changed = *current != endpoints;
            if changed {
                *current = endpoints;
            }
            changed
        });
    }

    /// 这台 Mac 在局域网里可以直连的地址。
    pub fn lan_endpoints(&self) -> Vec<String> {
        self.lan.borrow().clone()
    }

    /// 订阅此刻连着的手机。同一台手机短暂有两条连接时会出现两次。
    pub fn connected(&self) -> watch::Receiver<Vec<DeviceId>> {
        self.connected.subscribe()
    }

    /// 启动以来有几份配对文本已经用掉。
    pub fn pairings(&self) -> u64 {
        self.pairings.load(Ordering::Relaxed)
    }

    /// 握手时决定是否接受一台手机。
    fn authorize(&self, hello: &PeerHello) -> AuthDecision {
        match &hello.auth {
            Auth::Pair { token, device_name } => {
                if !self.tokens.consume(token, Instant::now()) {
                    return AuthDecision::Reject;
                }
                let device = PairedDevice {
                    device_id: hello.device_id,
                    public_key: hello.public_key,
                    name: device_name.clone(),
                    web_push: None,
                };
                // 记不下来就不接受：否则这台手机下次连接会被当成未配对。
                match self.devices().add(device) {
                    Ok(()) => {
                        self.pairings.fetch_add(1, Ordering::Relaxed);
                        // 重新配对之后又可以发键了。
                        self.barred
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .retain(|barred| *barred != hello.device_id);
                        AuthDecision::Accept
                    }
                    Err(_) => AuthDecision::Reject,
                }
            }
            Auth::Resume => match self.devices().get(hello.device_id) {
                Some(device) if device.public_key == hello.public_key => AuthDecision::Accept,
                _ => AuthDecision::Reject,
            },
        }
    }

    fn snapshot(&self) -> Snapshot {
        to_proto(
            &self.directory.snapshot(),
            self.input_allowed(),
            self.mic.get().is_some(),
        )
    }

    fn looks(&self) -> MutexGuard<'_, HashMap<DeviceId, Look>> {
        self.looks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 这台设备的网页最近有没有显示着；不是网页，或还没说过时为空。
    fn look(&self, device_id: DeviceId) -> Option<Look> {
        self.looks().get(&device_id).copied()
    }

    /// 收到了一个网页的信息：它说过自己显示着的话，此刻也还显示着。
    fn heard(&self, device_id: DeviceId, conn: u64) {
        if let Some(look) = self.looks().get_mut(&device_id)
            && look.conn == conn
            && look.visible
        {
            look.last = tokio::time::Instant::now();
        }
    }

    /// 一条连接结束了，它的网页当作不再显示着。
    fn gone(&self, device_id: DeviceId, conn: u64) {
        if let Some(look) = self.looks().get_mut(&device_id)
            && look.conn == conn
        {
            look.visible = false;
            self.looked.notify_one();
        }
    }

    /// 网页版专有的请求，其余的返回空。
    fn web_request(&self, device_id: DeviceId, conn: u64, request: &Request) -> Option<Response> {
        let Some(key) = self.push_key.get() else {
            // 没有带上网页版：交给后面当作不认识的请求处理。
            return None;
        };
        match request {
            Request::GetWebPushKey => Some(Response::WebPushKey { key: key.clone() }),
            Request::SetWebPush { target } => {
                if !push::is_usable(target) {
                    return Some(error(ErrorCode::BadRequest, "推送地址不可用"));
                }
                let saved = self.devices().set_web_push(device_id, Some(target.clone()));
                self.looked.notify_one();
                Some(match saved {
                    Ok(()) => Response::Done,
                    Err(_) => error(ErrorCode::Internal, "无法保存推送地址"),
                })
            }
            Request::WebVisible { visible } => {
                let now = tokio::time::Instant::now();
                let mut looks = self.looks();
                // 从显示变成收起的那一刻还看得到；一直收着的不算。
                let last = match looks.get(&device_id) {
                    Some(look) if !look.visible && !visible => look.last,
                    _ => now,
                };
                looks.insert(
                    device_id,
                    Look {
                        conn,
                        visible: *visible,
                        last,
                    },
                );
                drop(looks);
                self.looked.notify_one();
                Some(Response::Done)
            }
            _ => None,
        }
    }

    /// 在一条承载上服务一台手机，直到连接断开或配对被撤销。
    pub async fn serve<K: Carrier>(self: Arc<Self>, carrier: K) {
        // 握手限时：对端连上后迟迟不完成握手时不能一直占着资源。
        let accepting =
            SecureChannel::accept(carrier, &self.identity, |hello| self.authorize(hello));
        let Ok(Ok((channel, hello))) = tokio::time::timeout(HANDSHAKE_TIMEOUT, accepting).await
        else {
            return;
        };
        self.connected
            .send_modify(|list| list.push(hello.device_id));
        let _online = Online {
            connected: self.connected.clone(),
            device_id: hello.device_id,
        };
        let (tx, mut rx) = channel.split();
        let conn = self.next_conn.fetch_add(1, Ordering::Relaxed);
        // 麦克风会话给这台手机的应答和事件，按发生的先后。
        let (mic_out, mut mic_frames) = mpsc::unbounded_channel();
        let mut leaving = Leaving {
            service: self.clone(),
            device_id: hello.device_id,
            mic: self.mic.get().cloned(),
            conn,
            revoked: false,
        };
        let mut snapshots = self.directory.subscribe();
        let mut input_allowed = self.input_allowed.subscribe();
        let mut revoked = self.revoked.subscribe();
        let mut lan = self.lan.subscribe();
        // 已经告诉过这台手机的局域网地址。
        let mut told = Vec::new();
        let mut deadline = tokio::time::Instant::now() + IDLE_LIMIT;
        loop {
            let push = encode(&ServerFrame::Event {
                event: Event::Snapshot(self.snapshot()),
            });
            if tx.send(push).await.is_err() {
                return;
            }
            let endpoints = lan.borrow_and_update().clone();
            if endpoints != told {
                let push = encode(&ServerFrame::Event {
                    event: Event::Endpoints {
                        lan: endpoints.clone(),
                    },
                });
                if tx.send(push).await.is_err() {
                    return;
                }
                told = endpoints;
            }
            // 处理请求，直到快照或输入开关变化需要再推送一次。
            loop {
                tokio::select! {
                    message = tokio::time::timeout_at(deadline, rx.recv()) => {
                        let bytes = match message {
                            Ok(Ok(bytes)) => bytes,
                            Ok(Err(_)) => return,
                            Err(_) => {
                                // 太久没有动静。告诉手机这条连接结束了：它从后台回来时不用再等一次请求超时。
                                let closing = encode(&ServerFrame::Event { event: Event::Closing });
                                let _ = tx.send(closing).await;
                                return;
                            }
                        };
                        deadline = tokio::time::Instant::now() + IDLE_LIMIT;
                        self.heard(hello.device_id, conn);
                        // 音频帧直接交给麦克风会话。
                        if let Some((sequence, frame)) = decode_audio(&bytes) {
                            if let Some(mic) = self.mic.get() {
                                mic.frame(conn, sequence, frame);
                            }
                            continue;
                        }
                        // 解不出来的帧来自更新的版本，忽略即可。
                        let Ok(ClientFrame::Request { id, request }) = decode::<ClientFrame>(&bytes) else {
                            continue;
                        };
                        if let (Request::MicKey { key }, Some(mic)) = (&request, self.mic.get()) {
                            // 回车、换行、退格：立即发，不要求持有麦克风。
                            let response = mic.press(hello.device_id, *key);
                            if tx.send(encode(&ServerFrame::Response { id, response })).await.is_err() {
                                return;
                            }
                            continue;
                        }
                        if let (Some(request), Some(mic)) = (mic_request(&request), self.mic.get()) {
                            // 说话快捷键要等尾音播完，应答可能晚一秒多才来：它从 `mic_frames` 送回，这里接着收后面的音频帧。
                            let reply = Reply { id, out: mic_out.clone() };
                            mic.request(conn, hello.device_id, request, reply);
                            continue;
                        }
                        if matches!(request, Request::ListFolders { .. }) {
                            // 读文件夹可能要等人在 Mac 上点允许，不能让这条连接上别的事都停下来等它。
                            let (service, out) = (self.clone(), mic_out.clone());
                            tokio::spawn(async move {
                                let response = service.handle(request).await;
                                let _ = out.send(ServerFrame::Response { id, response });
                            });
                            continue;
                        }
                        let response = match self.web_request(hello.device_id, conn, &request) {
                            Some(response) => response,
                            None => self.handle(request).await,
                        };
                        if tx.send(encode(&ServerFrame::Response { id, response })).await.is_err() {
                            return;
                        }
                    }
                    changed = snapshots.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        break;
                    }
                    changed = input_allowed.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        break;
                    }
                    changed = lan.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        break;
                    }
                    Some(frame) = mic_frames.recv() => {
                        if tx.send(encode(&frame)).await.is_err() {
                            return;
                        }
                    }
                    notice = revoked.recv() => {
                        if matches!(notice, Ok(device_id) if device_id == hello.device_id) {
                            leaving.revoked = true;
                            // 告诉手机这条连接结束了，它不必等探测超时才发现。
                            let closing = encode(&ServerFrame::Event { event: Event::Closing });
                            let _ = tx.send(closing).await;
                            return;
                        }
                    }
                }
            }
        }
    }

    /// 替手机关闭会话或改名：`change` 做这件事，成不成以 cmux 的答复为准。
    /// 应答前尽量等会话清单跟上，手机收到应答时看到的多半已经是改过的。
    async fn manage(
        &self,
        change: impl Future<Output = Result<(), Response>>,
        settled: impl Fn() -> bool,
    ) -> Response {
        if !self.input_allowed() {
            return error(ErrorCode::InputDisabled, "Mac 已关闭手机输入");
        }
        if let Err(response) = change.await {
            return response;
        }
        self.refresh_until(settled).await;
        Response::Done
    }

    /// 反复刷新会话清单，直到 `settled` 成立或等到时限：cmux 改完以后，过几十毫秒清单才跟上。
    async fn refresh_until(&self, settled: impl Fn() -> bool) {
        let deadline = Instant::now() + LISTED_LIMIT;
        loop {
            self.directory.refresh_all().await;
            if settled() || Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(LISTED_STEP).await;
        }
    }

    /// 找到手机指定的会话。会话不存在，或不属于手机看到的那个工作区时返回错误应答。
    async fn locate(
        &self,
        surface_id: &str,
        workspace_id: Option<&str>,
    ) -> Result<SessionEntry, Response> {
        if !self.directory.snapshot().available() {
            self.directory.refresh_all().await;
            let now = self.directory.snapshot();
            if !now.available() {
                return Err(unavailable(now.link));
            }
        }
        let session = match self.directory.find(surface_id) {
            Some(session) => Some(session),
            None => {
                // 快照可能还没跟上刚新建的会话，刷新一次再找。
                self.directory.refresh_all().await;
                self.directory.find(surface_id)
            }
        };
        match session {
            Some(session)
                if workspace_id.is_none_or(|expected| expected == session.workspace_id) =>
            {
                Ok(session)
            }
            _ => Err(error(ErrorCode::SessionNotFound, "会话已关闭或已移动")),
        }
    }

    async fn handle(&self, request: Request) -> Response {
        match request {
            Request::Ping => Response::Pong,
            // 启用了麦克风功能时，这几个请求在收信息的循环里就处理了，到不了这里。
            Request::MicStart
            | Request::MicStop
            | Request::MicTalk { .. }
            | Request::MicMode { .. }
            | Request::MicKey { .. } => error(ErrorCode::MicUnavailable, "这台 Mac 没有麦克风功能"),
            Request::GetWebPushKey | Request::SetWebPush { .. } | Request::WebVisible { .. } => {
                error(ErrorCode::BadRequest, "这台 Mac 没有网页版")
            }
            Request::GetSnapshot => {
                // 手机主动来要，就是想看 cmux 此刻的样子：重新读一遍，不把已有的那份再给一次。
                self.directory.refresh_all().await;
                Response::Snapshot(self.snapshot())
            }
            Request::ReadTerminal { surface_id, lines } => {
                if let Err(response) = self.locate(&surface_id, None).await {
                    return response;
                }
                let lines = lines.clamp(1, MAX_TERMINAL_LINES);
                match self.api.read_text(&surface_id, lines).await {
                    Ok(text) => Response::Terminal {
                        surface_id,
                        // cmux 有多少给多少，给满了就说明上面可能还有。
                        more: text.split('\n').count() >= lines as usize,
                        text: tail_within(compact_screen(&text), MAX_TERMINAL_BYTES),
                    },
                    Err(failure) => cmux_failure(failure),
                }
            }
            Request::ReadConversation { surface_id, before } => {
                if let Err(response) = self.locate(&surface_id, None).await {
                    return response;
                }
                let transcript = match self.api.transcript(&surface_id).await {
                    Ok(transcript) => transcript,
                    Err(failure) => return cmux_failure(failure),
                };
                // 没有记录，或记录文件读不了(例如刚被清理)：都当作没有对话可显示。
                let page =
                    transcript.and_then(|transcript| ch_cmux::read_page(&transcript, before).ok());
                let available = page.is_some();
                let page = page.unwrap_or_default();
                Response::Conversation {
                    surface_id,
                    available,
                    items: page
                        .items
                        .into_iter()
                        .map(|item| ConversationItem {
                            id: item.id,
                            speaker: match item.speaker {
                                ch_cmux::Speaker::User => Speaker::User,
                                ch_cmux::Speaker::Assistant => Speaker::Assistant,
                                ch_cmux::Speaker::Tool => Speaker::Tool,
                            },
                            text: item.text,
                            images: item.images,
                        })
                        .collect(),
                    next_before: page.next_before,
                }
            }
            Request::ReadImage { surface_id, image } => {
                if let Err(response) = self.locate(&surface_id, None).await {
                    return response;
                }
                let transcript = match self.api.transcript(&surface_id).await {
                    Ok(transcript) => transcript,
                    Err(failure) => return cmux_failure(failure),
                };
                // 读一张几 MB 的图再缩小要占满处理器几十毫秒，放到专门的线程上，不卡住别的连接。
                let read = tokio::task::spawn_blocking(move || {
                    let image = ch_cmux::read_image(&transcript?, &image).ok()??;
                    Some(picture::fitted(image))
                });
                match read.await {
                    Ok(Some(Some(image))) => Response::Image {
                        mime: image.mime,
                        data: image.data,
                    },
                    Ok(Some(None)) => error(ErrorCode::TooLarge, "图片太大，请在 Mac 上查看"),
                    _ => error(ErrorCode::BadRequest, "这张图片已经读不到了"),
                }
            }
            Request::ListFolders { path } => self.list_folders(path).await,
            Request::CreateSession { place, launch } => {
                if !self.input_allowed() {
                    return error(ErrorCode::InputDisabled, "Mac 已关闭手机输入");
                }
                let input = self.commands().input(launch);
                let created = match place {
                    Place::Workspace { workspace_id } => {
                        let open = self
                            .directory
                            .snapshot()
                            .workspaces
                            .iter()
                            .any(|workspace| workspace.id == workspace_id);
                        if !open {
                            return error(ErrorCode::SessionNotFound, "工作区已关闭");
                        }
                        self.api.create_terminal(&workspace_id, &input).await
                    }
                    Place::NewWorkspace { directory, title } => {
                        let path = local_directory(directory.trim());
                        let directory = path.to_string_lossy();
                        let there = folders::present(vec![directory.to_string()]);
                        if !path.is_absolute() || there.await.is_empty() {
                            return error(ErrorCode::BadRequest, "Mac 上没有这个目录");
                        }
                        let created = self
                            .api
                            .create_workspace(&directory, title.trim(), &input)
                            .await;
                        if created.is_ok() {
                            self.recent().used(directory.trim_end_matches('/'));
                        }
                        created
                    }
                };
                match created {
                    Ok(created) => {
                        // 新会话进了目录再应答：手机拿到应答就会去读它，那时必须已经找得到。
                        self.refresh_until(|| self.directory.find(&created.surface_id).is_some())
                            .await;
                        Response::Created {
                            workspace_id: created.workspace_id,
                            surface_id: created.surface_id,
                        }
                    }
                    Err(failure) => cmux_failure(failure),
                }
            }
            Request::CloseSession {
                surface_id,
                workspace_id,
            } => {
                let change = async {
                    self.locate(&surface_id, Some(&workspace_id)).await?;
                    let closed = self.api.close_session(&workspace_id, &surface_id).await;
                    closed.map_err(cmux_failure)
                };
                let gone = || self.directory.find(&surface_id).is_none();
                self.manage(change, gone).await
            }
            Request::RenameSession {
                surface_id,
                workspace_id,
                title,
            } => {
                let title = title.trim();
                let change = async {
                    self.locate(&surface_id, Some(&workspace_id)).await?;
                    let renamed = self.api.rename_session(&workspace_id, &surface_id, title);
                    renamed.await.map_err(cmux_failure)
                };
                let shown = || {
                    let session = self.directory.find(&surface_id);
                    title.is_empty() || session.is_none_or(|session| session.title == title)
                };
                self.manage(change, shown).await
            }
            Request::RenameWorkspace {
                workspace_id,
                title,
            } => {
                let title = title.trim();
                let change = async {
                    let renamed = self.api.rename_workspace(&workspace_id, title);
                    renamed.await.map_err(cmux_failure)
                };
                let shown = || {
                    let snapshot = self.directory.snapshot();
                    let mut named = snapshot.workspaces.iter().filter(|w| w.id == workspace_id);
                    title.is_empty() || named.all(|workspace| workspace.title == title)
                };
                self.manage(change, shown).await
            }
            Request::SendText {
                surface_id,
                workspace_id,
                text,
                submit,
            } => {
                if !self.input_allowed() {
                    return error(ErrorCode::InputDisabled, "Mac 已关闭手机输入");
                }
                if text.len() > MAX_INPUT_BYTES {
                    return error(ErrorCode::TooLarge, "输入的文字过长");
                }
                if let Err(response) = self.locate(&surface_id, Some(&workspace_id)).await {
                    return response;
                }
                // 用最新的输入状态判断，快照可能落后几秒。
                match self.api.input_state(&surface_id).await {
                    // 输入区里已有没提交的文字时照常发送：接在后面一起提交，与在电脑上接着打字一样。
                    Ok(input) if input.blocks_typing && input.prompt != PromptState::Draft => {
                        return error(ErrorCode::BlockedByDialog, "该会话正在等待确认，请先处理");
                    }
                    Ok(_) => {}
                    Err(failure) => return cmux_failure(failure),
                }
                let entered = if !text.is_empty() {
                    self.api.paste_text(&surface_id, &text, submit).await
                } else if submit {
                    let enter = self.api.send_key(&surface_id, TerminalKey::Enter);
                    enter.await.map(|()| true)
                } else {
                    Ok(false)
                };
                let submitted = match entered {
                    Ok(submitted) => submitted,
                    Err(failure) => return cmux_failure(failure),
                };
                self.directory.refresh_surface(&surface_id).await;
                if submit && !submitted {
                    return Response::Typed;
                }
                Response::Done
            }
            Request::SendKey {
                surface_id,
                workspace_id,
                key,
            } => {
                if !self.input_allowed() {
                    return error(ErrorCode::InputDisabled, "Mac 已关闭手机输入");
                }
                if let Err(response) = self.locate(&surface_id, Some(&workspace_id)).await {
                    return response;
                }
                // 按键不受对话框限制：答复对话框正是靠按键。数字键作为单个字符送达。
                let sent = match key {
                    Key::Digit1 => self.api.send_text(&surface_id, "1").await,
                    Key::Digit2 => self.api.send_text(&surface_id, "2").await,
                    Key::Digit3 => self.api.send_text(&surface_id, "3").await,
                    Key::Enter => self.api.send_key(&surface_id, TerminalKey::Enter).await,
                    Key::ShiftEnter => {
                        self.api
                            .send_key(&surface_id, TerminalKey::ShiftEnter)
                            .await
                    }
                    Key::Escape => self.api.send_key(&surface_id, TerminalKey::Escape).await,
                    Key::Up => self.api.send_key(&surface_id, TerminalKey::Up).await,
                    Key::Down => self.api.send_key(&surface_id, TerminalKey::Down).await,
                    Key::Left => self.api.send_key(&surface_id, TerminalKey::Left).await,
                    Key::Right => self.api.send_key(&surface_id, TerminalKey::Right).await,
                    Key::PageUp => self.api.send_key(&surface_id, TerminalKey::PageUp).await,
                    Key::PageDown => self.api.send_key(&surface_id, TerminalKey::PageDown).await,
                    Key::Backspace => self.api.send_key(&surface_id, TerminalKey::Backspace).await,
                };
                if let Err(failure) = sent {
                    return cmux_failure(failure);
                }
                self.directory.refresh_surface(&surface_id).await;
                Response::Done
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_starting_with_a_tilde_is_under_the_home_directory() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());

        assert_eq!(local_directory("~"), home);
        assert_eq!(local_directory("~/work/a"), home.join("work/a"));
        assert_eq!(local_directory("/tmp/x"), PathBuf::from("/tmp/x"));
        // 别的用户的主目录不展开，当成普通路径(随后会因为不是绝对路径被拒绝)。
        assert_eq!(local_directory("~other/x"), PathBuf::from("~other/x"));
    }

    #[test]
    fn tail_within_keeps_end_on_char_boundary() {
        assert_eq!(tail_within("abc".to_owned(), 10), "abc");
        assert_eq!(tail_within("abcdef".to_owned(), 3), "def");
        // “好”占 3 个字节，上限 4 字节时不能从字符中间切开。
        assert_eq!(tail_within("你好".to_owned(), 4), "好");
    }
}
