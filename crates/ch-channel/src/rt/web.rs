//! 浏览器：计时用页面的定时器，任务排进页面的事件循环。
//!
//! 只有一个线程，任务不要求 `Send`；句柄本身可以放进要求 `Send` 的结构里。

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_util::future::{AbortHandle, Abortable};
use tokio::sync::{mpsc, oneshot};

pub use wasmtimer::std::Instant;
pub use wasmtimer::tokio::{MissedTickBehavior, interval, sleep, sleep_until, timeout};

/// 任务没有结果：被中止了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinError;

/// 一个后台任务的句柄。丢弃它不影响任务，与 tokio 相同。
pub struct JoinHandle<T> {
    abort: AbortHandle,
    done: oneshot::Receiver<T>,
}

impl<T> JoinHandle<T> {
    /// 中止任务。
    pub fn abort(&self) {
        self.abort.abort();
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.done)
            .poll(cx)
            .map(|done| done.map_err(|_| JoinError))
    }
}

/// 启动一个后台任务。
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + 'static,
    F::Output: 'static,
{
    let (abort, registration) = AbortHandle::new_pair();
    let (tx, done) = oneshot::channel();
    wasm_bindgen_futures::spawn_local(async move {
        if let Ok(output) = Abortable::new(future, registration).await {
            let _ = tx.send(output);
        }
    });
    JoinHandle { abort, done }
}

/// 一组任务，谁先完成先取谁的结果。丢弃时中止还没有完成的。
pub struct JoinSet<T> {
    tx: mpsc::UnboundedSender<Result<T, JoinError>>,
    rx: mpsc::UnboundedReceiver<Result<T, JoinError>>,
    running: usize,
    aborts: Vec<AbortHandle>,
}

impl<T: 'static> JoinSet<T> {
    /// 一个空的组。
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx,
            rx,
            running: 0,
            aborts: Vec::new(),
        }
    }

    /// 往组里加一个任务。
    pub fn spawn<F>(&mut self, future: F)
    where
        F: Future<Output = T> + 'static,
    {
        let (abort, registration) = AbortHandle::new_pair();
        let tx = self.tx.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let done = Abortable::new(future, registration).await;
            let _ = tx.send(done.map_err(|_| JoinError));
        });
        self.running += 1;
        self.aborts.push(abort);
    }

    /// 等下一个完成的任务。组里没有任务了返回空。可以安全取消。
    pub async fn join_next(&mut self) -> Option<Result<T, JoinError>> {
        if self.running == 0 {
            return None;
        }
        let done = self.rx.recv().await;
        self.running -= 1;
        done
    }
}

impl<T: 'static> Default for JoinSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Drop for JoinSet<T> {
    fn drop(&mut self) {
        self.aborts.iter().for_each(AbortHandle::abort);
    }
}
