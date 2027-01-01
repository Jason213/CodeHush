//! 手机端的连接与状态。界面只通过这里读写，不直接接触通道和协议编码。

mod conversation;
#[cfg(not(target_arch = "wasm32"))]
mod dial;
pub mod folders;
mod lane;
pub mod layout;
pub mod manage;
mod mic;
pub mod paging;
pub mod screen;
mod session;
mod store;
pub mod typing;
pub mod viewing;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ch_channel::rt::{self, Instant, JoinHandle};
use ch_channel::{
    Auth, Carrier, CarrierError, ChannelError, ChannelSender, Heard, Identity, PairingPayload,
    SecureChannel,
};
use ch_proto::{
    AUDIO_FRAME_SAMPLES, ClientFrame, Event, Request, Response, ServerFrame, Session, SessionState,
    Snapshot, decode, encode, encode_audio,
};
use tokio::sync::{broadcast, oneshot, watch};

use lane::Lane;

pub use ch_audio::dsp::Preset;
pub use ch_audio::{FRAME_SAMPLES, Frame};
pub use conversation::{Conversation, ConversationRow, outgoing_text};
#[cfg(not(target_arch = "wasm32"))]
pub use dial::{NetCarrier, NetDialer};
pub use mic::{Capture, CaptureError, FrameSink, Mic, MicLink, MicPhase, MicState};
pub use session::{Dialer, Link, PairFailure, PhoneSession, PhoneState, Route, Via};
pub use store::{Files, PhoneStore, Place, Preferences, SavedMac};

/// 这段文字是不是配对文本。扫码时据此跳过别的二维码。
pub fn is_pairing_text(text: &str) -> bool {
    PairingPayload::decode(text).is_ok()
}

/// 握手必须在这段时间内完成。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 等一个请求的应答时，这么久没有收到任何数据就放弃。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// 一直有数据在到时，一个请求最多等多久。
const REPLY_LIMIT: Duration = Duration::from_secs(60);

