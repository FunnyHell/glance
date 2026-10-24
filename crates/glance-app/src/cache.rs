//! In-memory caches of uploaded images and thumbnails with LRU eviction.

use crate::textures::Level;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A decoded image on the GPU.
pub struct CachedImage {
    /// Display levels, largest first (screen-sized preview and a small one).
    pub levels: Vec<Level>,
    /// Full resolution, loaded on demand when zooming past the preview.
    pub full: Option<Level>,
    pub full_width: u32,
    pub full_height: u32,
    /// True when the display levels are smaller than the original.
    pub reduced: bool,
    pub animated: bool,
    pub has_alpha: bool,
    last_used: u64,
}

impl CachedImage {
    pub fn new(
        levels: Vec<Level>,
        full_width: u32,
        full_height: u32,
        reduced: bool,
        animated: bool,
        has_alpha: bool,
    ) -> Self {
        Self {
            levels,
            full: None,
            full_width,
            full_height,
            reduced,
            animated,
            has_alpha,
            last_used: 0,
        }
    }

    pub fn byte_size(&self) -> usize {
        self.levels.iter().map(Level::byte_size).sum::<usize>() + self.full.as_ref().map_or(0, Level::byte_size)
    }

    /// The smallest level whose width still covers `display_px` physical pixels.
    pub fn best_level(&self, display_px: f32) -> Option<&Level> {
        let mut candidates: Vec<&Level> = self.levels.iter().chain(self.full.iter()).collect();
        candidates.sort_by_key(|l| l.width);
        candidates
            .iter()
            .find(|l| l.width as f32 >= display_px * 0.98)
            .or(candidates.last())
            .copied()
    }

    /// True when showing at `display_px` would need more detail than the display levels have.
    pub fn needs_full(&self, display_px: f32) -> bool {
        let best = self.levels.first().map_or(0, |l| l.width);
        self.reduced && display_px > best as f32 * 1.02
    }
}

/// Images outside the preload window kept for quick returns.
const RECENT_EXTRA: usize = 3;

/// Decoded images, bounded by a byte budget.
pub struct ImageCache {
    map: HashMap<PathBuf, CachedImage>,
    budget: usize,
    tick: u64,
}

impl ImageCache {
    pub fn new(budget: usize) -> Self {
        Self {
            map: HashMap::new(),
            budget,
            tick: 0,
        }
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
    }

    pub fn get(&mut self, path: &Path) -> Option<&mut CachedImage> {
        self.tick += 1;
        let tick = self.tick;
        let c = self.map.get_mut(path)?;
        c.last_used = tick;
        Some(c)
    }

    pub fn peek(&self, path: &Path) -> Option<&CachedImage> {
        self.map.get(path)
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.map.contains_key(path)
    }

    pub fn insert(&mut self, path: PathBuf, mut img: CachedImage) {
        self.tick += 1;
        img.last_used = self.tick;
        self.map.insert(path, img);
    }

    pub fn remove(&mut self, path: &Path) {
        self.map.remove(path);
    }

    pub fn total_bytes(&self) -> usize {
        self.map.values().map(CachedImage::byte_size).sum()
    }

    /// Drops every image except `keep`.
    pub fn retain_only(&mut self, keep: Option<&Path>) {
        self.map.retain(|p, _| Some(p.as_path()) == keep);
    }

    /// Drops full-resolution levels of every image except `keep`.
    pub fn drop_full_except(&mut self, keep: &Path) {
        for (p, c) in &mut self.map {
            if p != keep {
                c.full = None;
            }
        }
    }

    /// Evicts least recently used images until the budget is met. `protect` is ordered by
    /// importance; protected images are evicted last, from the least important. Besides the
    /// protected ones only [`RECENT_EXTRA`] recently shown images are kept, so memory does
    /// not grow with every picture flipped past.
    pub fn evict(&mut self, protect: &[PathBuf]) {
        let mut total = self.total_bytes();
        let mut unprotected: Vec<(u64, PathBuf)> = self
            .map
            .iter()
            .filter(|(p, _)| !protect.contains(p))
            .map(|(p, c)| (c.last_used, p.clone()))
            .collect();
        if total <= self.budget && unprotected.len() <= RECENT_EXTRA {
            return;
        }
        unprotected.sort();
        let mut extra = unprotected.len();
        for (_, p) in unprotected {
            if total <= self.budget && extra <= RECENT_EXTRA {
                return;
            }
            extra -= 1;
            if let Some(c) = self.map.remove(&p) {
                total -= c.byte_size();
            }
        }
        // Still over budget: drop full levels, then protected images from the far end.
        for p in protect.iter().rev() {
            if total <= self.budget {
                return;
            }
            if let Some(c) = self.map.get_mut(p)
                && let Some(full) = c.full.take()
            {
                total -= full.byte_size();
            }
        }
        for p in protect.iter().skip(1).rev() {
            if total <= self.budget {
                return;
            }
            if let Some(c) = self.map.remove(p) {
                total -= c.byte_size();
            }
        }
    }
}

