//! First-run wizard: offers standard folders and can search the disks for photo folders.

use crate::cache::ThumbCache;
use crate::folder_picker::{FolderPicker, PickerResult};
use crate::icons;
use crate::loader::{JobKey, JobKind, Loader, prio};
use eframe::egui::{self, Color32, RichText, vec2};
use glance_core::discover::{Candidate, DiscoverEvent, DiscoverOptions, discover};
use glance_core::platform;
use glance_core::settings::{LibrarySettings, WatchedFolder};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A folder holding several offered ones: path, how many, images in them.
type Suggestion = (PathBuf, usize, u64);

struct Choice {
    label: String,
    path: PathBuf,
    images: Option<u32>,
    samples: Vec<PathBuf>,
    checked: bool,
}

struct Search {
    cancel: Arc<AtomicBool>,
    rx: crossbeam_channel::Receiver<DiscoverEvent>,
    dirs: u64,
    current: String,
    done: bool,
}

pub enum WizardResult {
    Open,
    /// Finished: these folders should be watched.
    Done(Vec<WatchedFolder>),
    Skipped,
}

pub struct Wizard {
    choices: Vec<Choice>,
    roots: Vec<(PathBuf, bool)>,
    search: Option<Search>,
    picker: Option<FolderPicker>,
    /// Picture counts of the offered folders, computed in the background.
    counts: Option<crossbeam_channel::Receiver<(PathBuf, u32)>>,
    count_cancel: Arc<AtomicBool>,
    /// Register with the system when the wizard closes (Start menu, "Open with").
    pub integrate: bool,
    /// Parent suggestions with the state of the list they were computed for.
    suggest_cache: Option<((usize, usize, u64), Vec<Suggestion>)>,
}

impl Wizard {
    pub fn new(existing: &[WatchedFolder]) -> Self {
        let mut choices: Vec<Choice> = Vec::new();
        for f in platform::standard_folders() {
            choices.push(Choice {
                label: f.label,
                checked: f.path.file_name().is_some_and(|n| {
                    let n = n.to_string_lossy().to_lowercase();
                    n.contains("pictures") || n.contains("изображения") || n.contains("photos")
                }) || existing.iter().any(|e| platform::paths_equal(&e.path, &f.path)),
                path: f.path,
                images: None,
                samples: Vec::new(),
            });
        }
        for f in platform::device_dcim_folders() {
            choices.push(Choice {
                label: f.label,
                path: f.path,
                images: None,
                samples: Vec::new(),
                checked: true,
            });
        }
        for e in existing {
            if !choices.iter().any(|c| platform::paths_equal(&c.path, &e.path)) {
                choices.push(Choice {
                    label: platform::display_name(&e.path),
                    path: e.path.clone(),
                    images: None,
                    samples: Vec::new(),
                    checked: true,
                });
            }
        }
        let roots = platform::scan_roots().into_iter().map(|r| (r, true)).collect();
        let (tx, rx) = crossbeam_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let paths: Vec<PathBuf> = choices.iter().map(|c| c.path.clone()).collect();
        let c2 = Arc::clone(&cancel);
        let _ = std::thread::Builder::new().name("wizard-count".into()).spawn(move || {
            let opts = DiscoverOptions::default();
            for p in paths {
                let n = glance_core::discover::count_images(&p, &opts, &c2, 200_000);
                if tx.send((p, n)).is_err() {
                    return;
                }
            }
        });
        Self {
            choices,
            roots,
            search: None,
            picker: None,
            counts: Some(rx),
            count_cancel: cancel,
            integrate: cfg!(windows),
            suggest_cache: None,
        }
    }

    fn start_search(&mut self, ctx: &egui::Context, library: &LibrarySettings) {
        let roots: Vec<PathBuf> = self
            .roots
            .iter()
            .filter(|(_, on)| *on)
            .map(|(p, _)| p.clone())
            .collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        let opts = DiscoverOptions {
            min_images: library.min_images_per_folder,
            icon_max_px: library.icon_max_px,
            icon_max_bytes: library.icon_max_bytes,
            same_filesystem: true,
        };
        let c2 = Arc::clone(&cancel);
        let ctx2 = ctx.clone();
        let _ = std::thread::Builder::new().name("discover".into()).spawn(move || {
            discover(&roots, &opts, &c2, |ev| {
                let _ = tx.send(ev);
                ctx2.request_repaint();
            });
        });
        self.search = Some(Search {
            cancel,
            rx,
            dirs: 0,
            current: String::new(),
            done: false,
        });
    }

