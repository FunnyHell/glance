//! Lossless geometric transforms.

use crate::Rgba;

/// Rotates 90° clockwise.
pub fn rotate90_cw(src: &Rgba) -> Rgba {
    let (w, h) = (src.width, src.height);
    let mut dst = Rgba::new(h, w);
    for y in 0..h {
        for x in 0..w {
            dst.put(h - 1 - y, x, src.get(x, y));
        }
    }
    dst
}

/// Rotates 90° counter-clockwise.
pub fn rotate90_ccw(src: &Rgba) -> Rgba {
    let (w, h) = (src.width, src.height);
    let mut dst = Rgba::new(h, w);
    for y in 0..h {
        for x in 0..w {
            dst.put(y, w - 1 - x, src.get(x, y));
        }
    }
    dst
}

/// Rotates 180°.
pub fn rotate180(src: &Rgba) -> Rgba {
    let mut dst = src.clone();
    let px: Vec<[u8; 4]> = src
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .rev()
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect();
    for (i, p) in px.into_iter().enumerate() {
        dst.pixels[i * 4..i * 4 + 4].copy_from_slice(&p);
    }
    dst
}

/// Mirrors left-right.
pub fn flip_horizontal(src: &Rgba) -> Rgba {
    let mut dst = src.clone();
    let row = src.width as usize * 4;
    for line in dst.pixels.chunks_exact_mut(row) {
        let mut px: Vec<[u8; 4]> = line
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        px.reverse();
        for (i, p) in px.into_iter().enumerate() {
            line[i * 4..i * 4 + 4].copy_from_slice(&p);
        }
    }
    dst
}

/// Mirrors top-bottom.
pub fn flip_vertical(src: &Rgba) -> Rgba {
    let row = src.width as usize * 4;
    let mut pixels = Vec::with_capacity(src.pixels.len());
    for line in src.pixels.chunks_exact(row).rev() {
        pixels.extend_from_slice(line);
    }
    Rgba {
        width: src.width,
        height: src.height,
        pixels,
    }
}

/// Rotates by quarter turns clockwise (0..=3).
pub fn rotate_quarters(src: &Rgba, quarters: u8) -> Rgba {
    match quarters % 4 {
        1 => rotate90_cw(src),
        2 => rotate180(src),
        3 => rotate90_ccw(src),
        _ => src.clone(),
    }
}

/// Cuts out a rectangle (clamped to the image).
pub fn crop(src: &Rgba, r: crate::edit::region::IRect) -> Rgba {
    let mut out = Rgba::new(r.w, r.h);
    let row = r.w as usize * 4;
    for y in 0..r.h {
        let s = src.idx(r.x, r.y + y);
        let d = (y as usize) * row;
        out.pixels[d..d + row].copy_from_slice(&src.pixels[s..s + row]);
    }
    out
}

/// Size of the largest axis-aligned rectangle inside a `w`×`h` rectangle rotated by `angle`
/// radians (no empty corners).
pub fn inscribed_size(w: f32, h: f32, angle: f32) -> (f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (0.0, 0.0);
    }
    let (sin_a, cos_a) = (angle.sin().abs(), angle.cos().abs());
    let width_longer = w >= h;
    let (long, short) = if width_longer { (w, h) } else { (h, w) };
    if short <= 2.0 * sin_a * cos_a * long || (sin_a - cos_a).abs() < 1e-6 {
        let x = 0.5 * short;
        if width_longer {
            (x / sin_a.max(1e-6), x / cos_a.max(1e-6))
        } else {
            (x / cos_a.max(1e-6), x / sin_a.max(1e-6))
        }
    } else {
        let cos_2a = cos_a * cos_a - sin_a * sin_a;
        ((w * cos_a - h * sin_a) / cos_2a, (h * cos_a - w * sin_a) / cos_2a)
    }
}

