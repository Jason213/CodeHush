//! 扫描 Mac 上显示的配对二维码。
//!
//! iOS 用系统相机自带的二维码识别；Android 和网页版取相机的画面，在这里解码，不依赖手机上有没有谷歌服务，
//! 也不依赖浏览器会不会识别二维码。
//! 扫到别的二维码时不退出，提示一句接着扫。

use nsh_core::prelude::*;

/// 扫码的结果。
#[cfg_attr(
    not(any(target_os = "ios", target_os = "android", target_arch = "wasm32")),
    allow(dead_code, reason = "电脑上的调试窗口不接相机，只会得到 NoCamera")
)]
pub(crate) enum Scan {
    /// 扫到了配对文本。
    Text(String),
    /// 用户取消了。
    Cancelled,
    /// 用户没有允许使用相机。
    Denied,
    /// 这台设备没有相机，或相机打不开。
    NoCamera,
}

/// 打开相机扫码，结束后把结果交给 `done`。
pub(crate) fn scan(done: impl FnOnce(Scan) + 'static) {
    spawn(async move { done(platform::run().await) });
}

/// 从一帧相机画面的亮度里找出二维码的内容；没有或看不清时返回空。
#[cfg(any(target_os = "android", target_arch = "wasm32", test))]
pub(crate) fn read_code(luma: &[u8], width: usize, height: usize) -> Option<String> {
    quircs::Quirc::default()
        .identify(width, height, luma)
        .flatten()
        .find_map(|code| code.decode().ok())
        .and_then(|data| String::from_utf8(data.payload).ok())
}

#[cfg(target_os = "ios")]
mod platform {
    use std::ffi::{CStr, c_char};
    use std::sync::{Mutex, MutexGuard};

    use tokio::sync::oneshot;

    use super::Scan;

    unsafe extern "C" {
        fn ch_scan_start(offer: extern "C" fn(*const c_char) -> bool, end: extern "C" fn(i32));
    }

    /// 桥接层的回调没有地方带 Rust 的闭包，放在这里。同一时间只有一处在扫码。
    static SCANNING: Mutex<Option<oneshot::Sender<Scan>>> = Mutex::new(None);

    fn scanning() -> MutexGuard<'static, Option<oneshot::Sender<Scan>>> {
        SCANNING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn finish(result: Scan) {
        if let Some(waiting) = scanning().take() {
            let _ = waiting.send(result);
        }
    }

    /// 扫到了一个二维码；返回是不是配对文本。
    extern "C" fn offer(text: *const c_char) -> bool {
        // SAFETY: 桥接层给的是以空字符结尾的字符串，调用期间有效；这里复制一份。
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        let ours = ch_client::is_pairing_text(&text);
        if ours {
            finish(Scan::Text(text.into_owned()));
        }
        ours
    }

    /// 没有扫到就结束了。
    extern "C" fn end(reason: i32) {
        finish(match reason {
            1 => Scan::Denied,
            2 => Scan::NoCamera,
            _ => Scan::Cancelled,
        });
    }

    pub(super) async fn run() -> Scan {
        let (sender, receiver) = oneshot::channel();
        *scanning() = Some(sender);
        // SAFETY: 两个回调都是进程内始终有效的函数；界面操作由桥接层转到主队列。
        unsafe { ch_scan_start(offer, end) };
        receiver.await.unwrap_or(Scan::Cancelled)
    }
}

#[cfg(target_os = "android")]
mod platform {
    use std::ffi::c_void;
    use std::pin::Pin;
    use std::sync::Mutex;

    use nsh::jni::objects::{JByteArray, JClass, JValue};
    use nsh::jni::{JNIEnv, NativeMethod};
    use nsh::{activity, permissions};

    use super::Scan;
    use crate::android;

    const CAMERA: &str = "android.permission.CAMERA";
    /// 相机打不开时 `ScanActivity` 返回的结果码。
    const NO_CAMERA: i32 = 1;

    /// 已经打开的扫码页，等它返回结果。
    type Started = Pin<
        Box<dyn Future<Output = Result<activity::ActivityResult, activity::ActivityError>> + Send>,
    >;

    /// 扫到的配对文本。扫码页结束后由 [`run`] 取走。
    static FOUND: Mutex<Option<String>> = Mutex::new(None);

    fn found() -> std::sync::MutexGuard<'static, Option<String>> {
        FOUND
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `ScanActivity.offer`：看一帧画面。0 没有二维码，1 是配对文本，2 是别的二维码。
    extern "system" fn offer(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        frame: JByteArray<'_>,
        width: i32,
        height: i32,
    ) -> i32 {
        // 画面是 NV21 格式，最前面的 宽×高 个字节就是亮度。
        let (width, height) = (width as usize, height as usize);
        let mut luma = vec![0_i8; width * height];
        if env.get_byte_array_region(&frame, 0, &mut luma).is_err() {
            return 0;
        }
        let luma: Vec<u8> = luma.into_iter().map(|value| value as u8).collect();
        match super::read_code(&luma, width, height) {
            None => 0,
            Some(text) if ch_client::is_pairing_text(&text) => {
                *found() = Some(text);
                1
            }
            Some(_) => 2,
        }
    }