    fn poll_search(&mut self) {
        if let Some(rx) = &self.counts {
            for (path, n) in rx.try_iter() {
                if let Some(c) = self.choices.iter_mut().find(|c| c.path == path) {
                    c.images = Some(n);
                    // Nothing to show there: do not watch it by default.
                    if n == 0 {
                        c.checked = false;
                    }
                }
            }
        }
        let Some(s) = &mut self.search else { return };
        while let Ok(ev) = s.rx.try_recv() {
            match ev {
                DiscoverEvent::Progress { dirs, current } => {
                    s.dirs = dirs;
                    s.current = platform::display_path(&current);
                }
                DiscoverEvent::Found(Candidate { path, images, samples }) => {
                    match self.choices.iter_mut().find(|c| platform::paths_equal(&c.path, &path)) {
                        Some(c) => {
                            c.images = Some(images);
                            c.samples = samples;
                        }
                        None => self.choices.push(Choice {
                            label: platform::display_path(&path),
                            path,
                            images: Some(images),
                            samples,
                            checked: false,
                        }),
                    }
                }
                DiscoverEvent::Done { dirs, .. } => {
                    s.dirs = dirs;
                    s.done = true;
                }
            }
        }
    }

    /// Folders that contain several of the offered ones: watching the parent is one entry
    /// instead of hundreds. Returns (folder, offered subfolders, images in them).
    fn parent_suggestions(&self) -> Vec<Suggestion> {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let excluded = |p: &std::path::Path| {
            p.parent().is_none()
                || home.as_deref().is_some_and(|h| platform::paths_equal(h, p))
                || self.roots.iter().any(|(r, _)| platform::paths_equal(r, p))
        };
        let mut counts: std::collections::HashMap<PathBuf, (usize, u64)> = std::collections::HashMap::new();
        let ticked: Vec<&PathBuf> = self.choices.iter().filter(|c| c.checked).map(|c| &c.path).collect();
        for c in &self.choices {
            let Some(n) = c.images.filter(|n| *n > 0) else { continue };
            // Folders inside a ticked one are covered already.
            if ticked
                .iter()
                .any(|t| platform::path_starts_with(&c.path, t) && !platform::paths_equal(&c.path, t))
            {
                continue;
            }
            for a in c.path.ancestors().skip(1) {
                if excluded(a) {
                    break;
                }
                let e = counts.entry(a.to_path_buf()).or_default();
                e.0 += 1;
                e.1 += n as u64;
            }
        }
        // Of a chain of folders holding the same subfolders, the deepest one is the precise
        // suggestion: skip folders with a child that holds as many.
        let loose: std::collections::HashSet<&std::path::Path> = counts
            .iter()
            .filter_map(|(p, (n, _))| {
                let parent = p.parent()?;
                (counts.get(parent).map(|(pn, _)| pn) == Some(n)).then_some(parent)
            })
            .collect();
        let mut out: Vec<Suggestion> = counts
            .iter()
            .filter(|(p, (n, _))| *n >= 3 && !loose.contains(p.as_path()))
            // Already offered and ticked: nothing to suggest.
            .filter(|(p, _)| {
                !self
                    .choices
                    .iter()
                    .any(|c| c.checked && (platform::paths_equal(&c.path, p) || platform::path_starts_with(p, &c.path)))
            })
            .map(|(p, (n, i))| (p.clone(), *n, *i))
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out.truncate(8);
        out
    }

