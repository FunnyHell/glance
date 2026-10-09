//! Colour corrections. All parameters are neutral at their default values.

use crate::Rgba;
use rayon::prelude::*;

/// A set of colour corrections, applied in a fixed order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorAdjust {
    /// -1..1
    pub brightness: f32,
    /// -1..1
    pub contrast: f32,
    /// -1..1 (-1 = greyscale)
    pub saturation: f32,
    /// Stops, -3..3
    pub exposure: f32,
    /// 0.2..5, 1 = neutral
    pub gamma: f32,
    /// -1 (cool) .. 1 (warm)
    pub temperature: f32,
    /// -1 (green) .. 1 (magenta)
    pub tint: f32,
    /// -1..1, lifts or deepens dark tones
    pub shadows: f32,
    /// -1..1, raises or recovers bright tones
    pub highlights: f32,
    /// 0..1
    pub sharpen: f32,
    /// -1..1 (positive darkens the corners)
    pub vignette: f32,
    /// Input black and white points per channel (levels), 0..255.
    pub black: [u8; 3],
    pub white: [u8; 3],
}

impl Default for ColorAdjust {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            exposure: 0.0,
            gamma: 1.0,
            temperature: 0.0,
            tint: 0.0,
            shadows: 0.0,
            highlights: 0.0,
            sharpen: 0.0,
            vignette: 0.0,
            black: [0; 3],
            white: [255; 3],
        }
    }
}

impl ColorAdjust {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    /// Per-channel curve covering levels, exposure, brightness, contrast, gamma and white balance.
    fn luts(&self) -> [[u8; 256]; 3] {
        let gain = 2f32.powf(self.exposure);
        let wb = [
            1.0 + 0.2 * self.temperature,
            1.0 - 0.15 * self.tint,
            1.0 - 0.2 * self.temperature,
        ];
        let inv_gamma = 1.0 / self.gamma.clamp(0.05, 20.0);
        let mut luts = [[0u8; 256]; 3];
        for (c, lut) in luts.iter_mut().enumerate() {
            let lo = self.black[c] as f32 / 255.0;
            let hi = (self.white[c] as f32 / 255.0).max(lo + 1.0 / 255.0);
            for (i, out) in lut.iter_mut().enumerate() {
                let mut v = i as f32 / 255.0;
                v = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
                v *= gain * wb[c];
                v = if self.brightness >= 0.0 {
                    v + self.brightness * (1.0 - v.min(1.0))
                } else {
                    v * (1.0 + self.brightness)
                };
                v = (v - 0.5) * (1.0 + self.contrast) + 0.5;
                v = v.clamp(0.0, 1.0).powf(inv_gamma);
                *out = (v * 255.0 + 0.5) as u8;
            }
        }
        luts
    }

    /// Applies the corrections, returning a new image.
    pub fn apply(&self, src: &Rgba) -> Rgba {
        if self.is_neutral() {
            return src.clone();
        }
        let luts = self.luts();
        let mut out = src.clone();
        let (sat, sh, hl) = (self.saturation, self.shadows, self.highlights);
        let per_pixel = sat != 0.0 || sh != 0.0 || hl != 0.0;
        let stride = src.width as usize * 4;
        out.pixels.par_chunks_mut(stride.max(4)).for_each(|row| {
            for px in row.as_chunks_mut::<4>().0 {
                let mut rgb = [
                    luts[0][px[0] as usize] as f32,
                    luts[1][px[1] as usize] as f32,
                    luts[2][px[2] as usize] as f32,
                ];
                if per_pixel {
                    let lum = (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]) / 255.0;
                    let lift = sh * 0.5 * (1.0 - lum).powi(2) + hl * 0.5 * lum.powi(2);
                    for v in &mut rgb {
                        let mut x = *v / 255.0;
                        x = lum + (x - lum) * (1.0 + sat);
                        x += lift;
                        *v = x.clamp(0.0, 1.0) * 255.0;
                    }
                }
                px[0] = rgb[0] as u8;
                px[1] = rgb[1] as u8;
                px[2] = rgb[2] as u8;
            }
        });
        if self.sharpen > 0.0 {
            out = sharpen(&out, self.sharpen);
        }
        if self.vignette != 0.0 {
            vignette(&mut out, self.vignette);
        }
        out
    }
}

/// Unsharp mask with a 3×3 box blur.
pub fn sharpen(src: &Rgba, amount: f32) -> Rgba {
    let (w, h) = (src.width as i64, src.height as i64);
    if w < 3 || h < 3 {
        return src.clone();
    }
    let amount = amount.clamp(0.0, 2.0) * 1.5;
    let mut out = src.clone();
    let stride = w as usize * 4;
    out.pixels.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
        let y = y as i64;
        for x in 0..w {
            for c in 0..3 {
                let mut sum = 0u32;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let sx = (x + dx).clamp(0, w - 1) as usize;
                        let sy = (y + dy).clamp(0, h - 1) as usize;
                        sum += src.pixels[(sy * w as usize + sx) * 4 + c] as u32;
                    }
                }
                let orig = src.pixels[(y as usize * w as usize + x as usize) * 4 + c] as f32;
                let blur = sum as f32 / 9.0;
                row[x as usize * 4 + c] = (orig + (orig - blur) * amount).clamp(0.0, 255.0) as u8;
            }
        }
    });
    out
}

