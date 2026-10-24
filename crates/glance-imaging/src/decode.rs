//! Decoding of still images with EXIF orientation applied.

use crate::exif_info::Orientation;
use crate::formats::{FileKind, kind_from_path};
use crate::resize::{ResizeQuality, fit_within};
use crate::{ImagingError, Result, Rgba};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer, images::Image};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

/// Images at or above this pixel count get a reduced preview first.
pub const LARGE_IMAGE_PIXELS: u64 = 50_000_000;

/// Allocation limit for one decode.
const MAX_ALLOC: u64 = 3 * 1024 * 1024 * 1024;

/// What a file contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentKind {
    Still,
    Animated,
}

/// A decoded still image.
#[derive(Clone, Debug)]
pub struct StillImage {
    pub image: Rgba,
    /// Oriented size of the full-resolution image.
    pub full_width: u32,
    pub full_height: u32,
    /// True when `image` is smaller than the full resolution.
    pub reduced: bool,
    pub has_alpha: bool,
}

fn open_buffered(path: &Path) -> Result<BufReader<File>> {
    let file = File::open(path).map_err(|e| ImagingError::io(path, e))?;
    Ok(BufReader::with_capacity(256 * 1024, file))
}

fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// Opens the file once and detects the real format by content (the extension is the
/// fallback). The reader is positioned at the start of the file.
fn reader_for(path: &Path) -> Result<ImageReader<BufReader<File>>> {
    let mut reader = ImageReader::new(open_buffered(path)?)
        .with_guessed_format()
        .map_err(|e| ImagingError::io(path, e))?;
    if reader.format().is_none() {
        let format = kind_from_path(path)
            .map(FileKind::image_format)
            .ok_or_else(|| ImagingError::Unsupported(path.display().to_string()))?;
        reader.set_format(format);
    }
    reader.limits(limits());
    Ok(reader)
}

/// Detects the real format by content, falling back to the extension.
pub fn detect_format(path: &Path) -> Result<ImageFormat> {
    reader_for(path)?
        .format()
        .ok_or_else(|| ImagingError::Unsupported(path.display().to_string()))
}

/// Checks whether the file is an animation. Reads only headers.
pub fn content_kind(path: &Path) -> Result<ContentKind> {
    let reader = reader_for(path)?;
    let format = reader.format();
    let mut file = reader.into_inner();
    Ok(match format {
        Some(ImageFormat::Gif) => ContentKind::Animated,
        Some(ImageFormat::WebP) => image::codecs::webp::WebPDecoder::new(&mut file)
            .map(|d| kind(d.has_animation()))
            .unwrap_or(ContentKind::Still),
        Some(ImageFormat::Png) => image::codecs::png::PngDecoder::new(&mut file)
            .and_then(|d| d.is_apng())
            .map(kind)
            .unwrap_or(ContentKind::Still),
        _ => ContentKind::Still,
    })
}

fn kind(animated: bool) -> ContentKind {
    if animated {
        ContentKind::Animated
    } else {
        ContentKind::Still
    }
}

/// Oriented dimensions from headers only (no pixel decoding).
pub fn dimensions(path: &Path) -> Result<(u32, u32)> {
    let mut decoder = reader_for(path)?
        .into_decoder()
        .map_err(|e| ImagingError::decode(path, e))?;
    let (w, h) = decoder.dimensions();
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    Ok(if swaps(orientation) { (h, w) } else { (w, h) })
}

/// Size and raw EXIF block from a JPEG header, without touching the compressed data.
pub struct JpegHeader {
    /// Stored (not oriented) size.
    pub width: u32,
    pub height: u32,
    /// TIFF-structured EXIF payload of the APP1 segment, if present.
    pub exif: Option<Vec<u8>>,
}

