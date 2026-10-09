//! Encoding edited images, keeping EXIF with a normalised orientation.

use crate::formats::{FileKind, kind_from_path};
use crate::{ImagingError, Result, Rgba};
use image::ImageEncoder;
use std::path::Path;

/// Sets the Orientation tag (0x0112) of a raw TIFF/EXIF block to 1 ("as stored"), in place.
/// Returns false if the block could not be parsed.
pub fn normalize_exif_orientation(raw: &mut [u8]) -> bool {
    if raw.len() < 8 {
        return false;
    }
    let le = match &raw[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return false,
    };
    let u16_at = |b: &[u8], o: usize| -> Option<u16> {
        let s = b.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let u32_at = |b: &[u8], o: usize| -> Option<u32> {
        let s = b.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    let Some(ifd) = u32_at(raw, 4).map(|v| v as usize) else {
        return false;
    };
    let Some(count) = u16_at(raw, ifd) else { return false };
    for i in 0..count as usize {
        let e = ifd + 2 + i * 12;
        if u16_at(raw, e) == Some(0x0112) && u16_at(raw, e + 2) == Some(3) {
            let one = if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
            if let Some(v) = raw.get_mut(e + 8..e + 10) {
                v.copy_from_slice(&one);
                return true;
            }
        }
    }
    true
}

/// Raw EXIF of a source file (JPEG only), with the orientation normalised.
pub fn exif_for_copy(source: &Path) -> Option<Vec<u8>> {
    if kind_from_path(source) != Some(FileKind::Jpeg) {
        return None;
    }
    let f = std::fs::File::open(source).ok()?;
    let mut r = std::io::BufReader::new(f);
    let mut exif = crate::decode::jpeg_header(&mut r)?.exif?;
    normalize_exif_orientation(&mut exif).then_some(exif)
}

/// Encodes `img` for the format of `target` (by extension).
pub fn encode_for(img: &Rgba, target: &Path, jpeg_quality: u8, exif: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let kind = kind_from_path(target).unwrap_or(FileKind::Png);
    let mut out = Vec::new();
    let enc_err = |e: image::ImageError| ImagingError::Encode(e.to_string());
    match kind {
        FileKind::Jpeg => match exif {
            Some(exif) => {
                let rgb: Vec<u8> = img
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| {
                        let a = p[3] as u32;
                        [0, 1, 2].map(|c| ((p[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8)
                    })
                    .collect();
                let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, jpeg_quality.clamp(1, 100));
                let _ = enc.set_exif_metadata(exif);
                enc.write_image(&rgb, img.width, img.height, image::ExtendedColorType::Rgb8)
                    .map_err(enc_err)?;
            }
            None => out = crate::thumb::encode_jpeg(img, jpeg_quality, [255, 255, 255])?,
        },
        FileKind::Png => {
            let mut enc = image::codecs::png::PngEncoder::new(&mut out);
            if let Some(exif) = exif {
                let _ = enc.set_exif_metadata(exif);
            }
            enc.write_image(&img.pixels, img.width, img.height, image::ExtendedColorType::Rgba8)
                .map_err(enc_err)?;
        }
        FileKind::WebP => {
            let mut enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
            if let Some(exif) = exif {
                let _ = enc.set_exif_metadata(exif);
            }
            enc.write_image(&img.pixels, img.width, img.height, image::ExtendedColorType::Rgba8)
                .map_err(enc_err)?;
        }
        other => {
            let rgba = img.clone().into_image().ok_or(ImagingError::Empty)?;
            let dynimg = image::DynamicImage::ImageRgba8(rgba);
            let dynimg = if matches!(other, FileKind::Bmp) {
                image::DynamicImage::ImageRgb8(dynimg.to_rgb8())
            } else {
                dynimg
            };
            dynimg
                .write_to(&mut std::io::Cursor::new(&mut out), other.image_format())
                .map_err(enc_err)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orientation_is_reset() {
        let mut raw = vec![
            0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        assert!(normalize_exif_orientation(&mut raw));
        let info = crate::exif_info::info_from_raw(raw).unwrap();
        assert_eq!(info.orientation.0, 1);
        assert!(!normalize_exif_orientation(&mut [1, 2, 3]));
    }

    #[test]
    fn encodes_every_writable_format() {
        let img = Rgba::filled(20, 10, [10, 200, 30, 255]);
        for ext in ["jpg", "png", "webp", "bmp", "tiff", "gif", "ico"] {
            let p = std::path::PathBuf::from(format!("x.{ext}"));
            let bytes = encode_for(&img, &p, 90, None).unwrap_or_else(|e| panic!("{ext}: {e}"));
            let back = crate::decode::decode_bytes(&bytes, crate::exif_info::Orientation::NORMAL, None).unwrap();
            assert_eq!((back.image.width, back.image.height), (20, 10), "{ext}");
        }
    }

    #[test]
    fn jpeg_keeps_exif() {
        let raw = vec![
            0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let img = Rgba::filled(8, 8, [1, 2, 3, 255]);
        let bytes = encode_for(&img, Path::new("a.jpg"), 90, Some(raw)).unwrap();
        let h = crate::decode::jpeg_header(&mut std::io::Cursor::new(&bytes)).unwrap();
        assert!(h.exif.is_some());
    }
}