/// Darkens (positive) or brightens (negative) towards the corners.
pub fn vignette(img: &mut Rgba, strength: f32) {
    let (w, h) = (img.width as f32, img.height as f32);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let norm = (cx * cx + cy * cy).max(1.0);
    let stride = img.width as usize * 4;
    img.pixels
        .par_chunks_mut(stride.max(4))
        .enumerate()
        .for_each(|(y, row)| {
            let dy = y as f32 + 0.5 - cy;
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let dx = x as f32 + 0.5 - cx;
                let r2 = (dx * dx + dy * dy) / norm;
                let f = (1.0 - strength * r2 * r2.sqrt()).clamp(0.0, 2.0);
                for v in &mut px[..3] {
                    *v = (*v as f32 * f).clamp(0.0, 255.0) as u8;
                }
            }
        });
}

/// Per-channel black and white points that clip `clip` of the pixels on each side.
pub fn auto_levels(img: &Rgba, clip: f32) -> ([u8; 3], [u8; 3]) {
    let mut hist = [[0u64; 256]; 3];
    for px in img.pixels.as_chunks::<4>().0 {
        for c in 0..3 {
            hist[c][px[c] as usize] += 1;
        }
    }
    let total = (img.width as u64 * img.height as u64).max(1);
    let cut = (total as f64 * clip.clamp(0.0, 0.2) as f64) as u64;
    let mut black = [0u8; 3];
    let mut white = [255u8; 3];
    for c in 0..3 {
        let mut acc = 0;
        for (i, n) in hist[c].iter().enumerate() {
            acc += n;
            if acc > cut {
                black[c] = i as u8;
                break;
            }
        }
        acc = 0;
        for (i, n) in hist[c].iter().enumerate().rev() {
            acc += n;
            if acc > cut {
                white[c] = i as u8;
                break;
            }
        }
        if white[c] <= black[c] {
            black[c] = 0;
            white[c] = 255;
        }
    }
    (black, white)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> Rgba {
        let mut img = Rgba::new(16, 1);
        for x in 0..16 {
            let v = (x * 16) as u8;
            img.put(x, 0, [v, v, v, 255]);
        }
        img
    }

    #[test]
    fn neutral_is_identity() {
        let img = gradient();
        assert_eq!(ColorAdjust::default().apply(&img), img);
    }

    #[test]
    fn brightness_and_exposure_raise_values() {
        let img = gradient();
        let a = ColorAdjust {
            brightness: 0.5,
            ..Default::default()
        };
        let out = a.apply(&img);
        assert!(out.get(4, 0)[0] > img.get(4, 0)[0]);
        let e = ColorAdjust {
            exposure: -1.0,
            ..Default::default()
        };
        assert!(e.apply(&img).get(10, 0)[0] < img.get(10, 0)[0]);
    }

    #[test]
    fn saturation_minus_one_is_grey() {
        let img = Rgba::filled(2, 2, [200, 50, 50, 255]);
        let a = ColorAdjust {
            saturation: -1.0,
            ..Default::default()
        };
        let p = a.apply(&img).get(0, 0);
        assert!(p[0].abs_diff(p[1]) <= 1 && p[1].abs_diff(p[2]) <= 1);
    }

    #[test]
    fn temperature_shifts_red_blue() {
        let img = Rgba::filled(1, 1, [128, 128, 128, 255]);
        let warm = ColorAdjust {
            temperature: 1.0,
            ..Default::default()
        }
        .apply(&img)
        .get(0, 0);
        assert!(warm[0] > warm[2]);
    }

    #[test]
    fn auto_levels_stretch_range() {
        let mut img = Rgba::new(10, 1);
        for x in 0..10 {
            let v = 100 + x as u8 * 5;
            img.put(x, 0, [v, v, v, 255]);
        }
        let (b, w) = auto_levels(&img, 0.0);
        assert_eq!((b[0], w[0]), (100, 145));
        let out = ColorAdjust {
            black: b,
            white: w,
            ..Default::default()
        }
        .apply(&img);
        assert_eq!(out.get(0, 0)[0], 0);
        assert_eq!(out.get(9, 0)[0], 255);
    }

    #[test]
    fn vignette_darkens_corners_only() {
        let mut img = Rgba::filled(21, 21, [200, 200, 200, 255]);
        vignette(&mut img, 1.0);
        assert!(img.get(0, 0)[0] < 150);
        assert!(img.get(10, 10)[0] >= 199);
    }

    #[test]
    fn sharpen_increases_edge_contrast() {
        let mut img = Rgba::filled(6, 6, [100, 100, 100, 255]);
        for y in 0..6 {
            for x in 3..6 {
                img.put(x, y, [200, 200, 200, 255]);
            }
        }
        let s = sharpen(&img, 1.0);
        assert!(s.get(3, 3)[0] > 200);
        assert!(s.get(2, 3)[0] < 100);
    }
}