/// A thumbnail on the GPU.
pub struct CachedThumb {
    pub tex: TextureHandle,
    pub source_width: u32,
    pub source_height: u32,
    /// Long side of the texture, px.
    pub px: u32,
    /// When it arrived (thumbnails fade in).
    pub loaded_at: std::time::Instant,
    last_used: u64,
}

impl CachedThumb {
    /// Opacity for a short fade-in after loading (0..=1).
    pub fn fade(&self) -> f32 {
        if !crate::style::effects() {
            return 1.0;
        }
        (self.loaded_at.elapsed().as_secs_f32() / 0.15).min(1.0)
    }
}

impl CachedThumb {
    fn bytes(&self) -> usize {
        let s = self.tex.size();
        s[0] * s[1] * 4
    }

    /// True if a sharper version could be loaded for `want` px.
    pub fn wants_bigger(&self, want: u32) -> bool {
        let full = self.source_width.max(self.source_height);
        self.px < want && self.px < full
    }
}

/// Thumbnails, bounded by bytes of texture memory.
pub struct ThumbCache {
    map: HashMap<PathBuf, CachedThumb>,
    failed: HashMap<PathBuf, String>,
    budget: usize,
    total: usize,
    tick: u64,
}

impl ThumbCache {
    pub fn new(budget: usize) -> Self {
        Self {
            map: HashMap::new(),
            failed: HashMap::new(),
            budget,
            total: 0,
            tick: 0,
        }
    }

    pub fn get(&mut self, path: &Path) -> Option<&CachedThumb> {
        self.tick += 1;
        let tick = self.tick;
        let t = self.map.get_mut(path)?;
        t.last_used = tick;
        Some(&*t)
    }

    pub fn peek(&self, path: &Path) -> Option<&CachedThumb> {
        self.map.get(path)
    }

    pub fn failure(&self, path: &Path) -> Option<&str> {
        self.failed.get(path).map(String::as_str)
    }

    pub fn insert(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        image: ColorImage,
        source_width: u32,
        source_height: u32,
    ) {
        self.tick += 1;
        let px = image.width().max(image.height()) as u32;
        // Never replace a sharper thumbnail with a smaller one (e.g. from the filmstrip).
        if self.map.get(&path).is_some_and(|t| t.px >= px) {
            return;
        }
        let tex = ctx.load_texture(format!("thumb:{}", path.display()), image, TextureOptions::LINEAR);
        self.failed.remove(&path);
        let entry = CachedThumb {
            tex,
            source_width,
            source_height,
            px,
            // A sharper replacement of a visible thumbnail must not blink.
            loaded_at: match self.map.get(&path) {
                Some(old) => old.loaded_at,
                None => std::time::Instant::now(),
            },
            last_used: self.tick,
        };
        self.total += entry.bytes();
        if let Some(old) = self.map.insert(path, entry) {
            self.total -= old.bytes();
        }
        if self.total > self.budget {
            let mut items: Vec<(u64, PathBuf)> = self.map.iter().map(|(p, t)| (t.last_used, p.clone())).collect();
            items.sort();
            let target = self.budget / 10 * 9;
            for (_, p) in items {
                if self.total <= target {
                    break;
                }
                if let Some(t) = self.map.remove(&p) {
                    self.total -= t.bytes();
                }
            }
        }
    }

    pub fn set_failed(&mut self, path: PathBuf, reason: String) {
        self.failed.insert(path, reason);
    }

    pub fn remove(&mut self, path: &Path) {
        if let Some(t) = self.map.remove(path) {
            self.total -= t.bytes();
        }
        self.failed.remove(path);
    }

    /// Forgets failures so that files fixed on disk are retried.
    pub fn clear_failures(&mut self) {
        self.failed.clear();
    }
}
