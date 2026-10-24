//! Disk cache of thumbnails with a size limit and LRU eviction.
//!
//! Thumbnails are JPEG files under `<cache>/thumbs/xx/<key>.jpg`. The key depends on the
//! path, size and modification time, so a changed file gets a new thumbnail automatically.
//! Bookkeeping (size, last access, source dimensions) lives in the `thumbs` table.

use crate::platform::path_key;
use crate::{CoreError, Result};
use glance_imaging::resize::{ResizeQuality, downscale_to_fit};
use glance_imaging::thumb::{Thumbnail, decode_thumbnail_bytes, encode_jpeg, make_thumbnail};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

const JPEG_QUALITY: u8 = 85;
/// Accesses are written to the database in batches of this size.
const ACCESS_BATCH: usize = 256;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_secs() -> i64 {
    crate::folder::unix_seconds(std::time::SystemTime::now())
}

/// FNV-1a, 64 bit: stable across Rust versions (unlike `DefaultHasher`).
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Cache key of a file version.
pub fn thumb_key(path: &Path, size: u64, mtime: i64, px: u32) -> String {
    let mut buf = path_key(path);
    buf.extend_from_slice(&size.to_le_bytes());
    buf.extend_from_slice(&mtime.to_le_bytes());
    buf.extend_from_slice(&px.to_le_bytes());
    format!("{:016x}", fnv1a(&buf))
}

pub struct ThumbStore {
    dir: PathBuf,
    conn: Mutex<Connection>,
    pending: Mutex<HashMap<String, i64>>,
    total: AtomicU64,
    limit: AtomicU64,
    /// Long side of stored thumbnails.
    px: u32,
}

impl ThumbStore {
    /// Opens the store. `db_path` is the main index database (the `thumbs` table must exist).
    pub fn open(dir: &Path, db_path: &Path, limit_bytes: u64, px: u32) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
        // Make sure the schema exists (also when the store is opened first).
        drop(crate::db::Db::open(db_path)?);
        let conn = Connection::open(db_path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let total: i64 = conn.query_row("SELECT COALESCE(SUM(bytes), 0) FROM thumbs", [], |r| r.get(0))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            conn: Mutex::new(conn),
            pending: Mutex::new(HashMap::new()),
            total: AtomicU64::new(total.max(0) as u64),
            limit: AtomicU64::new(limit_bytes),
            px,
        })
    }

    pub fn px(&self) -> u32 {
        self.px
    }

    pub fn total_bytes(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    fn file_for(&self, key: &str) -> PathBuf {
        self.dir.join(&key[..2]).join(format!("{key}.jpg"))
    }

    fn touch(&self, key: &str) {
        let mut p = lock(&self.pending);
        p.insert(key.to_string(), now_secs());
        if p.len() >= ACCESS_BATCH {
            let batch = std::mem::take(&mut *p);
            drop(p);
            self.write_accesses(batch);
        }
    }

    fn write_accesses(&self, batch: HashMap<String, i64>) {
        let mut conn = lock(&self.conn);
        let Ok(tx) = conn.transaction() else { return };
        if let Ok(mut st) = tx.prepare_cached("UPDATE thumbs SET last_access = ?2 WHERE key = ?1") {
            for (k, t) in &batch {
                let _ = st.execute(params![k, t]);
            }
        }
        let _ = tx.commit();
    }

    /// Writes pending access times.
    pub fn flush(&self) {
        let batch = std::mem::take(&mut *lock(&self.pending));
        if !batch.is_empty() {
            self.write_accesses(batch);
        }
    }

    /// Cached bytes and source dimensions for a key.
    pub fn get(&self, key: &str) -> Option<(Vec<u8>, u32, u32)> {
        // Every decoder thread goes through here: cached statements, short lock.
        let dims: Option<(u32, u32)> = {
            let conn = lock(&self.conn);
            conn.prepare_cached("SELECT src_w, src_h FROM thumbs WHERE key = ?1")
                .and_then(|mut st| st.query_row([key], |r| Ok((r.get(0)?, r.get(1)?))).optional())
                .ok()
                .flatten()
        };
        let (w, h) = dims?;
        match std::fs::read(self.file_for(key)) {
            Ok(bytes) => {
                self.touch(key);
                Some((bytes, w, h))
            }
            Err(_) => {
                // The file was removed behind our back: forget the record.
                if let Ok(mut st) = lock(&self.conn).prepare_cached("DELETE FROM thumbs WHERE key = ?1") {
                    let _ = st.execute([key]);
                }
                None
            }
        }
    }

    pub fn put(&self, key: &str, bytes: &[u8], src_w: u32, src_h: u32) -> Result<()> {
        let path = self.file_for(key);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes).map_err(|e| CoreError::io(&tmp, e))?;
        std::fs::rename(&tmp, &path).map_err(|e| CoreError::io(&path, e))?;
        let old: Option<i64> = {
            let conn = lock(&self.conn);
            let old = conn
                .prepare_cached("SELECT bytes FROM thumbs WHERE key = ?1")?
                .query_row([key], |r| r.get(0))
                .optional()?;
            conn.prepare_cached(
                "INSERT OR REPLACE INTO thumbs (key, bytes, last_access, src_w, src_h) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![key, bytes.len() as i64, now_secs(), src_w, src_h])?;
            old
        };
        if let Some(o) = old {
            self.total.fetch_sub(o.max(0) as u64, Ordering::Relaxed);
        }
        self.total.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.evict_if_needed();
        Ok(())
    }

    /// Deletes least recently used thumbnails until the cache is under 90% of the limit.
    pub fn evict_if_needed(&self) {
        let limit = self.limit.load(Ordering::Relaxed);
        if self.total.load(Ordering::Relaxed) <= limit {
            return;
        }
        self.flush();
        let target = limit / 10 * 9;
        let victims: Vec<(String, i64)> = {
            let conn = lock(&self.conn);
            let Ok(mut st) = conn.prepare("SELECT key, bytes FROM thumbs ORDER BY last_access ASC, key ASC") else {
                return;
            };
            let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) else {
                return;
            };
            let mut total = self.total.load(Ordering::Relaxed);
            let mut out = Vec::new();
            for (k, b) in rows.flatten() {
                if total <= target {
                    break;
                }
                total = total.saturating_sub(b.max(0) as u64);
                out.push((k, b));
            }
            out
        };
        // One transaction for the whole batch instead of a commit per thumbnail.
        let mut conn = lock(&self.conn);
        let Ok(tx) = conn.transaction() else { return };
        let mut freed = 0u64;
        if let Ok(mut st) = tx.prepare_cached("DELETE FROM thumbs WHERE key = ?1") {
            for (k, b) in &victims {
                let _ = std::fs::remove_file(self.file_for(k));
                if st.execute([k]).is_ok() {
                    freed += b.max(&0).unsigned_abs();
                }
            }
        }
        if tx.commit().is_ok() {
            self.total.fetch_sub(freed, Ordering::Relaxed);
        }
    }

    /// Returns a thumbnail no larger than `want_px`, from the cache or freshly made.
    pub fn thumbnail(&self, path: &Path, want_px: u32) -> std::result::Result<Thumbnail, String> {
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        let mtime = meta.modified().map(crate::folder::unix_seconds).unwrap_or(0);
        let key = thumb_key(path, meta.len(), mtime, self.px);
        if let Some((bytes, w, h)) = self.get(&key)
            && let Ok(img) = decode_thumbnail_bytes(&bytes)
        {
            let image = downscale_to_fit(img, want_px, ResizeQuality::Fast).map_err(|e| e.short_reason())?;
            return Ok(Thumbnail {
                image,
                source_width: w,
                source_height: h,
                from_exif: false,
            });
        }
        let t = make_thumbnail(path, self.px).map_err(|e| e.short_reason())?;
        match encode_jpeg(&t.image, JPEG_QUALITY, [24, 24, 26]) {
            Ok(bytes) => {
                if let Err(e) = self.put(&key, &bytes, t.source_width, t.source_height) {
                    tracing::warn!("cannot store thumbnail: {e}");
                }
            }
            Err(e) => tracing::warn!("cannot encode thumbnail: {e}"),
        }
        let image = downscale_to_fit(t.image, want_px, ResizeQuality::Fast).map_err(|e| e.short_reason())?;
        Ok(Thumbnail { image, ..t })
    }
}

