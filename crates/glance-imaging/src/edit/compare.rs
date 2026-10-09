//! Helpers for comparing two images.

use crate::resize::{ResizeQuality, resize_rgba};
use crate::{ImagingError, Result, Rgba};

/// Per-pixel absolute difference, multiplied by `gain` and clamped. Alpha is opaque.
/// Both images must have the same size.
pub fn difference(a: &Rgba, b: &Rgba, gain: f32) -> Result<Rgba> {
    if a.width != b.width || a.height != b.height {
        return Err(ImagingError::Resize("images differ in size".into()));
    }
    let mut out = Rgba::new(a.width, a.height);
    let gain = gain.max(0.0);
    for ((o, pa), pb) in out
        .pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(a.pixels.as_chunks::<4>().0)
        .zip(b.pixels.as_chunks::<4>().0)
    {
        for c in 0..3 {
            let d = (pa[c] as f32 - pb[c] as f32).abs() * gain;
            o[c] = d.min(255.0) as u8;
        }
        o[3] = 255;
    }
    Ok(out)
}

/// Brings `b` to the size of `a` so they can be compared pixel by pixel. Images of different
/// aspect are stretched: comparison is by relative position, as in the synchronised views.
pub fn match_size(a: &Rgba, b: &Rgba) -> Result<Rgba> {
    if a.width == b.width && a.height == b.height {
        return Ok(b.clone());
    }
    resize_rgba(b, a.width, a.height, ResizeQuality::Best)
}

/// Mean absolute difference per channel (0..=255); 0 means identical.
pub fn mean_difference(a: &Rgba, b: &Rgba) -> Result<f64> {
    let d = difference(a, b, 1.0)?;
    let n = (d.width as u64 * d.height as u64 * 3).max(1);
    let sum: u64 = d
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64)
        .sum();
    Ok(sum as f64 / n as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difference_is_amplified_and_clamped() {
        let a = Rgba::filled(2, 2, [100, 100, 100, 255]);
        let mut b = a.clone();
        b.put(1, 1, [110, 90, 200, 255]);
        let d = difference(&a, &b, 4.0).unwrap();
        assert_eq!(d.get(0, 0), [0, 0, 0, 255]);
        assert_eq!(d.get(1, 1), [40, 40, 255, 255]);
        assert!(difference(&a, &Rgba::new(3, 2), 1.0).is_err());
    }

    #[test]
    fn identical_images_have_zero_mean() {
        let a = Rgba::filled(4, 4, [1, 2, 3, 255]);
        assert_eq!(mean_difference(&a, &a).unwrap(), 0.0);
        let b = match_size(&a, &Rgba::filled(8, 8, [1, 2, 3, 255])).unwrap();
        assert_eq!((b.width, b.height), (4, 4));
        assert!(mean_difference(&a, &b).unwrap() < 1.0);
    }
}
