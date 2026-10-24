//! Background decoding with a priority queue and cancellation.
//!
//! Jobs are pushed into a shared heap; every push spawns one task on the rayon pool that
//! pops the *most urgent* job at the moment it runs. Jobs nobody wants any more are skipped.

use crate::textures::PreparedLevel;
use crossbeam_channel::{Receiver, Sender};
use eframe::egui::ColorImage;
use glance_imaging::decode::{ContentKind, StillImage};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Lower value = more urgent.
pub type Priority = u32;

pub mod prio {
    use super::Priority;
    pub const CURRENT: Priority = 0;
    pub const CURRENT_FULL: Priority = 1;
    pub const PRELOAD: Priority = 10;
    pub const THUMB_VISIBLE: Priority = 20;
    pub const THUMB_PREFETCH: Priority = 40;
}

/// What to produce.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum JobKind {
    /// Screen-sized preview (or the full image if it is small) plus a small level.
    Display { max_side: u32 },
    /// Full resolution.
    Full,
    /// Thumbnail with the given long side.
    Thumb { size: u32 },
    /// Per-pixel difference with another image, both at most `max_side` on the long side.
    Diff { other: PathBuf, max_side: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct JobKey {
    pub path: PathBuf,
    pub kind: JobKind,
}

/// A decoded result ready for upload to the GPU.
pub enum Payload {
    Display {
        /// Largest first.
        levels: Vec<PreparedLevel>,
        full_width: u32,
        full_height: u32,
        reduced: bool,
        animated: bool,
        has_alpha: bool,
    },
    Full(PreparedLevel),
    Thumb {
        image: ColorImage,
        source_width: u32,
        source_height: u32,
    },
    /// Raw difference (gain 1); the UI applies the gain.
    Diff(glance_imaging::Rgba),
}

pub struct LoadResult {
    pub key: JobKey,
    pub outcome: Result<Payload, String>,
}

/// Function that produces a thumbnail; replaced by the disk-cached version in the library.
pub type ThumbFn = dyn Fn(&std::path::Path, u32) -> Result<glance_imaging::thumb::Thumbnail, String> + Send + Sync;

struct Queued {
    priority: Priority,
    seq: u64,
    key: JobKey,
    token: Arc<AtomicBool>,
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority && self.seq == other.seq
    }
}
impl Eq for Queued {}
impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Queued {
    // BinaryHeap is a max-heap: invert so the lowest priority value (and oldest) pops first.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

struct Pending {
    priority: Priority,
    token: Arc<AtomicBool>,
}

struct Shared {
    heap: Mutex<BinaryHeap<Queued>>,
    pending: Mutex<HashMap<JobKey, Pending>>,
    seq: AtomicU64,
    tx: Sender<LoadResult>,
    wake: Box<dyn Fn() + Send + Sync>,
    thumb_fn: Mutex<Arc<ThumbFn>>,
    max_texture_side: AtomicU32,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct Loader {
    shared: Arc<Shared>,
    pool: rayon::ThreadPool,
    rx: Receiver<LoadResult>,
}

impl Loader {
    pub fn new(threads: usize, wake: impl Fn() + Send + Sync + 'static) -> anyhow::Result<Self> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .thread_name(|i| format!("decoder-{i}"))
            .build()?;
        let default_thumb: Arc<ThumbFn> =
            Arc::new(|p, s| glance_imaging::thumb::make_thumbnail(p, s).map_err(|e| e.short_reason()));
        Ok(Self {
            shared: Arc::new(Shared {
                heap: Mutex::new(BinaryHeap::new()),
                pending: Mutex::new(HashMap::new()),
                seq: AtomicU64::new(0),
                tx,
                wake: Box::new(wake),
                thumb_fn: Mutex::new(default_thumb),
                max_texture_side: AtomicU32::new(8192),
            }),
            pool,
            rx,
        })
    }

    /// Replaces the thumbnail producer (e.g. with one backed by the disk cache).
    pub fn set_thumb_fn(&self, f: Arc<ThumbFn>) {
        *lock(&self.shared.thumb_fn) = f;
    }

    /// GPU texture size limit; larger levels are split into tiles.
    pub fn set_max_texture_side(&self, side: usize) {
        let side = side.clamp(1024, 16384) as u32;
        self.shared.max_texture_side.store(side, AtomicOrdering::Relaxed);
    }

    /// Requests a job. If the same job is already pending, only its priority is raised.
    pub fn request(&self, key: JobKey, priority: Priority) {
        let mut pending = lock(&self.shared.pending);
        if let Some(p) = pending.get_mut(&key) {
            if priority >= p.priority {
                return;
            }
            // Re-queue with the better priority; the old heap entry dies with its token.
            p.token.store(true, AtomicOrdering::Relaxed);
        }
        let token = Arc::new(AtomicBool::new(false));
        pending.insert(
            key.clone(),
            Pending {
                priority,
                token: Arc::clone(&token),
            },
        );
        drop(pending);
        let seq = self.shared.seq.fetch_add(1, AtomicOrdering::Relaxed);
        lock(&self.shared.heap).push(Queued {
            priority,
            seq,
            key,
            token,
        });
        let shared = Arc::clone(&self.shared);
        self.pool.spawn(move || run_one(&shared));
    }

    pub fn pending_count(&self) -> usize {
        lock(&self.shared.pending).len()
    }

    /// Cancels every pending job for which `keep` returns false.
    pub fn retain(&self, mut keep: impl FnMut(&JobKey) -> bool) {
        lock(&self.shared.pending).retain(|k, p| {
            let k_keep = keep(k);
            if !k_keep {
                p.token.store(true, AtomicOrdering::Relaxed);
            }
            k_keep
        });
    }

    /// Finished results; call every frame.
    pub fn drain(&self) -> impl Iterator<Item = LoadResult> + '_ {
        self.rx.try_iter()
    }
}

fn run_one(shared: &Shared) {
    let job = loop {
        let Some(job) = lock(&shared.heap).pop() else {
            return;
        };
        if !job.token.load(AtomicOrdering::Relaxed) {
            break job;
        }
    };
    let thumb_fn = Arc::clone(&lock(&shared.thumb_fn));
    let max_tex = shared.max_texture_side.load(AtomicOrdering::Relaxed);
    let t = std::time::Instant::now();
    let outcome = execute(&job.key, thumb_fn.as_ref(), max_tex);
    tracing::debug!(
        "job {:?} {} took {:.1} ms",
        job.key.kind,
        job.key.path.display(),
        t.elapsed().as_secs_f64() * 1000.0
    );
    let still_wanted = {
        let mut pending = lock(&shared.pending);
        match pending.get(&job.key) {
            Some(p) if Arc::ptr_eq(&p.token, &job.token) => {
                pending.remove(&job.key);
                true
            }
            _ => false,
        }
    };
    if still_wanted && !job.token.load(AtomicOrdering::Relaxed) {
        let _ = shared.tx.send(LoadResult { key: job.key, outcome });
        (shared.wake)();
    }
}

/// Long side of the small level used when the image is shown much smaller than the screen.
pub const SMALL_LEVEL: u32 = 512;

fn execute(key: &JobKey, thumb_fn: &ThumbFn, max_tex: u32) -> Result<Payload, String> {
    use glance_imaging::decode::{decode_still, decode_still_with_kind};
    use glance_imaging::resize::{ResizeQuality, downscale_to_fit};
    match &key.kind {
        JobKind::Display { max_side } => {
            let (
                StillImage {
                    image,
                    full_width,
                    full_height,
                    reduced,
                    has_alpha,
                },
                kind,
            ) = decode_still_with_kind(&key.path, Some(*max_side)).map_err(|e| e.short_reason())?;
            let animated = kind == ContentKind::Animated;
            let mut levels = Vec::with_capacity(2);
            levels.push(PreparedLevel::from_rgba(&image, max_tex));
            if image.width.max(image.height) > SMALL_LEVEL * 2 {
                let small = downscale_to_fit(image, SMALL_LEVEL, ResizeQuality::Fast).map_err(|e| e.short_reason())?;
                levels.push(PreparedLevel::from_rgba(&small, max_tex));
            }
            Ok(Payload::Display {
                levels,
                full_width,
                full_height,
                reduced,
                animated,
                has_alpha,
            })
        }
        JobKind::Full => {
            let still = decode_still(&key.path, None).map_err(|e| e.short_reason())?;
            Ok(Payload::Full(PreparedLevel::from_rgba(&still.image, max_tex)))
        }
        JobKind::Diff { other, max_side } => {
            use glance_imaging::edit::compare::{difference, match_size};
            let a = decode_still(&key.path, Some(*max_side)).map_err(|e| e.short_reason())?;
            let b = decode_still(other, Some(*max_side)).map_err(|e| e.short_reason())?;
            let b = match_size(&a.image, &b.image).map_err(|e| e.short_reason())?;
            let d = difference(&a.image, &b, 1.0).map_err(|e| e.short_reason())?;
            Ok(Payload::Diff(d))
        }
        JobKind::Thumb { size } => {
            let t = thumb_fn(&key.path, *size)?;
            Ok(Payload::Thumb {
                image: crate::textures::to_color_image(&t.image),
                source_width: t.source_width,
                source_height: t.source_height,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heap_pops_most_urgent_first() {
        let mut h = BinaryHeap::new();
        let t = Arc::new(AtomicBool::new(false));
        for (p, s) in [(10, 0), (0, 1), (5, 2), (0, 3)] {
            h.push(Queued {
                priority: p,
                seq: s,
                key: JobKey {
                    path: PathBuf::from(format!("{s}")),
                    kind: JobKind::Full,
                },
                token: Arc::clone(&t),
            });
        }
        let order: Vec<u64> = std::iter::from_fn(|| h.pop().map(|q| q.seq)).collect();
        assert_eq!(order, vec![1, 3, 2, 0]);
    }

    #[test]
    fn cancelled_jobs_do_not_report() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        image::RgbImage::from_pixel(8, 8, image::Rgb([1, 2, 3]))
            .save(&p)
            .unwrap();
        let loader = Loader::new(1, || {}).unwrap();
        let key = JobKey {
            path: p.clone(),
            kind: JobKind::Full,
        };
        loader.request(key.clone(), prio::CURRENT);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut got = None;
        while got.is_none() && std::time::Instant::now() < deadline {
            got = loader.drain().next();
        }
        let r = got.expect("result");
        assert!(matches!(r.outcome, Ok(Payload::Full(ref lvl)) if lvl.width == 8));

        // Cancelled immediately: either never runs or its result is dropped.
        loader.request(key.clone(), prio::CURRENT);
        loader.retain(|_| false);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(loader.drain().next().is_none());
    }
}
