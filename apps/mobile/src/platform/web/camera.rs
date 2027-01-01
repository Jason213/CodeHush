//! 网页里扫码：盖一层相机画面，隔一会儿取一帧交给 Rust 识别。

use std::cell::Cell;

use tokio::sync::oneshot;
use wasm_bindgen::prelude::*;

use crate::scan::{Scan, read_code};

#[wasm_bindgen(inline_js = r#"
export function open_camera(look, end) {
  // 用浏览器的顶层对话框，才会盖在页面所有内容上面。
  const layer = document.createElement('dialog');
  layer.setAttribute('aria-label', '扫码配对');
  layer.style.cssText = 'position:fixed;inset:0;width:100%;height:100%;max-width:none;max-height:none;margin:0;padding:0;border:0;background:#000;overflow:hidden';
  const video = document.createElement('video');
  video.muted = true; video.playsInline = true;
  video.style.cssText = 'width:100%;height:100%;object-fit:cover';
  const label = 'position:absolute;left:0;right:0;text-align:center;color:#fff;font:16px -apple-system,sans-serif;text-shadow:0 1px 4px #000;';
  const hint = document.createElement('div');
  hint.setAttribute('role', 'status');
  hint.textContent = '对准 Mac 上显示的配对二维码';
  hint.style.cssText = label + 'top:calc(env(safe-area-inset-top) + 28px)';
  const cancel = document.createElement('button');
  cancel.textContent = '取消';
  cancel.style.cssText = label + 'bottom:calc(env(safe-area-inset-bottom) + 20px);margin:0 auto;width:120px;height:48px;border:0;background:none;font-size:17px';
  layer.append(video, hint, cancel);
  document.body.append(layer);
  const camera = { closed: false };
  camera.close = () => {
    camera.closed = true;
    clearTimeout(camera.timer);
    camera.stream?.getTracks().forEach((track) => track.stop());
    layer.remove();
  };
  cancel.onclick = () => end(0);
  layer.oncancel = (event) => { event.preventDefault(); end(0); };
  layer.showModal();
  const canvas = document.createElement('canvas');
  const paper = canvas.getContext('2d', { willReadFrequently: true });
  const read = () => {
    if (camera.closed) return;
    const scale = Math.min(1, 1280 / Math.max(video.videoWidth, video.videoHeight, 1));
    const width = Math.round(video.videoWidth * scale), height = Math.round(video.videoHeight * scale);
    if (width && height) {
      canvas.width = width; canvas.height = height;
      paper.drawImage(video, 0, 0, width, height);
      const pixels = paper.getImageData(0, 0, width, height).data;
      const luma = new Uint8Array(width * height);
      for (let i = 0; i < luma.length; i++) luma[i] = (pixels[4 * i] * 77 + pixels[4 * i + 1] * 150 + pixels[4 * i + 2] * 29) >> 8;
      if (look(luma, width, height)) hint.textContent = '这不是轻码的配对二维码';
    }
    if (!camera.closed) camera.timer = setTimeout(read, 120);
  };
  (async () => {
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: 'environment', width: { ideal: 1280 }, height: { ideal: 960 } } });
      camera.stream = stream;
      if (camera.closed) return camera.close();
      video.srcObject = stream;
      await video.play();
      read();
    } catch (error) {
      if (!camera.closed) end(error?.name === 'NotAllowedError' ? 1 : 2);
    }
  })();
  return camera;
}
export function close_camera(camera) { camera.close(); }
"#)]
extern "C" {
    fn open_camera(
        look: &Closure<dyn FnMut(Vec<u8>, usize, usize) -> bool>,
        end: &Closure<dyn FnMut(i32)>,
    ) -> JsValue;
    fn close_camera(camera: &JsValue);
}

/// 打开着的相机。丢弃时关掉，等结果的页面没了也一样。
struct Open(JsValue);

impl Drop for Open {
    fn drop(&mut self) {
        close_camera(&self.0);
    }
}

/// 打开相机扫配对二维码，直到扫到、取消或打不开。
pub(crate) async fn scan() -> Scan {
    let (sender, receiver) = oneshot::channel();
    let sender = std::rc::Rc::new(Cell::new(Some(sender)));
    let finish = move |result: Scan| {
        if let Some(waiting) = sender.take() {
            let _ = waiting.send(result);
        }
    };
    let found = finish.clone();
    // 看一帧画面，返回看到的是不是别的二维码。
    let look = Closure::new(move |luma: Vec<u8>, width: usize, height: usize| {
        match read_code(&luma, width, height) {
            Some(text) if ch_client::is_pairing_text(&text) => {
                found(Scan::Text(text));
                false
            }
            Some(_) => true,
            None => false,
        }
    });
    let end = Closure::new(move |reason: i32| {
        finish(match reason {
            1 => Scan::Denied,
            2 => Scan::NoCamera,
            _ => Scan::Cancelled,
        });
    });
    let _open = Open(open_camera(&look, &end));
    receiver.await.unwrap_or(Scan::Cancelled)
}
