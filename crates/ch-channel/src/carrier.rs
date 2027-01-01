use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc;

use crate::rt::Instant;

/// 承载层的错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CarrierError {
    /// 连接已关闭。
    #[error("连接已关闭")]
    Closed,
    /// 经中继转发时对端不在线。
    #[error("对端不在线")]
    PeerOffline,
    /// 其他错误，只带不含地址的简短说明。
    #[error("承载出错：{0}")]
    Other(String),
}

/// 按帧收发字节的承载。帧必须按发送顺序、完整地到达对端。
pub trait Carrier: Send + 'static {
    /// 发送一帧。
    fn send(&mut self, frame: Vec<u8>) -> impl Future<Output = Result<(), CarrierError>> + Send;

    /// 接收一帧。
    ///
    /// 实现必须可以安全取消：返回的 future 被丢弃时不能丢失已经到达的帧。
    fn recv(&mut self) -> impl Future<Output = Result<Vec<u8>, CarrierError>> + Send;

    /// 之后每收到一些数据就记到 `heard`，还没凑成一帧的也算。
    ///
    /// 默认不记：没有“收到半帧”这回事的承载不用实现，使用者按整帧记就够了。
    fn report_to(&mut self, heard: Heard) {
        let _ = heard;
    }
}

/// 最近一次收到数据的时刻，复制出来的几份记的是同一处。慢的链路上据此分清“还在传”和“断了”。
#[derive(Debug, Clone)]
pub struct Heard(Arc<Mutex<Instant>>);

impl Heard {
    /// 从现在算起。
    pub fn now() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    /// 记下此刻收到了数据。
    pub fn mark(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    /// 最近一次收到数据的时刻。
    pub fn at(&self) -> Instant {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 进程内的承载，测试和同进程联调用。
pub struct MemoryCarrier {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
}

/// 创建一对互相连通的内存承载。任一端被丢弃后，另一端的收发返回 [`CarrierError::Closed`]。
pub fn memory_pair() -> (MemoryCarrier, MemoryCarrier) {
    let (a_tx, b_rx) = mpsc::unbounded_channel();
    let (b_tx, a_rx) = mpsc::unbounded_channel();
    (
        MemoryCarrier { tx: a_tx, rx: a_rx },
        MemoryCarrier { tx: b_tx, rx: b_rx },
    )
}

impl Carrier for MemoryCarrier {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        self.tx.send(frame).map_err(|_| CarrierError::Closed)
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        self.rx.recv().await.ok_or(CarrierError::Closed)
    }
}
