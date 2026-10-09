//! The settings window.

use crate::icons;
use crate::input::{button_of, mods_of};
use eframe::egui::{self, Color32, Event, MouseWheelUnit, RichText};
use glance_core::bindings::{Action, Controls, Input, Mode, Preset, Trigger};
use glance_core::paths::AppPaths;
use glance_core::platform;
use glance_core::settings::{CompareLayout, GpuBackend, Grouping, Settings, SortKey, Transition};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    General,
    Library,
    Gallery,
    Viewer,
    Compare,
    Editor,
    Controls,
    Performance,
}

impl Tab {
    const ALL: [Tab; 8] = [
        Tab::General,
        Tab::Library,
        Tab::Gallery,
        Tab::Viewer,
        Tab::Compare,
        Tab::Editor,
        Tab::Controls,
        Tab::Performance,
    ];

    fn label(self) -> &'static str {
        match self {
            Tab::General => "Общие",
            Tab::Library => "Библиотека",
            Tab::Gallery => "Галерея",
            Tab::Viewer => "Просмотр",
            Tab::Compare => "Сравнение",
            Tab::Editor => "Редактор",
            Tab::Controls => "Управление",
            Tab::Performance => "Производительность",
        }
    }
}

pub enum SettingsEvent {
    /// Watched folders changed (add, remove, recursive, excludes).
    RootsChanged,
    /// Pick a folder to add to the library.
    AddRoot,
    Rescan,
    BindingsChanged,
    /// Memory limits changed.
    LimitsChanged,
    ThemeChanged,
    RegisterAssociations,
}

/// Where a new trigger is being recorded.
struct Capture {
    mode: Mode,
    action: Action,
    double: bool,
    /// Frames to ignore (the click that started the capture).
    skip: u8,
}

pub struct SettingsWindow {
    tab: Tab,
    mode: Mode,
    capture: Option<Capture>,
    filter: String,
    exclude_input: Vec<String>,
}

impl Default for SettingsWindow {
    fn default() -> Self {
        Self {
            tab: Tab::General,
            mode: Mode::Viewer,
            capture: None,
            filter: String::new(),
            exclude_input: Vec::new(),
        }
    }
}

fn mode_label(m: Mode) -> &'static str {
    match m {
        Mode::Gallery => "Галерея",
        Mode::Viewer => "Просмотр",
        Mode::Compare => "Сравнение",
        Mode::Editor => "Редактор",
    }
}

/// Russian description of a trigger for the UI.
pub fn trigger_label(t: &Trigger) -> String {
    let s = t.to_string();
    s.replace("Wheel Up", "Колесо вверх")
        .replace("Wheel Down", "Колесо вниз")
        .replace("Double Mouse Left", "Двойной щелчок")
        .replace("Double Mouse ", "Двойной щелчок ")
        .replace("Mouse Left", "ЛКМ")
        .replace("Mouse Right", "ПКМ")
        .replace("Mouse Middle", "Средняя кнопка")
        .replace("Mouse Back", "Кнопка «назад»")
        .replace("Mouse Forward", "Кнопка «вперёд»")
        .replace("Space", "Пробел")
        .replace("PageDown", "PgDn")
        .replace("PageUp", "PgUp")
        .replace("Right", "Вправо")
        .replace("Left", "Влево")
        .replace("Up", "Вверх")
        .replace("Down", "Вниз")
}

/// The first trigger the user produces this frame, if any.
fn captured_trigger(ctx: &egui::Context, double: bool) -> Option<Trigger> {
    ctx.input(|i| {
        for ev in &i.events {
            match ev {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => return Some(Trigger::with(mods_of(*modifiers), Input::Key(key.name().to_string()))),
                Event::MouseWheel {
                    unit, delta, modifiers, ..
                } => {
                    let y = if delta.y != 0.0 { delta.y } else { delta.x };
                    let threshold = if *unit == MouseWheelUnit::Point { 4.0 } else { 0.0 };
                    if y.abs() > threshold {
                        let input = if y > 0.0 { Input::WheelUp } else { Input::WheelDown };
                        return Some(Trigger::with(mods_of(*modifiers), input));
                    }
                }
                Event::PointerButton {
                    button,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let b = button_of(*button);
                    let input = if double { Input::DoubleClick(b) } else { Input::Click(b) };
                    return Some(Trigger::with(mods_of(*modifiers), input));
                }
                _ => {}
            }
        }
        None
    })
}

