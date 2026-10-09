//! The rename dialog shared by the gallery and the viewer.

use eframe::egui::{self, Color32};
use glance_core::platform;
use std::path::{Path, PathBuf};

pub struct RenameDialog {
    pub path: PathBuf,
    text: String,
    pub error: Option<String>,
    focus: bool,
}

pub enum RenameOutcome {
    Open,
    Cancelled,
    /// The user confirmed a valid new path.
    Submit(PathBuf),
}

/// Checks a new file name; returns the target path.
pub fn validate(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let name = new_name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err("Недопустимое имя".into());
    }
    let target = path.with_file_name(name);
    if target.exists() && !platform::paths_equal(&target, path) {
        return Err("Файл с таким именем уже есть".into());
    }
    Ok(target)
}

impl RenameDialog {
    pub fn new(path: PathBuf) -> Self {
        Self {
            text: platform::display_name(&path),
            path,
            error: None,
            focus: true,
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) -> RenameOutcome {
        let mut outcome = RenameOutcome::Open;
        egui::Modal::new(egui::Id::new("rename_modal")).show(ctx, |ui| {
            ui.heading("Переименовать");
            let r = ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(380.0));
            if self.focus {
                r.request_focus();
                self.focus = false;
            }
            let mut submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if let Some(e) = &self.error {
                ui.colored_label(Color32::from_rgb(230, 100, 90), e);
            }
            ui.horizontal(|ui| {
                submit |= ui.button("Переименовать").clicked();
                if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    outcome = RenameOutcome::Cancelled;
                }
            });
            if submit {
                match validate(&self.path, &self.text) {
                    Ok(t) if platform::paths_equal(&t, &self.path) && t == self.path => {
                        outcome = RenameOutcome::Cancelled
                    }
                    Ok(t) => outcome = RenameOutcome::Submit(t),
                    Err(e) => self.error = Some(e),
                }
            }
        });
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.jpg");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(dir.path().join("b.jpg"), b"x").unwrap();
        assert!(validate(&a, "").is_err());
        assert!(validate(&a, "x/y.jpg").is_err());
        assert!(validate(&a, "b.jpg").is_err());
        assert_eq!(validate(&a, " c.jpg ").unwrap(), dir.path().join("c.jpg"));
        assert!(validate(&a, "a.jpg").is_ok());
    }
}
