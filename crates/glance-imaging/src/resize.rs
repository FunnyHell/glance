use crate::{ImagingError, Result, Rgba};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer, images::Image};

/// Quality of a resize operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeQuality {
    /// Bilinear filter: fast, good for thumbnails and previews.
    Fast,
    /// Lanczos3 filter: slower, used when saving.
    Best,
}

/// Computes the size that fits `(w, h)` inside a square of `max_side`, keeping aspect ratio.
/// Never upscales.
pub fn fit_within(w: u32, h: u32, max_side: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (0, 0);
    }
    let long = w.max(h);
    if long <= max_side {
        return (w, h);
    }
    let scale = max_side as f64 / long as f64;
    let nw = ((w as f64 * scale).round() as u32).max(1);
    let nh = ((h as f64 * scale).round() as u32).max(1);
    (nw, nh)
}

/// Resizes an RGBA image to exactly `(dst_w, dst_h)`.
pub fn resize_rgba(src: &Rgba, dst_w: u32, dst_h: u32, quality: ResizeQuality) -> Result<Rgba> {
    if src.width == 0 || src.height == 0 || dst_w == 0 || dst_h == 0 {
        return Err(ImagingError::Empty);
    }
    if src.width == dst_w && src.height == dst_h {
        return Ok(src.clone());
    }
    let src_img = Image::from_vec_u8(src.width, src.height, src.pixels.clone(), PixelType::U8x4)
        .map_err(|e| ImagingError::Resize(e.to_string()))?;
    resize_image(&src_img, dst_w, dst_h, quality)
}

/// Like [`resize_rgba`] but consumes the source and avoids one copy.
pub fn resize_rgba_owned(src: Rgba, dst_w: u32, dst_h: u32, quality: ResizeQuality) -> Result<Rgba> {
    if src.width == 0 || src.height == 0 || dst_w == 0 || dst_h == 0 {
        return Err(ImagingError::Empty);
    }
    if src.width == dst_w && src.height == dst_h {
        return Ok(src);
    }
    let src_img = Image::from_vec_u8(src.width, src.height, src.pixels, PixelType::U8x4)
        .map_err(|e| ImagingError::Resize(e.to_string()))?;
    resize_image(&src_img, dst_w, dst_h, quality)
}

fn resize_image(src_img: &Image<'_>, dst_w: u32, dst_h: u32, quality: ResizeQuality) -> Result<Rgba> {
    let mut dst = Image::new(dst_w, dst_h, PixelType::U8x4);
    let alg = match quality {
        ResizeQuality::Fast => ResizeAlg::Convolution(FilterType::Bilinear),
        ResizeQuality::Best => ResizeAlg::Convolution(FilterType::Lanczos3),
    };
    let opts = ResizeOptions::new().resize_alg(alg);
    let mut resizer = Resizer::new();
    resizer
        .resize(src_img, &mut dst, &opts)
        .map_err(|e| ImagingError::Resize(e.to_string()))?;
    Ok(Rgba {
        width: dst_w,
        height: dst_h,
        pixels: dst.into_vec(),
    })
}

/// Downscales so that the long side is at most `max_side`. Returns the source if it already fits.
pub fn downscale_to_fit(src: Rgba, max_side: u32, quality: ResizeQuality) -> Result<Rgba> {
    let (w, h) = fit_within(src.width, src.height, max_side);
    if (w, h) == (src.width, src.height) {
        return Ok(src);
    }
    resize_rgba_owned(src, w, h, quality)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_aspect() {
        assert_eq!(fit_within(4000, 3000, 320), (320, 240));
        assert_eq!(fit_within(3000, 4000, 320), (240, 320));
        assert_eq!(fit_within(100, 50, 320), (100, 50));
        assert_eq!(fit_within(10000, 1, 100), (100, 1));
        assert_eq!(fit_within(0, 5, 100), (0, 0));
    }

    #[test]
    fn resize_produces_requested_size() {
        let src = Rgba::filled(64, 32, [10, 20, 30, 255]);
        let out = resize_rgba(&src, 16, 8, ResizeQuality::Fast).unwrap();
        assert_eq!((out.width, out.height), (16, 8));
        assert_eq!(out.pixels.len(), 16 * 8 * 4);
        assert_eq!(out.get(5, 5), [10, 20, 30, 255]);
    }
}
