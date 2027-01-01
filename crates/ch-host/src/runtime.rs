//! Mac 端的运行时：保存设置，保持与中继的连接，把连上的手机交给 [`HostService`]，并汇总界面要显示的状态。

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ch_channel::{DeviceId, Identity, RelayConnection, TcpCarrier};
use ch_cmux::{CmuxApi, CmuxLink, SessionDirectory};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};

use crate::push::{self, Courier, PushKey};
use crate::site::{self, Site};
use crate::tunnel::{Tunnel, WebProblem};
use crate::{HostService, LaunchCommands, MicBackend, MicHolder, PairedDevices, TalkShortcut};

/// 与中继断开或连接失败后，隔多久再试。
const RELAY_RETRY: Duration = Duration::from_secs(3);
/// 多久重新看一次本机的局域网地址。换了网络后要让手机知道新地址。
const LAN_REFRESH: Duration = Duration::from_secs(30);
/// 网页版没能对外提供时，隔多久再看一次。用户多半正在装 Tailscale 或开启证书。
const WEB_RETRY: Duration = Duration::from_secs(10);

/// 接收连接出错后，隔多久再接收。
pub(crate) const ACCEPT_RETRY: Duration = Duration::from_secs(1);

/// 保存局域网直连端口和网页服务端口的文件。
const LAN_PORT: &str = "lan-port";
const WEB_PORT: &str = "web-port";
/// 保存网页版推送密钥的文件。
const WEB_PUSH_KEY: &str = "web-push-key";

/// 最多告诉手机几个地址。每个连不上的地址都要让手机等一会儿。
const MAX_LAN_ADDRESSES: usize = 3;

/// 手机能不能直接连到这块网卡上的这个地址。
///
/// 认两类地址：
/// - 以太网和 Wi-Fi(macOS 上名字以 `en` 开头)上的私有 IPv4 地址，同一个网络里的手机连得到。
/// - 100.64.0.0/10 段的地址。Tailscale 这类组网软件给每台设备分配的就是这一段，加入同一个网络的手机在哪里都连得到。
///
/// 其他代理和 VPN 的虚拟网卡、给虚拟机用的网桥上也有看着像内网的地址，手机却连不到，所以不能按“默认出口”来取。
fn reachable_from_lan(interface: &str, ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            let [first, second, ..] = ip.octets();
            let mesh = first == 100 && (64..=127).contains(&second);
            mesh || (interface.starts_with("en") && ip.is_private())
        }
        std::net::IpAddr::V6(_) => false,
    }
}

/// 这台 Mac 可以让手机直连的地址。读不到网卡信息时为空。
fn lan_ips() -> Vec<std::net::IpAddr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|interface| reachable_from_lan(&interface.name, interface.ip()))
        .map(|interface| interface.ip())
        .take(MAX_LAN_ADDRESSES)
        .collect()
}

/// Mac 端保存的设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HostSettings {
    /// 这台 Mac 在手机上显示的名称。
    pub mac_name: String,
    /// 中继地址，形如 `ws://主机:端口`。空表示还没有配置。
    pub relay: String,
    /// 中继的访问码。
    pub access_code: String,
    /// 是否允许手机输入和答复。
    pub input_allowed: bool,
    /// 麦克风模式的说话快捷键；空表示不发送。
    pub talk_shortcut: Option<TalkShortcut>,
    /// 手机新建会话时启动各种 agent 的命令。
    pub commands: LaunchCommands,
    /// 是否提供网页版。
    pub web: bool,
    /// 是否不让这台 Mac 因为空闲而休眠。由应用去做，这里只保存。
    pub keep_awake: bool,
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            mac_name: String::new(),
            relay: String::new(),
            access_code: String::new(),
            input_allowed: true,
            talk_shortcut: Some(TalkShortcut::RIGHT_COMMAND),
            commands: LaunchCommands::default(),
            web: false,
            keep_awake: false,
        }
    }
}

/// Mac 端的本地存储：本机身份、已配对的手机和设置，都在同一个目录里。
#[derive(Debug, Clone)]
pub struct HostStore {
    dir: PathBuf,
}

