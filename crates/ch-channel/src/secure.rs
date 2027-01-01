use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::carrier::{Carrier, CarrierError};
use crate::identity::{DeviceId, Identity};

/// 握手使用的 Noise 参数，两端必须一致。
const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
/// 握手前言，把握手绑定到本协议和版本。
const PROLOGUE: &[u8] = b"codehush-next/1";
/// 应用层信息的单条上限。
pub const MAX_MESSAGE_BYTES: usize = 1_048_576;
/// 每个加密帧携带的最大明文，留出标志字节和认证标签后不超过 Noise 的 65535 字节上限。
const CHUNK_BYTES: usize = 60_000;
const TAG_BYTES: usize = 16;
const NOISE_MAX: usize = 65_535;

/// 通道层的错误。
#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    /// 承载层出错或连接关闭。
    #[error(transparent)]
    Carrier(#[from] CarrierError),
    /// 握手失败。
    #[error("握手失败：{0}")]
    Handshake(String),
    /// 对端出示的身份公钥与预期不符，可能被冒充。
    #[error("对端身份与配对时不符")]
    RemoteKeyMismatch,
    /// 对端拒绝了本次连接：未配对、已撤销或令牌无效。
    #[error("对端拒绝了连接")]
    Rejected,
    /// 信息超过 1 MiB 上限。
    #[error("信息超过大小上限")]
    TooLarge,
    /// 解密或校验失败，通道不能继续使用。
    #[error("解密失败")]
    Decrypt,
}

/// 发起方在握手里出示的凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Auth {
    /// 首次配对：出示二维码里的一次性令牌。
    #[serde(rename_all = "camelCase")]
    Pair {
        /// 一次性配对令牌。
        #[serde(with = "crate::b64")]
        token: [u8; 16],
        /// 本设备的显示名称。
        device_name: String,
    },
    /// 已配对设备再次连接，凭身份公钥认证。
    Resume,
}

/// 握手第三条信息里加密携带的内容。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hello {
    device_id: DeviceId,
    auth: Auth,
}

/// 接受方在握手中得知的发起方信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerHello {
    /// 发起方自报的设备标识。
    pub device_id: DeviceId,
    /// 发起方的身份公钥，已由握手证明对方持有对应私钥。
    pub public_key: [u8; 32],
    /// 发起方出示的凭据。
    pub auth: Auth,
}

/// 接受方对一次握手的决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthDecision {
    /// 接受。
    Accept,
    /// 拒绝。
    Reject,
}

pub(crate) fn noise_params() -> Result<snow::params::NoiseParams, ChannelError> {
    NOISE_PATTERN
        .parse()
        .map_err(|_| ChannelError::Handshake("Noise 参数无效".to_owned()))
}

fn noise(error: snow::Error) -> ChannelError {
    ChannelError::Handshake(error.to_string())
}

/// 端到端加密的信息通道。握手完成后才存在。
pub struct SecureChannel<C: Carrier> {
    carrier: C,
    transport: snow::TransportState,
    // 尚未收齐的分块。放在结构里而不是局部变量里，接收被取消时不会丢数据。
    partial: Vec<u8>,
}

