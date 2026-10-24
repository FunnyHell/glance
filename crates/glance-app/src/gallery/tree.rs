//! The folder tree and the tag list on the left.
use super::*;

pub(super) fn root_menu(r: &egui::Response, root: &WatchedFolder, events: &mut Vec<GalleryEvent>) {
    let root = root.clone();
    r.context_menu(|ui| {
        if ui.button("Пересканировать").clicked() {
            events.push(GalleryEvent::Rescan);
            ui.close();
        }
        if ui.button("Показать в файловом менеджере").clicked() {
            let _ = platform::open_with_default(&root.path);
            ui.close();
        }
        let mut rec = root.recursive;
        if ui.checkbox(&mut rec, "С подпапками").changed() {
            events.push(GalleryEvent::SetRecursive(root.path.clone(), rec));
            ui.close();
        }
        if !root.excludes.is_empty() {
            ui.menu_button("Исключения", |ui| {
                for e in &root.excludes {
                    ui.label(platform::display_path(e));
                }
            });
        }
        ui.separator();
        if ui.button("Убрать из библиотеки").clicked() {
            events.push(GalleryEvent::RemoveRoot(root.path.clone()));
            ui.close();
        }
    });
}

impl Gallery {
    pub(super) fn roots_of<'s>(env: &'s Env<'_>) -> &'s [WatchedFolder] {
        &env.settings.library.folders
    }

