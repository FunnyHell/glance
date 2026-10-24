//! The photo library: the index service, watched folders and file operations on it.

use super::*;

impl GlanceApp {
    pub(super) fn start_library(&mut self) {
        if self.library.is_some() {
            return;
        }
        let wake = wake_fn(&self.ctx_cell);
        match Library::start(
            self.paths.db_file(),
            self.settings.library.folders.clone(),
            self.settings.library.watch_changes,
            wake,
        ) {
            Ok(lib) => self.library = Some(lib),
            Err(e) => self.problem(format!("Библиотека недоступна: {e}")),
        }
    }

    pub(super) fn lib(&self, cmd: LibCmd) {
        if let Some(l) = &self.library {
            l.send(cmd);
        }
    }

    pub(super) fn roots_changed(&mut self) {
        self.save_settings();
        self.start_library();
        self.lib(LibCmd::SetRoots(self.settings.library.folders.clone()));
    }

    pub(super) fn handle_library(&mut self) {
        let Some(lib) = &self.library else { return };
        let events: Vec<_> = lib.events().collect();
        if events.is_empty() {
            return;
        }
        let mut loaded = false;
        for ev in &events {
            if let glance_core::library::LibEvent::Changed { upserted, .. } = ev {
                // Changed files get fresh thumbnails.
                for f in upserted {
                    if self
                        .model
                        .files
                        .get(&f.id)
                        .is_some_and(|old| old.mtime != f.mtime || old.size != f.size)
                    {
                        self.thumbs.remove(&f.path);
                        self.images.remove(&f.path);
                    }
                }
            }
            match ev {
                glance_core::library::LibEvent::RootsRecovered(roots) if self.settings.library.folders.is_empty() => {
                    self.settings.library.folders = roots.clone();
                    self.settings.general.first_run_done = true;
                    self.wizard = None;
                    self.save_settings();
                    self.toasts
                        .push(format!("Список папок восстановлен из библиотеки: {}", roots.len()));
                }
                glance_core::library::LibEvent::Unavailable(e) => {
                    self.problem(format!("Библиотека недоступна — не удалось открыть индекс {e}"));
                }
                _ => {}
            }
            loaded |= matches!(ev, glance_core::library::LibEvent::Loaded { .. });
        }
        self.model.apply_batch(events);
        if loaded && self.bench.is_some() {
            println!("library_loaded_ms={:.1}", self.started.elapsed().as_secs_f64() * 1000.0);
        }
        if self.model.watch_limit && !self.settings.library.watch_hint_shown {
            self.settings.library.watch_hint_shown = true;
            self.show_watch_hint = true;
            self.save_settings();
        }
    }

    /// Runs `f` with the index id of `path`, or explains that the file is not in the library.
    pub(super) fn with_file(&mut self, path: &Path, f: impl FnOnce(&mut Self, glance_core::db::FileId)) {
        match self.model.file_by_path(path).map(|r| r.id) {
            Some(id) => f(self, id),
            None => self
                .toasts
                .push("Теги и рейтинг доступны для файлов из отслеживаемых папок"),
        }
    }

    /// Toggles quick tag `slot` (1..=9) on files: removed if all have it, added otherwise.
    pub(super) fn quick_tag(&mut self, ids: Vec<glance_core::db::FileId>, slot: usize) {
        let name = self.settings.tags.quick_tags.get(slot - 1).cloned().unwrap_or_default();
        if name.trim().is_empty() {
            self.toasts
                .push(format!("Быстрый тег Alt+{slot} не назначен (назначается в окне тегов)"));
            return;
        }
        let key = glance_core::db::tag_key(&name);
        let tag = self
            .model
            .tags
            .iter()
            .find(|t| glance_core::db::tag_key(&t.name) == key)
            .map(|t| t.id);
        let all_have = tag.is_some_and(|t| {
            ids.iter()
                .all(|id| self.model.files.get(id).is_some_and(|f| f.tags.contains(&t)))
        });
        match (tag, all_have) {
            (Some(t), true) => {
                self.lib(LibCmd::RemoveTag(ids, t));
                self.toasts.push(format!("Тег «{name}» снят"));
            }
            _ => {
                self.lib(LibCmd::AddTag(ids, name.clone()));
                self.toasts.push(format!("Тег «{name}» добавлен"));
            }
        }
    }

