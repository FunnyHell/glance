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

const PROGID: &str = "Glance.Image";
const CLASSES: &str = r"HKEY_CURRENT_USER\Software\Classes";
const CAPABILITIES: &str = r"Software\Glance\Capabilities";

/// Escapes a value for a `.reg` file.
fn reg_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Applies a `.reg` script in one go (one process instead of dozens of `reg add`).
fn reg_import(script: &str) -> std::io::Result<()> {
    let path = std::env::temp_dir().join(format!("glance-{}.reg", std::process::id()));
    // regedit format: UTF-16 LE with a byte order mark.
    let mut bytes = vec![0xFF, 0xFE];
    for u in format!("Windows Registry Editor Version 5.00\r\n\r\n{script}").encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&path, bytes)?;
    let status = Command::new("reg.exe")
        .arg("import")
        .arg(&path)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let _ = std::fs::remove_file(&path);
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err(std::io::Error::other("reg import failed")),
        Err(e) => Err(e),
    }
}

fn reg_query_default(key: &str) -> Option<String> {
    let out = Command::new("reg.exe")
        .args(["query", key, "/ve"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = text.lines().find(|l| l.contains("REG_SZ"))?;
    Some(line.split("REG_SZ").nth(1)?.trim().to_string())
}

/// Tells Explorer that file associations changed ("Open with" refreshes at once).
fn notify_associations_changed() {
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
}

fn start_menu_shortcut() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?;
    Some(
        base.config_dir()
            .join(r"Microsoft\Windows\Start Menu\Programs\Glance.lnk"),
    )
}

fn desktop_shortcut() -> Option<PathBuf> {
    Some(directories::UserDirs::new()?.desktop_dir()?.join("Glance.lnk"))
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Creates a `.lnk` through the shell's own COM object.
fn create_shortcut(lnk: &Path, exe: &Path) -> std::io::Result<()> {
    if let Some(dir) = lnk.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let exe_s = exe.display().to_string();
    let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
    let script = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath = {}; \
         $s.WorkingDirectory = {}; $s.IconLocation = {}; $s.Description = 'Glance: просмотр и галерея изображений'; $s.Save()",
        ps_quote(&lnk.display().to_string()),
        ps_quote(&exe_s),
        ps_quote(&dir),
        ps_quote(&format!("{exe_s},0")),
    );
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() && lnk.exists() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("cannot create {}", lnk.display())))
    }
}

pub fn integrate(
    exe: &Path,
    _mimes: &[&str],
    extensions: &[&str],
    opts: super::IntegrationOptions,
) -> std::io::Result<()> {
    let exe_s = exe.display().to_string();
    let command = reg_str(&format!("\"{exe_s}\" \"%1\""));
    let icon = reg_str(&format!("\"{exe_s}\",0"));
    let mut s = String::new();
    // The file type "Glance image".
    s += &format!(
        "[{CLASSES}\\{PROGID}]\r\n@=\"Изображение Glance\"\r\n\"FriendlyTypeName\"=\"Изображение Glance\"\r\n\r\n"
    );
    s += &format!("[{CLASSES}\\{PROGID}\\DefaultIcon]\r\n@={icon}\r\n\r\n");
    s += &format!("[{CLASSES}\\{PROGID}\\shell\\open]\r\n\"FriendlyAppName\"=\"Glance\"\r\n\r\n");
    s += &format!("[{CLASSES}\\{PROGID}\\shell\\open\\command]\r\n@={command}\r\n\r\n");
    // The application itself: name and icon in "Open with".
    let app = format!("{CLASSES}\\Applications\\glance.exe");
    s += &format!("[{app}]\r\n\"FriendlyAppName\"=\"Glance\"\r\n\r\n");
    s += &format!("[{app}\\DefaultIcon]\r\n@={icon}\r\n\r\n");
    s += &format!("[{app}\\shell\\open]\r\n\"FriendlyAppName\"=\"Glance\"\r\n\r\n");
    s += &format!("[{app}\\shell\\open\\command]\r\n@={command}\r\n\r\n");
    s += &format!("[{app}\\SupportedTypes]\r\n");
    for ext in extensions {
        s += &format!("\".{ext}\"=\"\"\r\n");
    }
    s += "\r\n";
    // Default-apps capabilities (Settings → Apps → Default apps → Glance).
    s += &format!(
        "[HKEY_CURRENT_USER\\{CAPABILITIES}]\r\n\"ApplicationName\"=\"Glance\"\r\n\
         \"ApplicationDescription\"=\"Быстрый просмотр и галерея изображений\"\r\n\"ApplicationIcon\"={icon}\r\n\r\n"
    );
    s += &format!("[HKEY_CURRENT_USER\\{CAPABILITIES}\\FileAssociations]\r\n");
    for ext in extensions {
        s += &format!("\".{ext}\"=\"{PROGID}\"\r\n");
    }
    s += "\r\n";
    s += &format!(
        "[HKEY_CURRENT_USER\\Software\\RegisteredApplications]\r\n\"Glance\"={}\r\n\r\n",
        reg_str(CAPABILITIES)
    );
    for ext in extensions {
        s += &format!("[{CLASSES}\\.{ext}\\OpenWithProgids]\r\n\"{PROGID}\"=hex(0):\r\n\r\n");
    }
    reg_import(&s)?;
    let mut errors = Vec::new();
    for (want, lnk) in [
        (opts.start_menu, start_menu_shortcut()),
        (opts.desktop, desktop_shortcut()),
    ] {
        let Some(lnk) = lnk else { continue };
        if want {
            if let Err(e) = create_shortcut(&lnk, exe) {
                errors.push(e.to_string());
            }
        } else {
            let _ = std::fs::remove_file(&lnk);
        }
    }
    notify_associations_changed();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(std::io::Error::other(errors.join("; ")))
    }
}