impl SettingsWindow {
    /// True while a trigger is being recorded (screens must not react to input).
    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    /// Returns events and whether the window stays open.
    pub fn ui(&mut self, ctx: &egui::Context, s: &mut Settings, paths: &AppPaths) -> (Vec<SettingsEvent>, bool) {
        let mut events = Vec::new();
        let mut open = true;
        let before = s.clone();
        egui::Window::new("Настройки")
            .collapsible(false)
            .resizable(true)
            .default_size([760.0, 560.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(160.0);
                        for t in Tab::ALL {
                            if ui.selectable_label(self.tab == t, t.label()).clicked() {
                                self.tab = t;
                                self.capture = None;
                            }
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        ui.vertical(|ui| match self.tab {
                            Tab::General => general(ui, s, paths, &mut events),
                            Tab::Library => self.library(ui, s, &mut events),
                            Tab::Gallery => gallery(ui, s),
                            Tab::Viewer => viewer(ui, s),
                            Tab::Compare => compare(ui, s),
                            Tab::Editor => editor(ui, s),
                            Tab::Controls => self.controls(ui, ctx, &mut s.controls, &mut events),
                            Tab::Performance => performance(ui, s, &mut events),
                        });
                    });
                });
            });
        if s.general.dark_theme != before.general.dark_theme {
            events.push(SettingsEvent::ThemeChanged);
        }
        if s.performance.memory_limit_mb != before.performance.memory_limit_mb {
            events.push(SettingsEvent::LimitsChanged);
        }
        if !open {
            self.capture = None;
        }
        (events, open)
    }

    fn library(&mut self, ui: &mut egui::Ui, s: &mut Settings, events: &mut Vec<SettingsEvent>) {
        ui.heading("Отслеживаемые папки");
        let mut remove = None;
        let mut changed = false;
        self.exclude_input.resize(s.library.folders.len(), String::new());
        for (i, f) in s.library.folders.iter_mut().enumerate() {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(platform::display_path(&f.path)).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(format!("{} Убрать", icons::CLOSE)).clicked() {
                            remove = Some(i);
                        }
                    });
                });
                changed |= ui.checkbox(&mut f.recursive, "С подпапками").changed();
                let mut drop_ex = None;
                for (j, e) in f.excludes.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("исключено: {}", platform::display_path(e))).color(Color32::GRAY),
                        );
                        if ui.small_button(icons::CLOSE).clicked() {
                            drop_ex = Some(j);
                        }
                    });
                }
                if let Some(j) = drop_ex {
                    f.excludes.remove(j);
                    changed = true;
                }
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.exclude_input[i])
                            .hint_text("Исключить подпапку (путь)")
                            .desired_width(320.0),
                    );
                    if ui.button("Исключить").clicked() && !self.exclude_input[i].trim().is_empty() {
                        let p = std::path::PathBuf::from(self.exclude_input[i].trim());
                        let p = if p.is_absolute() { p } else { f.path.join(p) };
                        f.excludes.push(p);
                        self.exclude_input[i].clear();
                        changed = true;
                    }
                });
            });
        }
        if let Some(i) = remove {
            s.library.folders.remove(i);
            changed = true;
        }
        if changed {
            events.push(SettingsEvent::RootsChanged);
        }
        ui.horizontal(|ui| {
            if ui.button(format!("{} Добавить папку…", icons::PLUS)).clicked() {
                events.push(SettingsEvent::AddRoot);
            }
            if ui.button(format!("{} Пересканировать", icons::REFRESH)).clicked() {
                events.push(SettingsEvent::Rescan);
            }
        });
        ui.separator();
        ui.checkbox(
            &mut s.library.watch_changes,
            "Следить за изменениями в папках (после перезапуска)",
        );
        ui.label("Поиск папок на дисках:");
        ui.add(egui::Slider::new(&mut s.library.min_images_per_folder, 1..=200).text("мин. изображений в папке"));
        ui.add(egui::Slider::new(&mut s.library.icon_max_px, 16..=256).text("иконки: до, px"));
        let mut kb = (s.library.icon_max_bytes / 1024) as u32;
        if ui
            .add(egui::Slider::new(&mut kb, 1..=128).text("иконки: до, КБ"))
            .changed()
        {
            s.library.icon_max_bytes = kb as u64 * 1024;
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, c: &mut Controls, events: &mut Vec<SettingsEvent>) {
        ui.horizontal(|ui| {
            for m in Mode::ALL {
                if ui.selectable_label(self.mode == m, mode_label(m)).clicked() {
                    self.mode = m;
                    self.capture = None;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Пресет для этого режима:");
            for p in Preset::ALL {
                if ui.button(p.label()).clicked() {
                    c.reset_profile(self.mode, p);
                    events.push(SettingsEvent::BindingsChanged);
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Сбросить всё управление").clicked() {
                *c = Controls::default();
                events.push(SettingsEvent::BindingsChanged);
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(format!("{} Поиск действия", icons::SEARCH))
                    .desired_width(200.0),
            );
        });
        let conflicts = c.conflicts(self.mode);
        if !conflicts.is_empty() {
            ui.colored_label(Color32::from_rgb(240, 150, 80), "Конфликты привязок:");
            for (t, actions) in &conflicts {
                let names: Vec<&str> = actions.iter().map(|a| a.label()).collect();
                ui.colored_label(
                    Color32::from_rgb(240, 150, 80),
                    format!("{} → {}", trigger_label(t), names.join(", ")),
                );
            }
        }
        // Recording a trigger.
        if let Some(cap) = &mut self.capture {
            let mut cancel = false;
            ui.group(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Нажмите клавишу, сочетание, прокрутите колесо или нажмите кнопку мыши для «{}»",
                        cap.action.label()
                    ))
                    .strong(),
                );
                ui.horizontal(|ui| {
                    ui.checkbox(&mut cap.double, "Двойной щелчок");
                    cancel = ui.button("Отмена").clicked();
                });
            });
            if cancel {
                self.capture = None;
            }
            if let Some(cap) = &mut self.capture {
                if cap.skip > 0 {
                    cap.skip -= 1;
                } else if let Some(t) = captured_trigger(ctx, cap.double) {
                    let is_escape = matches!(&t.input, Input::Key(k) if k == "Escape") && t.mods == Default::default();
                    let list = c.profile_mut(cap.mode).entry(cap.action).or_default();
                    if !list.contains(&t) && !(is_escape && cap.action != Action::Close) {
                        list.push(t);
                        events.push(SettingsEvent::BindingsChanged);
                    }
                    self.capture = None;
                    // Do not let the recorded input act on the app.
                    ctx.input_mut(|i| i.events.clear());
                }
            }
        }
        ui.separator();
        let q = self.filter.to_lowercase();
        let conflicted: Vec<Trigger> = conflicts.iter().map(|(t, _)| t.clone()).collect();
        egui::Grid::new("bindings")
            .num_columns(2)
            .striped(true)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for action in Action::ALL.iter().copied().filter(|a| relevant(self.mode, *a)) {
                    if !q.is_empty() && !action.label().to_lowercase().contains(&q) {
                        continue;
                    }
                    ui.label(action.label());
                    ui.horizontal_wrapped(|ui| {
                        let mut remove = None;
                        let triggers = c.profile(self.mode).get(&action).cloned().unwrap_or_default();
                        for (i, t) in triggers.iter().enumerate() {
                            let mut text = RichText::new(format!("{} {}", trigger_label(t), icons::CLOSE)).small();
                            if conflicted.contains(t) {
                                text = text.color(Color32::from_rgb(240, 150, 80));
                            }
                            if ui.button(text).on_hover_text("Убрать привязку").clicked() {
                                remove = Some(i);
                            }
                        }
                        if let Some(i) = remove {
                            if let Some(list) = c.profile_mut(self.mode).get_mut(&action) {
                                list.remove(i);
                            }
                            events.push(SettingsEvent::BindingsChanged);
                        }
                        if ui
                            .small_button(icons::PLUS)
                            .on_hover_text("Добавить привязку")
                            .clicked()
                        {
                            self.capture = Some(Capture {
                                mode: self.mode,
                                action,
                                double: false,
                                skip: 1,
                            });
                        }
                    });
                    ui.end_row();
                }
            });
    }
}