/// 手机端操作失败的原因。
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// 建立或使用通道时出错。
    #[error(transparent)]
    Channel(#[from] ChannelError),
    /// 等待应答超时。
    #[error("等待 Mac 应答超时")]
    Timeout,
    /// 连接已经断开。
    #[error("与 Mac 的连接已断开")]
    Closed,
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>>;

fn lock(waiting: &Waiting) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Response>>> {
    waiting
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 每收到一帧就记到 `heard` 的承载。能在一帧收齐之前就记的承载自己还会多记几次。
struct Listening<K> {
    inner: K,
    heard: Heard,
}

impl<K: Carrier> Carrier for Listening<K> {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        self.inner.send(frame).await
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        let frame = self.inner.recv().await?;
        self.heard.mark();
        Ok(frame)
    }
}

/// 与一台已配对 Mac 的一次连接。丢弃后连接关闭。
pub struct PhoneClient {
    tx: ChannelSender,
    waiting: Waiting,
    /// 最近一次收到数据的时刻。
    heard: Heard,
    next_id: AtomicU64,
    snapshots: watch::Receiver<Option<Arc<Snapshot>>>,
    endpoints: watch::Receiver<Vec<String>>,
    closed: watch::Receiver<bool>,
    reader: JoinHandle<()>,
    /// 麦克风的有序发送通道，和把它发出去的任务。
    lane: Arc<Lane>,
    sender: JoinHandle<()>,
    mic_events: broadcast::Sender<Event>,
}

impl PhoneClient {
    /// 首次配对：用配对信息里的令牌向 Mac 登记本设备。
    ///
    /// # 错误
    /// Mac 的身份与配对信息不符返回 `ChannelError::RemoteKeyMismatch`；令牌无效或过期返回 `ChannelError::Rejected`。
    pub async fn pair<K: Carrier>(
        carrier: K,
        identity: &Identity,
        payload: &PairingPayload,
        device_name: &str,
    ) -> Result<Self, ClientError> {
        let auth = Auth::Pair {
            token: payload.token,
            device_name: device_name.to_owned(),
        };
        Self::start(carrier, identity, payload.mac_public_key, auth).await
    }

    /// 已配对设备再次连接。
    ///
    /// # 错误
    /// 配对已被 Mac 撤销时返回 `ChannelError::Rejected`。
    pub async fn resume<K: Carrier>(
        carrier: K,
        identity: &Identity,
        mac_public_key: [u8; 32],
    ) -> Result<Self, ClientError> {
        Self::start(carrier, identity, mac_public_key, Auth::Resume).await
    }

    async fn start<K: Carrier>(
        mut carrier: K,
        identity: &Identity,
        mac_public_key: [u8; 32],
        auth: Auth,
    ) -> Result<Self, ClientError> {
        let heard = Heard::now();
        carrier.report_to(heard.clone());
        let carrier = Listening {
            inner: carrier,
            heard: heard.clone(),
        };
        let connecting = SecureChannel::connect(carrier, identity, mac_public_key, auth);
        let channel = rt::timeout(HANDSHAKE_TIMEOUT, connecting)
            .await
            .map_err(|_| ClientError::Timeout)??;
        let (tx, mut rx) = channel.split();
        let waiting: Waiting = Arc::default();
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (endpoints_tx, endpoints) = watch::channel(Vec::new());
        let (closed_tx, closed) = watch::channel(false);
        let mic_events = broadcast::channel(64).0;
        let reader_mic_events = mic_events.clone();
        let lane = Arc::new(Lane::default());
        let sender = rt::spawn({
            let (lane, tx) = (lane.clone(), tx.clone());
            async move { while tx.send(lane.next().await).await.is_ok() {} }
        });
        let reader_waiting = waiting.clone();
        let reader = rt::spawn(async move {
            while let Ok(bytes) = rx.recv().await {
                // 解不出来的帧来自更新的版本，忽略即可。
                let Ok(frame) = decode::<ServerFrame>(&bytes) else {
                    continue;
                };
                match frame {
                    ServerFrame::Response { id, response } => {
                        if let Response::Snapshot(snapshot) = &response {
                            snapshot_tx.send_replace(Some(Arc::new(snapshot.clone())));
                        }
                        if let Some(reply) = lock(&reader_waiting).remove(&id) {
                            let _ = reply.send(response);
                        }
                    }
                    ServerFrame::Event {
                        event: Event::Snapshot(snapshot),
                    } => {
                        snapshot_tx.send_replace(Some(Arc::new(snapshot)));
                    }
                    ServerFrame::Event {
                        event: Event::Endpoints { lan },
                    } => {
                        endpoints_tx.send_replace(lan);
                    }
                    // Mac 主动结束连接：不再等后续的帧。
                    ServerFrame::Event {
                        event: Event::Closing,
                    } => break,
                    ServerFrame::Event {
                        event: event @ (Event::MicEnded { .. } | Event::MicState { .. }),
                    } => {
                        // 没有人在听时发不出去，不要紧。
                        let _ = reader_mic_events.send(event);
                    }
                    ServerFrame::Event {
                        event: Event::Unknown,
                    } => {}
                }
            }
            // 丢弃等待中的应答端，正在等待的请求立即得到“已断开”。
            lock(&reader_waiting).clear();
            closed_tx.send_replace(true);
        });
        Ok(Self {
            tx,
            waiting,
            heard,
            next_id: AtomicU64::new(1),
            snapshots,
            endpoints,
            closed,
            reader,
            lane,
            sender,
            mic_events,
        })
    }

    /// 排进一帧音频，立即返回。可以在采集线程里调用。网络卡住时最多攒 0.5 秒，再多就丢最旧的。
    pub fn send_audio(&self, sequence: u32, samples: &[i16; AUDIO_FRAME_SAMPLES]) {
        self.lane.push_frame(encode_audio(sequence, samples));
    }

    /// 丢掉还没发出的音频帧。取消说话时用。
    pub fn drop_queued_audio(&self) {
        self.lane.drop_frames();
    }

    /// 把一个麦克风的请求排进有序通道，返回等应答的一端。
    ///
    /// 排队在调用时就完成了，不用等返回值被执行：先后两次调用的请求一定按调用的先后发出，
    /// 也不会越过此前排进去的音频帧。应答的错误与 [`PhoneClient::request_in_order`] 相同。
    pub fn submit_in_order(
        &self,
        request: Request,
    ) -> impl Future<Output = Result<Response, ClientError>> + Send + 'static {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply_tx, reply_rx) = oneshot::channel();
        let closed = *self.closed.borrow();
        if !closed {
            lock(&self.waiting).insert(id, reply_tx);
            self.lane
                .push_request(encode(&ClientFrame::Request { id, request }));
        }
        let waiting = self.waiting.clone();
        async move {
            if closed {
                return Err(ClientError::Closed);
            }
            match rt::timeout(REQUEST_TIMEOUT, reply_rx).await {
                Ok(Ok(response)) => Ok(response),
                Ok(Err(_)) => Err(ClientError::Closed),
                Err(_) => {
                    lock(&waiting).remove(&id);
                    Err(ClientError::Timeout)
                }
            }
        }
    }

    /// 发出一个麦克风的请求并等待应答。它与音频帧排在同一条队里，不会越过前面已经排进去的帧。
    ///
    /// # 错误
    /// 从排进队列算起 10 秒内没有应答返回 [`ClientError::Timeout`]；连接断开返回 [`ClientError::Closed`]。
    pub async fn request_in_order(&self, request: Request) -> Result<Response, ClientError> {
        self.submit_in_order(request).await
    }

    /// 订阅与麦克风有关的事件：失去麦克风，以及持续收音时 Mac 一侧的状态。
    pub fn mic_events(&self) -> broadcast::Receiver<Event> {
        self.mic_events.subscribe()
    }

    /// 最新的会话快照。连接后收到第一份快照前为空。
    pub fn snapshots(&self) -> watch::Receiver<Option<Arc<Snapshot>>> {
        self.snapshots.clone()
    }

    /// Mac 告知的局域网地址。连接后收到之前为空。
    pub fn endpoints(&self) -> watch::Receiver<Vec<String>> {
        self.endpoints.clone()
    }

    /// 发出一个请求并等待应答。Mac 返回的业务错误在 `Response::Error` 里，不算调用失败。
    ///
    /// # 错误
    /// 没有应答，并且 10 秒没有收到任何数据，或总共等了 60 秒，返回 [`ClientError::Timeout`]；
    /// 连接断开返回 [`ClientError::Closed`]。
    pub async fn request(&self, request: Request) -> Result<Response, ClientError> {
        self.request_within(request, REQUEST_TIMEOUT).await
    }

    /// 与 [`PhoneClient::request`] 相同，只是连续 `quiet` 没有收到任何数据就放弃。
    async fn request_within(
        &self,
        request: Request,
        quiet: Duration,
    ) -> Result<Response, ClientError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply_tx, reply_rx) = oneshot::channel();
        lock(&self.waiting).insert(id, reply_tx);
        let sent = Instant::now();
        let exchange = async {
            self.tx
                .send(encode(&ClientFrame::Request { id, request }))
                .await
                .map_err(|_| ClientError::Closed)?;
            reply_rx.await.map_err(|_| ClientError::Closed)
        };
        let silence = async {
            loop {
                let limit = (self.heard.at().max(sent) + quiet).min(sent + REPLY_LIMIT);
                if limit <= Instant::now() {
                    return;
                }
                rt::sleep_until(limit).await;
            }
        };
        let result = tokio::select! {
            result = exchange => result,
            () = silence => Err(ClientError::Timeout),
        };
        if result.is_err() {
            lock(&self.waiting).remove(&id);
        }
        result
    }

    /// 等到连接断开才返回，供上层决定何时重连。
    pub async fn closed(&self) {
        let mut closed = self.closed.clone();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// 快照里正在等待用户确认的会话，按显示顺序。角标数量等于它的长度。
    pub fn pending(snapshot: &Snapshot) -> Vec<&Session> {
        snapshot
            .workspaces
            .iter()
            .flat_map(|workspace| &workspace.sessions)
            .filter(|session| session.state == SessionState::WaitingForUser)
            .collect()
    }
}

impl Drop for PhoneClient {
    fn drop(&mut self) {
        self.reader.abort();
        self.sender.abort();
    }
}

#[cfg(test)]
mod tests {
    use ch_channel::memory_pair;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn handshake_times_out_when_mac_is_silent() {
        let (carrier, _silent_mac) = memory_pair();
        let identity = Identity::generate().unwrap();

        let result = tokio::time::timeout(
            Duration::from_secs(60),
            PhoneClient::resume(carrier, &identity, [1u8; 32]),
        )
        .await
        .expect("连接应在超时后自行返回");

        assert!(matches!(result, Err(ClientError::Timeout)));
    }
}
