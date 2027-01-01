use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ch_channel::rt::{self, Instant, JoinSet};
use ch_channel::{
    Carrier, CarrierError, ChannelError, DeviceId, Identity, PairingError, PairingPayload,
    relay_url_allowed,
};
use ch_proto::{Request, Response, Snapshot};
use tokio::sync::{Notify, watch};

use crate::store::{PhoneStore, SavedMac};
use crate::{ClientError, PhoneClient};

/// 连接失败后依次等待的秒数，用完后保持最后一个。
const RETRY_DELAYS: [u64; 4] = [1, 2, 5, 10];
/// 在线期间探测连接的间隔。切换网络后的半开连接不会自己报告关闭，只能靠探测发现。
const HEARTBEAT: Duration = Duration::from_secs(15);
/// 一个局域网地址从拨号到握手完成最多等多久。经组网软件中转时一个来回可能接近一秒，还会丢包，
/// 系统在第 1、3、7 秒重发连接请求，要给它留够时间。
pub(crate) const LAN_LIMIT: Duration = Duration::from_secs(8);
/// 一个地址这么久还没有结果，就同时开始试下一个，谁先连上用谁。不在同一个网络时不用干等。
const LAN_HEAD_START: Duration = Duration::from_millis(250);
/// 局域网地址这么久还没有结果，才开始试中继。比上面长：能直连就不走中继。
const RELAY_HEAD_START: Duration = Duration::from_millis(1500);
/// 探测连接时，这么久没有收到任何数据就当连接断了。比普通请求短：从后台回来时不能让用户对着一条死连接等太久。
const PROBE_LIMIT: Duration = Duration::from_secs(5);

/// 通往 Mac 的一条路。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// 局域网里的一个地址，形如 `192.168.1.20:51234`。
    Lan(String),
    /// 经中继。
    Relay,
}

/// 连接走的是哪一种路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// 局域网直连。
    Lan,
    /// 经中继的远程连接。
    Relay,
}

impl Route {
    fn via(&self) -> Via {
        match self {
            Self::Lan(_) => Via::Lan,
            Self::Relay => Via::Relay,
        }
    }
}

/// 探测一次连接：得到应答，或一直有数据在到，才算还通。
async fn alive(client: &PhoneClient) -> bool {
    client
        .request_within(Request::Ping, PROBE_LIMIT)
        .await
        .is_ok()
}

/// 建立通往 Mac 的承载。真实实现走局域网或中继，测试用内存承载替换。
pub trait Dialer: Send + Sync + 'static {
    /// 拨通后得到的承载。
    type Carrier: Carrier;

    /// 这台 Mac 可以尝试的路，按优先顺序。默认先局域网，后中继。
    fn routes(&self, mac: &SavedMac) -> Vec<Route> {
        mac.lan
            .iter()
            .cloned()
            .map(Route::Lan)
            .chain(mac.relay.is_some().then_some(Route::Relay))
            .collect()
    }

    /// 沿指定的路拨向一台已配对的 Mac。
    fn dial(
        &self,
        mac: &SavedMac,
        me: DeviceId,
        route: &Route,
    ) -> impl Future<Output = Result<Self::Carrier, CarrierError>> + Send;
}

/// 手机与 Mac 之间的连接状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// 尚未配对。
    Unpaired,
    /// 正在连接。
    Connecting,
    /// 已连接。
    Online,
    /// 中继可达，但 Mac 不在线或没有应答。
    MacOffline,
    /// 连不上中继。
    RelayUnreachable,
}

/// 界面需要的全部状态。
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneState {
    /// 连接状态。
    pub link: Link,
    /// 已连接时走的是哪一种路，未连接时为空。
    pub via: Option<Via>,
    /// 已配对的 Mac 的名称。
    pub mac_name: Option<String>,
    /// 最近一份会话快照。断开后保留，供界面标明“上次看到的内容”。
    pub snapshot: Option<Arc<Snapshot>>,
}

/// 配对失败的原因，`Display` 是给用户看的说明。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairFailure {
    /// 配对文本无法解析。
    #[error("{0}")]
    BadText(PairingError),
    /// 配对文本里既没有中继地址，也没有局域网地址。
    #[error("配对文本里没有可用的连接地址")]
    NoRelay,
    /// 这个版本不接受配对文本里的中继地址(发布版本只接受加密地址)。
    #[error("这个版本不支持配对文本里的中继地址")]
    InsecureRelay,
    /// 连不上中继。
    #[error("无法连接中继，请检查访问码和网络")]
    RelayUnreachable,
    /// Mac 不在线。
    #[error("连不上这台 Mac。请确认它开着，并且和手机在同一个 Wi-Fi 下，或两边都连上了 Tailscale")]
    MacOffline,
    /// 令牌已过期或已被使用。
    #[error("配对文本已过期或已被使用，请在 Mac 上重新生成")]
    Rejected,
    /// 应答的不是配对文本里的那台 Mac。
    #[error("Mac 的身份与配对文本不符，请重新生成配对文本")]
    WrongMac,
    /// 配对成功但无法保存。
    #[error("无法保存配对信息")]
    Storage,
}

/// 一条路没有走通的原因。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Miss {
    /// 连不上，或没有应答。局域网地址上答话的是别的机器也算：地址可能已经换给别人。
    NoAnswer,
    /// 连不上中继。
    RelayUnreachable,
    /// 经中继找到的不是配对时的那台 Mac。
    WrongMac,
    /// 确实是那台 Mac，它不认这台手机或这个令牌。换一条路也没用。
    Rejected,
}

#[derive(Default)]
struct Inner {
    /// 当前配对的 Mac。
    mac: Option<SavedMac>,
    /// 配对时已经建立、等待连接任务接手的连接，以及它走的路。
    ready: Option<(Arc<PhoneClient>, Via)>,
    /// 正在使用的连接。
    client: Option<Arc<PhoneClient>>,
}

impl Inner {
    /// 配对的 Mac 是否已经不是 `mac`，或有新建立的连接等着接手。
    fn replaced(&self, mac: &SavedMac) -> bool {
        self.ready.is_some() || self.mac.as_ref().map(|current| current.mac_id) != Some(mac.mac_id)
    }
}