impl HostStore {
    /// 用应用的私有数据目录创建。
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    /// 上次监听的端口，`name` 是记它的文件。没有记录，或记录读不懂时为空。
    fn load_port(&self, name: &str) -> Option<u16> {
        std::fs::read_to_string(self.dir.join(name))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// 记下这次监听的端口，下次启动接着用。
    fn save_port(&self, name: &str, port: u16) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.dir.join(name), port.to_string())
    }

    /// 在 `address` 上监听，接着用上次的端口；第一次监听，或上次的端口被别的程序占了，才让系统另分配一个并记下来。
    fn listen(&self, address: &str, name: &str) -> Option<(tokio::net::TcpListener, u16)> {
        let bind = |port: u16| {
            std::net::TcpListener::bind((address, port)).and_then(|listener| {
                listener.set_nonblocking(true)?;
                tokio::net::TcpListener::from_std(listener)
            })
        };
        let saved = self.load_port(name);
        let listener = saved
            .and_then(|port| bind(port).ok())
            .or_else(|| bind(0).ok())?;
        let port = listener.local_addr().ok()?.port();
        if saved != Some(port) {
            // 记不下来不影响这一次，只是下次启动端口又会变。
            let _ = self.save_port(name, port);
        }
        Some((listener, port))
    }

    /// 读取设置，没有保存过时得到默认值。
    ///
    /// # 错误
    /// 文件存在但无法读取或内容损坏时返回错误。
    pub fn load_settings(&self) -> io::Result<HostSettings> {
        match std::fs::read(self.settings_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(HostSettings::default()),
            Err(error) => Err(error),
        }
    }

    /// 保存设置，覆盖之前的内容。文件权限为仅本人可读写。
    ///
    /// # 错误
    /// 无法写入时返回错误。
    pub fn save_settings(&self, settings: &HostSettings) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let bytes = serde_json::to_vec(settings)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        // 先写临时文件再改名，避免写到一半时留下损坏的设置。
        let temporary = self.dir.join("settings.json.tmp");
        std::fs::write(&temporary, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&temporary, self.settings_path())
    }
}

/// 与中继的连接状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayState {
    /// 还没有填中继地址或访问码。
    NotConfigured,
    /// 正在连接。
    Connecting,
    /// 已连接，手机可以连进来。
    Online,
    /// 连不上：地址不通或访问码被拒绝。会继续重试。
    Unreachable,
}

/// 网页版的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebState {
    /// 没有打开。
    Off,
    /// 正在打开。
    Starting,
    /// 已经可以打开，附网址。
    On(String),
    /// 没能对外提供，会继续重试。
    Unavailable(WebProblem),
}

/// 一台已配对的手机和它此刻是否连着。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStatus {
    /// 手机的设备标识，撤销时用。
    pub device_id: DeviceId,
    /// 手机的显示名称。
    pub name: String,
    /// 此刻是否连着。
    pub online: bool,
}

/// 界面要显示的全部状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostState {
    /// 与中继的连接状态。
    pub relay: RelayState,
    /// 和 cmux 连上了没有。
    pub cmux: CmuxLink,
    /// 局域网直连监听的端口；监听不起来时为空。
    pub lan_port: Option<u16>,
    /// 手机在同一个网络下可以直连的地址。
    pub lan: Vec<String>,
    /// 已配对的手机，按配对先后。
    pub devices: Vec<DeviceStatus>,
    /// 启动以来有几份配对文本已经用掉。同一台手机重新配对时手机数量不变，这个数会变。
    pub pairings: u64,
    /// 此刻正在使用麦克风的手机和它的收音模式；没有，或没有启用麦克风功能时为空。
    pub mic_holder: Option<MicHolder>,
    /// 网页版的状态。这个构建没有带上网页时为空。
    pub web: Option<WebState>,
    /// 当前的设置。
    pub settings: HostSettings,
}