    pub(super) async fn run() -> Scan {
        match permissions::request(&[CAMERA]).await.as_deref() {
            Ok([permissions::Permission::Granted]) => {}
            _ => return Scan::Denied,
        }
        *found() = None;
        let started = android::java(|env| {
            let class = android::class(env, "com.codehush.next.mobile.ScanActivity")?;
            env.register_native_methods(
                &class,
                &[NativeMethod {
                    name: "offer".into(),
                    sig: "([BII)I".into(),
                    fn_ptr: offer as *mut c_void,
                }],
            )?;
            let app = android::app(env)?;
            let intent = env.new_object(
                "android/content/Intent",
                "(Landroid/content/Context;Ljava/lang/Class;)V",
                &[JValue::Object(&app), JValue::Object(&class)],
            )?;
            let started: Started = Box::pin(activity::start_for_result(env, &intent));
            Ok(started)
        });
        let result = match started {
            Ok(answer) => answer.await.map_err(|error| error.to_string()),
            Err(kind) => Err(kind),
        };
        match result {
            Ok(answer) if answer.code == activity::RESULT_OK => {
                found().take().map_or(Scan::Cancelled, Scan::Text)
            }
            Ok(answer) if answer.code == NO_CAMERA => Scan::NoCamera,
            Ok(_) => Scan::Cancelled,
            Err(kind) => {
                log::warn!(target: "codehush", "scan: {kind}");
                Scan::NoCamera
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod platform {
    pub(super) use crate::platform::scan as run;
}

/// 电脑上的调试窗口不接相机。
#[cfg(not(any(target_os = "ios", target_os = "android", target_arch = "wasm32")))]
mod platform {
    use super::Scan;

    pub(super) async fn run() -> Scan {
        Scan::NoCamera
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 1280;
    const HEIGHT: usize = 960;

    /// 模拟手机斜着拍到的屏幕：二维码在画面里宽 `size` 像素，转了一个角度，四周是灰底，带模糊和噪点。
    fn photo(text: &str, degrees: f32, size: f32) -> Vec<u8> {
        let code = qrcode::QrCode::new(text).unwrap();
        let modules = code.width() as f32;
        let colors = code.to_colors();
        let (sin, cos) = degrees.to_radians().sin_cos();
        let scale = (modules + 8.0) / size;
        let at = |x: f32, y: f32| {
            let (x, y) = (x - WIDTH as f32 / 2.0, y - HEIGHT as f32 / 2.0);
            let column = (x * cos + y * sin) * scale + modules / 2.0;
            let row = (y * cos - x * sin) * scale + modules / 2.0;
            let quiet = -4.0..modules + 4.0;
            if !quiet.contains(&column) || !quiet.contains(&row) {
                return 90.0;
            }
            let inside = 0.0..modules;
            if !inside.contains(&column) || !inside.contains(&row) {
                return 220.0;
            }
            match colors[row as usize * code.width() + column as usize] {
                qrcode::Color::Dark => 40.0,
                qrcode::Color::Light => 220.0,
            }
        };
        let mut noise = 1_u32;
        let mut image = Vec::with_capacity(WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let mut sum = 0.0;
                for (dx, dy) in [(0.0, 0.0), (0.7, 0.0), (0.0, 0.7), (0.7, 0.7)] {
                    sum += at(x as f32 + dx, y as f32 + dy);
                }
                noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let grain = ((noise >> 16) % 25) as f32 - 12.0;
                image.push((sum / 4.0 + grain) as u8);
            }
        }
        image
    }

    #[test]
    fn a_photo_of_the_pairing_code_gives_the_text() {
        // 长度接近真实的配对文本。
        let text = format!("chn1:{}", "Zm9vYmFyLWJhei1xdXgtMTIzNDU2Nzg5MA".repeat(10));

        for size in [400.0, 500.0, 600.0] {
            for degrees in [0.0, 12.0, 45.0, 90.0, 180.0] {
                // 单独一帧可能认不出；相机一直在送画面，手也会晃，连续几帧里认出来就行。
                let seen = [0.0, 1.5, -2.0, 3.0].iter().find_map(|shake| {
                    read_code(&photo(&text, degrees + shake, size), WIDTH, HEIGHT)
                });
                assert_eq!(
                    seen.as_deref(),
                    Some(text.as_str()),
                    "宽 {size}，转了 {degrees} 度"
                );
            }
        }
    }

    #[test]
    fn a_picture_without_a_code_gives_nothing() {
        assert_eq!(read_code(&vec![128; WIDTH * HEIGHT], WIDTH, HEIGHT), None);
    }
}