/// 手机端的会话：负责配对、连接和断线重连，并发布界面需要的状态。
pub struct PhoneSession<D: Dialer> {
    store: PhoneStore,
    identity: Identity,
    device_name: String,
    dialer: D,
    state: watch::Sender<PhoneState>,
    inner: Mutex<Inner>,
    /// 配对、解除配对或用户要求立即重试时唤醒连接任务。
    wake: Notify,
    /// 要求立即探测一次连接，回到前台或用户点重试时触发。
    probe: Notify,
}

impl<D: Dialer> PhoneSession<D> {
    /// 读取本地存储并启动连接任务。原生平台上必须在 tokio 运行时里调用。
    ///
    /// `device_name` 是本机在 Mac 的已配对设备列表里显示的名称。
    ///
    /// # 错误
    /// 本地存储损坏或无法读写时返回错误。
    pub fn start(store: PhoneStore, dialer: D, device_name: &str) -> io::Result<Arc<Self>> {
        let identity = store.identity()?;
        let mac = store.load_mac()?;
        let initial = PhoneState {
            link: if mac.is_some() {
                Link::Connecting
            } else {
                Link::Unpaired
            },
            via: None,
            mac_name: mac.as_ref().map(|mac| mac.mac_name.clone()),
            snapshot: None,
        };
        let session = Arc::new(Self {
            store,
            identity,
            device_name: device_name.to_owned(),
            dialer,
            state: watch::channel(initial).0,
            inner: Mutex::new(Inner {
                mac,
                ..Inner::default()
            }),
            wake: Notify::new(),
            probe: Notify::new(),
        });
        rt::spawn(session.clone().run());
        Ok(session)
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 订阅状态。
    pub fn state(&self) -> watch::Receiver<PhoneState> {
        self.state.subscribe()
    }

    /// 立即重试：未连接时放下手上的尝试从头再连，重试间隔也从最短的开始；已连接时马上探测一次连接是否还通。
    pub fn retry_now(&self) {
        self.wake.notify_one();
        self.probe.notify_one();
    }

    /// 解除配对：清除本地记录并断开连接。
    pub fn unpair(&self) {
        // 清除失败时内存里的记录也已去掉，下次启动会再次读到旧记录并重连，不会丢数据。
        let _ = self.store.clear_mac();
        {
            let mut inner = self.inner();
            inner.mac = None;
            inner.ready = None;
            inner.client = None;
        }
        self.wake.notify_one();
    }

    /// 此刻正在使用的连接，没有连上时为空。麦克风的一轮说话从头到尾绑定在同一条连接上。
    pub fn client(&self) -> Option<Arc<PhoneClient>> {
        self.inner().client.clone()
    }

    /// 向 Mac 发出请求。
    ///
    /// # 错误
    /// 未连接时返回 [`ClientError::Closed`]。
    pub async fn request(&self, request: Request) -> Result<Response, ClientError> {
        let client = self.inner().client.clone();
        match client {
            Some(client) => client.request(request).await,
            None => Err(ClientError::Closed),
        }
    }

    /// 用配对文本和中继访问码配对：先试配对文本里的局域网地址，再试中继。
    /// 成功后保存记录并进入已连接状态；已配对时会换成新的 Mac。只走局域网时访问码可以为空。
    ///
    /// # 错误
    /// 见 [`PairFailure`]。失败时原有的配对不受影响。
    pub async fn pair(
        self: &Arc<Self>,
        pairing_text: &str,
        access_code: &str,
    ) -> Result<(), PairFailure> {
        let payload = PairingPayload::decode(pairing_text).map_err(PairFailure::BadText)?;
        let mut mac = SavedMac {
            mac_id: payload.mac_id,
            mac_name: payload.mac_name.clone(),
            mac_public_key: payload.mac_public_key,
            relay: payload.relay.clone(),
            access_code: access_code.trim().to_owned(),
            lan: payload.lan.clone(),
        };
        // 这个版本不接受的中继地址不用；没有别的路可走时才报错。
        let insecure = mac
            .relay
            .as_deref()
            .is_some_and(|relay| !relay_url_allowed(relay));
        if insecure {
            mac.relay = None;
        }
        if self.dialer.routes(&mac).is_empty() {
            return Err(if insecure {
                PairFailure::InsecureRelay
            } else {
                PairFailure::NoRelay
            });
        }
        let (client, via) = self
            .open(&mac, Some(&payload))
            .await
            .map_err(|miss| match miss {
                Miss::NoAnswer => PairFailure::MacOffline,
                Miss::RelayUnreachable => PairFailure::RelayUnreachable,
                Miss::WrongMac => PairFailure::WrongMac,
                Miss::Rejected => PairFailure::Rejected,
            })?;
        self.store
            .save_mac(&mac)
            .map_err(|_| PairFailure::Storage)?;
        {
            let mut inner = self.inner();
            inner.mac = Some(mac);
            inner.ready = Some((Arc::new(client), via));
            // 从这里起不再往原来那台 Mac 发东西，不等连接任务处理到。
            inner.client = None;
        }
        self.wake.notify_one();
        Ok(())
    }

    /// 连上一台 Mac：按顺序试每一条路，前一条失败或迟迟没有结果就接着试下一条，最先完成握手的那条留下，其余放弃。
    ///
    /// 给出 `pairing` 时用里面的令牌配对，否则凭已有的配对恢复连接。
    async fn open(
        self: &Arc<Self>,
        mac: &SavedMac,
        pairing: Option<&PairingPayload>,
    ) -> Result<(PhoneClient, Via), Miss> {
        let mut waiting = VecDeque::from(self.dialer.routes(mac));
        // 丢弃时会中止里面还没有结果的尝试。
        let mut trying = JoinSet::new();
        let mut next = Instant::now();
        let mut miss = Miss::NoAnswer;
        loop {
            tokio::select! {
                Some(tried) = trying.join_next() => match tried {
                    Ok(Ok(opened)) => return Ok(opened),
                    Ok(Err(found)) => {
                        if found == Miss::Rejected {
                            // 不再试别的路，但等已经在试的出结果：同一个令牌只能用一次，
                            // 可能是另一条路已经用它配对成功，应答还在路上。
                            waiting.clear();
                        }
                        if found != Miss::NoAnswer && miss != Miss::Rejected {
                            miss = found;
                        }
                        next = Instant::now();
                    }
                    Err(_) => {}
                },
                () = rt::sleep_until(next), if !waiting.is_empty() => {
                    if let Some(route) = waiting.pop_front() {
                        let (session, mac, pairing) = (self.clone(), mac.clone(), pairing.cloned());
                        trying.spawn(async move {
                            session.attempt(&mac, &route, pairing.as_ref()).await
                        });
                    }
                    next = Instant::now()
                        + match waiting.front() {
                            Some(Route::Relay) => RELAY_HEAD_START,
                            _ => LAN_HEAD_START,
                        };
                }
                else => return Err(miss),
            }
        }
    }

    /// 沿一条路拨号并完成握手。局域网地址限时 [`LAN_LIMIT`]。
    async fn attempt(
        &self,
        mac: &SavedMac,
        route: &Route,
        pairing: Option<&PairingPayload>,
    ) -> Result<(PhoneClient, Via), Miss> {
        let opening = async {
            let carrier = self
                .dialer
                .dial(mac, self.identity.device_id, route)
                .await
                .map_err(|error| match error {
                    CarrierError::PeerOffline => Miss::NoAnswer,
                    _ => Miss::RelayUnreachable,
                })?;
            match pairing {
                Some(payload) => {
                    PhoneClient::pair(carrier, &self.identity, payload, &self.device_name).await
                }
                None => PhoneClient::resume(carrier, &self.identity, mac.mac_public_key).await,
            }
            .map_err(|error| match error {
                ClientError::Channel(ChannelError::Rejected) => Miss::Rejected,
                ClientError::Channel(ChannelError::RemoteKeyMismatch) => Miss::WrongMac,
                ClientError::Channel(ChannelError::Carrier(CarrierError::Other(_))) => {
                    Miss::RelayUnreachable
                }
                _ => Miss::NoAnswer,
            })
        };
        let opened = match route {
            Route::Lan(_) => match rt::timeout(LAN_LIMIT, opening).await {
                Ok(Err(Miss::Rejected)) => Err(Miss::Rejected),
                Ok(Ok(client)) => Ok(client),
                _ => Err(Miss::NoAnswer),
            },
            Route::Relay => opening.await,
        };
        opened.map(|client| (client, route.via()))
    }

    /// 记下 Mac 告知的局域网地址，下次连接先试它。配对的 Mac 已经换了时不动新记录。
    fn remember_lan(&self, mac_id: DeviceId, lan: Vec<String>) {
        let mut inner = self.inner();
        if let Some(mac) = inner.mac.as_mut()
            && mac.mac_id == mac_id
            && mac.lan != lan
        {
            mac.lan = lan;
            // 存不下来时内存里的地址照样生效，只是下次启动还用旧地址。
            let _ = self.store.save_mac(mac);
        }
    }

    /// 连接任务：未配对时等待；已配对时保持连接，断开后按退避间隔重连。
    async fn run(self: Arc<Self>) {
        let mut attempt = 0usize;
        loop {
            let (mac, ready) = {
                let mut inner = self.inner();
                (inner.mac.clone(), inner.ready.take())
            };
            let Some(mac) = mac else {
                self.state.send_modify(|state| {
                    state.link = Link::Unpaired;
                    state.via = None;
                    state.mac_name = None;
                    state.snapshot = None;
                });
                attempt = 0;
                self.wake.notified().await;
                continue;
            };
            self.state.send_if_modified(|state| {
                let changed = state.mac_name.as_deref() != Some(mac.mac_name.as_str());
                if changed {
                    state.mac_name = Some(mac.mac_name.clone());
                    state.snapshot = None;
                }
                changed
            });
            let (client, via) = match ready {
                Some(ready) => ready,
                None => {
                    if attempt == 0 {
                        self.state.send_modify(|state| {
                            state.link = Link::Connecting;
                            state.via = None;
                        });
                    }
                    let opened = tokio::select! {
                        opened = self.open(&mac, None) => opened,
                        // 用户点了重试、回到前台、换了网络，或配对变了：手上这次多半卡在旧的网络上，从头再来。
                        () = self.wake.notified() => {
                            attempt = 0;
                            continue;
                        }
                    };
                    match opened {
                        Ok((client, via)) => (Arc::new(client), via),
                        Err(Miss::Rejected) => {
                            // 配对已被 Mac 撤销：回到未配对，不再重连。期间若已换了 Mac 则不动新记录。
                            let mut inner = self.inner();
                            if inner.mac.as_ref().map(|current| current.mac_id) == Some(mac.mac_id)
                            {
                                let _ = self.store.clear_mac();
                                inner.mac = None;
                            }
                            continue;
                        }
                        Err(miss) => {
                            self.state.send_modify(|state| {
                                state.via = None;
                                state.link = match miss {
                                    Miss::RelayUnreachable => Link::RelayUnreachable,
                                    _ => Link::MacOffline,
                                };
                            });
                            let delay = RETRY_DELAYS[attempt.min(RETRY_DELAYS.len() - 1)];
                            attempt += 1;
                            tokio::select! {
                                () = rt::sleep(Duration::from_secs(delay)) => {}
                                // 重新从最短的间隔开始：组网软件往往比轻码晚几秒才通，只多试一次不够。
                                () = self.wake.notified() => attempt = 0,
                            }
                            continue;
                        }
                    }
                }
            };
            attempt = 0;
            {
                let mut inner = self.inner();
                if inner.replaced(&mac) {
                    continue;
                }
                inner.client = Some(client.clone());
            }
            let mut snapshots = client.snapshots();
            let mut endpoints = client.endpoints();
            let current = snapshots.borrow_and_update().clone();
            self.state.send_modify(|state| {
                state.link = Link::Online;
                state.via = Some(via);
                if current.is_some() {
                    state.snapshot = current;
                }
            });
            let mut heartbeat = rt::interval(HEARTBEAT);
            heartbeat.tick().await;
            // 正在进行的探测。慢的链路上要等很久才有结果，和下面别的事一起等，不耽误它们。
            let mut probing = None;
            loop {
                // 先处理已经到了的地址：它可能在订阅之前就来了。
                let lan = endpoints.borrow_and_update().clone();
                if !lan.is_empty() {
                    self.remember_lan(mac.mac_id, lan);
                }
                tokio::select! {
                    _ = client.closed() => break,
                    alive = async {
                        match probing.as_mut() {
                            Some(probing) => probing.await,
                            None => std::future::pending::<bool>().await,
                        }
                    } => {
                        if !alive {
                            break;
                        }
                        probing = None;
                    }
                    _ = heartbeat.tick(), if probing.is_none() => {
                        probing = Some(Box::pin(alive(&client)));
                    }
                    _ = self.probe.notified(), if probing.is_none() => {
                        probing = Some(Box::pin(alive(&client)));
                    }
                    changed = snapshots.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let latest = snapshots.borrow_and_update().clone();
                        if latest.is_some() {
                            self.state.send_modify(|state| state.snapshot = latest);
                        }
                    }
                    changed = endpoints.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    _ = self.wake.notified() => {
                        if self.inner().replaced(&mac) {
                            break;
                        }
                    }
                }
            }
            self.inner().client = None;
        }
    }
}

