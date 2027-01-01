//! 把配对文本画成二维码图片。

use base64::Engine;
use qrcode::{Color, EcLevel, QrCode};

/// 每个模块画成几个像素。
const SCALE: u32 = 6;
/// 四周留白的模块数，规范要求至少 4 个。
const QUIET: u32 = 4;

/// 一张正方形的 RGBA 位图。
pub(crate) struct Bitmap {
    /// 边长，像素。
    pub(crate) side: u32,
    /// 逐行排列的像素，每个 4 字节。
    pub(crate) rgba: Vec<u8>,
}

/// 把文字画成白底黑码的二维码。文字太长、放不进二维码时返回空。
pub(crate) fn bitmap(text: &str) -> Option<Bitmap> {
    let code = QrCode::with_error_correction_level(text, EcLevel::M).ok()?;
    let modules = code.width() as u32;
    let side = (modules + QUIET * 2) * SCALE;
    let mut rgba = vec![255u8; (side * side * 4) as usize];
    for (index, color) in code.to_colors().into_iter().enumerate() {
        if color != Color::Dark {
            continue;
        }
        let left = (index as u32 % modules + QUIET) * SCALE;
        let top = (index as u32 / modules + QUIET) * SCALE;
        for y in top..top + SCALE {
            for x in left..left + SCALE {
                let at = ((y * side + x) * 4) as usize;
                rgba[at..at + 3].fill(0);
            }
        }
    }
    Some(Bitmap { side, rgba })
}

/// 把文字画成二维码，编码成可以直接交给图片控件的地址。文字太长时返回空。
pub(crate) fn data_uri(text: &str) -> Option<String> {
    let image = bitmap(text)?;
    let png = nsh_core::image::rgba_png(image.side, image.side, &image.rgba);
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    Some(format!("data:image/png;base64,{encoded}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用解码库把画出来的图读回去，确认手机扫得出原文。
    fn read_back(image: &Bitmap) -> String {
        let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(
            image.side as usize,
            image.side as usize,
            |x, y| image.rgba[(y * image.side as usize + x) * 4],
        );
        let grids = prepared.detect_grids();
        assert_eq!(grids.len(), 1, "应恰好识别出一个二维码");
        grids[0].decode().unwrap().1
    }

    #[test]
    fn bitmap_decodes_back_to_the_pairing_text() {
        // 长度接近真实的配对文本。
        let text = format!("chn1:{}", "Zm9vYmFyLWJhei1xdXgtMTIzNDU2Nzg5MA".repeat(8));

        let image = bitmap(&text).unwrap();

        assert_eq!(image.rgba.len(), (image.side * image.side * 4) as usize);
        assert_eq!(read_back(&image), text);
    }

    #[test]
    fn data_uri_is_a_png() {
        let uri = data_uri("chn1:abc").unwrap();

        assert!(uri.starts_with("data:image/png;base64,iVBOR"));
    }

    #[test]
    fn text_too_long_for_a_qr_code_gives_none() {
        assert!(bitmap(&"x".repeat(8000)).is_none());
    }
}