/// Walks the JPEG markers up to the frame header (SOFn).
pub fn jpeg_header(r: &mut impl std::io::Read) -> Option<JpegHeader> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b).ok()?;
    if b != [0xFF, 0xD8] {
        return None;
    }
    let mut exif = None;
    loop {
        // Find the next marker (skip fill bytes).
        let mut m = [0u8; 1];
        r.read_exact(&mut m).ok()?;
        if m[0] != 0xFF {
            continue;
        }
        let mut marker = 0xFFu8;
        while marker == 0xFF {
            r.read_exact(&mut m).ok()?;
            marker = m[0];
        }
        match marker {
            // Standalone markers without a length.
            0x01 | 0xD0..=0xD7 => continue,
            0xD9 | 0xDA => return None,
            _ => {}
        }
        let mut len = [0u8; 2];
        r.read_exact(&mut len).ok()?;
        let len = u16::from_be_bytes(len) as usize;
        if len < 2 {
            return None;
        }
        let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            let mut sof = [0u8; 5];
            r.read_exact(&mut sof).ok()?;
            let height = u16::from_be_bytes([sof[1], sof[2]]) as u32;
            let width = u16::from_be_bytes([sof[3], sof[4]]) as u32;
            return (width > 0 && height > 0).then_some(JpegHeader { width, height, exif });
        }
        let mut data = vec![0u8; len - 2];
        r.read_exact(&mut data).ok()?;
        if marker == 0xE1 && exif.is_none() && data.starts_with(b"Exif\0\0") {
            data.drain(..6);
            exif = Some(data);
        }
    }
}

/// Stored size of a JPEG from its header.
pub fn jpeg_header_dims(r: &mut impl std::io::Read) -> Option<(u32, u32)> {
    jpeg_header(r).map(|h| (h.width, h.height))
}

/// Oriented dimensions plus EXIF, reading as little of the file as possible (one open, the
/// header segments only for JPEG). Used by the indexer, where whole-file reads are too slow.
pub fn header_info(path: &Path) -> Result<(u32, u32, Option<crate::exif_info::ExifInfo>)> {
    if kind_from_path(path) == Some(FileKind::Jpeg) {
        let mut f = BufReader::with_capacity(64 * 1024, File::open(path).map_err(|e| ImagingError::io(path, e))?);
        if let Some(h) = jpeg_header(&mut f) {
            let exif = h.exif.and_then(crate::exif_info::info_from_raw);
            let swap = exif.as_ref().is_some_and(|e| e.orientation.swaps_dimensions());
            return Ok(if swap {
                (h.height, h.width, exif)
            } else {
                (h.width, h.height, exif)
            });
        }
    }
    let (w, h) = dimensions(path)?;
    Ok((w, h, None))
}

fn swaps(o: image::metadata::Orientation) -> bool {
    use image::metadata::Orientation as O;
    matches!(o, O::Rotate90 | O::Rotate270 | O::Rotate90FlipH | O::Rotate270FlipH)
}

/// Decodes a still image (or the first frame of an animation).
///
/// With `max_side`, images larger than that on the long side are downscaled right after
/// decoding, and the full-resolution buffer is dropped.
pub fn decode_still(path: &Path, max_side: Option<u32>) -> Result<StillImage> {
    decode_still_with_kind(path, max_side).map(|(img, _)| img)
}

/// [`decode_still`] that also tells whether the file is an animation, from the same open
/// file (the viewer needs both; opening a file twice costs a seek on a hard disk).
pub fn decode_still_with_kind(path: &Path, max_side: Option<u32>) -> Result<(StillImage, ContentKind)> {
    let reader = reader_for(path)?;
    let format = reader.format();
    let file = reader.into_inner();
    let err = |e| ImagingError::decode(path, e);
    let (decoded, kind) = match format {
        Some(ImageFormat::Png) => match image::codecs::png::PngDecoder::with_limits(file, limits()) {
            Ok(d) => {
                let animated = d.is_apng().unwrap_or(false);
                (decode_with(Ok(d)), kind(animated))
            }
            Err(e) => return Err(err(e)),
        },
        Some(ImageFormat::WebP) => match image::codecs::webp::WebPDecoder::new(file) {
            Ok(mut d) => {
                let animated = d.has_animation();
                let _ = d.set_limits(limits());
                (decode_with(Ok(d)), kind(animated))
            }
            Err(e) => return Err(err(e)),
        },
        Some(f) => {
            let mut r = ImageReader::with_format(file, f);
            r.limits(limits());
            let kind = if f == ImageFormat::Gif {
                ContentKind::Animated
            } else {
                ContentKind::Still
            };
            (decode_with(r.into_decoder()), kind)
        }
        None => return Err(ImagingError::Unsupported(path.display().to_string())),
    };
    match decoded {
        Ok((img, orientation, has_alpha)) => Ok((finish(img, orientation, has_alpha, max_side)?, kind)),
        // `image` rejects PNG entries inside ICO files unless they are RGBA.
        Err(e) if format == Some(ImageFormat::Ico) => match ico_largest_png(path) {
            Some(png) => Ok((decode_bytes(&png, Orientation::NORMAL, max_side)?, ContentKind::Still)),
            None => Err(err(e)),
        },
        Err(e) => Err(err(e)),
    }
}

