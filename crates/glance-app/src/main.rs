#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Glance: a fast local image viewer and gallery.

mod anim_player;
mod app;
mod basket;
mod bench;
mod cache;
mod compare;
mod editor;
mod filmstrip;
mod folder_picker;
mod gallery;
mod icons;
mod input;
mod library_model;
mod loader;
mod logging;
mod rename;
mod settings_ui;
mod style;
mod tags;
mod textures;
mod toasts;
mod view;
mod viewer;
mod wizard;

use anyhow::Context as _;
use app::{Boot, GlanceApp};
use eframe::egui;
use eframe::wgpu;
use glance_core::library::Library;
use glance_core::paths::AppPaths;
use glance_core::platform::{self, InstanceMessage, InstanceServer};
use glance_core::settings::{GpuBackend, Settings};
use glance_core::thumbcache::ThumbStore;
use loader::{JobKey, JobKind, Loader, prio};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Long side used for the very first decode, before the monitor size is known.
const EARLY_DISPLAY_SIDE: u32 = 4096;

struct Args {
    file: Option<PathBuf>,
    new_instance: bool,
    bench: Option<bench::BenchKind>,
    /// Backend forced on the command line (also used when restarting after a failure).
    renderer: Option<GpuBackend>,
    /// Restarted after a failed backend: do not hand over to "another" instance.
    fallback: bool,
    /// Original arguments, for restarting with another backend.
    raw: Vec<OsString>,
}

fn backend_name(b: GpuBackend) -> &'static str {
    match b {
        GpuBackend::Auto => "auto",
        GpuBackend::Gl => "gl",
        GpuBackend::Vulkan => "vulkan",
        GpuBackend::Dx12 => "dx12",
        GpuBackend::Glow => "glow",
    }
}

fn parse_args() -> Args {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut args = Args {
        file: None,
        new_instance: false,
        bench: None,
        renderer: None,
        fallback: false,
        raw: raw.clone(),
    };
    for a in raw {
        match a.to_str() {
            Some("--new-instance") => args.new_instance = true,
            Some("--fallback") => args.fallback = true,
            Some(s) if bench::BenchKind::parse(s).is_some() => {
                args.bench = bench::BenchKind::parse(s);
                args.new_instance = true;
            }
            Some(s) if s.starts_with("--renderer=") => {
                let name = &s["--renderer=".len()..];
                args.renderer = GpuBackend::ALL.into_iter().find(|b| backend_name(*b) == name);
            }
            Some(s) if s.starts_with("--") => {}
            _ => {
                if args.file.is_none() {
                    args.file = Some(platform::path_from_arg(a));
                }
            }
        }
    }
    args
}

fn main() -> ExitCode {
    let started = Instant::now();
    match run(started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e:#}");
            eprintln!("Glance: {e:#}");
            // Without a console nobody would see the message otherwise.
            platform::show_error_box("Glance не запустился", &format!("{e:#}"));
            ExitCode::FAILURE
        }
    }
}