impl<D: Dialer> crate::MicLink for PhoneSession<D> {
    fn client(&self) -> Option<Arc<PhoneClient>> {
        PhoneSession::client(self)
    }

    fn mac(&self) -> Option<DeviceId> {
        self.inner().mac.as_ref().map(|mac| mac.mac_id)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    use ch_channel::{Heard, MemoryCarrier, memory_pair};
    use ch_cmux::SessionDirectory;
    use ch_cmux::testing::{FakeCmux, idle_agent};
    use ch_host::{HostService, PairedDevices};
    use ch_proto::Key;
    use tokio::task::JoinHandle;
    use tokio::time::timeout;

    use super::*;

    #[derive(Clone, Copy)]
    enum Mode {
        Up,
        MacOffline,
        RelayDown,
    }

    /// 局域网地址上的情况。
    #[derive(Clone, Copy)]
    enum Lan {
        /// 连不上：不在同一个网络。
        Down,
        /// 连上的就是配对的那台 Mac。
        Up,
        /// 连上了，但答话的是别的机器(地址已经换给别人)。
        OtherMac,
        /// 连上了，但对面什么都不回(例如手机上的代理接管了这个地址)。
        Silent,
        /// 连上的是配对的那台 Mac，但链路很慢：拨号和每一帧都要这么久才到，像经 Tailscale 中转的连接。
        Slow(Duration),
    }

    /// 把内存承载接到进程内的 Mac 端服务，并可模拟 Mac 不在线和中继不通。
    #[derive(Clone)]
    struct TestDialer {
        host: Arc<HostService<FakeCmux>>,
        mode: Arc<Mutex<Mode>>,
        lan: Arc<Mutex<Lan>>,
        /// 个别地址上的情况，没有列出的按 `lan`。
        addresses: Arc<Mutex<HashMap<String, Lan>>>,
        other: Arc<HostService<FakeCmux>>,
        /// 拨过的每一条路，按先后。
        dialed: Arc<Mutex<Vec<Route>>>,
        /// “不答话”的对端拿着的那一头。
        silent: Arc<Mutex<Vec<MemoryCarrier>>>,
        serving: Arc<Mutex<Vec<JoinHandle<()>>>>,
        stalled: Arc<AtomicBool>,
        /// 之后的每一帧都要 8 秒才收齐，期间一直有字节在到。
        trickle: Arc<AtomicBool>,
    }

    impl TestDialer {
        fn set(&self, mode: Mode) {
            *self.mode.lock().unwrap() = mode;
        }

        fn set_lan(&self, lan: Lan) {
            *self.lan.lock().unwrap() = lan;
        }

        fn set_address(&self, address: &str, lan: Lan) {
            self.addresses
                .lock()
                .unwrap()
                .insert(address.to_owned(), lan);
        }

        /// 接到指定的 Mac 端服务上，对方发来的每一帧晚 `delay` 才到。
        fn connect_to(&self, host: &Arc<HostService<FakeCmux>>, delay: Duration) -> TestCarrier {
            let (phone, mac) = memory_pair();
            let task = tokio::spawn(host.clone().serve(mac));
            self.serving.lock().unwrap().push(task);
            TestCarrier {
                inner: phone,
                stalled: self.stalled.clone(),
                trickle: self.trickle.clone(),
                heard: None,
                delay,
                arriving: None,
            }
        }

        /// 断开所有已建立的连接，模拟 Mac 端服务停止。
        fn drop_connections(&self) {
            for task in self.serving.lock().unwrap().drain(..) {
                task.abort();
            }
        }
    }

    /// 可以“卡住”的承载：卡住后连接不关闭，但发出去的帧不再送达，像切换网络后的半开连接。
    struct TestCarrier {
        inner: MemoryCarrier,
        stalled: Arc<AtomicBool>,
        trickle: Arc<AtomicBool>,
        heard: Option<Heard>,
        delay: Duration,
        /// 正在路上的一帧和它到达的时刻。放在结构里，接收被取消时不会丢。
        arriving: Option<(tokio::time::Instant, Vec<u8>)>,
    }

    impl Carrier for TestCarrier {
        async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
            if self.stalled.load(Ordering::SeqCst) {
                return Ok(());
            }
            self.inner.send(frame).await
        }

        async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
            if self.arriving.is_none() {
                let frame = self.inner.recv().await?;
                let delay = if self.trickle.load(Ordering::SeqCst) {
                    Duration::from_secs(8)
                } else {
                    self.delay
                };
                self.arriving = Some((tokio::time::Instant::now() + delay, frame));
            }
            if let Some((at, _)) = &self.arriving {
                while tokio::time::Instant::now() < *at {
                    let next = tokio::time::Instant::now() + Duration::from_secs(1);
                    tokio::time::sleep_until(next.min(*at)).await;
                    if let Some(heard) = &self.heard {
                        heard.mark();
                    }
                }
            }
            Ok(self.arriving.take().unwrap().1)
        }

