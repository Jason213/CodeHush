//! 网页连 Mac：回到提供这个网页的地址，用 WebSocket 收发，每个二进制信息就是一帧。

use ch_channel::{Carrier, CarrierError, DeviceId, rt};
use ch_client::{Route, SavedMac};
use tokio::sync::{mpsc, oneshot};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = r#"
export function connect(opened, frame, closed) {
  const socket = new WebSocket(new URL('link', document.baseURI).href.replace(/^http/, 'ws'));
  socket.binaryType = 'arraybuffer';
  socket.onopen = () => opened();
  socket.onmessage = (event) => { if (event.data instanceof ArrayBuffer) frame(new Uint8Array(event.data)); };
  socket.onclose = () => closed();
  return socket;
}
export function transmit(socket, bytes) { socket.send(bytes); }
export function hang_up(socket) {
  // 之后不再回调：Rust 那边的函数马上就要释放了。
  socket.onopen = socket.onmessage = socket.onclose = null;
  socket.close();
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    fn connect(
        opened: &Closure<dyn FnMut()>,
        frame: &Closure<dyn FnMut(Vec<u8>)>,
        closed: &Closure<dyn FnMut()>,
    ) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    fn transmit(socket: &JsValue, bytes: &[u8]) -> Result<(), JsValue>;
    fn hang_up(socket: &JsValue);
}

/// 拨向提供这个网页的 Mac。
pub(crate) struct PageDialer;

impl ch_client::Dialer for PageDialer {
    type Carrier = PageCarrier;

    /// 只有一条路：网页从哪里来就连回哪里。Mac 告诉的局域网地址在 HTTPS 的网页里连不了。
    fn routes(&self, _mac: &SavedMac) -> Vec<Route> {
        vec![Route::Lan(String::new())]
    }

    async fn dial(
        &self,
        _mac: &SavedMac,
        _me: DeviceId,
        _route: &Route,
    ) -> Result<PageCarrier, CarrierError> {
        let (opened, open) = oneshot::channel();
        let (out, outgoing) = mpsc::unbounded_channel();
        let (incoming, frames) = mpsc::unbounded_channel();
        rt::spawn(keep(opened, outgoing, incoming));
        open.await.map_err(|_| CarrierError::PeerOffline)?;
        Ok(PageCarrier { out, frames })
    }
}

/// 一条连接从建立到关闭。浏览器的对象不能跨线程传递，都留在这个任务里，承载只拿两条通道；
/// 承载被丢弃(包括还没拨通就放弃)时通道随之关闭，连接就断开。
async fn keep(
    opened: oneshot::Sender<()>,
    mut outgoing: mpsc::UnboundedReceiver<Vec<u8>>,
    incoming: mpsc::UnboundedSender<Vec<u8>>,
) {
    let mut opened = Some(opened);
    let on_open = Closure::new(move || {
        if let Some(opened) = opened.take() {
            let _ = opened.send(());
        }
    });
    let on_frame = Closure::new(move |frame: Vec<u8>| {
        let _ = incoming.send(frame);
    });
    let (closed, mut close) = mpsc::unbounded_channel();
    let on_close = Closure::new(move || {
        let _ = closed.send(());
    });
    let Ok(socket) = connect(&on_open, &on_frame, &on_close) else {
        return;
    };
    loop {
        tokio::select! {
            frame = outgoing.recv() => match frame {
                Some(frame) if transmit(&socket, &frame).is_ok() => {}
                _ => break,
            },
            _ = close.recv() => break,
        }
    }
    hang_up(&socket);
}

/// 一条 WebSocket 连接上的承载。
pub(crate) struct PageCarrier {
    out: mpsc::UnboundedSender<Vec<u8>>,
    frames: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl Carrier for PageCarrier {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        self.out.send(frame).map_err(|_| CarrierError::Closed)
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        self.frames.recv().await.ok_or(CarrierError::Closed)
    }
}
