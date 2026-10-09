//! Windows implementation of the platform layer.

use super::StandardFolder;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const OS_NAME: &str = "Windows";
pub const APP_DIR_NAME: &str = "Glance";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
/// Marks a path stored as raw UTF-16 because it is not valid Unicode.
const WIDE_MARKER: u8 = 0xFF;

pub fn path_to_bytes(path: &Path) -> Vec<u8> {
    match path.to_str() {
        Some(s) => s.as_bytes().to_vec(),
        None => {
            let mut out = vec![WIDE_MARKER];
            for unit in path.as_os_str().encode_wide() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
    }
}

pub fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    if let Some(rest) = bytes.strip_prefix(&[WIDE_MARKER]) {
        let wide: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return PathBuf::from(OsString::from_wide(&wide));
    }
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn normalized(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\").to_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

pub fn path_key(path: &Path) -> Vec<u8> {
    normalized(path).into_bytes()
}

pub fn path_starts_with(child: &Path, parent: &Path) -> bool {
    Path::new(&normalized(child)).starts_with(Path::new(&normalized(parent)))
}

fn existing_drives() -> Vec<PathBuf> {
    (b'C'..=b'Z')
        .map(|c| PathBuf::from(format!("{}:\\", c as char)))
        .filter(|p| p.exists())
        .collect()
}

pub fn extra_standard_folders() -> Vec<StandardFolder> {
    let mut out = Vec::new();
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(root) = std::env::var_os(var) {
            let root = PathBuf::from(root);
            for sub in ["Pictures", "Изображения", "Фото", "Photos"] {
                let p = root.join(sub);
                if p.is_dir() {
                    out.push(StandardFolder {
                        label: format!("OneDrive {sub}"),
                        path: p,
                    });
                }
            }
        }
    }
    out
}

pub fn external_roots() -> Vec<PathBuf> {
    let system = std::env::var_os("SystemDrive")
        .map(|d| PathBuf::from(format!("{}\\", d.to_string_lossy())))
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    existing_drives()
        .into_iter()
        .filter(|d| path_key(d) != path_key(&system))
        .collect()
}

pub fn scan_roots() -> Vec<PathBuf> {
    existing_drives()
}

const SYSTEM_DIRS: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "appdata",
    "$recycle.bin",
    "system volume information",
    "$winreagent",
    "$windows.~bt",
    "$windows.~ws",
    "recovery",
    "perflogs",
    "msocache",
    "config.msi",
    "windows.old",
];

pub fn is_system_dir(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy().to_lowercase();
    SYSTEM_DIRS.contains(&name.as_str())
}

pub fn is_hidden(path: &Path) -> bool {
    if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
        return true;
    }
    std::fs::symlink_metadata(path)
        .map(|m| m.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0)
        .unwrap_or(false)
}

pub fn filesystem_id(path: &Path) -> Option<u64> {
    match path.components().next()? {
        Component::Prefix(p) => {
            let s = p.as_os_str().to_string_lossy().to_lowercase();
            Some(s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
            }))
        }
        _ => None,
    }
}

pub fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    let arg = format!("/select,\"{}\"", path.display());
    Command::new("explorer.exe").raw_arg(arg).spawn().map(|_| ())
}

pub fn open_with_default(target: &Path) -> std::io::Result<()> {
    Command::new("explorer.exe").arg(target).spawn().map(|_| ())
}

fn reg(args: &[&str]) -> std::io::Result<()> {
    let status = Command::new("reg.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("reg.exe {} failed", args.join(" "))))
    }
}

