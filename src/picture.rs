//! The identity's picture: picked from the device, and made small enough to travel in the
//! portal's metadata as a `data:` URL.

use std::io::Cursor;

use base64::Engine;
use image::{DynamicImage, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder, imageops};

/// The most bytes a picked file may take before it is decoded.
const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
/// The longest the `data:` URL of a picture may be.
const MAX_URL_BYTES: usize = 16 * 1024;
/// The sides tried, largest first, and the JPEG qualities tried at each.
const SIDES: [u32; 3] = [128, 96, 64];
const QUALITIES: [u8; 3] = [80, 65, 50];

/// Asks the user for a picture, `None` if they cancel.
#[cfg(not(target_os = "android"))]
pub async fn pick() -> Option<Vec<u8>> {
    let file = rfd::AsyncFileDialog::new()
        .set_title("Choose a picture")
        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
        .pick_file()
        .await?;
    Some(file.read().await)
}

#[cfg(target_os = "android")]
pub use crate::android::pick_image as pick;

/// Turns the bytes of an image file into a small square JPEG, as a `data:` URL.
pub fn compress(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("This picture is too large.".into());
    }
    let image = decode(bytes).map_err(|e| {
        log::warn!("could not decode the picture: {e}");
        "This file is not a picture Caskade can read.".to_string()
    })?;
    let square = square(&image);
    for side in SIDES {
        let small = imageops::resize(&square, side, side, imageops::FilterType::Lanczos3);
        for quality in QUALITIES {
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, quality)
                .encode_image(&small)
                .map_err(|e| format!("could not compress the picture: {e}"))?;
            let url = format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&jpeg)
            );
            if url.len() <= MAX_URL_BYTES {
                return Ok(url);
            }
        }
    }
    Err("This picture could not be made small enough.".into())
}

/// Decodes an image upright, as its EXIF orientation says.
fn decode(bytes: &[u8]) -> image::ImageResult<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// The centre square of `image`, on white where it was transparent: JPEG has no alpha.
fn square(image: &DynamicImage) -> image::RgbImage {
    let side = image.width().min(image.height());
    let (x, y) = ((image.width() - side) / 2, (image.height() - side) / 2);
    let rgba = image.crop_imm(x, y, side, side).to_rgba8();
    image::RgbImage::from_fn(side, side, |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let over_white = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        image::Rgb([over_white(r), over_white(g), over_white(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_fn(width, height, |x, y| {
            image::Rgba([(x * 7) as u8, (y * 13) as u8, ((x ^ y) * 3) as u8, 255])
        });
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn makes_a_small_square_jpeg() {
        let url = compress(&png(1200, 800)).unwrap();
        assert!(url.len() <= MAX_URL_BYTES);
        let data = url.strip_prefix("data:image/jpeg;base64,").unwrap();
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!(back.width(), back.height());
        assert!(SIDES.contains(&back.width()));
    }

    #[test]
    fn refuses_what_is_not_a_picture() {
        assert!(compress(b"praline").is_err());
    }
}