impl Drop for ThumbStore {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let p = dir.join(name);
        let img = glance_imaging::Rgba::filled(w, h, [50, 100, 150, 255]);
        std::fs::write(&p, glance_imaging::thumb::encode_png(&img).unwrap()).unwrap();
        p
    }

    #[test]
    fn keys_are_stable_and_change_with_file() {
        let a = thumb_key(Path::new("/x/a.jpg"), 10, 20, 320);
        assert_eq!(a, thumb_key(Path::new("/x/a.jpg"), 10, 20, 320));
        assert_ne!(a, thumb_key(Path::new("/x/a.jpg"), 11, 20, 320));
        assert_ne!(a, thumb_key(Path::new("/x/a.jpg"), 10, 21, 320));
        assert_eq!(a.len(), 16);
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn thumbnails_are_cached_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let store = ThumbStore::open(&dir.path().join("thumbs"), &dir.path().join("db.sqlite"), 1 << 30, 320).unwrap();
        let p = png(dir.path(), "a.png", 1000, 500);
        let t1 = store.thumbnail(&p, 320).unwrap();
        assert_eq!((t1.image.width, t1.image.height), (320, 160));
        assert_eq!((t1.source_width, t1.source_height), (1000, 500));
        assert!(store.total_bytes() > 0);
        // Second call comes from the cache (source dims from the table), smaller on request.
        let t2 = store.thumbnail(&p, 100).unwrap();
        assert_eq!((t2.image.width, t2.image.height), (100, 50));
        assert_eq!((t2.source_width, t2.source_height), (1000, 500));
    }

    #[test]
    fn lru_eviction_respects_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = ThumbStore::open(&dir.path().join("thumbs"), &dir.path().join("db.sqlite"), 3000, 320).unwrap();
        for i in 0..10 {
            store.put(&format!("{i:016x}"), &[0u8; 1000], 1, 1).unwrap();
        }
        assert!(store.total_bytes() <= 3000);
        // The newest entry survives.
        assert!(store.get(&format!("{:016x}", 9)).is_some());
        assert!(store.get(&format!("{:016x}", 0)).is_none());
    }
}
