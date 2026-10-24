//! Times the decoding paths the UI uses: `decode_bench <image>... [--runs N] [--side PX]`.
//!
//! For every file: a 384 px thumbnail, a screen-sized preview (`--side`, default 2560) and
//! a full decode. Prints the median of `--runs` (default 5) runs in milliseconds.

use glance_imaging::decode::decode_still;
use glance_imaging::thumb::make_thumbnail;
use std::path::PathBuf;
use std::time::Instant;

fn median_ms(runs: usize, mut f: impl FnMut()) -> f64 {
    let mut t: Vec<f64> = (0..runs)
        .map(|_| {
            let s = Instant::now();
            f();
            s.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    t.sort_by(f64::total_cmp);
    t[t.len() / 2]
}

fn main() {
    let mut files = Vec::new();
    let (mut runs, mut side) = (5usize, 2560u32);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--runs" => runs = args.next().and_then(|v| v.parse().ok()).unwrap_or(runs),
            "--side" => side = args.next().and_then(|v| v.parse().ok()).unwrap_or(side),
            _ => files.push(PathBuf::from(a)),
        }
    }
    if files.is_empty() {
        eprintln!("usage: decode_bench <image>... [--runs N] [--side PX]");
        std::process::exit(2);
    }
    println!("{:<28} {:>10} {:>12} {:>10}", "file", "thumb384", "preview", "full");
    for f in &files {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let thumb = median_ms(runs, || {
            make_thumbnail(f, 384).expect("thumbnail");
        });
        let preview = median_ms(runs, || {
            decode_still(f, Some(side)).expect("preview");
        });
        let full = median_ms(runs.min(3), || {
            decode_still(f, None).expect("full");
        });
        println!("{name:<28} {thumb:>10.1} {preview:>12.1} {full:>10.1}");
    }
}