/// Mac 端的运行时。
pub struct HostRuntime<C: CmuxApi> {
    store: HostStore,
    service: Arc<HostService<C>>,
    directory: Arc<SessionDirectory<C>>,
    settings: Mutex<HostSettings>,
    relay: Mutex<RelayState>,
    lan_port: Option<u16>,
    state: watch::Sender<HostState>,
    /// 中继设置变了，连接要按新设置重来。
    reconfigured: Notify,
    web: Mutex<Option<WebState>>,
    /// 网页版的开关变了。
    web_switched: Notify,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl<C: CmuxApi + 'static> HostRuntime<C> {
    /// 读取本机保存的身份、配对清单和设置，并开始连接中继。必须在 tokio 运行时里调用。
    ///
    /// # 错误
    /// 本机保存的文件损坏或无法读写时返回错误。
    pub fn start(
        store: HostStore,
        api: Arc<C>,
        directory: Arc<SessionDirectory<C>>,
        mic: Option<Arc<dyn MicBackend>>,
    ) -> io::Result<Arc<Self>> {
        let settings = store.load_settings()?;
        let identity = Identity::load_or_create(&store.dir.join("identity.bin"))?;
        let devices = PairedDevices::load(store.dir.join("devices.json"))?;
        let service = HostService::new(api, directory.clone(), identity, devices);
        service.set_input_allowed(settings.input_allowed);
        service.set_talk_shortcut(settings.talk_shortcut);
        service.set_launch_commands(settings.commands.clone());
        service.recall_folders(store.dir.join("recent-folders.json"));
        if let Some(backend) = mic {
            service.enable_mic(backend);
        }
        let relay = if settings.relay.is_empty() || settings.access_code.is_empty() {
            RelayState::NotConfigured
        } else {
            RelayState::Connecting
        };
        // 局域网直连：手机记的是“地址加端口”，端口一变，没有配置中继的手机就再也找不到这台 Mac，所以接着用上次的。
        // 监听不起来时只走中继。
        let listening = store.listen("0.0.0.0", LAN_PORT);
        let lan_port = listening.as_ref().map(|(_, port)| *port);
        let runtime = Arc::new(Self {
            store,
            service,
            directory,
            lan_port,
            state: watch::channel(HostState {
                relay,
                cmux: CmuxLink::NotRunning,
                lan_port,
                lan: Vec::new(),
                devices: Vec::new(),
                pairings: 0,
                mic_holder: None,
                web: None,
                settings: settings.clone(),
            })
            .0,
            settings: Mutex::new(settings),
            relay: Mutex::new(relay),
            reconfigured: Notify::new(),
            web: Mutex::new(None),
            web_switched: Notify::new(),
        });
        runtime.publish();
        tokio::spawn(runtime.clone().run_relay());
        tokio::spawn(runtime.clone().follow());
        if let Some((listener, port)) = listening {
            tokio::spawn(runtime.clone().run_lan(listener, port));
        }
        Ok(runtime)
    }

    /// 订阅界面状态。
    pub fn state(&self) -> watch::Receiver<HostState> {
        self.state.subscribe()
    }

    /// 按各处的最新情况重算界面状态，有变化才通知。
    fn publish(&self) {
        let connected = self.service.connected().borrow().clone();
        let next = HostState {
            relay: *lock(&self.relay),
            cmux: self.directory.snapshot().link,
            lan_port: self.lan_port,
            lan: self.service.lan_endpoints(),
            devices: self
                .service
                .paired_devices()
                .into_iter()
                .map(|device| DeviceStatus {
                    online: connected.contains(&device.device_id),
                    device_id: device.device_id,
                    name: device.name,
                })
                .collect(),
            pairings: self.service.pairings(),
            mic_holder: self
                .service
                .mic_holder()
                .and_then(|holder| *holder.borrow()),
            web: lock(&self.web).clone(),
            settings: lock(&self.settings).clone(),
        };
        self.state.send_if_modified(|current| {
            let changed = *current != next;
            if changed {
                *current = next;
            }
            changed
        });
    }

    fn set_relay(&self, state: RelayState) {
        *lock(&self.relay) = state;
        self.publish();
    }

    fn set_web(&self, state: WebState) {
        *lock(&self.web) = Some(state);
        self.publish();
    }

