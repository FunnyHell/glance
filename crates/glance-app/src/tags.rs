//! Tag editing dialog (bulk, with autocomplete) and the lost-tags dialog.

use crate::icons;
use crate::library_model::LibraryModel;
use eframe::egui::{self, Color32, RichText};
use glance_core::db::{FileId, TagId, tag_key};
use glance_core::platform;

pub enum TagAction {
    Add(Vec<FileId>, String),
    Remove(Vec<FileId>, TagId),
    SetQuick(usize, String),
}

pub struct TagEditor {
    pub ids: Vec<FileId>,
    input: String,
    focus: bool,
}

/// Tags whose names start with (then contain) the typed text, best matches first.
pub fn suggestions<'a>(model: &'a LibraryModel, text: &str, limit: usize) -> Vec<&'a str> {
    let q = tag_key(text);
    if q.is_empty() {
        return Vec::new();
    }
    let mut starts: Vec<&str> = Vec::new();
    let mut contains: Vec<&str> = Vec::new();
    for t in &model.tags {
        let k = tag_key(&t.name);
        if k == q {
            continue;
        }
        if k.starts_with(&q) {
            starts.push(&t.name);
        } else if k.contains(&q) {
            contains.push(&t.name);
        }
    }
    starts.extend(contains);
    starts.truncate(limit);
    starts
}

pub fn color32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

impl TagEditor {
    pub fn new(ids: Vec<FileId>) -> Self {
        Self {
            ids,
            input: String::new(),
            focus: true,
        }
    }

    /// Returns actions; `false` in the second value closes the dialog.
    pub fn ui(&mut self, ctx: &egui::Context, model: &LibraryModel, quick: &[String]) -> (Vec<TagAction>, bool) {
        let mut actions = Vec::new();
        let mut open = true;
        let files: Vec<_> = self.ids.iter().filter_map(|id| model.files.get(id)).collect();
        egui::Modal::new(egui::Id::new("tag_editor")).show(ctx, |ui| {
            ui.set_width(460.0);
            let title = match files.len() {
                1 => format!("Теги: {}", files[0].name),
                n => format!("Теги для {n} файлов"),
            };
            ui.heading(title);
            if files.is_empty() {
                ui.label(
                    RichText::new("Файлы не в библиотеке: теги доступны только для отслеживаемых папок.")
                        .color(Color32::GRAY),
                );
            }
            ui.add_space(6.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("Новый или существующий тег, Enter — добавить")
                    .desired_width(440.0),
            );
            if self.focus {
                r.request_focus();
                self.focus = false;
            }
            let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if entered && !self.input.trim().is_empty() && !files.is_empty() {
                actions.push(TagAction::Add(self.ids.clone(), self.input.trim().to_string()));
                self.input.clear();
                self.focus = true;
            }
            let sugg = suggestions(model, &self.input, 8);
            if !sugg.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for s in sugg {
                        if ui.small_button(s).clicked() && !files.is_empty() {
                            actions.push(TagAction::Add(self.ids.clone(), s.to_string()));
                            self.input.clear();
                            self.focus = true;
                        }
                    }
                });
            }
            ui.separator();
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                if model.tags.is_empty() {
                    ui.label(RichText::new("Тегов пока нет.").color(Color32::GRAY));
                }
                for t in &model.tags {
                    let have = files.iter().filter(|f| f.tags.contains(&t.id)).count();
                    let all = have == files.len() && have > 0;
                    let some = have > 0 && !all;
                    ui.horizontal(|ui| {
                        let mut checked = all;
                        let cb = egui::Checkbox::new(&mut checked, "").indeterminate(some);
                        if ui.add_enabled(!files.is_empty(), cb).clicked() {
                            if all {
                                actions.push(TagAction::Remove(self.ids.clone(), t.id));
                            } else {
                                actions.push(TagAction::Add(self.ids.clone(), t.name.clone()));
                            }
                        }
                        ui.label(RichText::new(icons::DOT).color(color32(t.color)));
                        ui.label(&t.name);
                        if let Some(slot) = quick.iter().position(|q| tag_key(q) == tag_key(&t.name)) {
                            ui.label(RichText::new(format!("Alt+{}", slot + 1)).small().color(Color32::GRAY));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.menu_button(RichText::new(icons::KEYBOARD).small(), |ui| {
                                ui.label("Быстрая клавиша:");
                                for slot in 1..=9 {
                                    if ui.button(format!("Alt+{slot}")).clicked() {
                                        actions.push(TagAction::SetQuick(slot, t.name.clone()));
                                        ui.close();
                                    }
                                }
                            });
                        });
                    });
                }
            });
            ui.separator();
            if ui.button("Готово").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
        });
        (actions, open)
    }
}

pub enum LostAction {
    Resolve { lost: i64, file: FileId },
    Discard(i64),
}

/// Lists tags of files that disappeared and lets the user attach them to a file.
pub fn lost_dialog(ctx: &egui::Context, model: &LibraryModel) -> (Vec<LostAction>, bool) {
    let mut actions = Vec::new();
    let mut open = true;
    egui::Modal::new(egui::Id::new("lost_tags")).show(ctx, |ui| {
        ui.set_width(640.0);
        ui.heading("Потерянные теги");
        ui.label(
            RichText::new(
                "Эти файлы исчезли из отслеживаемых папок. Если файл перемещён, выберите его, чтобы вернуть теги и рейтинг.",
            )
            .color(Color32::GRAY),
        );
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            for l in &model.lost {
                ui.group(|ui| {
                    ui.label(RichText::new(platform::display_path(&l.path)).strong());
                    let mut info = vec![crate::viewer::human_size(l.size)];
                    if l.rating > 0 {
                        info.push(icons::STAR.repeat(l.rating as usize));
                    }
                    if l.favorite {
                        info.push(icons::HEART.to_string());
                    }
                    if !l.tags.is_empty() {
                        info.push(l.tags.join(", "));
                    }
                    ui.label(info.join(" · "));
                    let candidates = glance_core::lost::candidates_by_name(
                        &l.name,
                        model.files.values().map(|f| (f.path.as_path(), (f.id, f.path.clone()))),
                    );
                    for (id, path) in candidates.into_iter().take(5) {
                        if ui.button(format!("Вернуть теги файлу {}", platform::display_path(&path))).clicked() {
                            actions.push(LostAction::Resolve { lost: l.id, file: id });
                        }
                    }
                    if ui.button("Забыть").clicked() {
                        actions.push(LostAction::Discard(l.id));
                    }
                });
            }
        });
        if ui.button("Закрыть").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
    });
    (actions, open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glance_core::db::TagRec;

    #[test]
    fn autocomplete_prefers_prefix() {
        let mut m = LibraryModel::default();
        for (i, n) in ["Море", "Горы", "Мост", "Семья"].iter().enumerate() {
            m.tags.push(TagRec {
                id: i as i64,
                name: n.to_string(),
                color: [0, 0, 0],
            });
        }
        assert_eq!(suggestions(&m, "мо", 5), vec!["Море", "Мост"]);
        assert_eq!(suggestions(&m, "р", 5), vec!["Море", "Горы"]);
        assert!(suggestions(&m, "", 5).is_empty());
        assert!(suggestions(&m, "море", 5).is_empty());
    }
}
