//! 网页版的存储：浏览器的本地存储，每项一个键，内容编成 base64。

use std::io;

use ch_client::Place;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = r#"
const key = (name) => 'qingma:' + name;
export function load(name) {
  const text = localStorage.getItem(key(name));
  return text === null ? undefined : Uint8Array.from(atob(text), (char) => char.charCodeAt(0));
}
export function save(name, bytes) { localStorage.setItem(key(name), btoa(String.fromCharCode(...bytes))); }
export function erase(name) { localStorage.removeItem(key(name)); }
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    fn load(name: &str) -> Result<Option<Vec<u8>>, JsValue>;
    #[wasm_bindgen(catch)]
    fn save(name: &str, bytes: &[u8]) -> Result<(), JsValue>;
    #[wasm_bindgen(catch)]
    fn erase(name: &str) -> Result<(), JsValue>;
}

/// 浏览器的本地存储。用户关掉了网站数据，或存满了，读写会出错。
pub(crate) struct Browser;

fn refused(_: JsValue) -> io::Error {
    io::Error::other("浏览器不允许保存数据")
}

impl Place for Browser {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        load(name).map_err(refused)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        save(name, bytes).map_err(refused)
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        erase(name).map_err(refused)
    }
}