        fn report_to(&mut self, heard: Heard) {
            self.heard = Some(heard);
        }
    }

    impl Dialer for TestDialer {
        type Carrier = TestCarrier;

        async fn dial(
            &self,
            _mac: &SavedMac,
            _me: DeviceId,
            route: &Route,
        ) -> Result<TestCarrier, CarrierError> {
            self.dialed.lock().unwrap().push(route.clone());
            if let Route::Lan(address) = route {
                let known = self.addresses.lock().unwrap().get(address).copied();
                let lan = known.unwrap_or(*self.lan.lock().unwrap());
                return match lan {
                    Lan::Up => Ok(self.connect_to(&self.host, Duration::ZERO)),
                    Lan::OtherMac => Ok(self.connect_to(&self.other, Duration::ZERO)),
                    Lan::Slow(delay) => {
                        tokio::time::sleep(delay).await;
                        Ok(self.connect_to(&self.host, delay))
                    }
                    Lan::Silent => {
                        let (phone, mac) = memory_pair();
                        // 对端一直拿着连接不放，也不读不写。
                        self.silent.lock().unwrap().push(mac);
                        Ok(TestCarrier {
                            inner: phone,
                            stalled: self.stalled.clone(),
                            trickle: self.trickle.clone(),
                            heard: None,
                            delay: Duration::ZERO,
                            arriving: None,
                        })
                    }
                    Lan::Down => Err(CarrierError::Other("局域网连接失败".to_owned())),
                };
            }
            let mode = *self.mode.lock().unwrap();
            match mode {
                Mode::Up => Ok(self.connect_to(&self.host, Duration::ZERO)),
                Mode::MacOffline => Err(CarrierError::PeerOffline),
                Mode::RelayDown => Err(CarrierError::Other("连接中继失败".to_owned())),
            }
        }
    }

    struct World {
        dir: tempfile::TempDir,
        cmux: Arc<FakeCmux>,
        host: Arc<HostService<FakeCmux>>,
        dialer: TestDialer,
    }

    async fn service() -> (Arc<HostService<FakeCmux>>, Arc<FakeCmux>) {
        let fake = Arc::new(FakeCmux::new());
        fake.add_workspace("W1", "接口限流改造");
        fake.add_session("W1", "S1", "Claude Code", idle_agent());
        let directory = Arc::new(SessionDirectory::new(fake.clone()));
        directory.refresh_all().await;
        let host = HostService::new(
            fake.clone(),
            directory,
            Identity::generate().unwrap(),
            PairedDevices::in_memory(),
        );
        (host, fake)
    }

    async fn world() -> World {
        let (host, cmux) = service().await;
        let dialer = TestDialer {
            host: host.clone(),
            mode: Arc::new(Mutex::new(Mode::Up)),
            lan: Arc::new(Mutex::new(Lan::Down)),
            addresses: Arc::default(),
            other: service().await.0,
            dialed: Arc::default(),
            silent: Arc::default(),
            serving: Arc::default(),
            stalled: Arc::default(),
            trickle: Arc::default(),
        };
        World {
            dir: tempfile::tempdir().unwrap(),
            cmux,
            host,
            dialer,
        }
    }

    impl World {
        fn store(&self) -> PhoneStore {
            PhoneStore::new(self.dir.path())
        }

        fn start(&self) -> Arc<PhoneSession<TestDialer>> {
            PhoneSession::start(self.store(), self.dialer.clone(), "黄小五的 iPhone").unwrap()
        }

        fn pairing_text(&self) -> String {
            self.host
                .issue_pairing("黄小五的 MacBook Pro", Some("ws://relay.test:1".to_owned()))
                .encode()
        }

        async fn paired(&self) -> Arc<PhoneSession<TestDialer>> {
            let session = self.start();
            session
                .pair(&self.pairing_text(), "test-access-code-0001")
                .await
                .unwrap();
            wait_link(&session, Link::Online).await;
            session
        }
    }

    async fn wait_for(
        session: &PhoneSession<TestDialer>,
        done: impl Fn(&PhoneState) -> bool,
    ) -> PhoneState {
        let mut state = session.state();
        timeout(
            Duration::from_secs(300),
            state.wait_for(|state| done(state)),
        )
        .await
        .expect("等待状态超时")
        .unwrap()
        .clone()
    }

    async fn wait_link(session: &PhoneSession<TestDialer>, link: Link) -> PhoneState {
        wait_for(session, |state| state.link == link).await
    }

    #[tokio::test(start_paused = true)]
    async fn starts_unpaired_without_saved_mac() {
        let world = world().await;

        let session = world.start();

        let state = wait_link(&session, Link::Unpaired).await;
        assert_eq!(state.mac_name, None);
        assert!(state.snapshot.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn pair_goes_online_and_saves_mac() {
        let world = world().await;
        let session = world.start();

        session
            .pair(&world.pairing_text(), "  test-access-code-0001\n")
            .await
            .unwrap();

        let state = wait_for(&session, |state| {
            state.link == Link::Online && state.snapshot.is_some()
        })
        .await;
        assert_eq!(state.mac_name.as_deref(), Some("黄小五的 MacBook Pro"));
        assert_eq!(state.snapshot.unwrap().workspaces[0].title, "接口限流改造");
        let saved = world.store().load_mac().unwrap().unwrap();
        assert_eq!(saved.relay.as_deref(), Some("ws://relay.test:1"));
        assert_eq!(saved.access_code, "test-access-code-0001");
        assert_eq!(world.host.paired_devices()[0].name, "黄小五的 iPhone");
    }

    #[tokio::test(start_paused = true)]
    async fn saved_mac_resumes_on_start() {
        let world = world().await;
        drop(world.paired().await);

        let restarted = world.start();

        let state = wait_for(&restarted, |state| {
            state.link == Link::Online && state.snapshot.is_some()
        })
        .await;
        assert_eq!(state.mac_name.as_deref(), Some("黄小五的 MacBook Pro"));
    }

    #[tokio::test(start_paused = true)]
    async fn bad_pairing_text_is_reported() {
        let world = world().await;
        let session = world.start();

        let failure = session.pair("这不是配对文本", "code").await.unwrap_err();

        assert_eq!(failure, PairFailure::BadText(PairingError::BadPrefix));
        assert_eq!(failure.to_string(), "不是轻码的配对文本");
        assert_eq!(wait_link(&session, Link::Unpaired).await.mac_name, None);
    }

    #[tokio::test(start_paused = true)]
    async fn pairing_text_without_relay_is_reported() {
        let world = world().await;
        let session = world.start();
        let text = world.host.issue_pairing("Mac", None).encode();

        assert_eq!(
            session.pair(&text, "code").await.unwrap_err(),
            PairFailure::NoRelay
        );
    }

    #[tokio::test(start_paused = true)]
    async fn pairing_with_used_token_is_rejected_and_stays_unpaired() {
        let world = world().await;
        let text = world.pairing_text();
        let first = world.start();
        first.pair(&text, "code").await.unwrap();
        let other_dir = tempfile::tempdir().unwrap();
        let second = PhoneSession::start(
            PhoneStore::new(other_dir.path()),
            world.dialer.clone(),
            "第二台",
        )
        .unwrap();

        let failure = second.pair(&text, "code").await.unwrap_err();

        assert_eq!(failure, PairFailure::Rejected);
        assert_eq!(PhoneStore::new(other_dir.path()).load_mac().unwrap(), None);
        wait_link(&second, Link::Unpaired).await;
    }

    /// 设置里的“更换 Mac”靠这一条：没换成时原来的照常用，换成了才替换。
    #[tokio::test(start_paused = true)]
    async fn changing_the_mac_keeps_the_old_one_until_the_new_pairing_succeeds() {
        let world = world().await;
        let used = world.pairing_text();
        let session = world.start();
        session.pair(&used, "code").await.unwrap();
        wait_link(&session, Link::Online).await;

        assert_eq!(
            session.pair(&used, "code").await.unwrap_err(),
            PairFailure::Rejected
        );
        assert_eq!(
            session.request(Request::Ping).await.unwrap(),
            Response::Pong
        );
        let kept = world.store().load_mac().unwrap().unwrap();
        assert_eq!(kept.mac_name, "黄小五的 MacBook Pro");

        world.dialer.set_lan(Lan::OtherMac);
        world.dialer.other.set_lan_endpoints(vec![HOME.to_owned()]);
        let text = world
            .dialer
            .other
            .issue_pairing("书房的 Mac", None)
            .encode();
        session.pair(&text, "").await.unwrap();

        let state = wait_for(&session, |state| {
            state.link == Link::Online && state.mac_name.as_deref() == Some("书房的 Mac")
        })
        .await;
        assert_eq!(state.via, Some(Via::Lan));
        assert_ne!(
            world.store().load_mac().unwrap().unwrap().mac_id,
            kept.mac_id
        );
    }

    #[tokio::test(start_paused = true)]
    async fn pairing_when_mac_or_relay_is_down_is_reported() {
        let world = world().await;
        let session = world.start();
        let text = world.pairing_text();

        world.dialer.set(Mode::MacOffline);
        assert_eq!(
            session.pair(&text, "code").await.unwrap_err(),
            PairFailure::MacOffline
        );
        world.dialer.set(Mode::RelayDown);
        assert_eq!(
            session.pair(&text, "code").await.unwrap_err(),
            PairFailure::RelayUnreachable
        );
    }

    #[tokio::test(start_paused = true)]
    async fn mac_offline_is_shown_then_recovers_without_user_action() {
        let world = world().await;
        let session = world.paired().await;

        world.dialer.set(Mode::MacOffline);
        world.dialer.drop_connections();
        let offline = wait_link(&session, Link::MacOffline).await;
        assert!(offline.snapshot.is_some(), "断开后应保留最后一份快照");
        assert!(matches!(
            session.request(Request::Ping).await,
            Err(ClientError::Closed)
        ));

        world.dialer.set(Mode::Up);
        wait_link(&session, Link::Online).await;
        assert!(matches!(
            session.request(Request::Ping).await,
            Ok(Response::Pong)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn relay_unreachable_is_shown_and_retry_now_reconnects() {
        let world = world().await;
        let session = world.paired().await;

        world.dialer.set(Mode::RelayDown);
        world.dialer.drop_connections();
        wait_link(&session, Link::RelayUnreachable).await;

        world.dialer.set(Mode::Up);
        session.retry_now();
        wait_link(&session, Link::Online).await;
    }

    #[tokio::test(start_paused = true)]
    async fn revoked_pairing_returns_to_unpaired_and_clears_store() {
        let world = world().await;
        let session = world.paired().await;
        let phone_id = world.store().identity().unwrap().device_id;

        assert!(world.host.revoke(phone_id).unwrap());

        let state = wait_link(&session, Link::Unpaired).await;
        assert!(state.snapshot.is_none());
        assert_eq!(world.store().load_mac().unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn unpair_clears_store_and_disconnects() {
        let world = world().await;
        let session = world.paired().await;

        session.unpair();

        wait_link(&session, Link::Unpaired).await;
        assert_eq!(world.store().load_mac().unwrap(), None);
        assert!(matches!(
            session.request(Request::Ping).await,
            Err(ClientError::Closed)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn half_open_connection_is_detected_by_heartbeat() {
        let world = world().await;
        let session = world.paired().await;

        // 连接没有关闭，但发出去的帧再也到不了对端：手机从 Wi-Fi 切到蜂窝网络时就是这样。
        world.dialer.set(Mode::MacOffline);
        world.dialer.stalled.store(true, Ordering::SeqCst);

        wait_link(&session, Link::MacOffline).await;
    }

    #[tokio::test(start_paused = true)]
    async fn pairing_text_with_unsupported_relay_address_is_rejected() {
        let world = world().await;
        let session = world.start();
        let text = world
            .host
            .issue_pairing("Mac", Some("http://relay.test".to_owned()))
            .encode();

        assert_eq!(
            session.pair(&text, "code").await.unwrap_err(),
            PairFailure::InsecureRelay
        );
    }

    const HOME: &str = "192.168.1.20:51234";

    #[tokio::test(start_paused = true)]
    async fn lan_is_used_first_when_the_mac_answers_there() {
        let world = world().await;
        world.host.set_lan_endpoints(vec![HOME.to_owned()]);
        world.dialer.set_lan(Lan::Up);

        let session = world.paired().await;

        assert_eq!(session.state().borrow().via, Some(Via::Lan));
        assert_eq!(world.store().load_mac().unwrap().unwrap().lan, [HOME]);
    }

    #[tokio::test(start_paused = true)]
    async fn relay_is_used_when_the_lan_address_does_not_answer() {
        let world = world().await;
        world.host.set_lan_endpoints(vec![HOME.to_owned()]);

        let session = world.paired().await;

        assert_eq!(session.state().borrow().via, Some(Via::Relay));
        // 回到同一个网络后重连，改走局域网。
        world.dialer.set_lan(Lan::Up);
        world.dialer.drop_connections();
        let state = wait_for(&session, |state| state.via == Some(Via::Lan)).await;
        assert_eq!(state.link, Link::Online);
    }

    #[tokio::test(start_paused = true)]
    async fn another_machine_on_the_lan_address_is_not_trusted() {
        let world = world().await;
        world.host.set_lan_endpoints(vec![HOME.to_owned()]);
        let session = world.paired().await;

        // 那个地址后来换给了别的 Mac：它答话了，但身份对不上。
        world.dialer.set_lan(Lan::OtherMac);
        let before = world.dialer.dialed.lock().unwrap().len();
        world.dialer.drop_connections();
        // 等它重新拨过一轮。只看状态不行：重连很快，读到的可能还是断线前的“已连接”。
        for _ in 0..100 {
            if world.dialer.dialed.lock().unwrap().len() >= before + 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        assert_eq!(
            world.dialer.dialed.lock().unwrap()[before..],
            [Route::Lan(HOME.to_owned()), Route::Relay]
        );
        let state = wait_for(&session, |state| state.link == Link::Online).await;
        assert_eq!(state.via, Some(Via::Relay));
        // 没有被当成“配对已撤销”。
        assert!(world.store().load_mac().unwrap().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn pairing_text_without_a_relay_pairs_over_lan() {
        let world = world().await;
        world.host.set_lan_endpoints(vec![HOME.to_owned()]);
        world.dialer.set_lan(Lan::Up);
        let session = world.start();
        let text = world.host.issue_pairing("书房的 Mac", None).encode();

        // 只走局域网时不需要访问码。
        session.pair(&text, "").await.unwrap();

        let state = wait_link(&session, Link::Online).await;
        assert_eq!(state.via, Some(Via::Lan));
        assert_eq!(world.store().load_mac().unwrap().unwrap().relay, None);
    }

    #[tokio::test(start_paused = true)]
    async fn addresses_sent_by_the_mac_replace_the_saved_ones() {
        let world = world().await;
        let session = world.paired().await;
        assert!(world.store().load_mac().unwrap().unwrap().lan.is_empty());

        world
            .host
            .set_lan_endpoints(vec!["10.0.0.7:40000".to_owned()]);

        for _ in 0..50 {
            if world.store().load_mac().unwrap().unwrap().lan == ["10.0.0.7:40000"] {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            world.store().load_mac().unwrap().unwrap().lan,
            ["10.0.0.7:40000"]
        );
        drop(session);
    }

    #[tokio::test(start_paused = true)]
    async fn a_lan_address_that_connects_but_never_answers_does_not_hold_up_the_relay() {
        let world = world().await;
        world.host.set_lan_endpoints(vec![HOME.to_owned()]);
        let session = world.paired().await;

        // 离开家以后，那个地址上有东西接了连接却不答话。
        world.dialer.set_lan(Lan::Silent);
        let before = world.dialer.dialed.lock().unwrap().len();
        world.dialer.drop_connections();
        let started = tokio::time::Instant::now();
        for _ in 0..200 {
            if world.dialer.dialed.lock().unwrap().len() >= before + 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let state = wait_for(&session, |state| state.link == Link::Online).await;
        assert_eq!(state.via, Some(Via::Relay));
        assert!(
            started.elapsed() <= Duration::from_secs(4),
            "改走中继用了 {:?}",
            started.elapsed()
        );
    }

    /// 组网软件给 Mac 的地址。
    const TUNNEL: &str = "100.101.102.103:51234";

    /// 只走局域网地址配对好的一台手机，Mac 有两个地址：Wi-Fi 的和组网软件的。
    async fn paired_without_relay(world: &World) -> Arc<PhoneSession<TestDialer>> {
        world
            .host
            .set_lan_endpoints(vec![HOME.to_owned(), TUNNEL.to_owned()]);
        world.dialer.set_lan(Lan::Up);
        let session = world.start();
        let text = world.host.issue_pairing("书房的 Mac", None).encode();
        session.pair(&text, "").await.unwrap();
        wait_link(&session, Link::Online).await;
        session
    }

    /// 从此刻起多久连上。先等它离开“已连接”，不把断线前的状态当成连上了。
    async fn time_to_reconnect(session: &PhoneSession<TestDialer>) -> Duration {
        let started = tokio::time::Instant::now();
        wait_for(session, |state| state.link != Link::Online).await;
        wait_link(session, Link::Online).await;
        started.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn a_tunnel_with_a_long_round_trip_still_connects() {
        let world = world().await;
        let session = paired_without_relay(&world).await;

        // 出门以后：Wi-Fi 的地址不通，经中转的那个一个来回要 900 毫秒。
        world.dialer.set_address(HOME, Lan::Down);
        world
            .dialer
            .set_address(TUNNEL, Lan::Slow(Duration::from_millis(900)));
        world.dialer.drop_connections();

        let took = time_to_reconnect(&session).await;
        assert!(took <= Duration::from_secs(5), "用了 {took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_that_never_answers_does_not_hold_up_the_next_one() {
        let world = world().await;
        let session = paired_without_relay(&world).await;

        world.dialer.set_address(HOME, Lan::Silent);
        world.dialer.drop_connections();

        let took = time_to_reconnect(&session).await;
        assert!(took <= Duration::from_secs(1), "用了 {took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn pairing_works_over_a_slow_tunnel_behind_a_dead_address() {
        let world = world().await;
        world
            .host
            .set_lan_endpoints(vec![HOME.to_owned(), TUNNEL.to_owned()]);
        world.dialer.set_address(HOME, Lan::Silent);
        world
            .dialer
            .set_address(TUNNEL, Lan::Slow(Duration::from_millis(900)));
        let session = world.start();
        let text = world.host.issue_pairing("书房的 Mac", None).encode();

        session.pair(&text, "").await.unwrap();

        wait_link(&session, Link::Online).await;
    }

    /// 两个地址都通到同一台 Mac，令牌只能用一次：晚到的那条被拒绝，它的应答却先回来。
    #[tokio::test(start_paused = true)]
    async fn a_late_attempt_turned_down_does_not_undo_a_pairing_that_already_worked() {
        let world = world().await;
        world
            .host
            .set_lan_endpoints(vec![HOME.to_owned(), TUNNEL.to_owned()]);
        world
            .dialer
            .set_address(HOME, Lan::Slow(Duration::from_millis(400)));
        world
            .dialer
            .set_address(TUNNEL, Lan::Slow(Duration::from_millis(300)));
        let session = world.start();
        let text = world.host.issue_pairing("书房的 Mac", None).encode();

        session.pair(&text, "").await.unwrap();

        wait_link(&session, Link::Online).await;
        assert_eq!(world.host.paired_devices().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn retrying_by_hand_starts_over_from_the_shortest_wait() {
        let world = world().await;
        let session = paired_without_relay(&world).await;
        world.dialer.set_lan(Lan::Down);
        world.dialer.drop_connections();
        wait_link(&session, Link::MacOffline).await;
        // 已经退避到最长的间隔。
        tokio::time::sleep(Duration::from_secs(60)).await;

        session.retry_now();

        // 组网软件比轻码晚一会儿才通：接下来几秒里还会接着试，不用再等满 10 秒。
        tokio::time::sleep(Duration::from_millis(1500)).await;
        world.dialer.set_lan(Lan::Up);
        let started = tokio::time::Instant::now();
        wait_link(&session, Link::Online).await;
        assert!(
            started.elapsed() <= Duration::from_secs(3),
            "用了 {:?}",
            started.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn retrying_by_hand_shows_that_it_is_connecting() {
        let world = world().await;
        let session = paired_without_relay(&world).await;
        world.dialer.set_lan(Lan::Silent);
        world.dialer.drop_connections();
        wait_link(&session, Link::MacOffline).await;

        session.retry_now();

        let state = wait_link(&session, Link::Connecting).await;
        assert_eq!(state.via, None);
    }

    #[tokio::test(start_paused = true)]
    async fn retrying_does_not_wait_for_an_attempt_stuck_on_the_old_network() {
        let world = world().await;
        let session = paired_without_relay(&world).await;
        world.dialer.set_lan(Lan::Silent);
        world.dialer.drop_connections();
        wait_link(&session, Link::Connecting).await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        world.dialer.set_lan(Lan::Up);
        session.retry_now();

        let started = tokio::time::Instant::now();
        wait_link(&session, Link::Online).await;
        assert!(
            started.elapsed() <= Duration::from_millis(500),
            "用了 {:?}",
            started.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_large_reply_on_a_slow_link_is_not_taken_for_a_dead_connection() {
        let world = world().await;
        world
            .cmux
            .set_text("S1", &"一行很长的输出\n".repeat(20_000));
        let session = paired_without_relay(&world).await;
        world.dialer.set_address(HOME, Lan::Down);
        world
            .dialer
            .set_address(TUNNEL, Lan::Slow(Duration::from_secs(1)));
        world.dialer.drop_connections();
        time_to_reconnect(&session).await;
        let dialed = world.dialer.dialed.lock().unwrap().len();
        // 链路再慢一些：一份内容分成好几帧，全部到齐要十几秒。
        let reading = session.request(Request::ReadTerminal {
            surface_id: "S1".to_owned(),
            lines: 2000,
        });
        // 传到一半时回到前台，探测的应答排在这份内容后面。
        session.retry_now();

        let reply = reading.await.unwrap();

        assert!(matches!(reply, Response::Terminal { .. }), "{reply:?}");
        assert_eq!(world.dialer.dialed.lock().unwrap().len(), dialed);
    }

    /// 慢的链路上探测要等很久，换好 Mac 以后不能等它有了结果才离开旧的那台。
    #[tokio::test(start_paused = true)]
    async fn once_another_mac_is_paired_nothing_more_goes_to_the_old_one() {
        let world = world().await;
        let session = paired_without_relay(&world).await;
        world.dialer.set_address(HOME, Lan::Down);
        world
            .dialer
            .set_address(TUNNEL, Lan::Slow(Duration::from_secs(2)));
        world.dialer.drop_connections();
        time_to_reconnect(&session).await;
        session.retry_now();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let study = "192.168.1.30:51234";
        world.dialer.set_address(study, Lan::OtherMac);
        world.dialer.other.set_lan_endpoints(vec![study.to_owned()]);
        let text = world
            .dialer
            .other
            .issue_pairing("书房的 Mac", None)
            .encode();

        session.pair(&text, "").await.unwrap();
        let _ = session
            .request(Request::SendKey {
                workspace_id: "W1".to_owned(),
                surface_id: "S1".to_owned(),
                key: Key::Enter,
            })
            .await;

        assert_eq!(world.cmux.sent(), []);
        let state = wait_for(&session, |state| {
            state.mac_name.as_deref() == Some("书房的 Mac")
        })
        .await;
        assert_eq!(state.link, Link::Online);
    }

    /// 一帧最多约 6 万字节，慢的链路上光收齐一帧就可能超过探测的时限。
    #[tokio::test(start_paused = true)]
    async fn a_frame_still_arriving_is_not_taken_for_a_dead_connection() {
        let world = world().await;
        let session = paired_without_relay(&world).await;
        world.dialer.set_address(HOME, Lan::Down);
        world
            .dialer
            .set_address(TUNNEL, Lan::Slow(Duration::from_secs(1)));
        world.dialer.drop_connections();
        time_to_reconnect(&session).await;
        let dialed = world.dialer.dialed.lock().unwrap().len();
        world.dialer.trickle.store(true, Ordering::SeqCst);

        session.retry_now();
        tokio::time::sleep(Duration::from_secs(10)).await;

        assert_eq!(session.state().borrow().link, Link::Online);
        assert_eq!(world.dialer.dialed.lock().unwrap().len(), dialed);
    }

    #[tokio::test(start_paused = true)]
    async fn coming_back_to_the_foreground_notices_a_dead_connection_within_seconds() {
        let world = world().await;
        let session = world.paired().await;
        // 连接没有关闭，但发出去的帧再也到不了对端。
        world.dialer.set(Mode::MacOffline);
        world.dialer.stalled.store(true, Ordering::SeqCst);

        let started = tokio::time::Instant::now();
        session.retry_now();
        wait_for(&session, |state| state.link != Link::Online).await;

        assert!(
            started.elapsed() <= Duration::from_secs(6),
            "发现连接已断用了 {:?}",
            started.elapsed()
        );
    }
}