/// Actions that make sense in a mode.
fn relevant(mode: Mode, a: Action) -> bool {
    use Action::*;
    match mode {
        Mode::Viewer => !matches!(
            a,
            OpenSelected
                | SelectAll
                | CompareSelected
                | ThumbsBigger
                | ThumbsSmaller
                | Find
                | Rescan
                | Undo
                | Redo
                | Save
                | CopyResult
                | DeleteObject
        ),
        Mode::Gallery => !matches!(
            a,
            NextImage
                | PrevImage
                | FirstImage
                | LastImage
                | ZoomIn
                | ZoomOut
                | FitToWindow
                | ActualSize
                | ToggleFitActual
                | Close
                | Slideshow
                | ToggleInfo
                | OpenEditor
                | AddToCompare
                | PlayPause
                | PrevFrame
                | NextFrame
                | Undo
                | Redo
                | Save
                | CopyResult
                | DeleteObject
        ),
        Mode::Compare => matches!(
            a,
            ZoomIn
                | ZoomOut
                | FitToWindow
                | ActualSize
                | Close
                | ToggleFullscreen
                | Rating0
                | Rating1
                | Rating2
                | Rating3
                | Rating4
                | Rating5
                | ToggleFavorite
        ),
        Mode::Editor => matches!(
            a,
            Undo | Redo | Save | CopyResult | Close | DeleteObject | ZoomIn | ZoomOut | FitToWindow | ActualSize
        ),
    }
}

