//! Streaming animation decoding.
//!
//! Frames are decoded on a dedicated thread and handed over through a small bounded
//! channel, so a long animation never sits in memory as a whole. If all frames fit into
//! the cache budget, later loops are replayed from memory instead of decoding again.

use crate::{ImagingError, Result, Rgba};
use image::metadata::LoopCount;
use image::{AnimationDecoder, Frames, ImageFormat};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::time::Duration;

/// Frames shorter than this are treated like browsers do: shown for [`DEFAULT_DELAY`].
const MIN_DELAY: Duration = Duration::from_millis(20);
const DEFAULT_DELAY: Duration = Duration::from_millis(100);
/// How many decoded frames may wait in the channel.
const CHANNEL_DEPTH: usize = 3;

/// One fully composited frame.
#[derive(Debug)]
pub struct AnimFrame {
    pub image: Rgba,
    pub delay: Duration,
    /// Index of the frame within one loop.
    pub index: usize,
}

/// Messages from the decoder thread.
#[derive(Debug)]
pub enum AnimEvent {
    Frame(Arc<AnimFrame>),
    /// Total frame count, sent once the first loop has been decoded.
    FrameCount(usize),
    /// Playback is over (finite loop count reached or a single-frame file).
    Finished,
    Error(String),
}

/// Normalizes a frame delay.
pub fn normalize_delay(d: Duration) -> Duration {
    if d < MIN_DELAY { DEFAULT_DELAY } else { d }
}

fn delay_of(frame: &image::Frame) -> Duration {
    let (num, den) = frame.delay().numer_denom_ms();
    let ms = if den == 0 { 0.0 } else { num as f64 / den as f64 };
    normalize_delay(Duration::from_secs_f64(ms / 1000.0))
}

/// Opens an animation decoder and returns its frames iterator and loop count.
pub fn open_frames(path: &Path) -> Result<(Frames<'static>, LoopCount)> {
    let format = crate::decode::detect_format(path)?;
    let file = File::open(path).map_err(|e| ImagingError::io(path, e))?;
    let reader = BufReader::with_capacity(256 * 1024, file);
    let de = |e| ImagingError::decode(path, e);
    match format {
        ImageFormat::Gif => {
            let d = image::codecs::gif::GifDecoder::new(reader).map_err(de)?;
            let loops = d.loop_count();
            Ok((d.into_frames(), loops))
        }
        ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(reader).map_err(de)?;
            let loops = d.loop_count();
            Ok((d.into_frames(), loops))
        }
        ImageFormat::Png => {
            let d = image::codecs::png::PngDecoder::new(reader)
                .and_then(|d| d.apng())
                .map_err(de)?;
            let loops = d.loop_count();
            Ok((d.into_frames(), loops))
        }
        other => Err(ImagingError::Unsupported(format!("{other:?} is not animated"))),
    }
}

/// Handle to a running animation decoder. Dropping it stops the thread.
pub struct AnimationStream {
    rx: Receiver<AnimEvent>,
    cancel: Arc<AtomicBool>,
}

impl AnimationStream {
    /// Starts decoding `path` on a new thread. `cache_budget` is the number of bytes of
    /// frames that may be kept for replaying further loops. `wake` is called after each
    /// event so the UI can schedule a repaint.
    pub fn start(path: PathBuf, cache_budget: usize, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = sync_channel(CHANNEL_DEPTH);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel2 = Arc::clone(&cancel);
        let spawned = std::thread::Builder::new().name("anim-decoder".into()).spawn(move || {
            let sink = Sink { tx, wake: &wake };
            if let Err(e) = run_decoder(&path, cache_budget, &cancel2, &sink) {
                sink.send(AnimEvent::Error(e.short_reason()));
            }
        });
        if let Err(e) = spawned {
            tracing::error!("cannot spawn animation thread: {e}");
        }
        Self { rx, cancel }
    }

    /// Returns the next event if one is ready.
    pub fn try_next(&self) -> Option<AnimEvent> {
        match self.rx.try_recv() {
            Ok(ev) => Some(ev),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => None,
        }
    }
}

impl Drop for AnimationStream {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        // Unblocks a sender waiting on the full channel.
        while self.rx.try_recv().is_ok() {}
    }
}

struct Sink<'a, F: Fn()> {
    tx: SyncSender<AnimEvent>,
    wake: &'a F,
}

impl<F: Fn()> Sink<'_, F> {
    /// Returns false when the receiver is gone.
    fn send(&self, ev: AnimEvent) -> bool {
        let ok = self.tx.send(ev).is_ok();
        (self.wake)();
        ok
    }
}