fn run(started: Instant) -> anyhow::Result<()> {
    let args = parse_args();
    let paths = AppPaths::detect().context("cannot determine application folders")?;
    // Shown in a dialog once the window is up.
    let mut problems = Vec::new();
    if let Some(dir) = &paths.portable_unwritable {
        problems.push(format!(
            "Рядом с программой лежит portable.txt, но в папку {} нельзя записывать (например, это Program Files). \
             Настройки и библиотека хранятся в {}. Чтобы держать всё рядом с программой, перенесите её в обычную папку.",
            platform::display_path(dir),
            paths.describe()
        ));
    }
    if let Err(e) = paths.ensure() {
        eprintln!("Glance: {e}");
        problems.push(format!("Не удалось создать папку данных: {e}"));
    }
    logging::init(&paths);
    let stage = |name: &str| tracing::debug!("startup: {name} at {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    let settings = Settings::load(&paths.settings_file());
    stage("settings loaded");

    let single = settings.general.single_instance && !args.new_instance;
    if single && !args.fallback {
        let msg = match &args.file {
            Some(f) => InstanceMessage::Open(platform::canonical(f)),
            None => InstanceMessage::Activate,
        };
        if platform::send_to_running_instance(&msg) {
            return Ok(());
        }
    }
    stage("single-instance check done");
    let chain = backend_chain(
        args.renderer,
        settings.performance.gpu_backend,
        settings.viewer.translucent,
    );

    let ctx_cell: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    let wake = {
        let cell = Arc::clone(&ctx_cell);
        move || {
            if let Some(c) = cell.get() {
                c.request_repaint();
            }
        }
    };
    let loader = Loader::new(settings.performance.decode_threads(), wake.clone())?;
    install_thumb_store(&loader, &paths, &settings);
    // Start decoding right away, in parallel with window and GPU initialisation.
    if let Some(f) = &args.file {
        loader.request(
            JobKey {
                path: platform::canonical(f),
                kind: JobKind::Display {
                    max_side: EARLY_DISPLAY_SIDE,
                },
            },
            prio::CURRENT,
        );
    }

    stage("decoders started");
    let (ipc_tx, ipc_rx) = crossbeam_channel::unbounded();
    let instance = if single {
        let wake = wake.clone();
        match InstanceServer::start(move |m| {
            let _ = ipc_tx.send(m);
            wake();
        }) {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::warn!("single instance server not started: {e}");
                None
            }
        }
    } else {
        None
    };

    // Without a file the gallery comes first: load the index while the window is created.
    let library = if args.file.is_none() && args.bench.is_none_or(|b| b == bench::BenchKind::Gallery) {
        match Library::start(
            paths.db_file(),
            settings.library.folders.clone(),
            settings.library.watch_changes,
            wake.clone(),
        ) {
            Ok(l) => Some(l),
            Err(e) => {
                tracing::warn!("library not started: {e}");
                problems.push(format!("Библиотека недоступна: {e}"));
                None
            }
        }
    } else {
        None
    };

    let boot = Arc::new(Mutex::new(Some(Boot {
        started,
        paths,
        settings,
        loader,
        file: args.file.clone(),
        ipc_rx,
        instance,
        ctx_cell,
        bench: args.bench.map(|k| bench::Bench::new(k, started)),
        library,
        problems,
    })));

    stage("creating the window");
    let current = chain[0];
    match run_with(current, Arc::clone(&boot)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let unused = boot.lock().map(|b| b.is_some()).unwrap_or(false);
            match chain.get(1) {
                // winit cannot create a second event loop in one process: restart instead.
                Some(next) if unused => {
                    tracing::warn!(
                        "graphics backend {} failed: {e}; trying {}",
                        backend_name(current),
                        backend_name(*next)
                    );
                    drop(boot);
                    restart_with(&args, *next)
                }
                _ => Err(anyhow::anyhow!(
                    "cannot start the window ({}): {e}",
                    backend_name(current)
                )),
            }
        }
    }
}

/// Opens the disk thumbnail cache in the background. Thumbnail jobs that run before it is
/// ready wait for it briefly (on the worker thread) instead of regenerating thumbnails.
fn install_thumb_store(loader: &Loader, paths: &AppPaths, settings: &Settings) {
    let cell: Arc<OnceLock<Option<Arc<ThumbStore>>>> = Arc::new(OnceLock::new());
    let (dir, db) = (paths.thumbs_dir(), paths.db_file());
    let limit = settings.performance.thumb_cache_mb as u64 * 1024 * 1024;
    let px = settings.performance.thumb_px;
    let c2 = Arc::clone(&cell);
    let spawned = std::thread::Builder::new().name("thumb-store".into()).spawn(move || {
        let store = match ThumbStore::open(&dir, &db, limit, px) {
            Ok(s) => Some(Arc::new(s)),
            Err(e) => {
                tracing::warn!("thumbnail cache unavailable: {e}");
                None
            }
        };
        let _ = c2.set(store);
    });
    if spawned.is_err() {
        let _ = cell.set(None);
    }
    let f: Arc<loader::ThumbFn> = Arc::new(move |p, size| {
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while cell.get().is_none() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        match cell.get() {
            Some(Some(store)) => store.thumbnail(p, size),
            _ => glance_imaging::thumb::make_thumbnail(p, size).map_err(|e| e.short_reason()),
        }
    });
    loader.set_thumb_fn(f);
}

/// Starts this program again with another backend and the same arguments.
fn restart_with(args: &Args, backend: GpuBackend) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    for a in &args.raw {
        let s = a.to_string_lossy();
        if s.starts_with("--renderer=") || s == "--fallback" {
            continue;
        }
        cmd.arg(a);
    }
    cmd.arg(format!("--renderer={}", backend_name(backend)))
        .arg("--fallback");
    // Do not wait: this process exits so the new one can own the single-instance channel.
    cmd.spawn()?;
    Ok(())
}