    pub(super) fn move_files_to(&self, paths: Vec<PathBuf>, dir: PathBuf) {
        let tx = self.msgs_tx.clone();
        let wake = wake_fn(&self.ctx_cell);
        background(move || {
            let mut moved = 0;
            for from in paths {
                let Some(name) = from.file_name() else { continue };
                let to = dir.join(name);
                if to.exists() {
                    let _ = tx.send(AppMsg::Toast(format!(
                        "{} уже есть в папке назначения",
                        platform::display_name(&from)
                    )));
                    continue;
                }
                // Across drives `rename` fails: copy, then remove the original.
                let res = std::fs::rename(&from, &to)
                    .or_else(|_| std::fs::copy(&from, &to).and_then(|_| std::fs::remove_file(&from)));
                match res {
                    Ok(()) => {
                        moved += 1;
                        let _ = tx.send(AppMsg::Moved(from, to));
                    }
                    Err(e) => {
                        let _ = tx.send(AppMsg::Toast(format!(
                            "Не удалось переместить {}: {e}",
                            platform::display_name(&from)
                        )));
                    }
                }
            }
            if moved > 0 {
                let _ = tx.send(AppMsg::Toast(format!("Перемещено файлов: {moved}")));
            }
            wake();
        });
    }

    /// Counts the pictures first: an empty folder gets a question instead of a silent no-op.
    pub(super) fn check_and_add_folder(&mut self, path: PathBuf) {
        if self.settings.library.folders.iter().any(|f| {
            platform::paths_equal(&f.path, &path) || (f.recursive && platform::path_starts_with(&path, &f.path))
        }) {
            self.toasts
                .push(format!("{} уже в библиотеке", platform::display_path(&path)));
            return;
        }
        self.counting = Some(path.clone());
        self.toasts.push(format!("Проверяю {}…", platform::display_path(&path)));
        let tx = self.msgs_tx.clone();
        let wake = wake_fn(&self.ctx_cell);
        background(move || {
            let opts = glance_core::discover::DiscoverOptions::default();
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let n = glance_core::discover::count_images(&path, &opts, &cancel, 100_000);
            let _ = tx.send(AppMsg::FolderCounted(path, n));
            wake();
        });
    }

    pub(super) fn add_library_folder(&mut self, path: PathBuf, found: Option<u32>) {
        let mut list = self.settings.library.folders.clone();
        if add_root(&mut list, WatchedFolder::new(path.clone())) {
            self.settings.library.folders = list;
            self.roots_changed();
            self.toasts.push(match found {
                Some(n) => format!("Добавлено: {} — {n} изобр., индексация…", platform::display_path(&path)),
                None => format!(
                    "Добавлено: {} — новые изображения появятся сами",
                    platform::display_path(&path)
                ),
            });
        } else {
            self.toasts
                .push(format!("{} уже в библиотеке", platform::display_path(&path)));
        }
    }

    pub(super) fn empty_folder_ui(&mut self, ctx: &egui::Context) {
        let Some(path) = self.empty_folder.clone() else { return };
        let mut done = false;
        egui::Modal::new(egui::Id::new("empty_folder")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.heading("В папке нет изображений");
            ui.add_space(4.0);
            ui.label(format!(
                "В {} и во вложенных папках не найдено ни одного изображения \
                 (ярлыки .ico и мелкие значки не считаются).",
                platform::display_path(&path)
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Выбрать другую…").clicked() {
                    self.picker = Some(FolderPicker::new(
                        "Добавить папку в библиотеку",
                        path.parent().map(std::path::Path::to_path_buf),
                    ));
                    done = true;
                }
                if ui
                    .button("Всё равно добавить")
                    .on_hover_text("Glance будет следить за папкой и покажет изображения, когда они появятся")
                    .clicked()
                {
                    self.add_library_folder(path.clone(), None);
                    done = true;
                }
                if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    done = true;
                }
            });
        });
        if done {
            self.empty_folder = None;
        }
    }
}