impl<C: Carrier> SecureChannel<C> {
    /// 作为发起方建立通道。
    ///
    /// `expected_remote` 是配对时得到的对端身份公钥；对端出示的公钥不符时立即中止，
    /// 不会把本方的身份和凭据发给对方。
    ///
    /// # 错误
    /// 身份不符返回 [`ChannelError::RemoteKeyMismatch`]；被对端拒绝返回 [`ChannelError::Rejected`]。
    pub async fn connect(
        mut carrier: C,
        identity: &Identity,
        expected_remote: [u8; 32],
        auth: Auth,
    ) -> Result<Self, ChannelError> {
        let mut handshake = snow::Builder::new(noise_params()?)
            .local_private_key(identity.private_key())
            .map_err(noise)?
            .prologue(PROLOGUE)
            .map_err(noise)?
            .build_initiator()
            .map_err(noise)?;
        let mut buffer = vec![0u8; NOISE_MAX];
        let mut payload = vec![0u8; NOISE_MAX];

        let written = handshake.write_message(&[], &mut buffer).map_err(noise)?;
        carrier.send(buffer[..written].to_vec()).await?;

        let frame = carrier.recv().await?;
        handshake
            .read_message(&frame, &mut payload)
            .map_err(noise)?;
        if handshake.get_remote_static() != Some(&expected_remote[..]) {
            return Err(ChannelError::RemoteKeyMismatch);
        }

        let hello = serde_json::to_vec(&Hello {
            device_id: identity.device_id,
            auth,
        })
        .map_err(|error| ChannelError::Handshake(error.to_string()))?;
        let written = handshake
            .write_message(&hello, &mut buffer)
            .map_err(noise)?;
        carrier.send(buffer[..written].to_vec()).await?;

        let transport = handshake.into_transport_mode().map_err(noise)?;
        let mut channel = Self {
            carrier,
            transport,
            partial: Vec::new(),
        };
        match channel.recv().await?.as_slice() {
            [1] => Ok(channel),
            _ => Err(ChannelError::Rejected),
        }
    }

    /// 作为接受方建立通道。
    ///
    /// `verify` 在得知发起方的标识、公钥和凭据后被调用一次，由它决定是否接受。
    ///
    /// # 错误
    /// `verify` 拒绝时返回 [`ChannelError::Rejected`]，发起方也会得到同样的结果。
    pub async fn accept(
        mut carrier: C,
        identity: &Identity,
        verify: impl FnOnce(&PeerHello) -> AuthDecision + Send,
    ) -> Result<(Self, PeerHello), ChannelError> {
        let mut handshake = snow::Builder::new(noise_params()?)
            .local_private_key(identity.private_key())
            .map_err(noise)?
            .prologue(PROLOGUE)
            .map_err(noise)?
            .build_responder()
            .map_err(noise)?;
        let mut buffer = vec![0u8; NOISE_MAX];
        let mut payload = vec![0u8; NOISE_MAX];

        let frame = carrier.recv().await?;
        handshake
            .read_message(&frame, &mut payload)
            .map_err(noise)?;

        let written = handshake.write_message(&[], &mut buffer).map_err(noise)?;
        carrier.send(buffer[..written].to_vec()).await?;

        let frame = carrier.recv().await?;
        let read = handshake
            .read_message(&frame, &mut payload)
            .map_err(noise)?;
        let hello: Hello = serde_json::from_slice(&payload[..read])
            .map_err(|error| ChannelError::Handshake(error.to_string()))?;
        let public_key: [u8; 32] = handshake
            .get_remote_static()
            .and_then(|key| key.try_into().ok())
            .ok_or_else(|| ChannelError::Handshake("缺少对端公钥".to_owned()))?;
        let peer = PeerHello {
            device_id: hello.device_id,
            public_key,
            auth: hello.auth,
        };

        let decision = verify(&peer);
        let transport = handshake.into_transport_mode().map_err(noise)?;
        let mut channel = Self {
            carrier,
            transport,
            partial: Vec::new(),
        };
        match decision {
            AuthDecision::Accept => {
                channel.send(&[1]).await?;
                Ok((channel, peer))
            }
            AuthDecision::Reject => {
                // 尽力告知对方；对方已经断开也不影响结论。
                let _ = channel.send(&[0]).await;
                Err(ChannelError::Rejected)
            }
        }
    }