pub fn register_file_associations(exe: &Path, _mimes: &[&str], extensions: &[&str]) -> std::io::Result<String> {
    let exe = exe.display().to_string();
    let progid = "Glance.Image";
    let classes = "HKCU\\Software\\Classes";
    let command = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");
    reg(&[
        "add",
        &format!("{classes}\\{progid}"),
        "/ve",
        "/d",
        "Glance image",
        "/f",
    ])?;
    reg(&[
        "add",
        &format!("{classes}\\{progid}\\DefaultIcon"),
        "/ve",
        "/d",
        &icon,
        "/f",
    ])?;
    reg(&[
        "add",
        &format!("{classes}\\{progid}\\shell\\open\\command"),
        "/ve",
        "/d",
        &command,
        "/f",
    ])?;
    let app_key = format!("{classes}\\Applications\\glance.exe");
    reg(&[
        "add",
        &format!("{app_key}\\shell\\open\\command"),
        "/ve",
        "/d",
        &command,
        "/f",
    ])?;
    let caps = "HKCU\\Software\\Glance\\Capabilities";
    reg(&["add", caps, "/v", "ApplicationName", "/d", "Glance", "/f"])?;
    reg(&[
        "add",
        caps,
        "/v",
        "ApplicationDescription",
        "/d",
        "Fast local image viewer",
        "/f",
    ])?;
    for ext in extensions {
        let dotted = format!(".{ext}");
        reg(&[
            "add",
            &format!("{classes}\\{dotted}\\OpenWithProgids"),
            "/v",
            progid,
            "/t",
            "REG_NONE",
            "/f",
        ])?;
        reg(&[
            "add",
            &format!("{app_key}\\SupportedTypes"),
            "/v",
            &dotted,
            "/d",
            "",
            "/f",
        ])?;
        reg(&[
            "add",
            &format!("{caps}\\FileAssociations"),
            "/v",
            &dotted,
            "/d",
            progid,
            "/f",
        ])?;
    }
    reg(&[
        "add",
        "HKCU\\Software\\RegisteredApplications",
        "/v",
        "Glance",
        "/d",
        "Software\\Glance\\Capabilities",
        "/f",
    ])?;
    // Windows 10/11 only lets the user pick the default app; open the right settings page.
    let _ = Command::new("explorer.exe").arg("ms-settings:defaultapps").spawn();
    Ok("Glance is registered. Pick it in Settings → Apps → Default apps.".to_string())
}

pub fn canonical(path: &Path) -> PathBuf {
    let Ok(p) = std::fs::canonicalize(path) else {
        return std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    };
    // `canonicalize` returns `\\?\C:\...`; keep the familiar form unless it is a UNC path.
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p,
    }
}

/// Lets the running instance bring its window to the front (Windows only allows the
/// foreground process to hand over focus).
pub fn allow_foreground_handoff() {
    // SAFETY: plain Win32 call without pointers; ASFW_ANY allows any process.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
            windows_sys::Win32::UI::WindowsAndMessaging::ASFW_ANY,
        );
    }
}

pub fn watch_limit_hint() -> Option<&'static str> {
    None
}

pub fn file_uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    format!(
        "file:///{}",
        super::percent_encode_path(s.as_bytes()).replace("%3A", ":")
    )
}

pub fn path_from_uri_path(decoded: &[u8]) -> PathBuf {
    let s = String::from_utf8_lossy(decoded);
    let s = s.trim_start_matches('/');
    PathBuf::from(s.replace('/', "\\"))
}

pub fn instance_socket_name() -> std::io::Result<interprocess::local_socket::Name<'static>> {
    use interprocess::local_socket::{GenericNamespaced, ToNsName};
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    let name: String = format!("glance-instance-{user}")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    name.to_ns_name::<GenericNamespaced>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_keys() {
        assert_eq!(
            path_key(Path::new("C:\\Foo\\BAR.jpg")),
            path_key(Path::new("c:/foo/bar.JPG"))
        );
        assert!(path_starts_with(
            Path::new("C:\\Photos\\2020\\a.jpg"),
            Path::new("c:\\photos")
        ));
    }

    #[test]
    fn system_dirs() {
        assert!(is_system_dir(Path::new("C:\\Windows")));
        assert!(is_system_dir(Path::new("D:\\$RECYCLE.BIN")));
        assert!(!is_system_dir(Path::new("C:\\Users")));
    }

    #[test]
    fn uri() {
        assert_eq!(file_uri(Path::new("C:\\a b\\c.jpg")), "file:///C:/a%20b/c.jpg");
        assert_eq!(path_from_uri_path(b"/C:/a b/c.jpg"), PathBuf::from("C:\\a b\\c.jpg"));
    }
}
