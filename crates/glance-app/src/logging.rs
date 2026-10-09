//! Logging to a file in the data folder. Level from `GLANCE_LOG` (default `warn`).

use glance_core::paths::AppPaths;
use std::fs::OpenOptions;
use std::sync::Mutex;
use tracing::Level;

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

pub fn init(paths: &AppPaths) {
    let level = std::env::var("GLANCE_LOG")
        .ok()
        .and_then(|v| v.parse::<Level>().ok())
        .unwrap_or(Level::WARN);
    let file_path = paths.log_file();
    if std::fs::metadata(&file_path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(&file_path, file_path.with_extension("log.old"));
    }
    let file = OpenOptions::new().create(true).append(true).open(&file_path);
    let builder = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(false)
        .with_target(false);
    let installed = match file {
        Ok(f) => builder.with_writer(Mutex::new(f)).try_init(),
        Err(_) => builder.with_writer(std::io::stderr).try_init(),
    };
    if installed.is_err() {
        return;
    }
    std::panic::set_hook(Box::new(|info| {
        tracing::error!("panic: {info}");
        eprintln!("panic: {info}");
    }));
}
