//! 轻码中继。
//!
//! 设备凭访问码接入并登记自己的设备标识；中继按帧头里的目标标识转发二进制帧，
//! 不解析内容、不落盘。内容在两端之间端到端加密，中继只见密文。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use uuid::Uuid;

/// 携带访问码的请求头。放在请求头里而不是地址里，避免出现在访问日志中。
pub const ACCESS_CODE_HEADER: &str = "x-ch-access-code";
/// 单帧上限的默认值。一个加密帧加帧头约 6 万字节。
pub const DEFAULT_MAX_FRAME_BYTES: usize = 70_000;
/// 每条连接每 10 秒可转发字节数的默认上限。
pub const DEFAULT_MAX_BYTES_PER_WINDOW: usize = 16 * 1024 * 1024;
const RATE_WINDOW: Duration = Duration::from_secs(10);
const DEVICE_ID_BYTES: usize = 16;
const DEFAULT_LISTEN: &str = "0.0.0.0:38543";

/// 中继的运行配置。
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// 监听地址。
    pub listen: SocketAddr,
    /// 访问码，由部署的人自己定，不进入源码仓库。
    pub access_code: String,
    /// 单帧上限，超过的帧被丢弃。
    pub max_frame_bytes: usize,
    /// 每条连接每 10 秒可转发的字节数，超过后断开该连接。
    pub max_bytes_per_window: usize,
    /// 接入握手必须在这段时间内完成，否则断开。
    pub handshake_timeout: Duration,
}

impl RelayConfig {
    /// 用监听地址和访问码创建配置，其余取默认值。
    pub fn new(listen: SocketAddr, access_code: impl Into<String>) -> Self {
        Self {
            listen,
            access_code: access_code.into(),
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            max_bytes_per_window: DEFAULT_MAX_BYTES_PER_WINDOW,
            handshake_timeout: Duration::from_secs(10),
        }
    }

    /// 从环境变量读取配置。`get` 按名称返回变量的值。
    ///
    /// `CH_RELAY_ACCESS_CODE` 必填，至少 16 个可见 ASCII 字符；`CH_RELAY_LISTEN` 缺省为 `0.0.0.0:38543`。
    ///
    /// # 错误
    /// 访问码缺失或不合要求、监听地址无法解析时返回给运维看的说明。
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let code = get("CH_RELAY_ACCESS_CODE").unwrap_or_default();
        if code.len() < 16 || !code.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err("CH_RELAY_ACCESS_CODE 必须设置，且至少 16 个可见 ASCII 字符".to_owned());
        }
        let listen = get("CH_RELAY_LISTEN").unwrap_or_else(|| DEFAULT_LISTEN.to_owned());
        let listen = listen
            .parse()
            .map_err(|_| "CH_RELAY_LISTEN 不是合法的监听地址".to_owned())?;
        Ok(Self::new(listen, code))
    }
}

type DeviceKey = [u8; DEVICE_ID_BYTES];

struct Peer {
    connection: u64,
    tx: mpsc::Sender<Message>,
}

#[derive(Default)]
struct Hub {
    peers: HashMap<DeviceKey, Peer>,
    next_connection: u64,
}

fn lock(hub: &Mutex<Hub>) -> MutexGuard<'_, Hub> {
    hub.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 运行中继直到出错。绑定成功后通过 `ready` 报告实际监听的地址。
///
/// # 错误
/// 监听地址无法绑定时返回错误。
pub async fn serve(config: RelayConfig, ready: oneshot::Sender<SocketAddr>) -> std::io::Result<()> {
    let listener = TcpListener::bind(config.listen).await?;
    let _ = ready.send(listener.local_addr()?);
    let hub = Arc::new(Mutex::new(Hub::default()));
    let config = Arc::new(config);
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(handle(stream, hub.clone(), config.clone()));
            }
            // 句柄耗尽等暂时性错误：稍等再接受，不让整个中继退出。
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

fn refuse(status: StatusCode, text: &str) -> ErrorResponse {
    let mut response = ErrorResponse::new(Some(text.to_owned()));
    *response.status_mut() = status;
    response
}