    /// 带上网页版：`root` 是打包好的网页所在的目录，`tunnel` 把本机的网页服务提供给别的设备，
    /// `courier` 发送锁屏提醒。开着还是关着由设置决定。只调用一次，必须在 tokio 运行时里调用。
    ///
    /// # 错误
    /// 推送密钥读写失败时返回错误，此时没有网页版。
    pub fn offer_web(
        self: &Arc<Self>,
        root: PathBuf,
        tunnel: Arc<dyn Tunnel>,
        courier: Arc<dyn Courier>,
    ) -> io::Result<()> {
        let key = PushKey::load_or_create(&self.store.dir.join(WEB_PUSH_KEY))?;
        let _ = self.service.push_key.set(key.public());
        self.set_web(WebState::Off);
        tokio::spawn(self.clone().run_web(root, tunnel, key, courier));
        Ok(())
    }

    /// 打开或关闭网页版，立即生效并保存。
    ///
    /// # 错误
    /// 保存失败时返回错误，此时开关已经生效，但下次启动会回到之前的值。
    pub fn set_web_enabled(&self, enabled: bool) -> io::Result<()> {
        let settings = {
            let mut settings = lock(&self.settings);
            settings.web = enabled;
            settings.clone()
        };
        self.web_switched.notify_one();
        self.publish();
        self.store.save_settings(&settings)
    }

    /// 打开或关闭“允许手机输入和答复”，立即生效并保存。
    ///
    /// # 错误
    /// 保存失败时返回错误，此时开关已经生效，但下次启动会回到之前的值。
    pub fn set_input_allowed(&self, allowed: bool) -> io::Result<()> {
        let settings = {
            let mut settings = lock(&self.settings);
            settings.input_allowed = allowed;
            settings.clone()
        };
        self.service.set_input_allowed(allowed);
        self.publish();
        self.store.save_settings(&settings)
    }

    /// 设置要不要让这台 Mac 保持不休眠，并保存。
    ///
    /// # 错误
    /// 保存失败时返回错误，此时开关已经生效，但下次启动会回到之前的值。
    pub fn set_keep_awake(&self, keep: bool) -> io::Result<()> {
        let settings = {
            let mut settings = lock(&self.settings);
            settings.keep_awake = keep;
            settings.clone()
        };
        self.publish();
        self.store.save_settings(&settings)
    }

    /// 设置麦克风模式的说话快捷键(空表示不发送)，立即生效并保存。正在进行的一轮说话仍用它开始时的那个。
    ///
    /// # 错误
    /// 保存失败时返回错误，此时新的选择已经生效，但下次启动会回到之前的值。
    pub fn set_talk_shortcut(&self, shortcut: Option<TalkShortcut>) -> io::Result<()> {
        let settings = {
            let mut settings = lock(&self.settings);
            settings.talk_shortcut = shortcut;
            settings.clone()
        };
        self.service.set_talk_shortcut(shortcut);
        self.publish();
        self.store.save_settings(&settings)
    }

    /// 设置手机新建会话时启动各种 agent 的命令，立即生效并保存。
    ///
    /// # 错误
    /// 保存失败时返回错误，此时新命令已经生效，但下次启动会回到之前的值。
    pub fn set_launch_commands(&self, commands: LaunchCommands) -> io::Result<()> {
        let settings = {
            let mut settings = lock(&self.settings);
            settings.commands = commands.clone();
            settings.clone()
        };
        self.service.set_launch_commands(commands);
        self.publish();
        self.store.save_settings(&settings)
    }

    /// 保存显示名称、中继地址和访问码(首尾空白会去掉)。中继设置有变化时按新设置重新连接。
    ///
    /// # 错误
    /// 保存失败时返回错误，此时新设置已经生效，但下次启动会回到之前的值。
    pub fn save_settings(&self, mac_name: &str, relay: &str, access_code: &str) -> io::Result<()> {
        let (settings, relay_changed) = {
            let mut settings = lock(&self.settings);
            let relay_changed =
                settings.relay != relay.trim() || settings.access_code != access_code.trim();
            settings.mac_name = mac_name.trim().to_owned();
            settings.relay = relay.trim().to_owned();
            settings.access_code = access_code.trim().to_owned();
            (settings.clone(), relay_changed)
        };
        if relay_changed {
            self.reconfigured.notify_one();
        }
        self.publish();
        self.store.save_settings(&settings)
    }

