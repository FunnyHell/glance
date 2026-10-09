//! File handling for the editor: names of saved copies and backups of overwritten originals.

use crate::folder::unix_seconds;
use glance_imaging::exif_info::civil_from_days;
use std::path::{Path, PathBuf};

/// Path for "save as copy": the template (`{name}` = stem, `{ext}` = extension) next to the
/// original; a number is appended if the name is taken.
pub fn copy_path(original: &Path, template: &str) -> PathBuf {
    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = original
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "png".into());
    let base = template.replace("{name}", &stem).replace("{ext}", &ext);
    let dir = original.parent().unwrap_or(Path::new("."));
    let mut candidate = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    candidate
}

fn day_dir_name(ts: i64) -> String {
    let (y, m, d) = civil_from_days(ts.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Copies the original into `backup_dir/YYYY-MM-DD/HHMMSS_name` before it is overwritten.
pub fn backup_original(original: &Path, backup_dir: &Path) -> std::io::Result<PathBuf> {
    let now = unix_seconds(std::time::SystemTime::now());
    let dir = backup_dir.join(day_dir_name(now));
    std::fs::create_dir_all(&dir)?;
    let secs = now.rem_euclid(86_400);
    let name = original
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut target = dir.join(format!(
        "{:02}{:02}{:02}_{name}",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    ));
    let mut n = 2;
    while target.exists() {
        target = dir.join(format!(
            "{:02}{:02}{:02}_{n}_{name}",
            secs / 3600,
            secs / 60 % 60,
            secs % 60
        ));
        n += 1;
    }
    std::fs::copy(original, &target)?;
    Ok(target)
}

/// Deletes backup day folders older than `days`. Returns how many were removed.
pub fn cleanup_backups(backup_dir: &Path, days: u32, now: i64) -> usize {
    let cutoff = now.div_euclid(86_400) - days as i64;
    let Ok(rd) = std::fs::read_dir(backup_dir) else {
        return 0;
    };
    let mut removed = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let parts: Vec<&str> = name.split('-').collect();
        let parsed = (parts.len() == 3)
            .then(|| {
                Some((
                    parts[0].parse::<i64>().ok()?,
                    parts[1].parse::<u32>().ok()?,
                    parts[2].parse::<u32>().ok()?,
                ))
            })
            .flatten();
        if let Some((y, m, d)) = parsed
            && glance_imaging::exif_info::days_from_civil(y, m, d) < cutoff
            && std::fs::remove_dir_all(e.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Writes `bytes` to `target` atomically (temp file in the same folder, then rename).
pub fn write_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = target.with_extension("glance-tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_names_do_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let orig = dir.path().join("Фото.jpg");
        std::fs::write(&orig, b"x").unwrap();
        let c1 = copy_path(&orig, "{name}_edited");
        assert_eq!(c1.file_name().unwrap(), "Фото_edited.jpg");
        std::fs::write(&c1, b"x").unwrap();
        assert_eq!(
            copy_path(&orig, "{name}_edited").file_name().unwrap(),
            "Фото_edited (2).jpg"
        );
    }

    #[test]
    fn backups_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let orig = dir.path().join("a.png");
        std::fs::write(&orig, b"data").unwrap();
        let b = backup_original(&orig, &dir.path().join("backup")).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"data");
        std::fs::create_dir_all(dir.path().join("backup/2000-01-01")).unwrap();
        let now = unix_seconds(std::time::SystemTime::now());
        assert_eq!(cleanup_backups(&dir.path().join("backup"), 30, now), 1);
        assert!(b.exists());
        write_atomic(&orig, b"new").unwrap();
        assert_eq!(std::fs::read(&orig).unwrap(), b"new");
    }
}
