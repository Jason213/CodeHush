//! 经中继转发的承载。
//!
//! 一台设备与中继保持一条 WebSocket 连接，上面可以同时承载与多个对端的会话。
//! 每个二进制帧的格式是：16 字节对端设备标识、1 字节类型、负载。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Bytes, Error as WsError, Message};

use crate::carrier::{Carrier, CarrierError};
use crate::identity::DeviceId;

/// 携带访问码的请求头，与中继一致。
const ACCESS_CODE_HEADER: &str = "x-ch-access-code";
/// 发起方的第一帧：对端据此开启一个新会话，并关闭与该设备的旧会话。
const KIND_OPEN: u8 = 1;
/// 会话内的后续帧。
const KIND_DATA: u8 = 2;
const HEADER_BYTES: usize = 17;
/// 保活间隔，低于常见 NAT 的空闲超时。
const KEEPALIVE: Duration = Duration::from_secs(25);

type Inbox = mpsc::UnboundedSender<Result<Vec<u8>, CarrierError>>;

#[derive(Default)]
struct Routes {
    peers: HashMap<DeviceId, Inbox>,
    closed: bool,
}

fn lock(routes: &Mutex<Routes>) -> MutexGuard<'_, Routes> {
    routes
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 与中继的一条连接。丢弃后连接关闭，其上的全部承载随之关闭。
pub struct RelayConnection {
    out: mpsc::Sender<Message>,
    routes: Arc<Mutex<Routes>>,
    accepted: tokio::sync::Mutex<mpsc::Receiver<(DeviceId, RelayCarrier)>>,
    tasks: [JoinHandle<()>; 2],
}

impl RelayConnection {
    /// 连接中继并登记本设备。
    ///
    /// `url` 形如 `ws://主机:端口`，不带路径。
    ///
    /// # 错误
    /// 访问码被拒绝或网络不通时返回 [`CarrierError::Other`]，说明里不含地址。
    pub async fn connect(url: &str, access_code: &str, me: DeviceId) -> Result<Self, CarrierError> {
        Self::open(url, access_code, me, KEEPALIVE).await
    }

