//! Everything that differs between Windows and Linux lives here.
//!
//! The rest of the code base calls only the functions of this module and never uses
//! `#[cfg(target_os = ...)]` itself.

#[cfg(not(windows))]
mod linux;
#[cfg(not(windows))]
use linux as imp;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as imp;

mod instance;

pub use instance::{InstanceMessage, InstanceServer, send_to_running_instance};

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Name of the OS for logs and the about box.
pub const OS_NAME: &str = imp::OS_NAME;

/// Directory name used under the per-user config, cache and data roots.
pub fn app_dir_name() -> &'static str {
    imp::APP_DIR_NAME
}

/// Serializes a path to bytes without loss (non-UTF-8 names included).
pub fn path_to_bytes(path: &Path) -> Vec<u8> {
    imp::path_to_bytes(path)
}

/// Inverse of [`path_to_bytes`].
pub fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    imp::path_from_bytes(bytes)
}

/// Key for comparing paths the way the file system does: case-insensitive on Windows,
/// byte-exact on Linux.
pub fn path_key(path: &Path) -> Vec<u8> {
    imp::path_key(path)
}

/// True when two paths name the same entry by the file system's comparison rules.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// True when `child` is `parent` or inside it.
pub fn path_starts_with(child: &Path, parent: &Path) -> bool {
    imp::path_starts_with(child, parent)
}

/// A well-known folder offered in the first-run wizard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandardFolder {
    pub label: String,
    pub path: PathBuf,
}

/// Pictures, Desktop, Downloads and similar folders of this OS that exist.
pub fn standard_folders() -> Vec<StandardFolder> {
    let mut out = Vec::new();
    if let Some(user) = directories::UserDirs::new() {
        let candidates = [
            ("Pictures", user.picture_dir()),
            ("Desktop", user.desktop_dir()),
            ("Downloads", user.download_dir()),
        ];
        for (label, dir) in candidates {
            if let Some(dir) = dir
                && dir.is_dir()
            {
                out.push(StandardFolder {
                    label: label.to_string(),
                    path: dir.to_path_buf(),
                });
            }
        }
    }
    out.extend(imp::extra_standard_folders());
    dedup_folders(&mut out);
    out
}

/// DCIM folders on mounted removable devices (cameras, memory cards, phones in mass storage mode).
pub fn device_dcim_folders() -> Vec<StandardFolder> {
    let mut out = Vec::new();
    for root in imp::external_roots() {
        for name in ["DCIM", "dcim"] {
            let dcim = root.join(name);
            if dcim.is_dir() {
                out.push(StandardFolder {
                    label: format!("DCIM ({})", root.display()),
                    path: dcim,
                });
                break;
            }
        }
    }
    dedup_folders(&mut out);
    out
}

fn dedup_folders(v: &mut Vec<StandardFolder>) {
    let mut seen = std::collections::HashSet::new();
    v.retain(|f| seen.insert(path_key(&f.path)));
}

/// Mounted drives / external volumes.
pub fn external_roots() -> Vec<PathBuf> {
    imp::external_roots()
}

/// Roots offered for "Find folders with images": drive letters on Windows,
/// the home folder and mounted disks on Linux.
pub fn scan_roots() -> Vec<PathBuf> {
    imp::scan_roots()
}

/// System directories that the folder search must never enter.
pub fn is_system_dir(path: &Path) -> bool {
    imp::is_system_dir(path)
}

/// True for hidden entries (dot-files on Linux, hidden attribute or dot on Windows).
pub fn is_hidden(path: &Path) -> bool {
    imp::is_hidden(path)
}

/// Identifier of the file system a path lives on (device id); `None` if unknown.
pub fn filesystem_id(path: &Path) -> Option<u64> {
    imp::filesystem_id(path)
}

/// Moves a file to the OS trash.
pub fn move_to_trash(path: &Path) -> std::io::Result<()> {
    trash::delete(path).map_err(|e| std::io::Error::other(e.to_string()))
}

/// Shows a blocking error message box (Windows); elsewhere the message goes to stderr.
pub fn show_error_box(title: &str, text: &str) {
    imp::show_error_box(title, text)
}