fn general(ui: &mut egui::Ui, s: &mut Settings, paths: &AppPaths, events: &mut Vec<SettingsEvent>) {
    ui.checkbox(
        &mut s.general.single_instance,
        "Один экземпляр: открывать файлы в уже запущенном окне",
    );
    ui.checkbox(&mut s.general.animations, "Анимации (открытие, зум)");
    ui.checkbox(&mut s.general.dark_theme, "Тёмная тема");
    ui.separator();
    ui.label(RichText::new("Папки приложения").strong());
    let mode = if paths.portable {
        "портативный режим (portable.txt рядом с программой)"
    } else {
        "папки пользователя"
    };
    ui.label(format!("Режим: {mode}"));
    for (label, p) in [
        ("Настройки", &paths.config_dir),
        ("Данные", &paths.data_dir),
        ("Кэш", &paths.cache_dir),
    ] {
        ui.horizontal(|ui| {
            ui.label(format!("{label}:"));
            if ui.link(platform::display_path(p)).clicked() {
                let _ = platform::open_with_default(p);
            }
        });
    }
    ui.label(
        RichText::new(
            "Чтобы хранить всё рядом с программой, положите рядом с исполняемым файлом пустой файл portable.txt.",
        )
        .small()
        .color(Color32::GRAY),
    );
    ui.separator();
    if ui
        .button("Сделать Glance просмотрщиком изображений по умолчанию")
        .clicked()
    {
        events.push(SettingsEvent::RegisterAssociations);
    }
}

