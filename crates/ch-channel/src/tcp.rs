//! 局域网直连用的 TCP 承载：每帧前面是 4 字节的大端长度。

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::carrier::{Carrier, CarrierError, Heard};

/// 单帧上限，与中继一致。一个加密帧加帧头约 6 万字节。
const MAX_FRAME_BYTES: usize = 70_000;

/// 一条 TCP 连接上的承载。
pub struct TcpCarrier {
    reader: OwnedReadHalf,
    writer: OwnedWriteHalf,
    // 已经到达、还没凑成一帧的字节。放在结构里，接收被取消时不会丢。
    buffer: Vec<u8>,
    heard: Option<Heard>,
}

impl TcpCarrier {
    /// 用一条已经建立的连接创建。
    pub fn new(stream: TcpStream) -> Self {
        // 帧都很小，攒着不发只会增加延迟。设置失败不影响正确性。
        let _ = stream.set_nodelay(true);
        let (reader, writer) = stream.into_split();
        Self {
            reader,
            writer,
            buffer: Vec::new(),
            heard: None,
        }
    }

    /// 连接一个形如 `192.168.1.20:51234` 的地址，`limit` 之内连不上就放弃。
    ///
    /// # 错误
    /// 地址不合法、连不上或超时都返回 [`CarrierError::Other`]，说明里不含地址。
    pub async fn connect(address: &str, limit: Duration) -> Result<Self, CarrierError> {
        let failed = || CarrierError::Other("局域网连接失败".to_owned());
        let address: std::net::SocketAddr = address.parse().map_err(|_| failed())?;
        let stream = tokio::time::timeout(limit, TcpStream::connect(address))
            .await
            .map_err(|_| failed())?
            .map_err(|_| failed())?;
        Ok(Self::new(stream))
    }
}

impl Carrier for TcpCarrier {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        if frame.len() > MAX_FRAME_BYTES {
            return Err(CarrierError::Other("帧过大".to_owned()));
        }
        // 长度和内容一次写出，不会只发出一半帧头。
        let mut bytes = Vec::with_capacity(4 + frame.len());
        bytes.extend_from_slice(&(frame.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&frame);
        self.writer
            .write_all(&bytes)
            .await
            .map_err(|_| CarrierError::Closed)
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        loop {
            if let Some(header) = self.buffer.first_chunk::<4>() {
                let length = u32::from_be_bytes(*header) as usize;
                if length > MAX_FRAME_BYTES {
                    return Err(CarrierError::Other("帧过大".to_owned()));
                }
                if self.buffer.len() >= 4 + length {
                    let frame = self.buffer[4..4 + length].to_vec();
                    self.buffer.drain(..4 + length);
                    return Ok(frame);
                }
            }
            // 单次读取可以安全取消：被取消时要么什么都没读，要么读到的已经进了缓冲。
            let read = self
                .reader
                .read_buf(&mut self.buffer)
                .await
                .map_err(|_| CarrierError::Closed)?;
            if read == 0 {
                return Err(CarrierError::Closed);
            }
            if let Some(heard) = &self.heard {
                heard.mark();
            }
        }
    }

    fn report_to(&mut self, heard: Heard) {
        self.heard = Some(heard);
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    async fn pair() -> (TcpCarrier, TcpCarrier) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (dialed, accepted) = tokio::join!(
            TcpCarrier::connect(&address, Duration::from_secs(2)),
            listener.accept()
        );
        (dialed.unwrap(), TcpCarrier::new(accepted.unwrap().0))
    }

    #[tokio::test]
    async fn frames_arrive_whole_and_in_order_both_ways() {
        let (mut phone, mut mac) = pair().await;
        let big = vec![7u8; 60_000];

        phone.send(b"hello".to_vec()).await.unwrap();
        phone.send(Vec::new()).await.unwrap();
        phone.send(big.clone()).await.unwrap();
        mac.send("回应".as_bytes().to_vec()).await.unwrap();

        assert_eq!(mac.recv().await.unwrap(), b"hello");
        assert_eq!(mac.recv().await.unwrap(), b"");
        assert_eq!(mac.recv().await.unwrap(), big);
        assert_eq!(phone.recv().await.unwrap(), "回应".as_bytes());
    }

    #[tokio::test]
    async fn an_interrupted_receive_does_not_lose_what_already_arrived() {
        let (mut phone, mut mac) = pair().await;
        // 先只到一半：长度说有 5 个字节，实际只来了 2 个。
        phone
            .writer
            .write_all(&[0, 0, 0, 5, b'h', b'e'])
            .await
            .unwrap();
        let interrupted = tokio::time::timeout(Duration::from_millis(50), mac.recv()).await;
        assert!(interrupted.is_err(), "半帧不应该被当成一帧");

        phone.writer.write_all(b"llo").await.unwrap();

        assert_eq!(mac.recv().await.unwrap(), b"hello");
    }

    #[tokio::test]
    async fn half_a_frame_counts_as_having_heard_from_the_other_side() {
        let (mut phone, mut mac) = pair().await;
        let heard = Heard::now();
        mac.report_to(heard.clone());
        let before = heard.at();
        phone
            .writer
            .write_all(&[0, 0, 0, 5, b'h', b'e'])
            .await
            .unwrap();

        let unfinished = tokio::time::timeout(Duration::from_millis(50), mac.recv()).await;

        assert!(unfinished.is_err());
        assert!(heard.at() > before);
    }

    #[tokio::test]
    async fn oversized_frames_are_refused_on_both_sides() {
        let (mut phone, mut mac) = pair().await;

        assert!(phone.send(vec![0u8; MAX_FRAME_BYTES + 1]).await.is_err());
        // 对端声称要发一个超大的帧：直接断开，不去分配内存。
        phone
            .writer
            .write_all(&(MAX_FRAME_BYTES as u32 + 1).to_be_bytes())
            .await
            .unwrap();
        assert!(mac.recv().await.is_err());
    }

    #[tokio::test]
    async fn closing_one_side_ends_the_other() {
        let (phone, mut mac) = pair().await;

        drop(phone);

        assert_eq!(mac.recv().await.unwrap_err(), CarrierError::Closed);
    }

    #[tokio::test]
    async fn nothing_listening_gives_up_quickly() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        drop(listener);

        assert!(
            TcpCarrier::connect(&address, Duration::from_secs(2))
                .await
                .is_err()
        );
        assert!(
            TcpCarrier::connect("不是地址", Duration::from_secs(2))
                .await
                .is_err()
        );
    }
}