fn run_decoder<F: Fn()>(path: &Path, cache_budget: usize, cancel: &AtomicBool, sink: &Sink<'_, F>) -> Result<()> {
    let (_, loop_count) = open_frames(path)?;
    let max_loops = match loop_count {
        LoopCount::Infinite => None,
        LoopCount::Finite(n) => Some(n.get()),
    };
    let mut cache: Option<Vec<Arc<AnimFrame>>> = Some(Vec::new());
    let mut cache_bytes = 0usize;
    let mut cache_complete = false;
    let mut loops_done = 0u32;
    let mut frame_count = 0usize;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        if cache_complete {
            if let Some(frames) = &cache {
                for f in frames {
                    if cancel.load(Ordering::Relaxed) || !sink.send(AnimEvent::Frame(Arc::clone(f))) {
                        return Ok(());
                    }
                }
            }
        } else {
            let (frames, _) = open_frames(path)?;
            let mut index = 0usize;
            for frame in frames {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let frame = match frame {
                    Ok(f) => f,
                    Err(e) if index > 0 => {
                        // A truncated animation: play what could be decoded.
                        tracing::warn!("animation {} truncated: {e}", path.display());
                        break;
                    }
                    Err(e) => return Err(ImagingError::decode(path, e)),
                };
                let delay = delay_of(&frame);
                let image = Rgba::from_image(frame.into_buffer());
                let frame = Arc::new(AnimFrame { image, delay, index });
                if let Some(c) = cache.as_mut() {
                    cache_bytes += frame.image.byte_size();
                    if cache_bytes <= cache_budget {
                        c.push(Arc::clone(&frame));
                    } else {
                        cache = None;
                    }
                }
                if !sink.send(AnimEvent::Frame(frame)) {
                    return Ok(());
                }
                index += 1;
            }
            if loops_done == 0 {
                frame_count = index;
                if !sink.send(AnimEvent::FrameCount(index)) {
                    return Ok(());
                }
            }
            cache_complete = cache.is_some();
            if index == 0 {
                return Err(ImagingError::Empty);
            }
        }
        loops_done += 1;
        let done = frame_count <= 1 || max_loops.is_some_and(|n| loops_done >= n);
        if done {
            sink.send(AnimEvent::Finished);
            return Ok(());
        }
    }
}

/// Collects all frames of an animation (used for tests and small files).
pub fn decode_all(path: &Path) -> Result<Vec<AnimFrame>> {
    let (frames, _) = open_frames(path)?;
    frames
        .enumerate()
        .map(|(index, f)| {
            let f = f.map_err(|e| ImagingError::decode(path, e))?;
            let delay = delay_of(&f);
            Ok(AnimFrame {
                image: Rgba::from_image(f.into_buffer()),
                delay,
                index,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, RgbaImage};

    fn write_gif(path: &Path, delays_ms: &[u32], repeat: Repeat) {
        let file = File::create(path).unwrap();
        let mut enc = GifEncoder::new(file);
        enc.set_repeat(repeat).unwrap();
        for (i, d) in delays_ms.iter().enumerate() {
            let img = RgbaImage::from_pixel(4, 4, image::Rgba([(i * 60) as u8, 0, 0, 255]));
            enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(*d, 1)))
                .unwrap();
        }
    }

    #[test]
    fn delays_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.gif");
        write_gif(&p, &[50, 200, 0], Repeat::Infinite);
        let frames = decode_all(&p).unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].delay, Duration::from_millis(50));
        assert_eq!(frames[1].delay, Duration::from_millis(200));
        assert_eq!(frames[2].delay, DEFAULT_DELAY);
    }

    fn collect(stream: &AnimationStream, max: usize) -> Vec<AnimEvent> {
        let mut out = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while out.len() < max && std::time::Instant::now() < deadline {
            match stream.try_next() {
                Some(ev) => {
                    let end = matches!(ev, AnimEvent::Finished | AnimEvent::Error(_));
                    out.push(ev);
                    if end {
                        break;
                    }
                }
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        out
    }

    #[test]
    fn finite_loop_count_is_honoured() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("b.gif");
        write_gif(&p, &[30, 30], Repeat::Finite(2));
        let stream = AnimationStream::start(p, 1 << 20, || {});
        let events = collect(&stream, 100);
        let frames = events.iter().filter(|e| matches!(e, AnimEvent::Frame(_))).count();
        assert!(matches!(events.last(), Some(AnimEvent::Finished)));
        // GIF "repeat 2" means two extra repetitions in the netscape extension;
        // image maps it to a loop count, so at least two loops must be played.
        assert!(frames >= 4, "frames = {frames}");
    }

    #[test]
    fn streaming_without_cache_keeps_looping() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.gif");
        write_gif(&p, &[30, 30, 30], Repeat::Infinite);
        let stream = AnimationStream::start(p, 0, || {});
        let events = collect(&stream, 10);
        let indices: Vec<usize> = events
            .iter()
            .filter_map(|e| match e {
                AnimEvent::Frame(f) => Some(f.index),
                _ => None,
            })
            .collect();
        assert!(indices.len() >= 6);
        assert_eq!(&indices[..6], &[0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn single_frame_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.gif");
        write_gif(&p, &[100], Repeat::Infinite);
        let stream = AnimationStream::start(p, 1 << 20, || {});
        let events = collect(&stream, 10);
        assert!(matches!(events.last(), Some(AnimEvent::Finished)));
    }
}
