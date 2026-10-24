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
    /// `portable.txt` was found, but the program folder is not writable (for example
    /// `C:\Program Files`): the per-user folders are used instead.
    pub portable_unwritable: Option<PathBuf>,
}

impl AppPaths {
    /// Portable mode if `portable.txt` lies next to the executable and that folder is
    /// writable, per-user dirs otherwise.
    pub fn detect() -> Result<Self> {
        let mut unwritable = None;
        if let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf))
            && exe_dir.join(PORTABLE_MARKER).is_file()
        {
            let portable = Self::portable_in(&exe_dir);
            if portable.ensure().is_ok() && is_writable(&portable.config_dir) {
                return Ok(portable);
            }
            unwritable = Some(exe_dir);
        }
        let base = directories::BaseDirs::new().ok_or(CoreError::NoHome)?;
        let name = app_dir_name();
        Ok(Self {
            config_dir: base.config_dir().join(name),
            cache_dir: base.cache_dir().join(name),
            data_dir: base.data_dir().join(name),
            portable: false,
            portable_unwritable: unwritable,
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
            portable_unwritable: None,
        }
    }

    /// Where everything lives, for messages.
    pub fn describe(&self) -> String {
        crate::platform::display_path(&self.config_dir)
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

/// True if a file can be created in `dir` (directory permissions alone do not tell on
/// Windows, where `Program Files` looks writable but is not for a normal user).
fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(".glance-write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}