fn gallery(ui: &mut egui::Ui, s: &mut Settings) {
    let g = &mut s.gallery;
    ui.add(egui::Slider::new(&mut g.thumb_size, 48.0..=400.0).text("Размер миниатюр"));
    ui.checkbox(&mut g.square_thumbs, "Квадратные миниатюры");
    ui.label("Подписи:");
    ui.horizontal(|ui| {
        ui.checkbox(&mut g.show_name, "имя");
        ui.checkbox(&mut g.show_size, "размер");
        ui.checkbox(&mut g.show_date, "дата");
        ui.checkbox(&mut g.show_tags, "теги");
    });
    ui.add(egui::Slider::new(&mut g.spacing, 0.0..=32.0).text("Отступы"));
    ui.horizontal(|ui| {
        ui.label("Цвет фона");
        ui.color_edit_button_srgb(&mut g.background);
    });
    egui::ComboBox::from_label("Группировка")
        .selected_text(match g.grouping {
            Grouping::Folder => "По папкам",
            Grouping::Date => "По месяцам",
            Grouping::None => "Без группировки",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut g.grouping, Grouping::Folder, "По папкам");
            ui.selectable_value(&mut g.grouping, Grouping::Date, "По месяцам");
            ui.selectable_value(&mut g.grouping, Grouping::None, "Без группировки");
        });
    egui::ComboBox::from_label("Сортировка")
        .selected_text(match g.sort {
            SortKey::Name => "По имени",
            SortKey::Modified => "По дате изменения",
            SortKey::Taken => "По дате съёмки",
            SortKey::Size => "По размеру",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut g.sort, SortKey::Name, "По имени");
            ui.selectable_value(&mut g.sort, SortKey::Modified, "По дате изменения");
            ui.selectable_value(&mut g.sort, SortKey::Taken, "По дате съёмки");
            ui.selectable_value(&mut g.sort, SortKey::Size, "По размеру");
        });
    ui.checkbox(&mut g.sort_descending, "По убыванию");
}

fn viewer(ui: &mut egui::Ui, s: &mut Settings) {
    let v = &mut s.viewer;
    ui.horizontal(|ui| {
        ui.label("Цвет фона");
        ui.color_edit_button_srgb(&mut v.background);
    });
    ui.checkbox(&mut v.show_filmstrip, "Лента миниатюр внизу");
    ui.checkbox(&mut v.open_fullscreen, "Открывать из галереи на весь экран");
    ui.checkbox(&mut v.translucent, "Полупрозрачный фон вокруг фото, как в Picasa *");
    ui.add_enabled(
        v.translucent,
        egui::Slider::new(&mut v.translucent_alpha, 40..=255).text("Плотность фона"),
    );
    ui.checkbox(&mut v.wrap_around, "После последнего — снова первое");
    ui.add(egui::Slider::new(&mut v.zoom_step, 1.05..=2.0).text("Шаг зума"));
    ui.checkbox(
        &mut v.space_pauses_animation,
        "Пробел ставит анимацию на паузу (а не запускает слайд-шоу)",
    );
    ui.separator();
    ui.label(RichText::new("Слайд-шоу").strong());
    ui.add(egui::Slider::new(&mut v.slideshow_interval_secs, 0.5..=60.0).text("Интервал, с"));
    egui::ComboBox::from_label("Переход")
        .selected_text(match v.slideshow_transition {
            Transition::None => "Без перехода",
            Transition::Fade => "Растворение",
            Transition::Slide => "Сдвиг",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut v.slideshow_transition, Transition::None, "Без перехода");
            ui.selectable_value(&mut v.slideshow_transition, Transition::Fade, "Растворение");
            ui.selectable_value(&mut v.slideshow_transition, Transition::Slide, "Сдвиг");
        });
}

