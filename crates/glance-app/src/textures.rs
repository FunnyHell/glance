//! GPU-side images: levels of detail split into tiles that respect the texture size limit.

use eframe::egui::{self, Color32, ColorImage, Mesh, Pos2, Rect, TextureHandle, TextureOptions, pos2};
use glance_imaging::Rgba;

/// Converts straight-alpha RGBA to egui's premultiplied colors.
pub fn to_color_image(img: &Rgba) -> ColorImage {
    sub_color_image(img, 0, 0, img.width, img.height)
}

/// Copies a sub-rectangle into a [`ColorImage`].
pub fn sub_color_image(img: &Rgba, x0: u32, y0: u32, w: u32, h: u32) -> ColorImage {
    let mut pixels = Vec::with_capacity(w as usize * h as usize);
    let stride = img.width as usize * 4;
    for y in y0..y0 + h {
        let row = &img.pixels[y as usize * stride + x0 as usize * 4..y as usize * stride + (x0 + w) as usize * 4];
        for p in row.as_chunks::<4>().0 {
            pixels.push(if p[3] == 255 {
                Color32::from_rgb(p[0], p[1], p[2])
            } else {
                Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])
            });
        }
    }
    ColorImage::new([w as usize, h as usize], pixels)
}

/// A tile prepared on a worker thread, waiting for upload.
pub struct PreparedTile {
    pub x: u32,
    pub y: u32,
    pub image: ColorImage,
}

/// A level prepared on a worker thread.
pub struct PreparedLevel {
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<PreparedTile>,
}

impl PreparedLevel {
    /// Splits an image into tiles no larger than `max_side`.
    pub fn from_rgba(img: &Rgba, max_side: u32) -> Self {
        let max_side = max_side.max(256);
        let mut tiles = Vec::new();
        let mut y = 0;
        while y < img.height {
            let h = (img.height - y).min(max_side);
            let mut x = 0;
            while x < img.width {
                let w = (img.width - x).min(max_side);
                tiles.push(PreparedTile {
                    x,
                    y,
                    image: sub_color_image(img, x, y, w, h),
                });
                x += w;
            }
            y += h;
        }
        Self {
            width: img.width,
            height: img.height,
            tiles,
        }
    }
}

struct Tile {
    tex: TextureHandle,
    /// Position and size inside the level, in level pixels.
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

/// One uploaded level of detail.
pub struct Level {
    pub width: u32,
    pub height: u32,
    tiles: Vec<Tile>,
}

impl Level {
    pub fn upload(ctx: &egui::Context, name: &str, prepared: PreparedLevel) -> Self {
        let tiles = prepared
            .tiles
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                let w = t.image.width() as u32;
                let h = t.image.height() as u32;
                Tile {
                    tex: ctx.load_texture(format!("{name}#{i}"), t.image, TextureOptions::LINEAR),
                    x: t.x,
                    y: t.y,
                    w,
                    h,
                }
            })
            .collect();
        Self {
            width: prepared.width,
            height: prepared.height,
            tiles,
        }
    }

    pub fn byte_size(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// Maps a point in *unrotated full-resolution image* coordinates to the screen.
pub trait ImageToScreen {
    fn map(&self, p: Pos2) -> Pos2;
}

impl<F: Fn(Pos2) -> Pos2> ImageToScreen for F {
    fn map(&self, p: Pos2) -> Pos2 {
        self(p)
    }
}

/// Draws a level so that it covers the full-resolution image area `(full_w, full_h)`.
/// `to_screen` maps full-resolution image coordinates to screen points (rotation included).
pub fn paint_level(
    painter: &egui::Painter,
    level: &Level,
    full_w: u32,
    full_h: u32,
    to_screen: &dyn ImageToScreen,
    tint: Color32,
) {
    let sx = full_w as f32 / level.width.max(1) as f32;
    let sy = full_h as f32 / level.height.max(1) as f32;
    let clip = painter.clip_rect();
    for t in &level.tiles {
        let x0 = t.x as f32 * sx;
        let y0 = t.y as f32 * sy;
        let x1 = (t.x + t.w) as f32 * sx;
        let y1 = (t.y + t.h) as f32 * sy;
        let corners = [
            to_screen.map(pos2(x0, y0)),
            to_screen.map(pos2(x1, y0)),
            to_screen.map(pos2(x1, y1)),
            to_screen.map(pos2(x0, y1)),
        ];
        let bounds = Rect::from_points(&corners);
        if !bounds.intersects(clip) {
            continue;
        }
        paint_quad(painter, t.tex.id(), corners, tint);
    }
}

/// Paints a texture onto an arbitrary quad (corners clockwise from the texture's top-left).
pub fn paint_quad(painter: &egui::Painter, tex: egui::TextureId, corners: [Pos2; 4], tint: Color32) {
    let mut mesh = Mesh::with_texture(tex);
    let uvs = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
    for (p, uv) in corners.iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: *p,
            uv,
            color: tint,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

/// Paints a texture sub-rectangle `uv` into the axis-aligned `dest`, turned by quarter turns
/// clockwise.
pub fn paint_quad_uv(painter: &egui::Painter, tex: egui::TextureId, dest: Rect, uv: Rect, quarters: u8, tint: Color32) {
    let corners = [
        dest.left_top(),
        dest.right_top(),
        dest.right_bottom(),
        dest.left_bottom(),
    ];
    let uvs = [uv.left_top(), uv.right_top(), uv.right_bottom(), uv.left_bottom()];
    let q = (quarters % 4) as usize;
    let mut mesh = Mesh::with_texture(tex);
    for (i, p) in corners.iter().enumerate() {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: *p,
            uv: uvs[(i + 4 - q) % 4],
            color: tint,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

/// A tiny checkerboard texture for transparent images.
pub fn checker_texture(ctx: &egui::Context) -> TextureHandle {
    let size = 16;
    let mut pixels = Vec::with_capacity(size * size);
    for y in 0..size {
        for x in 0..size {
            let dark = (x / 8 + y / 8) % 2 == 0;
            pixels.push(if dark {
                Color32::from_gray(60)
            } else {
                Color32::from_gray(90)
            });
        }
    }
    ctx.load_texture(
        "checker",
        ColorImage::new([size, size], pixels),
        TextureOptions {
            wrap_mode: egui::TextureWrapMode::Repeat,
            ..TextureOptions::NEAREST
        },
    )
}

/// Paints the checkerboard over an axis-aligned screen rectangle.
pub fn paint_checker(painter: &egui::Painter, checker: &TextureHandle, rect: Rect) {
    let cell = 16.0;
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(rect.width() / cell, rect.height() / cell));
    painter.image(checker.id(), rect, uv, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_image() {
        let img = Rgba::filled(700, 300, [1, 2, 3, 255]);
        let lvl = PreparedLevel::from_rgba(&img, 256);
        assert_eq!(lvl.tiles.len(), 3 * 2);
        let area: usize = lvl.tiles.iter().map(|t| t.image.width() * t.image.height()).sum();
        assert_eq!(area, 700 * 300);
        let last = lvl.tiles.last().unwrap();
        assert_eq!((last.x, last.y), (512, 256));
        assert_eq!((last.image.width(), last.image.height()), (188, 44));
    }

    #[test]
    fn alpha_is_premultiplied() {
        let img = Rgba::filled(1, 1, [200, 100, 50, 128]);
        let c = to_color_image(&img);
        let px = c.pixels[0];
        assert_eq!(px.a(), 128);
        assert!(px.r() <= 101);
    }
}