    /// Watches `parent` instead of the offered folders inside it.
    fn choose_parent(&mut self, parent: PathBuf, images: u64) {
        for c in &mut self.choices {
            if platform::path_starts_with(&c.path, &parent) && !platform::paths_equal(&c.path, &parent) {
                c.checked = false;
            }
        }
        match self
            .choices
            .iter_mut()
            .find(|c| platform::paths_equal(&c.path, &parent))
        {
            Some(c) => c.checked = true,
            None => self.choices.insert(
                0,
                Choice {
                    label: platform::display_path(&parent),
                    path: parent,
                    images: Some(images.min(u32::MAX as u64) as u32),
                    samples: Vec::new(),
                    checked: true,
                },
            ),
        }
    }

    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        library: &LibrarySettings,
        thumbs: &mut ThumbCache,
        loader: &Loader,
    ) -> WizardResult {
        self.poll_search();
        if let Some(p) = &mut self.picker {
            match p.ui(ctx) {
                PickerResult::Open => return WizardResult::Open,
                PickerResult::Cancelled => self.picker = None,
                PickerResult::Picked(path) => {
                    self.picker = None;
                    match self.choices.iter_mut().find(|c| platform::paths_equal(&c.path, &path)) {
                        Some(c) => c.checked = true,
                        None => self.choices.push(Choice {
                            label: platform::display_path(&path),
                            path,
                            images: None,
                            samples: Vec::new(),
                            checked: true,
                        }),
                    }
                }
            }
        }
        let mut result = WizardResult::Open;
        let mut start = false;
        let key = (
            self.choices.len(),
            self.choices.iter().filter(|c| c.checked).count(),
            self.choices.iter().map(|c| c.images.unwrap_or(0) as u64).sum::<u64>(),
        );
        let suggestions = match &self.suggest_cache {
            Some((k, s)) if *k == key => s.clone(),
            _ => {
                let s = self.parent_suggestions();
                self.suggest_cache = Some((key, s.clone()));
                s
            }
        };
        let mut pick_parent: Option<(PathBuf, u64)> = None;
        egui::Modal::new(egui::Id::new("wizard")).show(ctx, |ui| {
            ui.set_width(720.0);
            ui.heading("Добро пожаловать в Glance");
            ui.label(
                RichText::new("Выберите папки с изображениями. Их всегда можно изменить позже в дереве папок.")
                    .color(Color32::GRAY),
            );
            ui.add_space(8.0);
            if !suggestions.is_empty() {
                ui.label(
                    RichText::new("Изображения лежат во вложенных папках — можно взять родительскую целиком:").strong(),
                );
                for (path, n, images) in &suggestions {
                    ui.horizontal(|ui| {
                        if ui.button(format!("{} Выбрать", icons::PLUS)).clicked() {
                            pick_parent = Some((path.clone(), *images));
                        }
                        ui.label(platform::display_path(path));
                        ui.label(
                            RichText::new(format!("· {n} папок, {images} изобр. (вместе с будущими подпапками)"))
                                .small()
                                .color(Color32::GRAY),
                        );
                    });
                }
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                if ui.small_button("Отметить все").clicked() {
                    for c in &mut self.choices {
                        c.checked = c.images != Some(0);
                    }
                }
                if ui.small_button("Снять все").clicked() {
                    for c in &mut self.choices {
                        c.checked = false;
                    }
                }
            });
            egui::ScrollArea::vertical()
                .max_height(380.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for c in &mut self.choices {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut c.checked, "");
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&c.label).strong());
                                let mut info = platform::display_path(&c.path);
                                match c.images {
                                    Some(0) => info.push_str(" · изображений нет"),
                                    Some(n) => info.push_str(&format!(" · {n} изобр.")),
                                    None => info.push_str(" · считаю…"),
                                }
                                ui.label(RichText::new(info).small().color(Color32::GRAY));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                for s in c.samples.iter().rev() {
                                    let size = vec2(56.0, 42.0);
                                    match thumbs.get(s) {
                                        Some(t) => {
                                            ui.add(egui::Image::new(&t.tex).fit_to_exact_size(size).corner_radius(3));
                                        }
                                        None => {
                                            loader.request(
                                                JobKey {
                                                    path: s.clone(),
                                                    kind: JobKind::Thumb { size: 128 },
                                                },
                                                prio::THUMB_VISIBLE,
                                            );
                                            ui.add_sized(size, egui::Spinner::new());
                                        }
                                    }
                                }
                            });
                        });
                        ui.separator();
                    }
                });
            ui.add_space(6.0);
            match &self.search {
                None => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Искать на:");
                        for (root, on) in &mut self.roots {
                            ui.checkbox(on, platform::display_path(root));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .button(format!("{} Найти папки с изображениями на дисках", icons::SEARCH))
                            .clicked()
                        {
                            start = true;
                        }
                        if ui.button(format!("{} Добавить папку вручную…", icons::PLUS)).clicked()
                        {
                            self.picker = Some(FolderPicker::new("Добавить папку", None));
                        }
                    });
                }
                Some(s) if !s.done => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("Просмотрено папок: {}", s.dirs));
                        if ui.button("Остановить").clicked() {
                            s.cancel.store(true, Ordering::Relaxed);
                        }
                    });
                    ui.label(RichText::new(&s.current).small().color(Color32::GRAY));
                }
                Some(s) => {
                    ui.label(
                        RichText::new(format!("Поиск завершён: просмотрено {} папок.", s.dirs)).color(Color32::GRAY),
                    );
                }
            }
            ui.add_space(8.0);
            if cfg!(windows) {
                ui.checkbox(
                    &mut self.integrate,
                    "Добавить Glance в меню «Пуск» и в «Открыть с помощью»",
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                let n = self.choices.iter().filter(|c| c.checked).count();
                if ui
                    .add_enabled(n > 0, egui::Button::new(format!("Готово ({n})")))
                    .clicked()
                {
                    result = WizardResult::Done(
                        self.choices
                            .iter()
                            .filter(|c| c.checked)
                            .map(|c| WatchedFolder::new(c.path.clone()))
                            .collect(),
                    );
                }
                if ui.button("Пропустить").clicked() {
                    result = WizardResult::Skipped;
                }
            });
        });
        if start {
            self.start_search(ctx, library);
        }
        if let Some((parent, images)) = pick_parent {
            self.choose_parent(parent, images);
        }
        if !matches!(result, WizardResult::Open)
            && let Some(s) = &self.search
        {
            s.cancel.store(true, Ordering::Relaxed);
        }
        result
    }
}