fn compare(ui: &mut egui::Ui, s: &mut Settings) {
    let c = &mut s.compare;
    ui.checkbox(&mut c.sync, "Синхронный зум и перемещение");
    egui::ComboBox::from_label("Раскладка по умолчанию")
        .selected_text(match c.layout {
            CompareLayout::Auto => "Авто",
            CompareLayout::SideBySide => "Рядом",
            CompareLayout::Stacked => "Друг под другом",
            CompareLayout::Row => "В ряд",
            CompareLayout::Grid => "2 × 2",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut c.layout, CompareLayout::Auto, "Авто");
            ui.selectable_value(&mut c.layout, CompareLayout::SideBySide, "Рядом");
            ui.selectable_value(&mut c.layout, CompareLayout::Stacked, "Друг под другом");
            ui.selectable_value(&mut c.layout, CompareLayout::Row, "В ряд");
            ui.selectable_value(&mut c.layout, CompareLayout::Grid, "2 × 2");
        });
    ui.add(
        egui::Slider::new(&mut c.diff_gain, 1.0..=32.0)
            .logarithmic(true)
            .text("Усиление разницы"),
    );
}

fn editor(ui: &mut egui::Ui, s: &mut Settings) {
    let e = &mut s.editor;
    ui.add(egui::Slider::new(&mut e.undo_steps, 5..=500).text("Шагов отмены"));
    ui.horizontal(|ui| {
        ui.label("Имя копии");
        ui.text_edit_singleline(&mut e.copy_template);
    });
    ui.label(
        RichText::new("{name} — имя исходного файла, {ext} — расширение")
            .small()
            .color(Color32::GRAY),
    );
    if !e.copy_template.contains("{name}") {
        ui.colored_label(Color32::from_rgb(240, 150, 80), "Шаблон должен содержать {name}");
    }
    ui.add(egui::Slider::new(&mut e.jpeg_quality, 50..=100).text("Качество JPEG"));
    ui.label(
        RichText::new("WebP сохраняется без потерь.")
            .small()
            .color(Color32::GRAY),
    );
    ui.add(egui::Slider::new(&mut e.backup_days, 1..=365).text("Хранить резервные копии, дней"));
    ui.add(egui::Slider::new(&mut e.brush_size, 1.0..=80.0).text("Толщина по умолчанию"));
    if ui.button("Очистить последние цвета").clicked() {
        e.recent_colors.clear();
    }
}

fn performance(ui: &mut egui::Ui, s: &mut Settings, events: &mut Vec<SettingsEvent>) {
    let p = &mut s.performance;
    ui.add(
        egui::Slider::new(&mut p.memory_limit_mb, 64..=4096)
            .logarithmic(true)
            .text("Память под изображения, МБ"),
    );
    ui.add(egui::Slider::new(&mut p.preload_depth, 0..=10).text("Предзагрузка соседей (±)"));
    ui.add(
        egui::Slider::new(&mut p.thumb_cache_mb, 64..=16_384)
            .logarithmic(true)
            .text("Кэш миниатюр на диске, МБ*"),
    );
    ui.add(egui::Slider::new(&mut p.thumb_px, 128..=1024).text("Размер миниатюр в кэше, px*"));
    let auto = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as u32;
    ui.add(egui::Slider::new(&mut p.decode_threads, 0..=auto.max(2)).text("Потоков декодирования (0 — авто)*"));
    egui::ComboBox::from_label("Графика*")
        .selected_text(p.gpu_backend.label())
        .show_ui(ui, |ui| {
            for b in GpuBackend::ALL {
                ui.selectable_value(&mut p.gpu_backend, b, b.label());
            }
        });
    ui.label(RichText::new("* — после перезапуска").small().color(Color32::GRAY));
    let _ = events;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_is_offered_somewhere() {
        for a in Action::ALL {
            assert!(Mode::ALL.iter().any(|m| relevant(*m, *a)), "{a:?}");
        }
    }

    #[test]
    fn labels_are_russian() {
        let t: Trigger = "Ctrl+Wheel Up".parse().unwrap();
        assert_eq!(trigger_label(&t), "Ctrl+Колесо вверх");
        let t: Trigger = "Double Mouse Left".parse().unwrap();
        assert_eq!(trigger_label(&t), "Двойной щелчок");
    }
}