/// Dark or light window title bar (Windows 10 2004+ / 11); no-op elsewhere.
pub fn set_dark_title_bar(hwnd: isize, dark: bool) {
    imp::set_dark_title_bar(hwnd, dark)
}

/// Blurs whatever is behind the transparent parts of a window (Windows 10/11).
/// `hwnd` is the native window handle; returns false if the system cannot do it.
pub fn enable_backdrop_blur(hwnd: isize) -> bool {
    imp::enable_backdrop_blur(hwnd)
}

/// Opens the system file manager with the file selected (or its folder as a fallback).
pub fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    imp::reveal_in_file_manager(path)
}

/// Opens a URL or file with the default handler.
pub fn open_with_default(target: &Path) -> std::io::Result<()> {
    imp::open_with_default(target)
}

/// What to set up besides the file associations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntegrationOptions {
    pub start_menu: bool,
    pub desktop: bool,
}

/// What is set up now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntegrationState {
    /// The program registered for "Open with" (may differ from the running one if moved).
    pub registered_exe: Option<PathBuf>,
    pub start_menu: bool,
    pub desktop: bool,
}

/// Registers the program with the system: "Open with", default-apps entry, Start menu
/// shortcut (Windows) / `.desktop` entry (Linux). Per user, no administrator rights.
pub fn integrate(exe: &Path, mimes: &[&str], extensions: &[&str], opts: IntegrationOptions) -> std::io::Result<()> {
    imp::integrate(exe, mimes, extensions, opts)
}

/// Undoes [`integrate`].
pub fn remove_integration(extensions: &[&str]) -> std::io::Result<()> {
    imp::remove_integration(extensions)
}

pub fn integration_state() -> IntegrationState {
    imp::integration_state()
}

/// Lets the user make Glance the default viewer (Windows only allows that in Settings).
pub fn open_default_apps_settings() -> std::io::Result<()> {
    imp::open_default_apps_settings()
}

/// Text explaining how to raise the inotify watch limit; `None` where not applicable.
pub fn watch_limit_hint() -> Option<&'static str> {
    imp::watch_limit_hint()
}

/// Absolute, symlink-resolved path in the form users know (no `\\?\` prefix on Windows).
pub fn canonical(path: &Path) -> PathBuf {
    imp::canonical(path)
}

/// Lossy display of a path for the UI.
pub fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Lossy display of a file name.
pub fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(path))
}

/// Parses a command-line argument into a path (handles `file://` URIs from file managers).
pub fn path_from_arg(arg: OsString) -> PathBuf {
    let bytes = path_to_bytes(Path::new(&arg));
    if let Some(rest) = bytes.strip_prefix(b"file://") {
        let decoded = percent_decode(rest);
        return imp::path_from_uri_path(&decoded);
    }
    PathBuf::from(arg)
}

/// Percent-decodes bytes (`%20` → space).
pub fn percent_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' && i + 2 < input.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(input[i + 1]), hex(input[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

/// Percent-encodes bytes for a `file://` URI path.
pub fn percent_encode_path(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `file://` URI for a path.
pub fn file_uri(path: &Path) -> String {
    imp::file_uri(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_roundtrip() {
        for p in ["C:/Фото/a b.jpg", "/home/u/Изображения/x.png", "rel/path"] {
            let path = Path::new(p);
            assert_eq!(path_from_bytes(&path_to_bytes(path)), path);
        }
    }

    #[test]
    fn percent_coding() {
        assert_eq!(percent_decode(b"a%20b%D0%A4"), "a bФ".as_bytes());
        assert_eq!(percent_decode(b"100%"), b"100%");
        assert_eq!(percent_decode(b"%4"), b"%4");
        assert_eq!(percent_encode_path("/a b/Ф".as_bytes()), "/a%20b/%D0%A4");
    }

    #[test]
    fn starts_with_is_component_based() {
        assert!(path_starts_with(Path::new("/a/b/c.jpg"), Path::new("/a/b")));
        assert!(!path_starts_with(Path::new("/a/bc/c.jpg"), Path::new("/a/b")));
    }
}