    /// 发送一条信息。超过 60000 字节的内容会分成多个加密帧。
    ///
    /// # 错误
    /// 超过 1 MiB 返回 [`ChannelError::TooLarge`]，此时什么都没有发出，通道仍可使用。
    pub async fn send(&mut self, message: &[u8]) -> Result<(), ChannelError> {
        if message.len() > MAX_MESSAGE_BYTES {
            return Err(ChannelError::TooLarge);
        }
        if message.is_empty() {
            return self.send_chunk(&[], true).await;
        }
        let mut chunks = message.chunks(CHUNK_BYTES).peekable();
        while let Some(chunk) = chunks.next() {
            self.send_chunk(chunk, chunks.peek().is_none()).await?;
        }
        Ok(())
    }

    async fn send_chunk(&mut self, chunk: &[u8], last: bool) -> Result<(), ChannelError> {
        let mut plain = Vec::with_capacity(chunk.len() + 1);
        plain.push(u8::from(last));
        plain.extend_from_slice(chunk);
        let mut frame = vec![0u8; plain.len() + TAG_BYTES];
        let written = self
            .transport
            .write_message(&plain, &mut frame)
            .map_err(noise)?;
        frame.truncate(written);
        Ok(self.carrier.send(frame).await?)
    }

    /// 接收一条完整的信息。可以安全取消。
    ///
    /// # 错误
    /// 帧被篡改或乱序返回 [`ChannelError::Decrypt`]，之后通道不能继续使用。
    pub async fn recv(&mut self) -> Result<Vec<u8>, ChannelError> {
        loop {
            let frame = self.carrier.recv().await?;
            if let Some(message) = self.accept_frame(&frame)? {
                return Ok(message);
            }
        }
    }