type Decoded = (DynamicImage, image::metadata::Orientation, bool);

fn decode_with<D: ImageDecoder>(decoder: image::ImageResult<D>) -> image::ImageResult<Decoded> {
    let mut decoder = decoder?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let has_alpha = decoder.color_type().has_alpha();
    DynamicImage::from_decoder(decoder).map(|img| (img, orientation, has_alpha))
}

/// Extracts the largest PNG-encoded entry of an ICO file.
fn ico_largest_png(path: &Path) -> Option<Vec<u8>> {
    let data = std::fs::read(path).ok()?;
    ico_png_entry(&data)
}

fn ico_png_entry(data: &[u8]) -> Option<Vec<u8>> {
    const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let u16_at = |o: usize| data.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = u16_at(4)? as usize;
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let e = 6 + i * 16;
        let w = match *data.get(e)? {
            0 => 256,
            v => v as u32,
        };
        let size = u32_at(e + 8)? as usize;
        let offset = u32_at(e + 12)? as usize;
        let bytes = data.get(offset..offset.checked_add(size)?)?;
        if bytes.starts_with(PNG_SIGNATURE) && best.is_none_or(|(bw, _)| w > bw) {
            best = Some((w, bytes));
        }
    }
    best.map(|(_, b)| b.to_vec())
}

/// Decodes from an in-memory encoded buffer (e.g. an embedded EXIF thumbnail).
pub fn decode_bytes(bytes: &[u8], orientation: Orientation, max_side: Option<u32>) -> Result<StillImage> {
    let cursor = std::io::Cursor::new(bytes);
    let reader = ImageReader::new(cursor)
        .with_guessed_format()
        .map_err(|e| ImagingError::io(Path::new("<memory>"), e))?;
    let decoder = reader
        .into_decoder()
        .map_err(|e| ImagingError::decode(Path::new("<memory>"), e))?;
    let has_alpha = decoder.color_type().has_alpha();
    let img = DynamicImage::from_decoder(decoder).map_err(|e| ImagingError::decode(Path::new("<memory>"), e))?;
    finish(img, orientation.to_image(), has_alpha, max_side)
}

/// Downscales to `max_side`, applies the orientation and converts to RGBA.
fn finish(
    img: DynamicImage,
    orientation: image::metadata::Orientation,
    has_alpha: bool,
    max_side: Option<u32>,
) -> Result<StillImage> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err(ImagingError::Empty);
    }
    let (full_w, full_h) = if swaps(orientation) { (h, w) } else { (w, h) };
    let target = max_side.map(|m| fit_within(w, h, m)).unwrap_or((w, h));
    let reduced = target != (w, h);
    let mut out = if reduced {
        downscale_dynamic(img, target.0, target.1)?
    } else {
        img
    };
    out.apply_orientation(orientation);
    let rgba = out.into_rgba8();
    Ok(StillImage {
        image: Rgba::from_image(rgba),
        full_width: full_w,
        full_height: full_h,
        reduced,
        has_alpha,
    })
}

