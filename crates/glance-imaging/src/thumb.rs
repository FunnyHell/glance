//! Thumbnail generation and encoding.

use crate::decode::{StillImage, decode_bytes, decode_still, jpeg_header, jpeg_header_dims};
use crate::exif_info::embedded_thumbnail_from_raw;
use crate::formats::{FileKind, kind_from_path};
use crate::resize::{ResizeQuality, downscale_to_fit};
use crate::{ImagingError, Result, Rgba};
use std::path::Path;

/// A generated thumbnail.
#[derive(Clone, Debug)]
pub struct Thumbnail {
    pub image: Rgba,
    /// Oriented size of the source image.
    pub source_width: u32,
    pub source_height: u32,
    /// True when the embedded EXIF thumbnail was used.
    pub from_exif: bool,
}

/// Creates a thumbnail whose long side is at most `max_side`.
///
/// For JPEG files the embedded EXIF thumbnail is tried first and used if its long side
/// is at least `max_side`.
pub fn make_thumbnail(path: &Path, max_side: u32) -> Result<Thumbnail> {
    if kind_from_path(path) == Some(FileKind::Jpeg)
        && let Some(t) = try_exif_thumbnail(path, max_side)
    {
        return Ok(t);
    }
    let still = decode_still(path, Some(max_side))?;
    from_still(still, max_side, false)
}

/// One read of the JPEG header gives the size, the orientation and the embedded thumbnail;
/// a thumbnail that is too small is rejected by its own header, before decoding it.
fn try_exif_thumbnail(path: &Path, max_side: u32) -> Option<Thumbnail> {
    let file = std::fs::File::open(path).ok()?;
    let header = jpeg_header(&mut std::io::BufReader::with_capacity(64 * 1024, file))?;
    let (bytes, orientation) = embedded_thumbnail_from_raw(header.exif?)?;
    let (tw, th) = jpeg_header_dims(&mut std::io::Cursor::new(&bytes))?;
    if tw.max(th) < max_side {
        return None;
    }
    let still = decode_bytes(&bytes, orientation, None).ok()?;
    // The EXIF thumbnail may be letterboxed to 4:3; the true aspect comes from the header.
    let (sw, sh) = if orientation.swaps_dimensions() {
        (header.height, header.width)
    } else {
        (header.width, header.height)
    };
    let thumb_aspect = still.image.width as f64 / still.image.height as f64;
    let src_aspect = sw as f64 / sh as f64;
    if (thumb_aspect - src_aspect).abs() > 0.02 {
        return None;
    }
    let mut t = from_still(still, max_side, true).ok()?;
    t.source_width = sw;
    t.source_height = sh;
    Some(t)
}

fn from_still(still: StillImage, max_side: u32, from_exif: bool) -> Result<Thumbnail> {
    let image = downscale_to_fit(still.image, max_side, ResizeQuality::Fast)?;
    Ok(Thumbnail {
        image,
        source_width: still.full_width,
        source_height: still.full_height,
        from_exif,
    })
}

/// Encodes RGBA as JPEG (alpha is composited over `background`).
pub fn encode_jpeg(img: &Rgba, quality: u8, background: [u8; 3]) -> Result<Vec<u8>> {
    let mut rgb = Vec::with_capacity(img.width as usize * img.height as usize * 3);
    for px in img.pixels.as_chunks::<4>().0 {
        let a = px[3] as u32;
        for c in 0..3 {
            let v = (px[c] as u32 * a + background[c] as u32 * (255 - a) + 127) / 255;
            rgb.push(v as u8);
        }
    }
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
    enc.encode(&rgb, img.width, img.height, image::ExtendedColorType::Rgb8)
        .map_err(|e| ImagingError::Encode(e.to_string()))?;
    Ok(out)
}

/// Encodes RGBA as PNG.
pub fn encode_png(img: &Rgba) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&img.pixels, img.width, img.height, image::ExtendedColorType::Rgba8)
        .map_err(|e| ImagingError::Encode(e.to_string()))?;
    Ok(out)
}

/// Decodes a cached thumbnail file.
pub fn decode_thumbnail_bytes(bytes: &[u8]) -> Result<Rgba> {
    Ok(decode_bytes(bytes, crate::exif_info::Orientation::NORMAL, None)?.image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_of_png() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.png");
        image::RgbImage::from_pixel(1000, 500, image::Rgb([1, 2, 3]))
            .save(&p)
            .unwrap();
        let t = make_thumbnail(&p, 320).unwrap();
        assert_eq!((t.image.width, t.image.height), (320, 160));
        assert_eq!((t.source_width, t.source_height), (1000, 500));
        assert!(!t.from_exif);
    }

    #[test]
    fn jpeg_roundtrip() {
        let img = Rgba::filled(32, 16, [200, 100, 50, 255]);
        let bytes = encode_jpeg(&img, 90, [0, 0, 0]).unwrap();
        let back = decode_thumbnail_bytes(&bytes).unwrap();
        assert_eq!((back.width, back.height), (32, 16));
        let px = back.get(10, 8);
        assert!((px[0] as i32 - 200).abs() < 6);
    }
}