    /// 解密一帧并拼接分块。收齐一条信息时返回它。
    fn accept_frame(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>, ChannelError> {
        let mut plain = vec![0u8; frame.len()];
        let read = self
            .transport
            .read_message(frame, &mut plain)
            .map_err(|_| ChannelError::Decrypt)?;
        let Some((&flag, chunk)) = plain[..read].split_first() else {
            return Err(ChannelError::Decrypt);
        };
        if self.partial.len() + chunk.len() > MAX_MESSAGE_BYTES {
            self.partial.clear();
            return Err(ChannelError::TooLarge);
        }
        self.partial.extend_from_slice(chunk);
        Ok((flag == 1).then(|| std::mem::take(&mut self.partial)))
    }

    /// 拆成可以分别交给不同任务的发送端和接收端。
    ///
    /// 内部起一个任务独占通道。发送端全部被丢弃后通道关闭。原生平台上必须在 tokio 运行时里调用。
    pub fn split(self) -> (ChannelSender, ChannelReceiver) {
        let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(32);
        let (in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>, ChannelError>>(32);
        let mut channel = self;
        crate::rt::spawn(async move {
            loop {
                tokio::select! {
                    outgoing = out_rx.recv() => {
                        let Some(message) = outgoing else { break };
                        if let Err(error) = channel.send(&message).await {
                            let _ = in_tx.send(Err(error)).await;
                            break;
                        }
                    }
                    frame = channel.carrier.recv() => {
                        let result = match frame {
                            Ok(frame) => channel.accept_frame(&frame),
                            Err(error) => Err(error.into()),
                        };
                        match result {
                            Ok(Some(message)) => {
                                if in_tx.send(Ok(message)).await.is_err() {
                                    break;
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                let _ = in_tx.send(Err(error)).await;
                                break;
                            }
                        }
                    }
                }
            }
        });
        (ChannelSender { tx: out_tx }, ChannelReceiver { rx: in_rx })
    }
}

/// 通道的发送端，可以克隆。
#[derive(Clone)]
pub struct ChannelSender {
    tx: mpsc::Sender<Vec<u8>>,
}

impl ChannelSender {
    /// 发送一条信息。
    ///
    /// # 错误
    /// 超过 1 MiB 返回 [`ChannelError::TooLarge`]；通道已关闭返回承载层的关闭错误。
    pub async fn send(&self, message: Vec<u8>) -> Result<(), ChannelError> {
        if message.len() > MAX_MESSAGE_BYTES {
            return Err(ChannelError::TooLarge);
        }
        self.tx
            .send(message)
            .await
            .map_err(|_| ChannelError::Carrier(CarrierError::Closed))
    }
}

/// 通道的接收端。
pub struct ChannelReceiver {
    rx: mpsc::Receiver<Result<Vec<u8>, ChannelError>>,
}

impl ChannelReceiver {
    /// 接收下一条信息。通道关闭后一直返回关闭错误。
    pub async fn recv(&mut self) -> Result<Vec<u8>, ChannelError> {
        self.rx
            .recv()
            .await
            .unwrap_or(Err(ChannelError::Carrier(CarrierError::Closed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::carrier::{MemoryCarrier, memory_pair};

    type Channel = SecureChannel<MemoryCarrier>;

    async fn establish(auth: Auth) -> (Channel, Channel, PeerHello, Identity) {
        let phone = Identity::generate().unwrap();
        let mac = Identity::generate().unwrap();
        let (a, b) = memory_pair();
        let (phone_side, mac_side) = tokio::join!(
            SecureChannel::connect(a, &phone, mac.public_key, auth),
            SecureChannel::accept(b, &mac, |_| AuthDecision::Accept),
        );
        let (mac_channel, hello) = mac_side.unwrap();
        (phone_side.unwrap(), mac_channel, hello, phone)
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[tokio::test]
    async fn handshake_then_messages_flow_both_ways() {
        let (mut phone, mut mac, _, _) = establish(Auth::Resume).await;

        phone.send("你好".as_bytes()).await.unwrap();
        assert_eq!(mac.recv().await.unwrap(), "你好".as_bytes());

        mac.send(b"").await.unwrap();
        mac.send(b"pong").await.unwrap();
        assert_eq!(phone.recv().await.unwrap(), b"");
        assert_eq!(phone.recv().await.unwrap(), b"pong");
    }

    #[tokio::test]
    async fn verifier_sees_device_key_and_credentials() {
        let auth = Auth::Pair {
            token: [5u8; 16],
            device_name: "黄小五的 iPhone".to_owned(),
        };

        let (_, _, hello, phone) = establish(auth.clone()).await;

        assert_eq!(hello.device_id, phone.device_id);
        assert_eq!(hello.public_key, phone.public_key);
        assert_eq!(hello.auth, auth);
    }

    #[tokio::test]
    async fn connect_fails_when_remote_key_differs() {
        let phone = Identity::generate().unwrap();
        let mac = Identity::generate().unwrap();
        let impostor = Identity::generate().unwrap();
        let (a, b) = memory_pair();

        let (phone_side, impostor_side) = tokio::join!(
            SecureChannel::connect(a, &phone, mac.public_key, Auth::Resume),
            SecureChannel::accept(b, &impostor, |_| AuthDecision::Accept),
        );

        assert!(matches!(phone_side, Err(ChannelError::RemoteKeyMismatch)));
        // 发起方在出示身份前就已中止，冒充者拿不到任何凭据。
        assert!(impostor_side.is_err());
    }

    #[tokio::test]
    async fn accept_rejects_unknown_device() {
        let phone = Identity::generate().unwrap();
        let mac = Identity::generate().unwrap();
        let (a, b) = memory_pair();

        let (phone_side, mac_side) = tokio::join!(
            SecureChannel::connect(a, &phone, mac.public_key, Auth::Resume),
            SecureChannel::accept(b, &mac, |_| AuthDecision::Reject),
        );

        assert!(matches!(phone_side, Err(ChannelError::Rejected)));
        assert!(matches!(mac_side, Err(ChannelError::Rejected)));
    }

    #[tokio::test]
    async fn large_message_is_chunked_and_intact() {
        let (mut phone, mut mac, _, _) = establish(Auth::Resume).await;
        let big = pattern(300_000);

        let (sent, received) = tokio::join!(mac.send(&big), phone.recv());

        sent.unwrap();
        assert_eq!(received.unwrap(), big);
    }

    #[tokio::test]
    async fn message_of_exactly_1_mib_is_accepted() {
        let (mut phone, mut mac, _, _) = establish(Auth::Resume).await;
        let big = pattern(MAX_MESSAGE_BYTES);

        let (sent, received) = tokio::join!(mac.send(&big), phone.recv());

        sent.unwrap();
        assert_eq!(received.unwrap().len(), MAX_MESSAGE_BYTES);
    }

    #[tokio::test]
    async fn message_over_1_mib_is_too_large_and_channel_survives() {
        let (mut phone, mut mac, _, _) = establish(Auth::Resume).await;

        let error = mac
            .send(&vec![0u8; MAX_MESSAGE_BYTES + 1])
            .await
            .unwrap_err();

        assert!(matches!(error, ChannelError::TooLarge));
        mac.send(b"still alive").await.unwrap();
        assert_eq!(phone.recv().await.unwrap(), b"still alive");
    }

    /// 从第 `corrupt_from` 帧起翻转最后一位的承载。
    struct Tamper {
        inner: MemoryCarrier,
        sent: usize,
        corrupt_from: usize,
    }

    impl Carrier for Tamper {
        async fn send(&mut self, mut frame: Vec<u8>) -> Result<(), CarrierError> {
            if self.sent >= self.corrupt_from
                && let Some(last) = frame.last_mut()
            {
                *last ^= 0x01;
            }
            self.sent += 1;
            self.inner.send(frame).await
        }

        async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
            self.inner.recv().await
        }
    }

    #[tokio::test]
    async fn tampered_frame_fails_decrypt() {
        let phone = Identity::generate().unwrap();
        let mac = Identity::generate().unwrap();
        let (a, b) = memory_pair();
        // 发起方的握手占前两帧，从第三帧(第一条业务信息)开始篡改。
        let tampering = Tamper {
            inner: a,
            sent: 0,
            corrupt_from: 2,
        };
        let (phone_side, mac_side) = tokio::join!(
            SecureChannel::connect(tampering, &phone, mac.public_key, Auth::Resume),
            SecureChannel::accept(b, &mac, |_| AuthDecision::Accept),
        );
        let mut phone_channel = phone_side.unwrap();
        let (mut mac_channel, _) = mac_side.unwrap();

        phone_channel.send(b"secret").await.unwrap();

        assert!(matches!(
            mac_channel.recv().await,
            Err(ChannelError::Decrypt)
        ));
    }

    #[tokio::test]
    async fn split_halves_carry_messages_concurrently() {
        let (phone, mac, _, _) = establish(Auth::Resume).await;
        let (phone_tx, mut phone_rx) = phone.split();
        let (mac_tx, mut mac_rx) = mac.split();

        phone_tx.send(b"from phone".to_vec()).await.unwrap();
        mac_tx.send(pattern(150_000)).await.unwrap();

        assert_eq!(mac_rx.recv().await.unwrap(), b"from phone");
        assert_eq!(phone_rx.recv().await.unwrap(), pattern(150_000));
    }

    #[tokio::test]
    async fn dropping_one_side_closes_the_other() {
        let (phone, mac, _, _) = establish(Auth::Resume).await;
        let (_phone_tx, mut phone_rx) = phone.split();
        drop(mac);

        let error = phone_rx.recv().await.unwrap_err();

        assert!(matches!(error, ChannelError::Carrier(CarrierError::Closed)));
    }

    #[tokio::test]
    async fn sender_rejects_oversized_message() {
        let (phone, _mac, _, _) = establish(Auth::Resume).await;
        let (phone_tx, _phone_rx) = phone.split();

        let error = phone_tx
            .send(vec![0u8; MAX_MESSAGE_BYTES + 1])
            .await
            .unwrap_err();

        assert!(matches!(error, ChannelError::TooLarge));
    }
}