impl Drop for Wizard {
    fn drop(&mut self) {
        self.count_cancel.store(true, Ordering::Relaxed);
        if let Some(s) = &self.search {
            s.cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wizard(paths: &[&str]) -> Wizard {
        Wizard {
            choices: paths
                .iter()
                .map(|p| Choice {
                    label: p.to_string(),
                    path: PathBuf::from(p),
                    images: Some(10),
                    samples: Vec::new(),
                    checked: false,
                })
                .collect(),
            roots: vec![(PathBuf::from(if cfg!(windows) { r"D:\" } else { "/" }), true)],
            search: None,
            picker: None,
            counts: None,
            count_cancel: Arc::new(AtomicBool::new(false)),
            integrate: false,
            suggest_cache: None,
        }
    }

    #[test]
    fn suggests_the_common_parent() {
        let (a, b, c, other) = if cfg!(windows) {
            (
                r"D:\Photos\Trips\a",
                r"D:\Photos\Trips\b",
                r"D:\Photos\Trips\c\d",
                r"D:\Other\x",
            )
        } else {
            ("/Photos/Trips/a", "/Photos/Trips/b", "/Photos/Trips/c/d", "/Other/x")
        };
        let mut w = wizard(&[a, b, c, other]);
        let s = w.parent_suggestions();
        assert_eq!(s.len(), 1, "{s:?}");
        let trips = PathBuf::from(a).parent().unwrap().to_path_buf();
        assert_eq!(s[0].0, trips);
        assert_eq!((s[0].1, s[0].2), (3, 30));
        w.choose_parent(trips, 30);
        assert!(w.choices[0].checked);
        assert!(w.choices.iter().skip(1).take(3).all(|c| !c.checked));
        assert!(w.parent_suggestions().is_empty());
    }
}
