//! Measures indexing speed: `cargo run --release -p glance-core --example index_bench -- <folder>`.
//! Runs a first (cold index) and a second (incremental, nothing changed) scan into a temp DB.

use glance_core::db::Db;
use glance_core::scanner::scan_root;
use glance_core::settings::WatchedFolder;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

fn main() {
    let Some(folder) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: index_bench <folder>");
        std::process::exit(2);
    };
    let dir = std::env::temp_dir().join(format!("glance-index-bench-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut db = match Db::open(&dir.join("bench.db")) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("cannot open db: {e}");
            std::process::exit(1);
        }
    };
    let root = WatchedFolder::new(folder);
    for pass in ["first", "second"] {
        let t = Instant::now();
        let mut chunks = 0;
        match scan_root(&mut db, &root, &AtomicBool::new(false), |_, _| chunks += 1) {
            Ok(s) => println!(
                "{pass} scan: {} files in {} folders, +{} ~{} -{}, {chunks} chunks, {:.2} s",
                s.files,
                s.folders,
                s.added,
                s.updated,
                s.removed,
                t.elapsed().as_secs_f64()
            ),
            Err(e) => eprintln!("scan failed: {e}"),
        }
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
