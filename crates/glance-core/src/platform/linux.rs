//! Linux (and other freedesktop systems) implementation of the platform layer.

use super::StandardFolder;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const OS_NAME: &str = "Linux";
pub const APP_DIR_NAME: &str = "glance";

pub fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

pub fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

pub fn path_key(path: &Path) -> Vec<u8> {
    let mut b = path_to_bytes(path);
    while b.len() > 1 && b.ends_with(b"/") {
        b.pop();
    }
    b
}

pub fn path_starts_with(child: &Path, parent: &Path) -> bool {
    child.starts_with(parent)
}

pub fn extra_standard_folders() -> Vec<StandardFolder> {
    // XDG user dirs (with localized names) are already covered by `directories`.
    // Fall back to ~/Pictures when user-dirs.dirs is missing.
    let mut out = Vec::new();
    if let Some(base) = directories::BaseDirs::new() {
        let p = base.home_dir().join("Pictures");
        if p.is_dir() {
            out.push(StandardFolder {
                label: "Pictures".into(),
                path: p,
            });
        }
    }
    out
}

fn user_name() -> Option<String> {
    std::env::var("USER").ok().or_else(|| {
        directories::BaseDirs::new().and_then(|b| b.home_dir().file_name().map(|n| n.to_string_lossy().into_owned()))
    })
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

pub fn external_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(user) = user_name() {
        out.extend(subdirs(&Path::new("/media").join(&user)));
        out.extend(subdirs(&Path::new("/run/media").join(&user)));
    }
    out.extend(subdirs(Path::new("/mnt")));
    out
}

pub fn scan_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(base) = directories::BaseDirs::new() {
        out.push(base.home_dir().to_path_buf());
    }
    out.extend(external_roots());
    out
}

const SYSTEM_DIRS: &[&str] = &[
    "/proc",
    "/sys",
    "/dev",
    "/run",
    "/usr",
    "/var",
    "/etc",
    "/boot",
    "/snap",
    "/tmp",
    "/lib",
    "/lib32",
    "/lib64",
    "/bin",
    "/sbin",
    "/lost+found",
    "/srv",
];

const HOME_JUNK: &[&str] = &[
    ".cache",
    ".local/share/Steam",
    ".var/app",
    ".local/share/Trash",
    ".steam",
    "snap",
];

pub fn is_system_dir(path: &Path) -> bool {
    if SYSTEM_DIRS.iter().any(|d| path == Path::new(d)) {
        return true;
    }
    if let Some(base) = directories::BaseDirs::new() {
        let home = base.home_dir();
        if let Ok(rel) = path.strip_prefix(home) {
            return HOME_JUNK.iter().any(|j| rel == Path::new(j));
        }
    }
    false
}

pub fn is_hidden(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.as_bytes().first() == Some(&b'.'))
}

pub fn filesystem_id(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.dev())
}

fn run_quiet(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    let uri = file_uri(path);
    let folder = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| path.to_path_buf());
    // D-Bus calls can block while the file manager starts; never block the UI thread.
    std::thread::Builder::new()
        .name("reveal".into())
        .spawn(move || {
            let dbus = run_quiet(Command::new("dbus-send").args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.FileManager1",
                "--type=method_call",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
                &format!("array:string:{uri}"),
                "string:",
            ]));
            let ok = dbus
                || run_quiet(Command::new("gdbus").args([
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.FileManager1",
                    "--object-path",
                    "/org/freedesktop/FileManager1",
                    "--method",
                    "org.freedesktop.FileManager1.ShowItems",
                    &format!("['{uri}']"),
                    "",
                ]));
            if !ok {
                let _ = Command::new("xdg-open")
                    .arg(&folder)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        })
        .map(|_| ())
}

pub fn open_with_default(target: &Path) -> std::io::Result<()> {
    Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Quotes an argument for the `Exec=` key of a desktop entry.
fn desktop_exec_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn desktop_file() -> Option<PathBuf> {
    Some(
        directories::BaseDirs::new()?
            .data_dir()
            .join("applications/glance.desktop"),
    )
}

/// Installs `glance.desktop` (menu entry and "Open with"); `start_menu` / `desktop` have no
/// separate meaning here.
pub fn integrate(
    exe: &Path,
    mimes: &[&str],
    _extensions: &[&str],
    _opts: super::IntegrationOptions,
) -> std::io::Result<()> {
    // Inside an AppImage the real executable path is in $APPIMAGE.
    let exe = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .unwrap_or_else(|| exe.to_path_buf());
    let file = desktop_file().ok_or_else(|| std::io::Error::other("no home directory"))?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName=Glance\nGenericName=Image Viewer\nComment=Fast local image viewer\n\
         Exec={} %F\nIcon=glance\nTerminal=false\nCategories=Graphics;Viewer;\nMimeType={};\n",
        desktop_exec_quote(&exe.to_string_lossy()),
        mimes.join(";")
    );
    std::fs::write(&file, desktop)?;
    if let Some(dir) = file.parent() {
        let _ = run_quiet(Command::new("update-desktop-database").arg(dir));
    }
    Ok(())
}

