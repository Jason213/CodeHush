//! 网页版用的 WebSocket 承载，Mac 一侧：每个二进制信息就是一帧。

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::carrier::{Carrier, CarrierError};

/// 一条已经完成握手的 WebSocket 连接上的承载。
pub struct WsCarrier<S> {
    socket: WebSocketStream<S>,
}

impl<S> WsCarrier<S> {
    /// 用一条已经完成 WebSocket 握手的连接创建。
    pub fn new(socket: WebSocketStream<S>) -> Self {
        Self { socket }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Carrier for WsCarrier<S> {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        self.socket
            .send(Message::binary(frame))
            .await
            .map_err(|_| CarrierError::Closed)
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        loop {
            // 取下一条信息可以安全取消：没收齐的部分留在连接里。
            match self.socket.next().await {
                Some(Ok(Message::Binary(frame))) => return Ok(frame.into()),
                // 控制帧由库自己应答；网页不发文字信息，发了也不认。
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Text(_))) => {}
                _ => return Err(CarrierError::Closed),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio_tungstenite::tungstenite::protocol::Role;

    use super::*;

    async fn pair() -> (
        WsCarrier<tokio::io::DuplexStream>,
        WebSocketStream<tokio::io::DuplexStream>,
    ) {
        let (mac, page) = tokio::io::duplex(1 << 20);
        (
            WsCarrier::new(WebSocketStream::from_raw_socket(mac, Role::Server, None).await),
            WebSocketStream::from_raw_socket(page, Role::Client, None).await,
        )
    }

    #[tokio::test]
    async fn frames_pass_both_ways_and_control_messages_are_skipped() {
        let (mut mac, mut page) = pair().await;

        page.send(Message::Ping(vec![1].into())).await.unwrap();
        page.send(Message::binary(vec![7; 60_000])).await.unwrap();
        assert_eq!(mac.recv().await.unwrap(), vec![7; 60_000]);

        mac.send(vec![1, 2, 3]).await.unwrap();
        loop {
            match page.next().await.unwrap().unwrap() {
                Message::Binary(frame) => {
                    assert_eq!(&frame[..], [1, 2, 3]);
                    break;
                }
                other => assert!(other.is_pong(), "{other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_closed_page_closes_the_carrier() {
        let (mut mac, mut page) = pair().await;

        page.close(None).await.unwrap();

        assert_eq!(mac.recv().await, Err(CarrierError::Closed));
    }
}
