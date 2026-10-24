//! Settings persistence, the settings window and start-up problems.

use super::*;

impl GlanceApp {
    pub(super) fn save_settings(&mut self) {
        self.last_autosave = Instant::now();
        match self.settings.save(&self.paths.settings_file()) {
            Ok(()) => self.saved_settings = self.settings.clone(),
            Err(e) => {
                tracing::warn!("cannot save settings: {e}");
                // Do not retry every second.
                self.saved_settings = self.settings.clone();
                self.problem(format!("Не удалось сохранить настройки: {e}"));
            }
        }
    }

    /// Saves changed settings at most once a second, so nothing is lost if the process
    /// is killed or the computer restarts.
    pub(super) fn autosave(&mut self) {
        if self.last_autosave.elapsed() >= std::time::Duration::from_secs(1) {
            self.last_autosave = Instant::now();
            if self.settings != self.saved_settings {
                self.save_settings();
            }
        }
    }

    pub(super) fn problem(&mut self, text: String) {
        if !self.problems.contains(&text) {
            self.problems.push(text);
        }
    }

    pub(super) fn problems_ui(&mut self, ctx: &egui::Context) {
        if self.problems.is_empty() {
            return;
        }
        let mut close = false;
        egui::Modal::new(egui::Id::new("problems")).show(ctx, |ui| {
            ui.set_max_width(560.0);
            ui.heading(format!("{} Внимание", crate::icons::WARNING));
            for p in &self.problems {
                ui.add_space(4.0);
                ui.label(p);
            }
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!("Папка данных: {}", self.paths.describe()))
                    .small()
                    .color(Color32::GRAY),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Понятно").clicked() {
                    close = true;
                }
                if ui.button("Открыть папку данных").clicked() {
                    let _ = platform::open_with_default(&self.paths.config_dir);
                }
            });
        });
        if close {
            self.problems.clear();
        }
    }

    pub(super) fn open_settings(&mut self) {
        if self.settings_window.is_none() {
            self.settings_window = Some(crate::settings_ui::SettingsWindow::default());
        }
    }

    pub(super) fn settings_window_ui(&mut self, ctx: &egui::Context) {
        let Some(win) = &mut self.settings_window else { return };
        let integration = self.integration.lock().ok().and_then(|g| g.clone());
        let (events, open) = win.ui(ctx, &mut self.settings, &self.paths, integration.as_ref());
        if !open {
            self.settings_window = None;
            self.settings = std::mem::take(&mut self.settings).sanitized();
            self.save_settings();
        }
        for ev in events {
            use crate::settings_ui::SettingsEvent as E;
            match ev {
                E::RootsChanged => self.roots_changed(),
                E::AddRoot => self.picker = Some(FolderPicker::new("Добавить папку в библиотеку", None)),
                E::Rescan => {
                    self.start_library();
                    self.lib(LibCmd::RescanAll);
                }
                E::BindingsChanged => {
                    self.bindings = Bindings::from_settings(&self.settings);
                    self.save_settings();
                }
                E::LimitsChanged => self.images.set_budget(self.settings.performance.memory_limit_bytes()),
                E::ThemeChanged => {
                    crate::style::apply(ctx, &self.settings);
                    self.dark_title = None;
                }
                E::Integrate { start_menu, desktop } => {
                    self.run_integration(IntegrationJob::Integrate(platform::IntegrationOptions {
                        start_menu,
                        desktop,
                    }))
                }
                E::RemoveIntegration => self.run_integration(IntegrationJob::Remove),
                E::MakeDefault => self.run_integration(IntegrationJob::MakeDefault),
            }
        }
    }
}
