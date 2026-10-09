//! Where the application keeps its files.

use crate::platform::app_dir_name;
use crate::{CoreError, Result};
use std::path::{Path, PathBuf};

/// Name of the marker file that switches to portable mode.
pub const PORTABLE_MARKER: &str = "portable.txt";

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
    pub portable: bool,
}

impl AppPaths {
    /// Portable mode if `portable.txt` lies next to the executable, per-user dirs otherwise.
    pub fn detect() -> Result<Self> {
        if let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf))
            && exe_dir.join(PORTABLE_MARKER).is_file()
        {
            return Ok(Self::portable_in(&exe_dir));
        }
        let base = directories::BaseDirs::new().ok_or(CoreError::NoHome)?;
        let name = app_dir_name();
        Ok(Self {
            config_dir: base.config_dir().join(name),
            cache_dir: base.cache_dir().join(name),
            data_dir: base.data_dir().join(name),
            portable: false,
        })
    }

    /// All data in `<dir>/GlanceData`.
    pub fn portable_in(dir: &Path) -> Self {
        let root = dir.join("GlanceData");
        Self {
            config_dir: root.join("config"),
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            portable: true,
        }
    }

    /// Everything under one directory (tests).
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            config_dir: dir.join("config"),
            cache_dir: dir.join("cache"),
            data_dir: dir.join("data"),
            portable: false,
        }
    }

    pub fn ensure(&self) -> Result<()> {
        for d in [
            &self.config_dir,
            &self.cache_dir,
            &self.data_dir,
            &self.thumbs_dir(),
            &self.backup_dir(),
        ] {
            std::fs::create_dir_all(d).map_err(|e| CoreError::io(d, e))?;
        }
        Ok(())
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.toml")
    }

    pub fn db_file(&self) -> PathBuf {
        self.data_dir.join("glance.db")
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.cache_dir.join("thumbs")
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.data_dir.join("backup")
    }

    pub fn log_file(&self) -> PathBuf {
        self.data_dir.join("glance.log")
    }
}