pub fn remove_integration(extensions: &[&str]) -> std::io::Result<()> {
    let mut s = String::new();
    s += &format!("[-{CLASSES}\\{PROGID}]\r\n\r\n");
    s += &format!("[-{CLASSES}\\Applications\\glance.exe]\r\n\r\n");
    s += "[-HKEY_CURRENT_USER\\Software\\Glance]\r\n\r\n";
    s += "[HKEY_CURRENT_USER\\Software\\RegisteredApplications]\r\n\"Glance\"=-\r\n\r\n";
    for ext in extensions {
        s += &format!("[{CLASSES}\\.{ext}\\OpenWithProgids]\r\n\"{PROGID}\"=-\r\n\r\n");
    }
    reg_import(&s)?;
    for lnk in [start_menu_shortcut(), desktop_shortcut()].into_iter().flatten() {
        let _ = std::fs::remove_file(lnk);
    }
    notify_associations_changed();
    Ok(())
}

pub fn integration_state() -> super::IntegrationState {
    let registered_exe =
        reg_query_default(&format!(r"HKCU\Software\Classes\{PROGID}\shell\open\command")).and_then(|cmd| {
            // "C:\path\glance.exe" "%1"
            let rest = cmd.strip_prefix('"')?;
            Some(PathBuf::from(&rest[..rest.find('"')?]))
        });
    super::IntegrationState {
        registered_exe,
        start_menu: start_menu_shortcut().is_some_and(|p| p.exists()),
        desktop: desktop_shortcut().is_some_and(|p| p.exists()),
    }
}

/// Windows 10/11 only let the user pick the default app; open Glance's page there.
pub fn open_default_apps_settings() -> std::io::Result<()> {
    Command::new("explorer.exe")
        .arg("ms-settings:defaultapps?registeredAppUser=Glance")
        .spawn()
        .map(|_| ())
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn show_error_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let (t, c) = (wide(text), wide(title));
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

pub fn set_dark_title_bar(hwnd: isize, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    let value: i32 = dark.into();
    unsafe {
        DwmSetWindowAttribute(
            hwnd as windows_sys::Win32::Foundation::HWND,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&value as *const i32).cast(),
            4,
        );
    }
}

/// Windows 11 22H2+: the acrylic system backdrop behind the client area. Windows 10: the
/// undocumented accent policy that DWM has supported since 1803.
pub fn enable_backdrop_blur(hwnd: isize) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Controls::MARGINS;
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    unsafe {
        let dark: i32 = 1;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            4,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        DwmExtendFrameIntoClientArea(hwnd, &margins);
        let kind = DWMSBT_TRANSIENTWINDOW;
        let hr = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE as u32, (&kind as *const i32).cast(), 4);
        if hr >= 0 && windows_build() >= 22621 {
            return true;
        }
        accent_blur(hwnd)
    }
}

fn windows_build() -> u32 {
    // The build number is in the registry; GetVersionEx lies without a manifest.
    std::process::Command::new("reg")
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "/v",
            "CurrentBuildNumber",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .last()
                .and_then(|n| n.parse().ok())
        })
        .unwrap_or(0)
}

/// `SetWindowCompositionAttribute(WCA_ACCENT_POLICY, ACCENT_ENABLE_BLURBEHIND)`.
unsafe fn accent_blur(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        gradient: u32,
        animation: u32,
    }
    #[repr(C)]
    struct CompositionData {
        attribute: u32,
        data: *mut core::ffi::c_void,
        size: usize,
    }
    type SetWca = unsafe extern "system" fn(windows_sys::Win32::Foundation::HWND, *mut CompositionData) -> i32;
    unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        if user32.is_null() {
            return false;
        }
        let Some(f) = GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast()) else {
            return false;
        };
        let set: SetWca = std::mem::transmute(f);
        let mut accent = AccentPolicy {
            state: 3, // ACCENT_ENABLE_BLURBEHIND
            flags: 0,
            gradient: 0,
            animation: 0,
        };
        let mut data = CompositionData {
            attribute: 19, // WCA_ACCENT_POLICY
            data: (&mut accent as *mut AccentPolicy).cast(),
            size: std::mem::size_of::<AccentPolicy>(),
        };
        set(hwnd, &mut data) != 0
    }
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
