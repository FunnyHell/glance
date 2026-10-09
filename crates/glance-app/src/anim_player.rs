//! Plays a streamed animation into a single reused texture.

use crate::textures::to_color_image;
use eframe::egui::{self, TextureHandle, TextureOptions};
use glance_imaging::anim::{AnimEvent, AnimFrame, AnimationStream};
use glance_imaging::resize::{ResizeQuality, downscale_to_fit};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How many past frames are kept for stepping backwards.
const HISTORY_FRAMES: usize = 64;
/// Byte cap for the history ring.
const HISTORY_BYTES: usize = 96 * 1024 * 1024;

pub struct AnimPlayer {
    pub path: PathBuf,
    stream: AnimationStream,
    texture: Option<TextureHandle>,
    pub size: (u32, u32),
    next_due: Option<Instant>,
    pub paused: bool,
    finished: bool,
    pub frame_count: Option<usize>,
    pub current_index: usize,
    history: VecDeque<Arc<AnimFrame>>,
    history_bytes: usize,
    /// Position inside `history` while stepping backwards; `None` = live.
    cursor: Option<usize>,
    max_texture_side: u32,
    pub error: Option<String>,
    /// A forward step was requested while the decoder had no frame ready.
    pending_step: bool,
}

impl AnimPlayer {
    pub fn start(ctx: &egui::Context, path: &Path, cache_budget: usize, max_texture_side: usize) -> Self {
        let ctx2 = ctx.clone();
        let stream = AnimationStream::start(path.to_path_buf(), cache_budget, move || ctx2.request_repaint());
        Self {
            path: path.to_path_buf(),
            stream,
            texture: None,
            size: (0, 0),
            next_due: None,
            paused: false,
            finished: false,
            frame_count: None,
            current_index: 0,
            history: VecDeque::new(),
            history_bytes: 0,
            cursor: None,
            max_texture_side: max_texture_side as u32,
            error: None,
            pending_step: false,
        }
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }

    fn show(&mut self, ctx: &egui::Context, frame: &AnimFrame) {
        let image = if frame.image.width.max(frame.image.height) > self.max_texture_side {
            match downscale_to_fit(frame.image.clone(), self.max_texture_side, ResizeQuality::Fast) {
                Ok(i) => to_color_image(&i),
                Err(_) => return,
            }
        } else {
            to_color_image(&frame.image)
        };
        self.size = (frame.image.width, frame.image.height);
        self.current_index = frame.index;
        match &mut self.texture {
            Some(t) if t.size() == image.size => t.set(image, TextureOptions::LINEAR),
            _ => self.texture = Some(ctx.load_texture("animation", image, TextureOptions::LINEAR)),
        }
    }

    fn push_history(&mut self, frame: Arc<AnimFrame>) {
        self.history_bytes += frame.image.byte_size();
        self.history.push_back(frame);
        while self.history.len() > HISTORY_FRAMES || (self.history_bytes > HISTORY_BYTES && self.history.len() > 1) {
            if let Some(old) = self.history.pop_front() {
                self.history_bytes -= old.image.byte_size();
            }
        }
    }

    /// Pulls the next frame from the decoder. Returns false if none is ready yet.
    fn advance_live(&mut self, ctx: &egui::Context) -> bool {
        loop {
            match self.stream.try_next() {
                Some(AnimEvent::Frame(f)) => {
                    self.show(ctx, &f);
                    let delay = f.delay;
                    self.push_history(f);
                    let now = Instant::now();
                    // Keep exact cadence unless we fell far behind (e.g. window was hidden).
                    self.next_due = Some(match self.next_due {
                        Some(due) if now.saturating_duration_since(due) < Duration::from_millis(250) => due + delay,
                        _ => now + delay,
                    });
                    return true;
                }
                Some(AnimEvent::FrameCount(n)) => self.frame_count = Some(n),
                Some(AnimEvent::Finished) => {
                    self.finished = true;
                    return false;
                }
                Some(AnimEvent::Error(e)) => {
                    self.error = Some(e);
                    self.finished = true;
                    return false;
                }
                None => return false,
            }
        }
    }

    /// Advances playback. Returns when the next repaint is needed.
    pub fn update(&mut self, ctx: &egui::Context) -> Option<Duration> {
        if self.texture.is_none() {
            // First frame: show as soon as it arrives, even when paused.
            if !self.advance_live(ctx) {
                return (!self.finished).then_some(Duration::from_millis(10));
            }
        }
        if self.pending_step {
            if self.advance_live(ctx) || self.finished {
                self.pending_step = false;
            } else {
                return Some(Duration::from_millis(5));
            }
        }
        if self.paused || self.cursor.is_some() {
            return None;
        }
        let now = Instant::now();
        let due = self.next_due.unwrap_or(now);
        if now >= due {
            if self.finished {
                return None;
            }
            if !self.advance_live(ctx) {
                // Decoder is behind; check again shortly.
                return (!self.finished).then_some(Duration::from_millis(5));
            }
        }
        self.next_due.map(|d| d.saturating_duration_since(Instant::now()))
    }

    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if !self.paused {
            self.cursor = None;
            self.next_due = None;
        }
    }

    /// Single frame forward (pauses playback).
    pub fn step_forward(&mut self, ctx: &egui::Context) {
        self.paused = true;
        if let Some(c) = self.cursor {
            if c + 1 < self.history.len() {
                self.cursor = Some(c + 1);
                let f = Arc::clone(&self.history[c + 1]);
                self.show(ctx, &f);
                return;
            }
            self.cursor = None;
        }
        // Never wait for the decoder on the UI thread: finish the step in `update`.
        if !self.advance_live(ctx) && !self.finished {
            self.pending_step = true;
        }
    }

    /// Single frame back (pauses playback). Limited to the history ring.
    pub fn step_back(&mut self, ctx: &egui::Context) {
        self.paused = true;
        let pos = self.cursor.unwrap_or(self.history.len().saturating_sub(1));
        if pos > 0 {
            self.cursor = Some(pos - 1);
            let f = Arc::clone(&self.history[pos - 1]);
            self.show(ctx, &f);
        }
    }
}
