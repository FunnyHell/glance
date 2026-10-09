//! Operations on a rectangular area: fill, pixelate, blur (hiding private data).

use crate::Rgba;

/// An integer rectangle in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl IRect {
    /// From float corners, clamped to the image. `None` if empty.
    pub fn from_f32(x0: f32, y0: f32, x1: f32, y1: f32, img_w: u32, img_h: u32) -> Option<Self> {
        let (lx, hx) = (x0.min(x1), x0.max(x1));
        let (ly, hy) = (y0.min(y1), y0.max(y1));
        let lx = lx.floor().clamp(0.0, img_w as f32) as u32;
        let ly = ly.floor().clamp(0.0, img_h as f32) as u32;
        let hx = hx.ceil().clamp(0.0, img_w as f32) as u32;
        let hy = hy.ceil().clamp(0.0, img_h as f32) as u32;
        (hx > lx && hy > ly).then_some(Self {
            x: lx,
            y: ly,
            w: hx - lx,
            h: hy - ly,
        })
    }
}

pub fn fill(img: &mut Rgba, r: IRect, color: [u8; 4]) {
    let a = color[3] as u32;
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let p = img.get(x, y);
            let mut o = p;
            for c in 0..3 {
                o[c] = ((color[c] as u32 * a + p[c] as u32 * (255 - a)) / 255) as u8;
            }
            o[3] = p[3].max(color[3]);
            img.put(x, y, o);
        }
    }
}

/// Replaces blocks of `block`×`block` pixels by their average.
pub fn pixelate(img: &mut Rgba, r: IRect, block: u32) {
    let block = block.max(2);
    let mut by = r.y;
    while by < r.y + r.h {
        let bh = block.min(r.y + r.h - by);
        let mut bx = r.x;
        while bx < r.x + r.w {
            let bw = block.min(r.x + r.w - bx);
            let mut sum = [0u64; 4];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let p = img.get(x, y);
                    for c in 0..4 {
                        sum[c] += p[c] as u64;
                    }
                }
            }
            let n = (bw * bh) as u64;
            let avg = [
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                (sum[3] / n) as u8,
            ];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    img.put(x, y, avg);
                }
            }
            bx += bw;
        }
        by += bh;
    }
}

/// Approximate gaussian blur inside the rectangle: three box blur passes.
pub fn blur(img: &mut Rgba, r: IRect, radius: u32) {
    let radius = radius.max(1) as i64;
    let (w, h) = (r.w as usize, r.h as usize);
    let mut buf: Vec<[f32; 4]> = Vec::with_capacity(w * h);
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let p = img.get(x, y);
            buf.push([p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32]);
        }
    }
    let mut tmp = buf.clone();
    for _ in 0..3 {
        box_pass(&buf, &mut tmp, w, h, radius, true);
        box_pass(&tmp, &mut buf, w, h, radius, false);
    }
    let mut i = 0;
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let v = buf[i];
            img.put(x, y, [v[0] as u8, v[1] as u8, v[2] as u8, v[3] as u8]);
            i += 1;
        }
    }
}

fn box_pass(src: &[[f32; 4]], dst: &mut [[f32; 4]], w: usize, h: usize, radius: i64, horizontal: bool) {
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    for line in 0..lines {
        let mut acc = [0f32; 4];
        let clampi = |i: i64| i.clamp(0, len as i64 - 1) as usize;
        for i in -radius..=radius {
            let v = src[at(line, clampi(i))];
            for c in 0..4 {
                acc[c] += v[c];
            }
        }
        let n = (2 * radius + 1) as f32;
        for i in 0..len {
            let o = &mut dst[at(line, i)];
            for c in 0..4 {
                o[c] = acc[c] / n;
            }
            let add = src[at(line, clampi(i as i64 + radius + 1))];
            let sub = src[at(line, clampi(i as i64 - radius))];
            for c in 0..4 {
                acc[c] += add[c] - sub[c];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker() -> Rgba {
        let mut img = Rgba::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                img.put(x, y, [v, v, v, 255]);
            }
        }
        img
    }

    #[test]
    fn rect_is_clamped() {
        assert_eq!(
            IRect::from_f32(-5.0, 2.0, 3.5, 20.0, 8, 8),
            Some(IRect { x: 0, y: 2, w: 4, h: 6 })
        );
        assert_eq!(IRect::from_f32(9.0, 9.0, 12.0, 12.0, 8, 8), None);
    }

    #[test]
    fn pixelate_averages_blocks_only_inside() {
        let mut img = checker();
        pixelate(&mut img, IRect { x: 0, y: 0, w: 4, h: 4 }, 4);
        let p = img.get(1, 1)[0];
        assert!((126..=128).contains(&p));
        assert_eq!(img.get(1, 1), img.get(3, 3));
        assert_eq!(img.get(5, 5)[0], 0);
    }

    #[test]
    fn blur_smooths_and_fill_paints() {
        let mut img = checker();
        blur(&mut img, IRect { x: 0, y: 0, w: 8, h: 8 }, 2);
        let p = img.get(4, 4)[0];
        assert!((100..=155).contains(&p), "{p}");
        fill(&mut img, IRect { x: 1, y: 1, w: 2, h: 2 }, [255, 0, 0, 255]);
        assert_eq!(img.get(2, 2), [255, 0, 0, 255]);
    }
}