pub fn remove_integration(_extensions: &[&str]) -> std::io::Result<()> {
    if let Some(file) = desktop_file() {
        let _ = std::fs::remove_file(&file);
        if let Some(dir) = file.parent() {
            let _ = run_quiet(Command::new("update-desktop-database").arg(dir));
        }
    }
    Ok(())
}

pub fn integration_state() -> super::IntegrationState {
    let text = desktop_file().and_then(|f| std::fs::read_to_string(f).ok());
    let registered_exe = text.as_deref().and_then(|t| {
        let exec = t.lines().find_map(|l| l.strip_prefix("Exec="))?;
        let path = exec.strip_prefix('"')?.split('"').next()?;
        Some(PathBuf::from(path.replace("\\\\", "\\")))
    });
    super::IntegrationState {
        start_menu: registered_exe.is_some(),
        registered_exe,
        desktop: false,
    }
}

/// Makes Glance the default for its MIME types (xdg-mime).
pub fn open_default_apps_settings() -> std::io::Result<()> {
    let text = desktop_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .ok_or_else(|| std::io::Error::other("glance.desktop is not installed"))?;
    let mimes: Vec<&str> = text
        .lines()
        .find_map(|l| l.strip_prefix("MimeType="))
        .map(|m| m.split(';').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let mut args = vec!["default", "glance.desktop"];
    args.extend(mimes);
    if run_quiet(Command::new("xdg-mime").args(&args)) {
        Ok(())
    } else {
        Err(std::io::Error::other("xdg-mime failed"))
    }
}

pub fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// Focus hand-over needs no permission on Linux desktops.
pub fn allow_foreground_handoff() {}

pub fn show_error_box(title: &str, text: &str) {
    eprintln!("{title}: {text}");
}

pub fn set_dark_title_bar(_hwnd: isize, _dark: bool) {}

/// The compositor decides about blur on Linux.
pub fn enable_backdrop_blur(_hwnd: isize) -> bool {
    false
}

pub fn watch_limit_hint() -> Option<&'static str> {
    Some(
        "The inotify watch limit is exhausted, so folder changes are picked up only on start and on \"Rescan\".\n\
         To raise the limit run:\n  echo fs.inotify.max_user_watches=524288 | sudo tee /etc/sysctl.d/40-glance.conf && sudo sysctl --system",
    )
}

pub fn file_uri(path: &Path) -> String {
    format!("file://{}", super::percent_encode_path(path.as_os_str().as_bytes()))
}

pub fn path_from_uri_path(decoded: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(decoded.to_vec()))
}

pub fn instance_socket_name() -> std::io::Result<interprocess::local_socket::Name<'static>> {
    use interprocess::local_socket::{GenericFilePath, ToFsName};
    let path = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if Path::new(&dir).is_dir() => PathBuf::from(dir).join("glance.sock"),
        _ => std::env::temp_dir().join(format!("glance-{}.sock", user_name().unwrap_or_else(|| "user".into()))),
    };
    path.to_fs_name::<GenericFilePath>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_utf8_roundtrip() {
        let raw = b"/tmp/\xff\xfe-\xd0\xa4.jpg".to_vec();
        let p = path_from_bytes(&raw);
        assert_eq!(path_to_bytes(&p), raw);
        assert!(p.to_str().is_none());
    }

    #[test]
    fn non_utf8_file_is_listed_and_decoded() {
        let dir = tempfile::tempdir().unwrap();
        let name = OsString::from_vec(b"\xff\xfe-photo.png".to_vec());
        let path = dir.path().join(&name);
        let mut png = Vec::new();
        let img = glance_imaging::Rgba::filled(6, 4, [10, 20, 30, 255]);
        png.extend(glance_imaging::thumb::encode_png(&img).unwrap());
        std::fs::write(&path, png).unwrap();
        let list = crate::folder::list_folder_images(dir.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].path, path);
        let decoded = glance_imaging::decode::decode_still(&list[0].path, None).unwrap();
        assert_eq!((decoded.image.width, decoded.image.height), (6, 4));
        // Survives a round trip through the database / settings encodings.
        assert_eq!(path_from_bytes(&path_to_bytes(&path)), path);
        assert_eq!(
            crate::serde_path::from_string(&crate::serde_path::to_string(&path)),
            path
        );
    }

    #[test]
    fn case_sensitive_keys() {
        assert_ne!(path_key(Path::new("/a/B.jpg")), path_key(Path::new("/a/b.jpg")));
        assert_eq!(path_key(Path::new("/a/b/")), path_key(Path::new("/a/b")));
    }

    #[test]
    fn system_dirs() {
        assert!(is_system_dir(Path::new("/proc")));
        assert!(!is_system_dir(Path::new("/home")));
    }

    #[test]
    fn exec_quoting() {
        assert_eq!(desktop_exec_quote("/opt/my app/gl$"), "\"/opt/my app/gl\\$\"");
    }
}