/// Bilinear sample with edge clamping.
fn sample(src: &Rgba, x: f32, y: f32) -> [u8; 4] {
    let x = x.clamp(0.0, src.width as f32 - 1.0);
    let y = y.clamp(0.0, src.height as f32 - 1.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(src.width - 1), (y0 + 1).min(src.height - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (a, b, c, d) = (src.get(x0, y0), src.get(x1, y0), src.get(x0, y1), src.get(x1, y1));
    let mut out = [0u8; 4];
    for i in 0..4 {
        let top = a[i] as f32 * (1.0 - fx) + b[i] as f32 * fx;
        let bot = c[i] as f32 * (1.0 - fx) + d[i] as f32 * fx;
        out[i] = (top * (1.0 - fy) + bot * fy + 0.5) as u8;
    }
    out
}

/// Rotates by `degrees` (positive = clockwise) and crops away the empty corners.
pub fn straighten(src: &Rgba, degrees: f32) -> Rgba {
    if degrees.abs() < 0.01 {
        return src.clone();
    }
    let a = degrees.to_radians();
    let (w, h) = (src.width as f32, src.height as f32);
    let (ow, oh) = inscribed_size(w, h, a);
    let (ow, oh) = ((ow.floor() as u32).max(1), (oh.floor() as u32).max(1));
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (ocx, ocy) = (ow as f32 / 2.0, oh as f32 / 2.0);
    let (sin, cos) = a.sin_cos();
    let mut out = Rgba::new(ow, oh);
    for y in 0..oh {
        for x in 0..ow {
            // Inverse rotation from the output pixel centre to the source.
            let (dx, dy) = (x as f32 + 0.5 - ocx, y as f32 + 0.5 - ocy);
            let sx = cos * dx + sin * dy + cx - 0.5;
            let sy = -sin * dx + cos * dy + cy - 0.5;
            out.put(x, y, sample(src, sx, sy));
        }
    }
    out
}

/// Maps a point through [`straighten`] (for moving drawn objects along).
pub fn straighten_point(p: (f32, f32), w: f32, h: f32, degrees: f32) -> (f32, f32) {
    let a = degrees.to_radians();
    let (ow, oh) = inscribed_size(w, h, a);
    let (sin, cos) = a.sin_cos();
    let (dx, dy) = (p.0 - w / 2.0, p.1 - h / 2.0);
    (
        cos * dx - sin * dy + ow.floor() / 2.0,
        sin * dx + cos * dy + oh.floor() / 2.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Rgba {
        // 3x2:  A B C
        //       D E F
        let mut img = Rgba::new(3, 2);
        for (i, (x, y)) in [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)].into_iter().enumerate() {
            img.put(x, y, [i as u8, 0, 0, 255]);
        }
        img
    }

    fn ids(img: &Rgba) -> Vec<u8> {
        img.pixels.as_chunks::<4>().0.iter().map(|c| c[0]).collect()
    }

    #[test]
    fn rotations() {
        let s = sample();
        let cw = rotate90_cw(&s);
        assert_eq!((cw.width, cw.height), (2, 3));
        assert_eq!(ids(&cw), vec![3, 0, 4, 1, 5, 2]);
        let ccw = rotate90_ccw(&s);
        assert_eq!(ids(&ccw), vec![2, 5, 1, 4, 0, 3]);
        assert_eq!(ids(&rotate180(&s)), vec![5, 4, 3, 2, 1, 0]);
        assert_eq!(rotate90_ccw(&rotate90_cw(&s)), s);
        assert_eq!(rotate_quarters(&s, 4), s);
    }

    #[test]
    fn straighten_has_no_empty_corners() {
        let img = Rgba::filled(200, 100, [9, 9, 9, 255]);
        let out = straighten(&img, 10.0);
        assert!(out.width < 200 && out.height < 100);
        for (x, y) in [
            (0, 0),
            (out.width - 1, 0),
            (0, out.height - 1),
            (out.width - 1, out.height - 1),
        ] {
            assert_eq!(out.get(x, y), [9, 9, 9, 255]);
        }
        assert_eq!(straighten(&img, 0.0), img);
        // The centre stays the centre.
        let c = straighten_point((100.0, 50.0), 200.0, 100.0, 10.0);
        assert!((c.0 - out.width as f32 / 2.0).abs() < 1.0 && (c.1 - out.height as f32 / 2.0).abs() < 1.0);
    }

    #[test]
    fn crop_copies_the_area() {
        let s = sample();
        let c = crop(&s, crate::edit::region::IRect { x: 1, y: 0, w: 2, h: 2 });
        assert_eq!(ids(&c), vec![1, 2, 4, 5]);
    }

    #[test]
    fn flips() {
        let s = sample();
        assert_eq!(ids(&flip_horizontal(&s)), vec![2, 1, 0, 5, 4, 3]);
        assert_eq!(ids(&flip_vertical(&s)), vec![3, 4, 5, 0, 1, 2]);
        assert_eq!(flip_vertical(&flip_vertical(&s)), s);
    }
}
