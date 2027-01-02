//! 对话里的图片太大、一条信息装不下时，缩小以后再传给手机。

use base64::{Engine, engine::general_purpose::STANDARD};
use ch_cmux::TranscriptImage;
use image::{RgbImage, codecs::jpeg::JpegEncoder, imageops};

/// 一张图片编码后最多多少字节，超过的一条信息装不下。
const MAX_IMAGE_BYTES: usize = 900_000;
/// 缩小时先试的边长，手机全屏看够清楚了；还装不下时每次再缩小四分之一。
const LONGEST_SIDE: u32 = 1600;
/// 缩到比这还小就看不清了，不再试。
const SHORTEST_SIDE: u32 = 300;
/// JPEG 的质量，满分 100。
const QUALITY: u8 = 85;

/// 得到一条信息装得下的图片：本来就装得下的原样返回，太大的缩小。认不出格式或怎么缩都装不下时为空。
///
/// 要解码和编码整张图，可能花上零点几秒，不要在异步任务里直接调用。
pub(crate) fn fitted(image: TranscriptImage) -> Option<TranscriptImage> {
    if image.data.len() <= MAX_IMAGE_BYTES {
        return Some(image);
    }
    let picture = image::load_from_memory(&STANDARD.decode(&image.data).ok()?).ok()?;
    // 用 JPEG：同样大小下比 PNG 清楚得多。它存不了透明，透明的地方垫上白底。
    let picture = picture.into_rgba8();
    let picture = RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [red, green, blue, alpha] = picture.get_pixel(x, y).0;
        let over_white = |color: u8| {
            let (color, alpha) = (u32::from(color), u32::from(alpha));
            ((color * alpha + 255 * (255 - alpha)) / 255) as u8
        };
        image::Rgb([over_white(red), over_white(green), over_white(blue)])
    });
    let (width, height) = picture.dimensions();
    let longest = width.max(height);
    let mut side = LONGEST_SIDE.min(longest);
    while side >= SHORTEST_SIDE {
        let scaled = |length: u32| (length * side / longest).max(1);
        let (width, height) = (scaled(width), scaled(height));
        let smaller = imageops::resize(&picture, width, height, imageops::Triangle);
        let mut bytes = Vec::new();
        let encoder = JpegEncoder::new_with_quality(&mut bytes, QUALITY);
        smaller.write_with_encoder(encoder).ok()?;
        let data = STANDARD.encode(&bytes);
        if data.len() <= MAX_IMAGE_BYTES {
            return Some(TranscriptImage {
                mime: "image/jpeg".to_owned(),
                data,
            });
        }
        side = side / 4 * 3;
    }
    None
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    #[test]
    fn a_picture_too_large_for_one_message_is_made_smaller_on_a_white_ground() {
        // 每个点的颜色都不一样，压不小；上面三分之一是透明的。
        let mut seed = 1u32;
        let picture = RgbaImage::from_fn(900, 600, |_, y| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [r, g, b, _] = seed.to_be_bytes();
            Rgba([r, g, b, if y < 200 { 0 } else { 255 }])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let original = TranscriptImage {
            mime: "image/png".to_owned(),
            data: STANDARD.encode(png.into_inner()),
        };
        assert!(original.data.len() > MAX_IMAGE_BYTES);

        let small = fitted(original).unwrap();

        assert!(small.data.len() <= MAX_IMAGE_BYTES);
        assert_eq!(small.mime, "image/jpeg");
        let small = image::load_from_memory(&STANDARD.decode(&small.data).unwrap()).unwrap();
        let (width, height) = (small.width(), small.height());
        assert!((f64::from(width) / f64::from(height) - 1.5).abs() < 0.01);
        let corner = small.to_rgb8().get_pixel(0, 0).0;
        assert!(corner.iter().all(|color| *color > 250), "{corner:?}");
    }

    #[test]
    fn a_picture_that_fits_is_left_alone_and_an_unreadable_one_is_refused() {
        let image = |data: String| TranscriptImage {
            mime: "image/png".to_owned(),
            data,
        };

        let fits = image("A".repeat(MAX_IMAGE_BYTES));
        assert_eq!(fitted(fits.clone()), Some(fits));
        assert_eq!(fitted(image("A".repeat(MAX_IMAGE_BYTES + 4))), None);
    }
}