    /// 按给定的保活间隔连接。
    async fn open(
        url: &str,
        access_code: &str,
        me: DeviceId,
        keepalive_every: Duration,
    ) -> Result<Self, CarrierError> {
        let failed = || CarrierError::Other("连接中继失败".to_owned());
        let mut request = format!("{}/v1/ws?device={me}", url.trim_end_matches('/'))
            .into_client_request()
            .map_err(|_| CarrierError::Other("中继地址无效".to_owned()))?;
        let code = access_code
            .parse()
            .map_err(|_| CarrierError::Other("访问码含有不支持的字符".to_owned()))?;
        request.headers_mut().insert(ACCESS_CODE_HEADER, code);
        let (ws, _) =
            tokio_tungstenite::connect_async(request)
                .await
                .map_err(|error| match error {
                    WsError::Http(response) if response.status().as_u16() == 401 => {
                        CarrierError::Other("中继拒绝了访问码".to_owned())
                    }
                    _ => failed(),
                })?;
        let (mut sink, mut source) = ws.split();
        let (out, mut out_rx) = mpsc::channel::<Message>(64);
        let (accept_tx, accept_rx) = mpsc::channel(16);
        let routes = Arc::new(Mutex::new(Routes::default()));

        let writer = tokio::spawn(async move {
            let mut keepalive = tokio::time::interval(keepalive_every);
            keepalive.tick().await;
            loop {
                let message = tokio::select! {
                    message = out_rx.recv() => match message {
                        Some(message) => message,
                        None => break,
                    },
                    _ = keepalive.tick() => Message::Ping(Bytes::new()),
                };
                if sink.send(message).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });

        let reader_routes = routes.clone();
        let reader_out = out.clone();
        let reader = tokio::spawn(async move {
            // 每个保活间隔都会收到对端对探测的回应；长时间什么都收不到说明连接已经断了(例如切换了网络)。
            let silence = keepalive_every * 5 / 2;
            while let Ok(Some(Ok(message))) = tokio::time::timeout(silence, source.next()).await {
                match message {
                    Message::Binary(frame) => {
                        dispatch(&reader_routes, &reader_out, &accept_tx, &frame)
                    }
                    Message::Text(text) => peer_offline(&reader_routes, text.as_str()),
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            let mut routes = lock(&reader_routes);
            routes.closed = true;
            for (_, inbox) in routes.peers.drain() {
                let _ = inbox.send(Err(CarrierError::Closed));
            }
        });

        Ok(Self {
            out,
            routes,
            accepted: tokio::sync::Mutex::new(accept_rx),
            tasks: [writer, reader],
        })
    }

    /// 取得通往某个对端的承载，由发起会话的一方使用。
    ///
    /// 对同一对端再次调用会开启新会话，之前那个承载收到关闭错误。
    pub fn carrier_to(&self, peer: DeviceId) -> RelayCarrier {
        let (inbox, rx) = mpsc::unbounded_channel();
        let mut routes = lock(&self.routes);
        if routes.closed {
            let _ = inbox.send(Err(CarrierError::Closed));
        } else if let Some(old) = routes.peers.insert(peer, inbox) {
            let _ = old.send(Err(CarrierError::Closed));
        }
        RelayCarrier {
            peer,
            out: self.out.clone(),
            rx,
            opened: false,
        }
    }

    /// 等待某个对端发起会话，由接受会话的一方使用。
    ///
    /// # 错误
    /// 与中继的连接关闭后返回 [`CarrierError::Closed`]。
    pub async fn accept(&self) -> Result<(DeviceId, RelayCarrier), CarrierError> {
        self.accepted
            .lock()
            .await
            .recv()
            .await
            .ok_or(CarrierError::Closed)
    }
}

impl Drop for RelayConnection {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// 把中继转来的一帧交给对应的会话。
fn dispatch(
    routes: &Mutex<Routes>,
    out: &mpsc::Sender<Message>,
    accept_tx: &mpsc::Sender<(DeviceId, RelayCarrier)>,
    frame: &[u8],
) {
    if frame.len() < HEADER_BYTES {
        return;
    }
    let mut id = [0u8; 16];
    id.copy_from_slice(&frame[..16]);
    let sender = DeviceId::from_bytes(id);
    let payload = frame[HEADER_BYTES..].to_vec();
    let mut routes = lock(routes);
    match frame[16] {
        KIND_OPEN => {
            let (inbox, rx) = mpsc::unbounded_channel();
            let _ = inbox.send(Ok(payload));
            if let Some(old) = routes.peers.insert(sender, inbox) {
                let _ = old.send(Err(CarrierError::Closed));
            }
            let carrier = RelayCarrier {
                peer: sender,
                out: out.clone(),
                rx,
                opened: true,
            };
            // 没有人在接受会话且队列已满：放弃这次会话，对端会超时重试。
            if accept_tx.try_send((sender, carrier)).is_err() {
                routes.peers.remove(&sender);
            }
        }
        KIND_DATA => {
            if let Some(inbox) = routes.peers.get(&sender)
                && inbox.send(Ok(payload)).is_err()
            {
                routes.peers.remove(&sender);
            }
        }
        _ => {}
    }
}

/// 处理中继的“对端不在线”通知。
fn peer_offline(routes: &Mutex<Routes>, text: &str) {
    let Ok(notice) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    if notice.get("type").and_then(|value| value.as_str()) != Some("peerOffline") {
        return;
    }
    let Some(peer) = notice
        .get("device")
        .and_then(|value| value.as_str())
        .and_then(|text| text.parse().ok())
    else {
        return;
    };
    if let Some(inbox) = lock(routes).peers.remove(&peer) {
        let _ = inbox.send(Err(CarrierError::PeerOffline));
    }
}

/// 经中继通往一个对端的承载。
pub struct RelayCarrier {
    peer: DeviceId,
    out: mpsc::Sender<Message>,
    rx: mpsc::UnboundedReceiver<Result<Vec<u8>, CarrierError>>,
    opened: bool,
}

impl Carrier for RelayCarrier {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        let mut bytes = Vec::with_capacity(HEADER_BYTES + frame.len());
        bytes.extend_from_slice(&self.peer.to_bytes());
        bytes.push(if self.opened { KIND_DATA } else { KIND_OPEN });
        bytes.extend_from_slice(&frame);
        self.out
            .send(Message::Binary(bytes.into()))
            .await
            .map_err(|_| CarrierError::Closed)?;
        self.opened = true;
        Ok(())
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        self.rx.recv().await.unwrap_or(Err(CarrierError::Closed))
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn idle_connection_to_the_real_relay_stays_usable() {
        const CODE: &str = "test-access-code-0001";
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(ch_relay::serve(
            ch_relay::RelayConfig::new("127.0.0.1:0".parse().unwrap(), CODE),
            ready_tx,
        ));
        let url = format!("ws://{}", ready_rx.await.unwrap());
        let keepalive = Duration::from_millis(40);
        let (mac_id, phone_id) = (DeviceId::random(), DeviceId::random());
        let mac = RelayConnection::open(&url, CODE, mac_id, keepalive)
            .await
            .unwrap();
        let phone = RelayConnection::open(&url, CODE, phone_id, keepalive)
            .await
            .unwrap();

        // 空闲 10 个保活间隔，远超“没有回应就断开”的 2.5 个间隔：中继要回应探测，连接才留得住。
        tokio::time::sleep(keepalive * 10).await;

        let mut to_mac = phone.carrier_to(mac_id);
        to_mac.send(b"hello".to_vec()).await.unwrap();
        let (from, mut carrier) = tokio::time::timeout(Duration::from_secs(2), mac.accept())
            .await
            .expect("空闲之后应该还能收到新会话")
            .expect("空闲之后连接不应被断开");
        assert_eq!(from, phone_id);
        assert_eq!(carrier.recv().await.unwrap(), b"hello");
    }

    #[tokio::test]
    async fn silent_peer_is_treated_as_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        // 完成握手后不再读写的服务端：像切换网络后留下的半开连接。
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let _ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            std::future::pending::<()>().await;
        });
        let link = RelayConnection::open(
            &url,
            "test-access-code-0001",
            DeviceId::random(),
            Duration::from_millis(40),
        )
        .await
        .unwrap();

        let closed = tokio::time::timeout(Duration::from_secs(3), link.accept()).await;

        assert!(matches!(closed, Ok(Err(CarrierError::Closed))));
        server.abort();
    }
}