/// Downscales without first expanding RGB to RGBA (saves memory for big photos).
fn downscale_dynamic(img: DynamicImage, w: u32, h: u32) -> Result<DynamicImage> {
    let (sw, sh) = (img.width(), img.height());
    let alg = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
    let mut resizer = Resizer::new();
    let map_err = |e: fast_image_resize::ResizeError| ImagingError::Resize(e.to_string());
    let buf_err = |e: fast_image_resize::ImageBufferError| ImagingError::Resize(e.to_string());
    match img {
        DynamicImage::ImageRgb8(buf) => {
            let src = Image::from_vec_u8(sw, sh, buf.into_raw(), PixelType::U8x3).map_err(buf_err)?;
            let mut dst = Image::new(w, h, PixelType::U8x3);
            resizer.resize(&src, &mut dst, &alg).map_err(map_err)?;
            let out = image::RgbImage::from_raw(w, h, dst.into_vec()).ok_or(ImagingError::Empty)?;
            Ok(DynamicImage::ImageRgb8(out))
        }
        DynamicImage::ImageLuma8(buf) => {
            let src = Image::from_vec_u8(sw, sh, buf.into_raw(), PixelType::U8).map_err(buf_err)?;
            let mut dst = Image::new(w, h, PixelType::U8);
            resizer.resize(&src, &mut dst, &alg).map_err(map_err)?;
            let out = image::GrayImage::from_raw(w, h, dst.into_vec()).ok_or(ImagingError::Empty)?;
            Ok(DynamicImage::ImageLuma8(out))
        }
        other => {
            let rgba = Rgba::from_image(other.into_rgba8());
            let small = crate::resize::resize_rgba_owned(rgba, w, h, ResizeQuality::Fast)?;
            let out = small.into_image().ok_or(ImagingError::Empty)?;
            Ok(DynamicImage::ImageRgba8(out))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(dir: &Path, name: &str, w: u32, h: u32) -> std::path::PathBuf {
        let p = dir.join(name);
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 7]));
        img.save(&p).unwrap();
        p
    }

    #[test]
    fn decodes_png_and_reduces() {
        let dir = tempfile::tempdir().unwrap();
        let p = write_png(dir.path(), "a.png", 400, 200);
        let full = decode_still(&p, None).unwrap();
        assert_eq!((full.image.width, full.image.height), (400, 200));
        assert!(!full.reduced);
        let small = decode_still(&p, Some(100)).unwrap();
        assert_eq!((small.image.width, small.image.height), (100, 50));
        assert_eq!((small.full_width, small.full_height), (400, 200));
        assert!(small.reduced);
        assert_eq!(dimensions(&p).unwrap(), (400, 200));
        assert_eq!(content_kind(&p).unwrap(), ContentKind::Still);
    }

    #[test]
    fn wrong_extension_is_detected_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let p = write_png(dir.path(), "a.png", 8, 8);
        let renamed = dir.path().join("really_png.jpg");
        std::fs::rename(&p, &renamed).unwrap();
        assert_eq!(detect_format(&renamed).unwrap(), ImageFormat::Png);
        assert!(decode_still(&renamed, None).is_ok());
    }

    #[test]
    fn jpeg_header_is_parsed_without_decoding() {
        let mut jpg = Vec::new();
        image::RgbImage::from_pixel(123, 45, image::Rgb([1, 2, 3]))
            .write_to(&mut std::io::Cursor::new(&mut jpg), ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(jpeg_header_dims(&mut std::io::Cursor::new(&jpg)), Some((123, 45)));
        assert_eq!(jpeg_header_dims(&mut std::io::Cursor::new(b"\xFF\xD8\xFF")), None);
        assert_eq!(jpeg_header_dims(&mut std::io::Cursor::new(b"PNG")), None);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.jpg");
        std::fs::write(&p, &jpg).unwrap();
        let (w, h, _) = header_info(&p).unwrap();
        assert_eq!((w, h), (123, 45));

        // Insert an APP1/EXIF segment with orientation 6 (rotate 90°) right after SOI.
        let tiff: &[u8] = &[
            0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, // little endian, IFD at 8
            0x01, 0x00, // one entry
            0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, // Orientation = 6
            0x00, 0x00, 0x00, 0x00, // no next IFD
        ];
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(tiff);
        let mut with_exif = vec![0xFF, 0xD8, 0xFF, 0xE1];
        with_exif.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        with_exif.extend_from_slice(&app1);
        with_exif.extend_from_slice(&jpg[2..]);
        std::fs::write(&p, &with_exif).unwrap();
        let (w, h, exif) = header_info(&p).unwrap();
        assert_eq!((w, h), (45, 123));
        assert_eq!(exif.unwrap().orientation.0, 6);
        // The full decoder agrees.
        let full = decode_still(&p, None).unwrap();
        assert_eq!((full.image.width, full.image.height), (45, 123));
    }

    #[test]
    fn ico_with_rgb_png_entry_decodes() {
        let mut png = Vec::new();
        image::RgbImage::from_pixel(16, 16, image::Rgb([9, 8, 7]))
            .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let mut ico = vec![0, 0, 1, 0, 1, 0];
        ico.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(&png);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("i.ico");
        std::fs::write(&p, &ico).unwrap();
        let img = decode_still(&p, None).unwrap();
        assert_eq!((img.image.width, img.image.height), (16, 16));
        assert_eq!(img.image.get(3, 3), [9, 8, 7, 255]);
        assert!(ico_png_entry(b"garbage").is_none());
    }

    #[test]
    fn broken_file_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("broken.jpg");
        std::fs::write(&p, b"\xFF\xD8\xFF\xE0garbage").unwrap();
        let err = decode_still(&p, None).unwrap_err();
        assert!(!err.short_reason().is_empty());
        assert!(decode_still(&dir.path().join("missing.png"), None).is_err());
    }
}