/// 校验接入请求，返回设备标识。
fn authorize(request: &Request, access_code: &str) -> Result<DeviceKey, ErrorResponse> {
    let uri = request.uri();
    if uri.path() == "/healthz" {
        return Err(refuse(StatusCode::OK, "ok"));
    }
    if uri.path() != "/v1/ws" {
        return Err(refuse(StatusCode::NOT_FOUND, "not found"));
    }
    let presented = request
        .headers()
        .get(ACCESS_CODE_HEADER)
        .and_then(|value| value.to_str().ok());
    if presented != Some(access_code) {
        return Err(refuse(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    uri.query()
        .into_iter()
        .flat_map(|query| query.split('&'))
        .find_map(|pair| pair.strip_prefix("device="))
        .and_then(|text| Uuid::parse_str(text).ok())
        .map(Uuid::into_bytes)
        .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "bad device"))
}

async fn handle(stream: TcpStream, hub: Arc<Mutex<Hub>>, config: Arc<RelayConfig>) {
    let mut device = None;
    let callback = |request: &Request, response: Response| {
        device = Some(authorize(request, &config.access_code)?);
        Ok(response)
    };
    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(1 << 20);
    ws_config.max_frame_size = Some(1 << 20);
    // 接入握手限时：连上后不说话的连接不能一直占着。
    let accepting =
        tokio_tungstenite::accept_hdr_async_with_config(stream, callback, Some(ws_config));
    let Ok(Ok(ws)) = tokio::time::timeout(config.handshake_timeout, accepting).await else {
        return;
    };
    let Some(me) = device else { return };

    let (mut sink, mut source) = ws.split();
    let (tx, mut rx) = mpsc::channel::<Message>(256);
    let connection = {
        let mut hub = lock(&hub);
        hub.next_connection += 1;
        let connection = hub.next_connection;
        // 同一设备的新连接顶替旧连接。
        if let Some(old) = hub.peers.insert(
            me,
            Peer {
                connection,
                tx: tx.clone(),
            },
        ) {
            let _ = old.tx.try_send(Message::Close(None));
        }
        connection
    };
    let writer = tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            let closing = matches!(message, Message::Close(_));
            if sink.send(message).await.is_err() || closing {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let mut window_start = Instant::now();
    let mut window_bytes = 0usize;
    while let Some(Ok(message)) = source.next().await {
        let frame = match message {
            Message::Binary(frame) => frame,
            Message::Close(_) => break,
            _ => continue,
        };
        if frame.len() < DEVICE_ID_BYTES || frame.len() > config.max_frame_bytes {
            continue;
        }
        if window_start.elapsed() > RATE_WINDOW {
            window_start = Instant::now();
            window_bytes = 0;
        }
        window_bytes += frame.len();
        if window_bytes > config.max_bytes_per_window {
            break;
        }
        let mut target = [0u8; DEVICE_ID_BYTES];
        target.copy_from_slice(&frame[..DEVICE_ID_BYTES]);
        let target_tx = lock(&hub).peers.get(&target).map(|peer| peer.tx.clone());
        let delivered = match target_tx {
            Some(target_tx) => {
                let mut forwarded = Vec::with_capacity(frame.len());
                forwarded.extend_from_slice(&me);
                forwarded.extend_from_slice(&frame[DEVICE_ID_BYTES..]);
                target_tx
                    .send(Message::Binary(forwarded.into()))
                    .await
                    .is_ok()
            }
            None => false,
        };
        if !delivered {
            let notice = serde_json::json!({
                "type": "peerOffline",
                "device": Uuid::from_bytes(target).hyphenated().to_string(),
            });
            let _ = tx.send(Message::text(notice.to_string())).await;
        }
    }

    {
        let mut hub = lock(&hub);
        if hub
            .peers
            .get(&me)
            .is_some_and(|peer| peer.connection == connection)
        {
            hub.peers.remove(&me);
        }
    }
    let _ = tx.try_send(Message::Close(None));
    drop(tx);
    let _ = writer.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn from_env_requires_access_code() {
        assert!(
            RelayConfig::from_env(env(&[]))
                .unwrap_err()
                .contains("CH_RELAY_ACCESS_CODE")
        );
        assert!(RelayConfig::from_env(env(&[("CH_RELAY_ACCESS_CODE", "too-short")])).is_err());
        assert!(
            RelayConfig::from_env(env(&[("CH_RELAY_ACCESS_CODE", "has space inside 1234")]))
                .is_err()
        );
    }

    #[test]
    fn from_env_uses_defaults() {
        let config =
            RelayConfig::from_env(env(&[("CH_RELAY_ACCESS_CODE", "0123456789abcdef")])).unwrap();

        assert_eq!(config.listen, "0.0.0.0:38543".parse().unwrap());
        assert_eq!(config.access_code, "0123456789abcdef");
        assert_eq!(config.max_frame_bytes, 70_000);
    }

    #[test]
    fn from_env_reads_listen_and_rejects_bad_address() {
        let config = RelayConfig::from_env(env(&[
            ("CH_RELAY_ACCESS_CODE", "0123456789abcdef"),
            ("CH_RELAY_LISTEN", "127.0.0.1:4000"),
        ]))
        .unwrap();
        assert_eq!(config.listen.port(), 4000);

        let error = RelayConfig::from_env(env(&[
            ("CH_RELAY_ACCESS_CODE", "0123456789abcdef"),
            ("CH_RELAY_LISTEN", "not-an-address"),
        ]))
        .unwrap_err();
        assert!(error.contains("CH_RELAY_LISTEN"));
    }
}
