//! Integration with the operating system: registration ("Open with", Start menu), the
//! window title bar colour and the remembered window geometry.

use super::*;

/// Background work on the system integration.
pub(super) enum IntegrationJob {
    /// Read the state; re-register if the registered program no longer exists (moved).
    Refresh,
    Integrate(platform::IntegrationOptions),
    Remove,
    MakeDefault,
}

/// MIME types and extensions Glance opens.
pub(super) fn integration_types() -> (Vec<&'static str>, Vec<&'static str>) {
    use glance_imaging::formats::FileKind;
    let mimes = FileKind::ALL.iter().map(|k| k.mime()).collect();
    let exts = FileKind::ALL
        .iter()
        .flat_map(|k| k.extensions().iter().copied())
        .collect();
    (mimes, exts)
}

impl GlanceApp {
    pub(super) fn run_integration(&self, job: IntegrationJob) {
        let state = Arc::clone(&self.integration);
        let tx = self.msgs_tx.clone();
        let wake = wake_fn(&self.ctx_cell);
        let _ = std::thread::Builder::new().name("integration".into()).spawn(move || {
            let (mimes, exts) = integration_types();
            let exe = std::env::current_exe().map(|e| platform::canonical(&e));
            let integrate = |opts| match &exe {
                Ok(exe) => platform::integrate(exe, &mimes, &exts, opts),
                Err(e) => Err(std::io::Error::other(e.to_string())),
            };
            let msg = match job {
                IntegrationJob::Refresh => {
                    let st = platform::integration_state();
                    match &st.registered_exe {
                        // The registered copy is gone (moved or deleted): point to this one.
                        Some(r) if !r.exists() && exe.is_ok() => Some(
                            match integrate(platform::IntegrationOptions {
                                start_menu: st.start_menu,
                                desktop: st.desktop,
                            }) {
                                Ok(()) => "Программа переехала — регистрация в системе обновлена".to_string(),
                                Err(e) => format!("Не удалось обновить регистрацию: {e}"),
                            },
                        ),
                        _ => None,
                    }
                }
                IntegrationJob::Integrate(opts) => Some(match integrate(opts) {
                    Ok(()) if cfg!(windows) => {
                        "Glance зарегистрирован: «Открыть с помощью» и поиск в меню «Пуск»".to_string()
                    }
                    Ok(()) => "Glance добавлен в меню приложений".to_string(),
                    Err(e) => format!("Не удалось зарегистрировать: {e}"),
                }),
                IntegrationJob::Remove => Some(match platform::remove_integration(&exts) {
                    Ok(()) => "Регистрация и ярлыки удалены".to_string(),
                    Err(e) => format!("Не удалось удалить регистрацию: {e}"),
                }),
                IntegrationJob::MakeDefault => {
                    let st = platform::integration_state();
                    let registered = match (&st.registered_exe, &exe) {
                        (Some(r), Ok(e)) => platform::paths_equal(r, e),
                        _ => false,
                    };
                    let reg = if registered {
                        Ok(())
                    } else {
                        integrate(platform::IntegrationOptions {
                            start_menu: st.start_menu || st.registered_exe.is_none(),
                            desktop: st.desktop,
                        })
                    };
                    Some(match reg.and_then(|()| platform::open_default_apps_settings()) {
                        Ok(()) if cfg!(windows) => "Выберите Glance в открывшихся «Параметрах»".to_string(),
                        Ok(()) => "Glance — просмотрщик изображений по умолчанию".to_string(),
                        Err(e) => format!("Не получилось: {e}"),
                    })
                }
            };
            if let Ok(mut g) = state.lock() {
                *g = Some(platform::integration_state());
            }
            if let Some(m) = msg {
                let _ = tx.send(AppMsg::Toast(m));
            }
            wake();
        });
    }

    /// Records the normal window geometry (not while maximized or full screen).
    pub(super) fn remember_window(&mut self, ctx: &egui::Context) {
        if self.bench.is_some() {
            return;
        }
        let (outer, inner, maximized, fullscreen, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.outer_rect,
                v.inner_rect,
                v.maximized.unwrap_or(false),
                v.fullscreen.unwrap_or(false),
                v.minimized.unwrap_or(false),
            )
        });
        if fullscreen || minimized {
            return;
        }
        let mut state = self
            .settings
            .general
            .window
            .unwrap_or(glance_core::settings::WindowState {
                // Off every screen: the position is not restored until a normal one is known.
                x: -100_000.0,
                y: -100_000.0,
                width: 1280.0,
                height: 820.0,
                maximized: false,
            });
        state.maximized = maximized;
        if !maximized && let (Some(outer), Some(inner)) = (outer, inner) {
            // The viewport reports UI points (with the interface scale applied); the window is
            // created in system units, so undo the scale.
            let z = ctx.zoom_factor();
            state.x = (outer.min.x * z).round();
            state.y = (outer.min.y * z).round();
            state.width = (inner.width() * z).round();
            state.height = (inner.height() * z).round();
        }
        if self.settings.general.window != Some(state) {
            self.settings.general.window = Some(state);
        }
    }

    /// Keeps the Windows title bar in the theme's colour (also when the system theme flips).
    pub(super) fn sync_title_bar(&mut self, ctx: &egui::Context) {
        let Some(hwnd) = self.hwnd else { return };
        let dark = crate::style::effective_theme(ctx, &self.settings) != glance_core::settings::Theme::Light;
        if self.dark_title != Some(dark) {
            self.dark_title = Some(dark);
            platform::set_dark_title_bar(hwnd, dark);
        }
    }
}