    /// 生成一份配对文本，其中的令牌 5 分钟内有效、只能用一次。
    /// 既没有配置中继、也没有局域网地址时手机无从连接，返回空。
    pub fn issue_pairing(&self) -> Option<String> {
        let settings = lock(&self.settings).clone();
        if settings.relay.is_empty() && self.service.lan_endpoints().is_empty() {
            return None;
        }
        let relay = (!settings.relay.is_empty()).then_some(settings.relay);
        Some(
            self.service
                .issue_pairing(&settings.mac_name, relay)
                .encode(),
        )
    }

    /// 撤销一台手机的配对，并立即断开它当前的连接。
    ///
    /// # 错误
    /// 配对清单写回文件失败时返回错误。
    pub fn revoke(&self, device_id: DeviceId) -> io::Result<()> {
        self.service.revoke(device_id)?;
        self.publish();
        Ok(())
    }

    /// 跟随会话目录和手机连接的变化刷新界面状态。
    async fn follow(self: Arc<Self>) {
        let mut snapshots = self.directory.subscribe();
        let mut connected = self.service.connected();
        let mut holder = self.service.mic_holder();
        loop {
            tokio::select! {
                changed = snapshots.changed() => if changed.is_err() { return },
                changed = connected.changed() => if changed.is_err() { return },
                changed = async {
                    match holder.as_mut() {
                        Some(holder) => holder.changed().await,
                        None => std::future::pending().await,
                    }
                } => if changed.is_err() { return },
            }
            self.publish();
        }
    }

