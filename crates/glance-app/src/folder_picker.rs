//! A small built-in folder browser (works the same on Windows and Linux, no extra deps).

use eframe::egui::{self, Color32, RichText};
use glance_core::natsort::natural_cmp;
use glance_core::platform;
use std::path::{Path, PathBuf};

pub struct FolderPicker {
    title: String,
    current: Option<PathBuf>,
    entries: Vec<PathBuf>,
    path_text: String,
    error: Option<String>,
    show_hidden: bool,
    places: Vec<(String, PathBuf)>,
}

pub enum PickerResult {
    Open,
    Picked(PathBuf),
    Cancelled,
}

fn list_subdirs(dir: &Path, show_hidden: bool) -> std::io::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| show_hidden || !platform::is_hidden(p))
        .collect();
    out.sort_by(|a, b| natural_cmp(&platform::display_name(a), &platform::display_name(b)));
    Ok(out)
}

impl FolderPicker {
    pub fn new(title: impl Into<String>, start: Option<PathBuf>) -> Self {
        let mut places: Vec<(String, PathBuf)> = platform::standard_folders()
            .into_iter()
            .map(|f| (f.label, f.path))
            .collect();
        for root in platform::scan_roots() {
            places.push((platform::display_path(&root), root));
        }
        let mut p = Self {
            title: title.into(),
            current: None,
            entries: Vec::new(),
            path_text: String::new(),
            error: None,
            show_hidden: false,
            places,
        };
        let start = start.or_else(|| p.places.first().map(|(_, p)| p.clone()));
        if let Some(s) = start {
            p.navigate(s);
        }
        p
    }

    fn navigate(&mut self, dir: PathBuf) {
        match list_subdirs(&dir, self.show_hidden) {
            Ok(e) => {
                self.entries = e;
                self.path_text = platform::display_path(&dir);
                self.current = Some(dir);
                self.error = None;
            }
            Err(e) => self.error = Some(format!("Не удаётся открыть папку: {e}")),
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) -> PickerResult {
        let mut result = PickerResult::Open;
        let mut go: Option<PathBuf> = None;
        egui::Modal::new(egui::Id::new("folder_picker")).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.heading(&self.title);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let up = self.current.as_ref().and_then(|c| c.parent().map(Path::to_path_buf));
                if ui
                    .add_enabled(up.is_some(), egui::Button::new(format!("{} Вверх", crate::icons::UP)))
                    .clicked()
                {
                    go = up;
                }
                let r = ui.add(egui::TextEdit::singleline(&mut self.path_text).desired_width(470.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = Some(PathBuf::from(self.path_text.trim()));
                }
                if ui.checkbox(&mut self.show_hidden, "Скрытые").changed()
                    && let Some(c) = self.current.clone()
                {
                    go = Some(c);
                }
            });
            ui.add_space(4.0);
            ui.horizontal_top(|ui| {
                // Without a bound the vertical separator stretches to the whole screen height.
                ui.set_height(340.0);
                egui::ScrollArea::vertical()
                    .id_salt("places")
                    .max_height(340.0)
                    .show(ui, |ui| {
                        ui.set_width(170.0);
                        // Inside a horizontal row the lists would be laid out sideways.
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            for (label, path) in &self.places {
                                let selected = self.current.as_ref() == Some(path);
                                if ui
                                    .selectable_label(selected, label)
                                    .on_hover_text(platform::display_path(path))
                                    .clicked()
                                {
                                    go = Some(path.clone());
                                }
                            }
                        });
                    });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("entries")
                    .max_height(340.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            if self.entries.is_empty() {
                                ui.label(RichText::new("Нет вложенных папок").color(Color32::GRAY));
                            }
                            for e in &self.entries {
                                let r = ui.selectable_label(
                                    false,
                                    format!("{} {}", crate::icons::FOLDER, platform::display_name(e)),
                                );
                                if r.double_clicked() || r.clicked() {
                                    go = Some(e.clone());
                                }
                            }
                        });
                    });
            });
            if let Some(err) = &self.error {
                ui.colored_label(Color32::from_rgb(230, 110, 100), err);
            }
            ui.separator();
            ui.horizontal(|ui| {
                let can = self.current.is_some();
                if ui.add_enabled(can, egui::Button::new("Выбрать эту папку")).clicked()
                    && let Some(c) = &self.current
                {
                    result = PickerResult::Picked(c.clone());
                }
                if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    result = PickerResult::Cancelled;
                }
            });
        });
        if let Some(dir) = go {
            self.navigate(dir);
        }
        result
    }
}
