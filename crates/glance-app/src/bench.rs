//! Built-in measurements for the performance targets (`--bench-*` flags).
//!
//! * `--bench-open FILE` — time from process start to the image on screen.
//! * `--bench-nav=N FILE` — latency of "next image" with preloading finished.
//! * `--bench-flip=N FILE` — frame times while flipping one image per frame.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BenchKind {
    Open,
    Nav(usize),
    Flip(usize),
    /// Time until the first page of the gallery shows all its thumbnails.
    Gallery,
}

impl BenchKind {
    pub fn parse(arg: &str) -> Option<Self> {
        if arg == "--bench-open" {
            return Some(BenchKind::Open);
        }
        if arg == "--bench-gallery" {
            return Some(BenchKind::Gallery);
        }
        if let Some(n) = arg.strip_prefix("--bench-nav=") {
            return n.parse().ok().map(BenchKind::Nav);
        }
        if let Some(n) = arg.strip_prefix("--bench-flip=") {
            return n.parse().ok().map(BenchKind::Flip);
        }
        None
    }
}

/// What the bench wants the viewer to do this frame.
pub enum BenchStep {
    Nothing,
    Next,
    Quit,
}

pub struct Bench {
    kind: BenchKind,
    started: Instant,
    first_shown: Option<Instant>,
    step_at: Option<Instant>,
    settle_until: Option<Instant>,
    latencies: Vec<f64>,
    frame_times: Vec<f64>,
    last_frame: Option<Instant>,
    done: usize,
    finished: bool,
}

impl Bench {
    pub fn new(kind: BenchKind, started: Instant) -> Self {
        Self {
            kind,
            started,
            first_shown: None,
            step_at: None,
            settle_until: None,
            latencies: Vec::new(),
            frame_times: Vec::new(),
            last_frame: None,
            done: 0,
            finished: false,
        }
    }

    /// Called once per frame after the viewer ran. `shown` = current image is drawn from a
    /// decoded texture; `idle` = no decoding jobs are pending.
    /// Gallery measurement: `ready` = the first page is complete.
    pub fn gallery_frame(&mut self, ready: bool) -> BenchStep {
        if self.finished || ready {
            if !self.finished {
                println!(
                    "gallery_first_page_ms={:.1}",
                    self.started.elapsed().as_secs_f64() * 1000.0
                );
            }
            self.finished = true;
            return BenchStep::Quit;
        }
        BenchStep::Nothing
    }

    pub fn is_gallery(&self) -> bool {
        self.kind == BenchKind::Gallery
    }

    pub fn frame(&mut self, shown: bool, idle: bool, listing_done: bool) -> BenchStep {
        if self.finished {
            return BenchStep::Quit;
        }
        let step = self.step(shown, idle, listing_done);
        if matches!(step, BenchStep::Quit) {
            self.finished = true;
        }
        step
    }

    fn step(&mut self, shown: bool, idle: bool, listing_done: bool) -> BenchStep {
        let now = Instant::now();
        let frame_dt = self.last_frame.map(|t| (now - t).as_secs_f64() * 1000.0);
        self.last_frame = Some(now);
        if self.first_shown.is_none() {
            if shown {
                self.first_shown = Some(now);
                println!("first_image_ms={:.1}", (now - self.started).as_secs_f64() * 1000.0);
                if self.kind == BenchKind::Open {
                    return BenchStep::Quit;
                }
            }
            return BenchStep::Nothing;
        }
        match self.kind {
            BenchKind::Open | BenchKind::Gallery => BenchStep::Quit,
            BenchKind::Nav(n) => {
                if let Some(t) = self.step_at {
                    if !shown {
                        return BenchStep::Nothing;
                    }
                    self.latencies.push((now - t).as_secs_f64() * 1000.0);
                    self.step_at = None;
                    self.done += 1;
                    self.settle_until = Some(now + Duration::from_millis(300));
                }
                if self.done >= n {
                    report("nav_latency_ms", &mut self.latencies);
                    return BenchStep::Quit;
                }
                // Wait until the folder is listed and preloading has finished.
                let settled = self.settle_until.is_none_or(|t| now >= t);
                if listing_done && idle && settled {
                    self.step_at = Some(now);
                    return BenchStep::Next;
                }
                BenchStep::Nothing
            }
            BenchKind::Flip(n) => {
                if !listing_done {
                    return BenchStep::Nothing;
                }
                if let Some(dt) = frame_dt
                    && self.done > 0
                {
                    self.frame_times.push(dt);
                }
                if self.done >= n {
                    report("flip_frame_ms", &mut self.frame_times);
                    return BenchStep::Quit;
                }
                self.done += 1;
                BenchStep::Next
            }
        }
    }
}

fn report(name: &str, v: &mut [f64]) {
    if v.is_empty() {
        println!("{name}: no samples");
        return;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let pct = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    println!(
        "{name}: n={} mean={mean:.1} p50={:.1} p95={:.1} max={:.1}",
        v.len(),
        pct(0.5),
        pct(0.95),
        v[v.len() - 1]
    );
}
