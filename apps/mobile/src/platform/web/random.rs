//! 随机数：身份密钥、握手和配对都要用，直接取浏览器的 Web Crypto。
//!
//! nsh 打包网页时让 `getrandom` 改用应用提供的实现，不写这个函数网页就打不开。

use getrandom::Error;
use wasm_bindgen::prelude::*;

/// `crypto.getRandomValues` 一次最多给这么多字节。
const MOST: usize = 65_536;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_namespace = crypto, js_name = getRandomValues)]
    fn fill(bytes: &mut [u8]) -> Result<JsValue, JsValue>;
}

/// 见 `getrandom` 文档的“自定义后端”一节，名称和参数都由它规定。
///
/// # Safety
/// `getrandom` 保证 `at` 起的 `len` 个字节可写。
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(at: *mut u8, len: usize) -> Result<(), Error> {
    // 传进来的内存可能还没有初始化，先清零才能当作切片借给浏览器。
    let bytes = unsafe {
        at.write_bytes(0, len);
        std::slice::from_raw_parts_mut(at, len)
    };
    for part in bytes.chunks_mut(MOST) {
        fill(part).map_err(|_| Error::UNSUPPORTED)?;
    }
    Ok(())
}