/// Order in which graphics backends are tried, starting with `cli` or the setting.
///
/// wgpu over OpenGL starts about twice as fast as Vulkan or DX12 and uses the least memory,
/// so `Auto` tries it first; eframe's own OpenGL renderer is the last resort.
///
/// A transparent window (translucent viewer background) needs real per-pixel alpha: on
/// Windows only eframe's OpenGL renderer delivers it (wgpu surfaces are composed over an
/// opaque backing even when they report alpha), so it goes first then.
fn backend_chain(cli: Option<GpuBackend>, setting: GpuBackend, translucent: bool) -> Vec<GpuBackend> {
    const AUTO: [GpuBackend; 4] = [GpuBackend::Gl, GpuBackend::Vulkan, GpuBackend::Dx12, GpuBackend::Glow];
    const TRANSLUCENT: [GpuBackend; 4] = [GpuBackend::Glow, GpuBackend::Gl, GpuBackend::Vulkan, GpuBackend::Dx12];
    let start = cli.unwrap_or(setting);
    if start == GpuBackend::Auto {
        return if translucent && cfg!(windows) {
            TRANSLUCENT
        } else {
            AUTO
        }
        .to_vec();
    }
    // A forced backend first, then whatever follows it in the automatic order.
    let pos = AUTO.iter().position(|b| *b == start).unwrap_or(0);
    let mut out = vec![start];
    out.extend(AUTO.iter().skip(pos + 1).copied());
    out
}

/// The window icon (the same picture as in the packages).
fn app_icon() -> egui::IconData {
    const PNG: &[u8] = include_bytes!("../../../packaging/icons/glance-64.png");
    match glance_imaging::thumb::decode_thumbnail_bytes(PNG) {
        Ok(img) => egui::IconData {
            width: img.width,
            height: img.height,
            rgba: img.pixels,
        },
        Err(_) => egui::IconData::default(),
    }
}

fn run_with(backend: GpuBackend, boot: Arc<Mutex<Option<Boot>>>) -> eframe::Result<()> {
    let (translucent, window) = boot
        .lock()
        .ok()
        .and_then(|b| {
            b.as_ref().map(|b| {
                let g = &b.settings.general;
                (b.settings.viewer.translucent, g.window.filter(|_| g.remember_window))
            })
        })
        .unwrap_or((false, None));
    let mut wgpu_options = eframe::WgpuConfiguration::default();
    let wgpu_backends = match backend {
        GpuBackend::Glow => None,
        GpuBackend::Auto | GpuBackend::Gl => Some(wgpu::Backends::GL),
        GpuBackend::Vulkan => Some(wgpu::Backends::VULKAN),
        GpuBackend::Dx12 => Some(wgpu::Backends::DX12),
    };
    let renderer = match wgpu_backends {
        None => eframe::Renderer::Glow,
        Some(backends) => {
            let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
            // WGPU_BACKEND still overrides everything, for diagnostics.
            setup.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or(backends);
            wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(setup);
            eframe::Renderer::Wgpu
        }
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Glance")
        .with_app_id("glance")
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([480.0, 320.0])
        .with_drag_and_drop(true)
        .with_transparent(translucent)
        .with_icon(app_icon());
    // The window comes back where it was (a position far off any screen is ignored).
    if let Some(w) = window.filter(|w| w.width >= 480.0 && w.height >= 320.0) {
        viewport = viewport
            .with_inner_size([w.width, w.height])
            .with_maximized(w.maximized);
        if (-100.0..10_000.0).contains(&w.x) && (-20.0..10_000.0).contains(&w.y) {
            viewport = viewport.with_position([w.x, w.y]);
        }
    }
    let options = eframe::NativeOptions {
        renderer,
        wgpu_options,
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Glance",
        options,
        Box::new(move |cc| {
            let boot = boot
                .lock()
                .ok()
                .and_then(|mut b| b.take())
                .ok_or("application state was already used")?;
            Ok(Box::new(GlanceApp::new(cc, boot)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_chain_order() {
        assert_eq!(
            backend_chain(None, GpuBackend::Auto, false),
            vec![GpuBackend::Gl, GpuBackend::Vulkan, GpuBackend::Dx12, GpuBackend::Glow]
        );
        assert_eq!(
            backend_chain(Some(GpuBackend::Vulkan), GpuBackend::Auto, false),
            vec![GpuBackend::Vulkan, GpuBackend::Dx12, GpuBackend::Glow]
        );
        assert_eq!(backend_chain(None, GpuBackend::Glow, false), vec![GpuBackend::Glow]);
        if cfg!(windows) {
            assert_eq!(backend_chain(None, GpuBackend::Auto, true)[0], GpuBackend::Glow);
        }
    }

    #[test]
    fn icon_decodes() {
        let i = app_icon();
        assert_eq!((i.width, i.height), (64, 64));
        assert_eq!(i.rgba.len(), 64 * 64 * 4);
    }
}