    pub(super) fn tree_panel(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading("Библиотека");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(icons::PLUS).on_hover_text("Добавить папку").clicked() {
                    events.push(GalleryEvent::AddRoot);
                }
                if ui.button(icons::SETTINGS).on_hover_text("Настройки (Ctrl+,)").clicked() {
                    events.push(GalleryEvent::OpenSettings);
                }
                if ui
                    .button(icons::REFRESH)
                    .on_hover_text("Пересканировать (F5)")
                    .clicked()
                {
                    events.push(GalleryEvent::Rescan);
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let all = env.library.files.len();
            if ui
                .selectable_label(self.source == Source::All, format!("Все фото ({all})"))
                .clicked()
            {
                self.go_to(Source::All);
            }
            ui.add_space(4.0);
            let roots: Vec<WatchedFolder> = Self::roots_of(env).to_vec();
            if roots.is_empty() {
                ui.label(RichText::new("Папки ещё не добавлены.").color(Color32::GRAY));
                if ui.button("Мастер первого запуска…").clicked() {
                    events.push(GalleryEvent::OpenWizard);
                }
            }
            for root in &roots {
                let id = env
                    .library
                    .folders
                    .values()
                    .find(|f| platform::paths_equal(&f.path, &root.path))
                    .map(|f| f.id);
                match id {
                    Some(id) => self.folder_node(ui, env, id, Some(root), events),
                    None => {
                        let label = format!("{} {} (нет файлов)", icons::FOLDER, platform::display_path(&root.path));
                        let r = ui.label(RichText::new(label).color(Color32::GRAY));
                        root_menu(&r, root, events);
                    }
                }
            }
            self.tags_section(ui, env, events);
        });
    }

    pub(super) fn tags_section(&mut self, ui: &mut egui::Ui, env: &Env<'_>, events: &mut Vec<GalleryEvent>) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} Теги", icons::TAG)).strong());
            if !self.tag_filter.is_empty() {
                let mode = if self.tags_any { "ИЛИ" } else { "И" };
                if ui
                    .small_button(mode)
                    .on_hover_text("Все отмеченные теги (И) или любой из них (ИЛИ)")
                    .clicked()
                {
                    self.tags_any = !self.tags_any;
                }
                if ui.small_button(icons::CLOSE).on_hover_text("Сбросить фильтр").clicked() {
                    self.tag_filter.clear();
                }
            }
        });
        if env.library.tags.is_empty() {
            ui.label(
                RichText::new("Тегов нет. Выделите фото и нажмите T.")
                    .small()
                    .color(Color32::GRAY),
            );
        }
        let mut counts: std::collections::HashMap<TagId, usize> = std::collections::HashMap::new();
        for f in env.library.files.values() {
            for t in &f.tags {
                *counts.entry(*t).or_default() += 1;
            }
        }
        for t in &env.library.tags {
            let state = self.tag_filter.get(&t.id).copied();
            let (mark, color) = match state {
                Some(true) => ("+", Color32::from_rgb(120, 200, 120)),
                Some(false) => ("−", Color32::from_rgb(230, 110, 100)),
                None => (" ", Color32::GRAY),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(mark).monospace().color(color));
                ui.label(RichText::new(icons::DOT).color(crate::tags::color32(t.color)));
                let r = ui
                    .selectable_label(
                        state.is_some(),
                        format!("{} ({})", t.name, counts.get(&t.id).copied().unwrap_or(0)),
                    )
                    .on_hover_text("Щелчок: показывать с тегом → без тега → все");
                if r.clicked() {
                    match state {
                        None => {
                            self.tag_filter.insert(t.id, true);
                        }
                        Some(true) => {
                            self.tag_filter.insert(t.id, false);
                        }
                        Some(false) => {
                            self.tag_filter.remove(&t.id);
                        }
                    }
                }
                let (id, name, mut color) = (t.id, t.name.clone(), t.color);
                r.context_menu(|ui| {
                    if ui.button("Переименовать…").clicked() {
                        self.tag_rename = Some((id, name.clone()));
                        ui.close();
                    }
                    ui.horizontal(|ui| {
                        ui.label("Цвет");
                        if ui.color_edit_button_srgb(&mut color).changed() {
                            events.push(GalleryEvent::TagColor(id, color));
                        }
                    });
                    if ui.button("Удалить тег").clicked() {
                        self.tag_filter.remove(&id);
                        events.push(GalleryEvent::DeleteTag(id));
                        ui.close();
                    }
                });
            });
        }
        if !env.library.lost.is_empty()
            && ui
                .link(
                    RichText::new(format!("Потерянные теги ({})", env.library.lost.len()))
                        .color(Color32::from_rgb(230, 170, 90)),
                )
                .clicked()
        {
            events.push(GalleryEvent::OpenLost);
        }
        if let Some((id, text)) = &mut self.tag_rename {
            let mut done = None;
            egui::Modal::new(egui::Id::new("tag_rename")).show(ui.ctx(), |ui| {
                ui.heading("Переименовать тег");
                let r = ui.text_edit_singleline(text);
                r.request_focus();
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() || enter {
                        done = Some(true);
                    }
                    if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        done = Some(false);
                    }
                });
            });
            match done {
                Some(true) => {
                    if !text.trim().is_empty() {
                        events.push(GalleryEvent::RenameTag(*id, text.trim().to_string()));
                    }
                    self.tag_rename = None;
                }
                Some(false) => self.tag_rename = None,
                None => {}
            }
        }
    }

    pub(super) fn folder_node(
        &mut self,
        ui: &mut egui::Ui,
        env: &Env<'_>,
        id: FolderId,
        root: Option<&WatchedFolder>,
        events: &mut Vec<GalleryEvent>,
    ) {
        let model = env.library;
        let Some(folder) = model.folders.get(&id) else { return };
        let name = if root.is_some() {
            platform::display_path(&folder.path)
        } else {
            platform::display_name(&folder.path)
        };
        let count = model.count_recursive(id);
        // Folders without pictures (documents only, empty) are not shown.
        let children: Vec<FolderId> = model
            .children
            .get(&Some(id))
            .map(|c| c.iter().copied().filter(|c| model.count_recursive(*c) > 0).collect())
            .unwrap_or_default();
        let selected = self.source == Source::Folder(id);
        let label = format!("{name} ({count})");
        let path = folder.path.clone();
        if children.is_empty() {
            let r = ui.selectable_label(selected, format!("   {label}"));
            if r.clicked() {
                self.go_to(Source::Folder(id));
            }
            self.folder_menu(&r, &path, root, events);
            return;
        }
        let open = self.expanded.contains(&id) || root.is_some() && !self.expanded.contains(&-id);
        let header_id = ui.make_persistent_id(("folder", id));
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), header_id, open);
        let header = state.show_header(ui, |ui| {
            let r = ui.selectable_label(selected, label);
            if r.clicked() {
                self.go_to(Source::Folder(id));
            }
            self.folder_menu(&r, &path, root, events);
        });
        header.body(|ui| {
            for c in children {
                self.folder_node(ui, env, c, None, events);
            }
        });
        state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), header_id, open);
        if state.is_open() {
            self.expanded.insert(id);
        } else {
            self.expanded.remove(&id);
        }
    }

    pub(super) fn folder_menu(
        &self,
        r: &egui::Response,
        path: &Path,
        root: Option<&WatchedFolder>,
        events: &mut Vec<GalleryEvent>,
    ) {
        if let Some(root) = root {
            root_menu(r, root, events);
            return;
        }
        let path = path.to_path_buf();
        r.context_menu(|ui| {
            if ui.button("Показать в файловом менеджере").clicked() {
                let _ = platform::open_with_default(&path);
                ui.close();
            }
            if ui.button("Исключить из библиотеки").clicked() {
                events.push(GalleryEvent::Exclude(path.clone()));
                ui.close();
            }
        });
    }
}