    /// 局域网直连：接受同一个网络里手机的连接，并定时更新告知手机的本机地址。
    async fn run_lan(self: Arc<Self>, listener: tokio::net::TcpListener, port: u16) {
        let mut refresh = tokio::time::interval(LAN_REFRESH);
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    // 谁都可以连上来；握手时不是已配对的手机会被拒绝。
                    match accepted {
                        Ok((stream, _)) => {
                            tokio::spawn(self.service.clone().serve(TcpCarrier::new(stream)));
                        }
                        // 多半是打开的文件太多，马上再试还是一样，只会空转。
                        Err(_) => tokio::time::sleep(ACCEPT_RETRY).await,
                    }
                }
                _ = refresh.tick() => {
                    let endpoints = lan_ips().iter().map(|ip| format!("{ip}:{port}")).collect();
                    self.service.set_lan_endpoints(endpoints);
                    self.publish();
                }
            }
        }
    }

    /// 按开关提供或停掉网页版；没能对外提供时隔一会儿再试。
    async fn run_web(
        self: Arc<Self>,
        root: PathBuf,
        tunnel: Arc<dyn Tunnel>,
        key: PushKey,
        courier: Arc<dyn Courier>,
    ) {
        // 外部程序可能要等几秒，不占用网络线程。
        let close = |port: u16| {
            let tunnel = tunnel.clone();
            tokio::task::spawn_blocking(move || tunnel.close(port))
        };
        loop {
            if !lock(&self.settings).web {
                // 启动时也收一次：上次可能没有收回来，留着会转发到以后占用这个端口的别的程序。
                if let Some(port) = self.store.load_port(WEB_PORT) {
                    let _ = close(port).await;
                }
                self.set_web(WebState::Off);
                self.web_switched.notified().await;
                continue;
            }
            if !matches!(*lock(&self.web), Some(WebState::Unavailable(_))) {
                self.set_web(WebState::Starting);
            }
            let saved = self.store.load_port(WEB_PORT);
            let opened = match self.store.listen("127.0.0.1", WEB_PORT) {
                Some((listener, port)) => {
                    let tunnel = tunnel.clone();
                    let opened = tokio::task::spawn_blocking(move || {
                        // 上次的端口被别的程序占了，先收回到那里的转发，手机不能再过去。
                        if let Some(old) = saved.filter(|saved| *saved != port) {
                            tunnel.close(old).map_err(|problem| (problem, Some(old)))?;
                        }
                        tunnel.open(port).map_err(|problem| (problem, None))
                    });
                    match opened.await {
                        Ok(Ok(origin)) => Ok((listener, origin)),
                        Ok(Err((problem, unclosed))) => {
                            if let Some(old) = unclosed {
                                // 没收回来就还记着旧的，下次接着收。
                                let _ = self.store.save_port(WEB_PORT, old);
                            }
                            Err(problem)
                        }
                        Err(_) => Err(WebProblem::Failed),
                    }
                }
                None => Err(WebProblem::Failed),
            };
            match opened {
                Ok((listener, origin)) => {
                    self.set_web(WebState::On(format!("{origin}/")));
                    let site = Site {
                        root: root.clone(),
                        origin,
                    };
                    tokio::select! {
                        () = site::serve(listener, site, self.service.clone()) => {}
                        // 只在打开的时候提醒；重新打开后从头记起，不补发关着的时候的。
                        () = push::run(&self.service, &key, &courier) => {}
                        () = async {
                            while lock(&self.settings).web {
                                self.web_switched.notified().await;
                            }
                        } => {}
                    }
                }
                Err(problem) => {
                    self.set_web(WebState::Unavailable(problem));
                    tokio::select! {
                        () = tokio::time::sleep(WEB_RETRY) => {}
                        () = self.web_switched.notified() => {}
                    }
                }
            }
        }
    }

    /// 保持与中继的连接：没配置时等待；连上后把每台连进来的手机交给服务；断开或失败后重试。
    async fn run_relay(self: Arc<Self>) {
        let mut failed = false;
        loop {
            let (relay, code) = {
                let settings = lock(&self.settings);
                (settings.relay.clone(), settings.access_code.clone())
            };
            if relay.is_empty() || code.is_empty() {
                self.set_relay(RelayState::NotConfigured);
                failed = false;
                self.reconfigured.notified().await;
                continue;
            }
            // 连续失败期间保持“连不上”，不在两种状态之间来回跳。
            if !failed {
                self.set_relay(RelayState::Connecting);
            }
            let reconfigured =
                match RelayConnection::connect(&relay, &code, self.service.device_id()).await {
                    Ok(link) => {
                        failed = false;
                        self.set_relay(RelayState::Online);
                        let reconfigured = loop {
                            tokio::select! {
                                accepted = link.accept() => match accepted {
                                    Ok((_, carrier)) => {
                                        tokio::spawn(self.service.clone().serve(carrier));
                                    }
                                    Err(_) => break false,
                                },
                                _ = self.reconfigured.notified() => break true,
                            }
                        };
                        self.set_relay(RelayState::Connecting);
                        reconfigured
                    }
                    Err(_) => {
                        failed = true;
                        self.set_relay(RelayState::Unreachable);
                        false
                    }
                };
            if !reconfigured {
                tokio::select! {
                    _ = tokio::time::sleep(RELAY_RETRY) => {}
                    _ = self.reconfigured.notified() => failed = false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_network_addresses_are_offered_to_the_phone() {
        let offered = |name: &str, ip: &str| reachable_from_lan(name, ip.parse().unwrap());

        // Tailscale 这类组网软件给每台设备一个 100.64.0.0/10 段的地址，网卡是虚拟的。
        assert!(offered("utun4", "100.101.102.103"));
        assert!(offered("utun4", "100.64.0.1"));
        assert!(offered("utun4", "100.127.255.254"));
        // 这一段之外的 100.x 是公网地址。
        assert!(!offered("utun4", "100.63.255.255"));
        assert!(!offered("utun4", "100.128.0.1"));
    }

    #[test]
    fn only_private_addresses_on_real_network_cards_are_offered_to_the_phone() {
        let offered = |name: &str, ip: &str| reachable_from_lan(name, ip.parse().unwrap());

        assert!(offered("en0", "192.168.1.20"));
        assert!(offered("en5", "10.0.0.5"));
        assert!(offered("en1", "172.16.4.9"));
        // 代理和 VPN 的虚拟网卡：地址看着像内网，手机却连不到。
        assert!(!offered("utun1024", "198.18.0.1"));
        assert!(!offered("utun3", "10.8.0.2"));
        // 给虚拟机或共享网络用的网桥。
        assert!(!offered("bridge100", "192.168.64.1"));
        assert!(!offered("lo0", "127.0.0.1"));
        // 没拿到地址时系统自己分配的，和公网地址。
        assert!(!offered("en0", "169.254.10.3"));
        assert!(!offered("en0", "203.0.113.7"));
        assert!(!offered("en0", "fe80::1"));
    }
}
