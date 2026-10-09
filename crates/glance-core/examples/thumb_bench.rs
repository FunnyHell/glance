//! Times cached thumbnail reads: `thumb_bench <thumbs dir> <db file> <image folder> [count]`.

use glance_core::thumbcache::ThumbStore;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len() < 3 {
        eprintln!("usage: thumb_bench <thumbs dir> <db file> <image folder> [count]");
        std::process::exit(2);
    }
    let count: usize = args.get(3).and_then(|c| c.to_str()?.parse().ok()).unwrap_or(40);
    let t = Instant::now();
    let store = match ThumbStore::open(&args[0], &args[1], 1 << 30, 320) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("open: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&args[2])
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    for pass in 0..2 {
        let t = Instant::now();
        for f in files.iter().take(count) {
            if let Err(e) = store.thumbnail(f, 192) {
                eprintln!("{}: {e}", f.display());
            }
        }
        println!(
            "pass {pass}: {count} thumbnails in {:.1} ms",
            t.elapsed().as_secs_f64() * 1000.0
        );
    }
}
