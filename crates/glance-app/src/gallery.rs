//! The gallery: folder tree on the left, a virtualized thumbnail grid on the right.

use crate::app::Env;
use crate::icons;
use crate::input::{self, WheelAccumulator};
use crate::library_model::LibraryModel;
use crate::loader::{JobKey, JobKind, prio};
use crate::rename::{RenameDialog, RenameOutcome};
use crate::textures::paint_quad_uv;
use crate::viewer::human_size;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, pos2, vec2,
};
use glance_core::bindings::Action;
use glance_core::db::{FileId, FileRec, FolderId, TagId};
use glance_core::natsort::natural_key;
use glance_core::platform;
use glance_core::settings::{Grouping, SortKey, WatchedFolder};
use glance_imaging::exif_info::{civil_from_days, format_timestamp};
use glance_imaging::formats::FileKind;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

mod cell;
mod tree;
mod view;

use cell::*;
use view::*;

/// What the gallery shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    All,
    Folder(FolderId),
}

/// Where browser-style "forward" leads.
#[derive(Clone, Debug)]
pub enum NavEntry {
    Source(Source),
    /// The picture the viewer was closed on, with the list it was opened with.
    Viewer {
        ids: Vec<FileId>,
        id: FileId,
    },
}

/// Requests from the gallery to the application.
#[derive(Debug, Clone)]
pub enum GalleryEvent {
    /// Open the viewer with this list at `index`.
    Open {
        ids: Vec<FileId>,
        index: usize,
    },
    Rescan,
    AddRoot,
    RemoveRoot(PathBuf),
    SetRecursive(PathBuf, bool),
    Exclude(PathBuf),
    Rotate(Vec<FileId>, bool),
    Trash(Vec<PathBuf>),
    Renamed(PathBuf, PathBuf),
    OpenWizard,
    /// Compare these files (2–4), or add a single one to the comparison basket.
    Compare(Vec<PathBuf>),
    /// Add these files to the comparison basket.
    AddToBasket(Vec<PathBuf>),
    Edit(PathBuf),
    Rate(Vec<FileId>, u8),
    Favorite(Vec<FileId>, bool),
    EditTags(Vec<FileId>),
    QuickTag(Vec<FileId>, usize),
    MoveTo(Vec<PathBuf>),
    RenameTag(TagId, String),
    TagColor(TagId, [u8; 3]),
    DeleteTag(TagId),
    OpenLost,
    OpenSettings,
}

pub struct Gallery {
    pub source: Source,
    /// Browser-style history of the shown folder (side mouse buttons, Alt+arrows).
    nav_back: Vec<Source>,
    pub nav_forward: Vec<NavEntry>,
    /// Scroll position of every folder shown, restored when coming back to it.
    scroll_of: std::collections::HashMap<Source, f32>,
    scroll_y: f32,
    /// Scroll position to apply once the new folder is laid out (frames left to try).
    restore_scroll: Option<(f32, u8)>,
    search: String,
    kind_filter: Option<FileKind>,
    min_rating: u8,
    favorites_only: bool,
    view: Option<ViewCache>,
    /// When the view was last rebuilt (rebuilds are throttled during scans).
    built_at: std::time::Instant,
    layout: Option<Layout>,
    pub selection: HashSet<FileId>,
    anchor: Option<usize>,
    rubber: Option<(Pos2, HashSet<FileId>)>,
    /// Browser-style auto-scroll with the middle button: anchor point and whether the button
    /// is held (released = stop on the next click).
    autoscroll: Option<(Pos2, bool)>,
    /// Scroll so this file is visible on the next frame.
    pub scroll_to: Option<FileId>,
    wheel: WheelAccumulator,
    rename: Option<(FileId, RenameDialog)>,
    focus_search: bool,
    /// Thumbnails on screen plus prefetch margin (for cancelling stale jobs).
    pub visible: Vec<PathBuf>,
    /// Thumbnails actually on screen.
    pub on_screen: Vec<PathBuf>,
    /// Screen rectangles of the pictures drawn this frame (for the opening animation).
    pub cell_rects: std::collections::HashMap<FileId, Rect>,
    expanded: HashSet<FolderId>,
    /// Tag filter: true = must have (AND / OR), false = must not have.
    tag_filter: std::collections::HashMap<TagId, bool>,
    tags_any: bool,
    tag_rename: Option<(TagId, String)>,
}

/// Tag filter: every excluded tag absent, and all (or any) included tags present.
pub fn tag_filter_matches(tags: &[TagId], filter: &[(TagId, bool)], any: bool) -> bool {
    if filter.iter().any(|(t, inc)| !inc && tags.contains(t)) {
        return false;
    }
    let mut includes = filter.iter().filter(|(_, inc)| *inc).peekable();
    if includes.peek().is_none() {
        return true;
    }
    if any {
        includes.any(|(t, _)| tags.contains(t))
    } else {
        includes.all(|(t, _)| tags.contains(t))
    }
}

impl Gallery {
    /// Shows another folder, remembering the current one for "back".
    fn go_to(&mut self, source: Source) {
        if source != self.source {
            let old = self.switch_to(source);
            self.nav_back.push(old);
            if self.nav_back.len() > 64 {
                self.nav_back.remove(0);
            }
            self.nav_forward.clear();
        }
    }

    /// Changes the shown folder keeping each folder's scroll position; returns the old one.
    fn switch_to(&mut self, source: Source) -> Source {
        self.scroll_of.insert(self.source, self.scroll_y);
        self.restore_scroll = Some((self.scroll_of.get(&source).copied().unwrap_or(0.0), 10));
        tracing::debug!("gallery: show {source:?}");
        std::mem::replace(&mut self.source, source)
    }
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            source: Source::All,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            scroll_of: Default::default(),
            scroll_y: 0.0,
            restore_scroll: None,
            search: String::new(),
            kind_filter: None,
            min_rating: 0,
            favorites_only: false,
            view: None,
            built_at: std::time::Instant::now(),
            layout: None,
            selection: HashSet::new(),
            anchor: None,
            rubber: None,
            autoscroll: None,
            scroll_to: None,
            wheel: WheelAccumulator::default(),
            rename: None,
            focus_search: false,
            visible: Vec::new(),
            on_screen: Vec::new(),
            cell_rects: std::collections::HashMap::new(),
            expanded: HashSet::new(),
            tag_filter: std::collections::HashMap::new(),
            tags_any: false,
            tag_rename: None,
        }
    }
}

impl Gallery {
    /// The current list in display order.
    pub fn items(&self) -> &[FileId] {
        self.view.as_ref().map(|v| v.items.as_slice()).unwrap_or(&[])
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) -> Vec<GalleryEvent> {
        let mut events = Vec::new();
        let key = self.view_key(env);
        if let Some(v) = &self.view
            && v.key != key
        {
            // While a scan streams in changes, a few rebuilds per second are enough; the
            // user's own changes (filters, sorting) still apply at once.
            let only_revision = ViewKey {
                revision: v.key.revision,
                ..key.clone()
            } == v.key;
            let wait = std::time::Duration::from_millis(250).saturating_sub(self.built_at.elapsed());
            if only_revision && env.library.scanning.is_some() && !wait.is_zero() {
                ui.ctx().request_repaint_after(wait);
            } else {
                self.rebuild_view(env.library, key);
            }
        } else if self.view.is_none() {
            self.rebuild_view(env.library, key);
        }

        egui::Panel::left("gallery_tree")
            .resizable(true)
            .default_size(250.0)
            .size_range(160.0..=480.0)
            .show(ui, |ui| self.tree_panel(ui, env, &mut events));

        egui::Panel::top("gallery_toolbar")
            .frame(egui::Frame::new().fill(ui.visuals().panel_fill).inner_margin(6.0))
            .show(ui, |ui| self.toolbar(ui, env, &mut events));

        egui::Panel::bottom("gallery_status").exact_size(24.0).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                let n = self.items().len();
                ui.label(RichText::new(format!("Изображений: {n}")).color(Color32::GRAY));
                if !self.selection.is_empty() {
                    ui.label(RichText::new(format!("· выделено: {}", self.selection.len())).color(Color32::GRAY));
                    self.selection_actions(ui, env, &mut events);
                }
                if let Some(root) = &env.library.scanning {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!("Индексация {}", platform::display_path(root))).color(Color32::GRAY),
                    );
                }
            });
        });

        let bg = crate::style::gallery_bg(ui.ctx(), env.settings);
        egui::CentralPanel::no_frame().show(ui, |ui| {
            ui.painter().rect_filled(ui.max_rect(), 0.0, bg);
            self.grid(ui, env, &mut events);
        });

        self.keyboard(ui.ctx(), env, &mut events);

        if let Some((id, dlg)) = &mut self.rename {
            match dlg.ui(ui.ctx()) {
                RenameOutcome::Open => {}
                RenameOutcome::Cancelled => self.rename = None,
                RenameOutcome::Submit(target) => match env.rename_file(&dlg.path, &target) {
                    Ok(()) => {
                        events.push(GalleryEvent::Renamed(dlg.path.clone(), target));
                        self.scroll_to = Some(*id);
                        self.rename = None;
                    }
                    Err(e) => dlg.error = Some(e),
                },
            }
        }
        events
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
        let theme_bg = crate::style::theme_gallery_bg(ui.ctx(), env.settings);
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text(format!("{} Поиск по имени", icons::SEARCH))
                    .desired_width(200.0),
            );
            if self.focus_search {
                r.request_focus();
                self.focus_search = false;
            }
            if !self.search.is_empty() && ui.small_button(icons::CLOSE).clicked() {
                self.search.clear();
            }
            egui::ComboBox::from_id_salt("kind_filter")
                .selected_text(self.kind_filter.map_or("Все типы", FileKind::label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.kind_filter, None, "Все типы");
                    for k in FileKind::ALL {
                        ui.selectable_value(&mut self.kind_filter, Some(k), k.label());
                    }
                });
            egui::ComboBox::from_id_salt("rating_filter")
                .selected_text(if self.min_rating == 0 {
                    "Любой рейтинг".to_string()
                } else {
                    format!("{}+", icons::STAR.repeat(self.min_rating as usize))
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.min_rating, 0, "Любой рейтинг");
                    for r in 1..=5u8 {
                        ui.selectable_value(
                            &mut self.min_rating,
                            r,
                            format!("{} и выше", icons::STAR.repeat(r as usize)),
                        );
                    }
                });
            ui.toggle_value(&mut self.favorites_only, icons::HEART)
                .on_hover_text("Только избранное");
            ui.separator();
            let g = &mut env.settings.gallery;
            egui::ComboBox::from_id_salt("sort")
                .selected_text(sort_label(g.sort))
                .show_ui(ui, |ui| {
                    for s in [SortKey::Name, SortKey::Modified, SortKey::Taken, SortKey::Size] {
                        ui.selectable_value(&mut g.sort, s, sort_label(s));
                    }
                });
            let dir = if g.sort_descending { icons::DOWN } else { icons::UP };
            if ui.button(dir).on_hover_text("Направление сортировки").clicked() {
                g.sort_descending = !g.sort_descending;
            }
            egui::ComboBox::from_id_salt("grouping")
                .selected_text(group_label(g.grouping))
                .show_ui(ui, |ui| {
                    for gr in [Grouping::Folder, Grouping::Date, Grouping::None] {
                        ui.selectable_value(&mut g.grouping, gr, group_label(gr));
                    }
                });
            ui.add(egui::Slider::new(&mut g.thumb_size, 64.0..=400.0).show_value(false))
                .on_hover_text("Размер миниатюр (Ctrl + колесо)");
            // Stays open while ticking boxes; a click outside or on the button closes it.
            let keep_open =
                egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            egui::containers::menu::MenuButton::new("Вид")
                .config(keep_open)
                .ui(ui, |ui| {
                    ui.checkbox(&mut g.square_thumbs, "Квадратные миниатюры");
                    ui.separator();
                    ui.label("Подписи:");
                    ui.checkbox(&mut g.show_name, "Имя");
                    ui.checkbox(&mut g.show_size, "Размер");
                    ui.checkbox(&mut g.show_date, "Дата");
                    ui.checkbox(&mut g.show_tags, "Теги");
                    ui.separator();
                    ui.add(egui::Slider::new(&mut g.spacing, 0.0..=32.0).text("Отступы"));
                    ui.horizontal(|ui| {
                        ui.label("Фон");
                        crate::style::bg_picker(ui, &mut g.background, theme_bg);
                    });
                });
            let _ = events;
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
        let ctx = ui.ctx().clone();
        let width = ui.available_width();
        self.ensure_layout(width, env);
        let ppp = ctx.pixels_per_point();
        let thumb_px = ((env.settings.gallery.thumb_size * ppp / 64.0).ceil() as u32 * 64)
            .clamp(64, env.settings.performance.thumb_px.max(64));
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let grid_rect = ui.max_rect();

        // Ctrl + wheel changes the thumbnail size instead of scrolling.
        let over_grid = pointer.is_some_and(|p| grid_rect.contains(p));
        let triggers = input::collect(&ctx, &mut self.wheel, over_grid);
        for (action, _) in input::actions_for(&triggers.wheel, env.bindings) {
            let g = &mut env.settings.gallery;
            match action {
                Action::ThumbsBigger => g.thumb_size = (g.thumb_size * 1.1).min(400.0),
                Action::ThumbsSmaller => g.thumb_size = (g.thumb_size / 1.1).max(64.0),
                _ => {}
            }
        }
        if ctx.input(|i| i.modifiers.command) && over_grid {
            ctx.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        }

        let Some(layout) = &self.layout else { return };
        let total_h = layout.total_h;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("grid")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
        if let Some((y, _)) = self.restore_scroll {
            area = area.vertical_scroll_offset(y);
        }
        if let Some(target) = self.scroll_to.take()
            && let Some(idx) = self.items().iter().position(|i| *i == target)
        {
            let (y, _) = layout.item_pos[idx];
            area = area.vertical_scroll_offset((y - grid_rect.height() / 3.0).max(0.0));
        }
        let mut open: Option<usize> = None;
        let mut context_target: Option<usize> = None;
        self.visible.clear();
        self.on_screen.clear();
        self.cell_rects.clear();
        let out = area.show_viewport(ui, |ui, viewport| {
            let origin = ui.min_rect().min;
            let content = Rect::from_min_size(origin, vec2(width, total_h));
            let resp = ui.allocate_rect(content, Sense::click_and_drag());
            let Some(layout) = &self.layout else { return };
            let painter = ui.painter_at(viewport.translate(origin.to_vec2()));
            let first = layout.rows.partition_point(|r| r.y + r.h < viewport.min.y);
            let last = layout.rows.partition_point(|r| r.y <= viewport.max.y);
            let view = self.view.as_ref();
            let model = env.library;
            // Prefetch one screen below and above at lower priority.
            let pre_lo = layout
                .rows
                .partition_point(|r| r.y + r.h < viewport.min.y - viewport.height());
            let pre_hi = layout
                .rows
                .partition_point(|r| r.y <= viewport.max.y + viewport.height());
            for (ri, row) in layout.rows.iter().enumerate().take(pre_hi).skip(pre_lo) {
                if let RowKind::Cells { start, end } = row.kind {
                    for idx in start..end {
                        let Some(f) = view.and_then(|v| v.items.get(idx)).and_then(|id| model.files.get(id)) else {
                            continue;
                        };
                        self.visible.push(f.path.clone());
                        if (first..last).contains(&ri) {
                            self.on_screen.push(f.path.clone());
                        }
                        let need = env.thumbs.peek(&f.path).is_none_or(|t| t.wants_bigger(thumb_px))
                            && env.thumbs.failure(&f.path).is_none();
                        if need {
                            let p = if (first..last).contains(&ri) {
                                prio::THUMB_VISIBLE
                            } else {
                                prio::THUMB_PREFETCH
                            };
                            env.loader.request(
                                JobKey {
                                    path: f.path.clone(),
                                    kind: JobKind::Thumb { size: thumb_px },
                                },
                                p,
                            );
                        }
                    }
                }
            }
            let rubber_rect = self
                .rubber
                .as_ref()
                .zip(pointer)
                .map(|((start, _), p)| Rect::from_two_pos(*start, p));
            let light_bg = crate::style::is_light(crate::style::gallery_bg(&ctx, env.settings));
            for row in layout.rows.iter().take(last).skip(first) {
                match row.kind {
                    RowKind::Header(gi) => {
                        if let Some(g) = view.and_then(|v| v.groups.get(gi)) {
                            let r = Rect::from_min_size(
                                origin + vec2(layout.spacing, row.y),
                                vec2(width - 2.0 * layout.spacing, HEADER_H),
                            );
                            painter.text(
                                r.left_center() + vec2(2.0, 2.0),
                                Align2::LEFT_CENTER,
                                format!("{}   {}", g.title, g.len),
                                FontId::proportional(15.0),
                                if light_bg {
                                    Color32::from_gray(40)
                                } else {
                                    Color32::from_gray(200)
                                },
                            );
                            painter.line_segment(
                                [r.left_bottom() - vec2(0.0, 3.0), r.right_bottom() - vec2(0.0, 3.0)],
                                Stroke::new(
                                    1.0,
                                    if light_bg {
                                        Color32::from_gray(205)
                                    } else {
                                        Color32::from_gray(55)
                                    },
                                ),
                            );
                        }
                    }
                    RowKind::Cells { start, end } => {
                        for idx in start..end {
                            let Some(id) = view.and_then(|v| v.items.get(idx)).copied() else {
                                continue;
                            };
                            let Some(f) = model.files.get(&id) else { continue };
                            let rect = Self::cell_rect(layout, origin, idx);
                            let in_rubber = rubber_rect.is_some_and(|r| r.intersects(rect));
                            let selected = self.selection.contains(&id) || in_rubber;
                            let hovered = pointer.is_some_and(|p| rect.contains(p)) && self.rubber.is_none();
                            let hover_t = if crate::style::effects() {
                                ctx.animate_bool_with_time(ui.id().with(("hover", id)), hovered, 0.12)
                            } else if hovered {
                                1.0
                            } else {
                                0.0
                            };
                            if let Some(r) = draw_cell(&painter, env, f, rect, selected, hover_t, light_bg) {
                                self.cell_rects.insert(id, r);
                            }
                            // Tick to select without modifier keys: on hover, or on every
                            // picture once something is selected.
                            let tick = if selected || !self.selection.is_empty() {
                                1.0
                            } else {
                                hover_t
                            };
                            if tick > 0.0 {
                                let over = pointer.is_some_and(|p| check_rect(rect).contains(p));
                                draw_check(&painter, check_rect(rect), selected, over, tick);
                            }
                        }
                    }
                }
            }
            if let Some(r) = rubber_rect {
                painter.rect(
                    r,
                    0.0,
                    Color32::from_rgba_unmultiplied(80, 140, 255, 40),
                    Stroke::new(1.0, Color32::from_rgb(90, 150, 255)),
                    StrokeKind::Inside,
                );
            }

            // ---- interaction ----
            let mods = ctx.input(|i| i.modifiers);
            if resp.drag_started_by(egui::PointerButton::Primary)
                && let Some(p) = resp.interact_pointer_pos()
            {
                // The press position, not where the drag threshold was crossed.
                let start = ctx.input(|i| i.pointer.press_origin()).unwrap_or(p);
                match self.hit(origin, start) {
                    // Dragging a picture: carry the selection (or just it) to the compare basket.
                    Some(idx) => {
                        let id = self.items()[idx];
                        if !self.selection.contains(&id) {
                            self.selection = HashSet::from([id]);
                            self.anchor = Some(idx);
                        }
                        let paths: Vec<PathBuf> = self
                            .selected_in_order()
                            .iter()
                            .filter_map(|id| env.library.files.get(id).map(|f| f.path.clone()))
                            .collect();
                        egui::DragAndDrop::set_payload(&ctx, crate::basket::DraggedFiles(paths));
                    }
                    None => {
                        let base = if mods.command || mods.shift {
                            self.selection.clone()
                        } else {
                            HashSet::new()
                        };
                        self.rubber = Some((start, base));
                    }
                }
            }
            if let Some(files) = egui::DragAndDrop::payload::<crate::basket::DraggedFiles>(&ctx)
                && let Some(p) = pointer
            {
                let text = match files.0.len() {
                    1 => platform::display_name(&files.0[0]),
                    n => format!("{n} файла(ов)"),
                };
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("dnd_ghost")));
                let galley = painter.layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE);
                let r = Rect::from_min_size(p + vec2(14.0, 10.0), galley.size() + vec2(12.0, 8.0));
                painter.rect_filled(r, 4.0, Color32::from_rgba_unmultiplied(40, 80, 160, 230));
                painter.galley(r.min + vec2(6.0, 4.0), galley, Color32::WHITE);
            }
            if resp.drag_stopped()
                && let (Some((start, base)), Some(end)) = (self.rubber.take(), pointer.or(resp.interact_pointer_pos()))
            {
                let r = Rect::from_two_pos(start, end);
                let mut sel = base;
                if let Some(view) = &self.view {
                    for (idx, id) in view.items.iter().enumerate() {
                        if Self::cell_rect(layout, origin, idx).intersects(r) {
                            sel.insert(*id);
                        }
                    }
                }
                self.selection = sel;
            }
            // Middle button: click to start auto-scroll (any click stops it), or hold and drag.
            let middle_down = ctx.input(|i| i.pointer.button_down(egui::PointerButton::Middle));
            let any_press = ctx.input(|i| i.pointer.any_pressed());
            match self.autoscroll {
                None => {
                    if ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle))
                        && let Some(p) = pointer.filter(|p| viewport.translate(origin.to_vec2()).contains(*p))
                    {
                        self.autoscroll = Some((p, true));
                    }
                }
                Some((anchor, held)) => {
                    let moved = pointer.is_some_and(|p| (p - anchor).length() > 12.0);
                    if held && !middle_down {
                        // Released without moving: keep scrolling until the next click.
                        self.autoscroll = if moved { None } else { Some((anchor, false)) };
                    } else if !held && any_press {
                        self.autoscroll = None;
                    }
                }
            }
            if let (Some((anchor, _)), Some(p)) = (self.autoscroll, pointer) {
                let d = p.y - anchor.y;
                let dead = 10.0;
                let speed = (d.abs() - dead).max(0.0).powf(1.3) * 4.0 * d.signum();
                let dt = ctx.input(|i| i.stable_dt).min(0.05);
                if speed != 0.0 {
                    ui.scroll_with_delta(vec2(0.0, -speed * dt));
                }
                ctx.set_cursor_icon(egui::CursorIcon::AllScroll);
                let painter =
                    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("autoscroll")));
                painter.circle(
                    anchor,
                    14.0,
                    Color32::from_black_alpha(160),
                    Stroke::new(1.5, Color32::WHITE),
                );
                painter.text(
                    anchor,
                    Align2::CENTER_CENTER,
                    "⏶\n⏷",
                    FontId::proportional(9.0),
                    Color32::WHITE,
                );
                ctx.request_repaint();
            }
            if self.rubber.is_some() {
                // Auto-scroll while dragging near the edges.
                if let Some(p) = pointer {
                    let vr = viewport.translate(origin.to_vec2());
                    let dy = if p.y < vr.top() + 30.0 {
                        -12.0
                    } else if p.y > vr.bottom() - 30.0 {
                        12.0
                    } else {
                        0.0
                    };
                    if dy != 0.0 {
                        ui.scroll_with_delta(vec2(0.0, -dy));
                        ctx.request_repaint();
                    }
                }
            }
            if resp.clicked() || resp.secondary_clicked() {
                let p = resp.interact_pointer_pos();
                match p.and_then(|p| self.hit(origin, p)) {
                    Some(idx) => {
                        let id = self.items()[idx];
                        let on_tick = p.is_some_and(|p| check_rect(Self::cell_rect(layout, origin, idx)).contains(p));
                        if resp.clicked() && on_tick && !mods.shift {
                            if !self.selection.remove(&id) {
                                self.selection.insert(id);
                            }
                            self.anchor = Some(idx);
                        } else if resp.secondary_clicked() {
                            if !self.selection.contains(&id) {
                                self.selection = HashSet::from([id]);
                                self.anchor = Some(idx);
                            }
                            context_target = Some(idx);
                        } else if mods.shift {
                            let a = self.anchor.unwrap_or(idx);
                            let (lo, hi) = (a.min(idx), a.max(idx));
                            if !mods.command {
                                self.selection.clear();
                            }
                            let range: Vec<FileId> = self.items()[lo..=hi].to_vec();
                            self.selection.extend(range);
                        } else if mods.command {
                            if !self.selection.remove(&id) {
                                self.selection.insert(id);
                            }
                            self.anchor = Some(idx);
                        } else {
                            self.selection = HashSet::from([id]);
                            self.anchor = Some(idx);
                        }
                    }
                    None => {
                        if !mods.command && !mods.shift && resp.clicked() {
                            self.selection.clear();
                        }
                    }
                }
            }
            if resp.double_clicked()
                && let Some(p) = resp.interact_pointer_pos()
                && let Some(idx) = self.hit(origin, p)
                && !check_rect(Self::cell_rect(layout, origin, idx)).contains(p)
            {
                open = Some(idx);
            }
            if let Some(idx) = context_target.or(self.anchor) {
                // The lists are built only while the menu is open.
                resp.context_menu(|ui| {
                    let ids: Vec<FileId> = self.selected_in_order();
                    let paths: Vec<PathBuf> = ids
                        .iter()
                        .filter_map(|id| env.library.files.get(id).map(|f| f.path.clone()))
                        .collect();
                    self.context_menu(ui, env, events, idx, &ids, &paths)
                });
            }
            if let Some(f) = pointer
                .filter(|_| self.rubber.is_none())
                .and_then(|p| self.hit(origin, p))
                .and_then(|idx| self.items().get(idx))
                .and_then(|id| env.library.files.get(id))
            {
                resp.clone().on_hover_ui_at_pointer(|ui| {
                    ui.label(RichText::new(&f.name).strong());
                    ui.label(format!("{} × {} · {}", f.width, f.height, human_size(f.size)));
                    ui.label(format_timestamp(file_date(f)));
                });
            }
        });
        self.scroll_y = out.state.offset.y;
        // The new folder may need a frame or two before it is tall enough to scroll there.
        if let Some((y, tries)) = self.restore_scroll {
            self.restore_scroll = ((self.scroll_y - y).abs() > 1.0 && tries > 1).then_some((y, tries - 1));
            if self.restore_scroll.is_some() {
                ui.ctx().request_repaint();
            }
        }
        if let Some(idx) = open {
            events.push(GalleryEvent::Open {
                ids: self.items().to_vec(),
                index: idx,
            });
        }
        if self.items().is_empty() {
            let msg = if env.library.files.is_empty() {
                if env.settings.library.folders.is_empty() {
                    "Добавьте папки с изображениями: кнопка «➕» слева или мастер первого запуска."
                } else if env.library.scanning.is_some() {
                    "Идёт индексация…"
                } else {
                    "В отслеживаемых папках нет изображений."
                }
            } else {
                "Ничего не найдено."
            };
            ui.painter().text(
                grid_rect.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(16.0),
                Color32::GRAY,
            );
        }
    }

    fn selected_in_order(&self) -> Vec<FileId> {
        self.items()
            .iter()
            .copied()
            .filter(|id| self.selection.contains(id))
            .collect()
    }

    fn context_menu(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut Env<'_>,
        events: &mut Vec<GalleryEvent>,
        idx: usize,
        ids: &[FileId],
        paths: &[PathBuf],
    ) {
        let single = ids.len() == 1;
        if ui.button("Открыть").clicked() {
            events.push(GalleryEvent::Open {
                ids: self.items().to_vec(),
                index: idx,
            });
            ui.close();
        }
        let label = if ids.len() >= 2 {
            format!("Сравнить ({})", ids.len().min(crate::compare::MAX_ITEMS))
        } else {
            "Добавить к сравнению".to_string()
        };
        if ui.button(label).clicked() {
            events.push(GalleryEvent::Compare(paths.to_vec()));
            ui.close();
        }
        if ui
            .add_enabled(single, egui::Button::new(format!("{} Редактировать", icons::EDIT)))
            .clicked()
            && let Some(p) = paths.first()
        {
            events.push(GalleryEvent::Edit(p.clone()));
            ui.close();
        }
        if ui.button(format!("{} Теги…", icons::TAG)).clicked() {
            events.push(GalleryEvent::EditTags(ids.to_vec()));
            ui.close();
        }
        ui.menu_button(format!("{} Рейтинг", icons::STAR), |ui| {
            for r in 0..=5u8 {
                let label = if r == 0 {
                    "Без рейтинга".to_string()
                } else {
                    icons::STAR.repeat(r as usize)
                };
                if ui.button(label).clicked() {
                    events.push(GalleryEvent::Rate(ids.to_vec(), r));
                    ui.close();
                }
            }
        });
        let all_fav = ids
            .iter()
            .all(|id| env.library.files.get(id).is_some_and(|f| f.favorite));
        let fav_label = if all_fav {
            "Убрать из избранного"
        } else {
            "В избранное"
        };
        if ui.button(format!("{} {fav_label}", icons::HEART)).clicked() {
            events.push(GalleryEvent::Favorite(ids.to_vec(), !all_fav));
            ui.close();
        }
        ui.separator();
        if ui.button("Повернуть по часовой").clicked() {
            events.push(GalleryEvent::Rotate(ids.to_vec(), true));
            ui.close();
        }
        if ui.button("Повернуть против часовой").clicked() {
            events.push(GalleryEvent::Rotate(ids.to_vec(), false));
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(single, egui::Button::new("Копировать изображение"))
            .clicked()
            && let Some(p) = paths.first()
        {
            env.copy_image(p.clone());
            ui.close();
        }
        if ui.button("Копировать путь").clicked() {
            let text = paths
                .iter()
                .map(|p| platform::display_path(p))
                .collect::<Vec<_>>()
                .join("\n");
            env.copy_text(text);
            ui.close();
        }
        if ui.add_enabled(single, egui::Button::new("Показать в папке")).clicked()
            && let Some(p) = paths.first()
        {
            if let Err(e) = platform::reveal_in_file_manager(p) {
                env.toast(format!("Не удалось открыть файловый менеджер: {e}"));
            }
            ui.close();
        }
        ui.separator();
        if ui.add_enabled(single, egui::Button::new("Переименовать…")).clicked()
            && let (Some(id), Some(p)) = (ids.first(), paths.first())
        {
            self.rename = Some((*id, RenameDialog::new(p.clone())));
            ui.close();
        }
        if ui.button("Переместить в папку…").clicked() {
            events.push(GalleryEvent::MoveTo(paths.to_vec()));
            ui.close();
        }
        let label = if single {
            "Удалить в корзину".to_string()
        } else {
            format!("Удалить в корзину ({})", ids.len())
        };
        if ui.button(label).clicked() {
            events.push(GalleryEvent::Trash(paths.to_vec()));
            ui.close();
        }
    }

    /// Buttons for the selected pictures in the status bar. The selection is turned into
    /// lists only when a button is pressed (it can hold every picture of the library).
    fn selection_actions(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
        enum Act {
            Compare,
            Basket,
            Tags,
            Rate(u8),
            Move,
            Trash,
        }
        let n = self.selection.len();
        let small = |text: String| egui::Button::new(text).small();
        let mut act = None;
        ui.separator();
        let max = crate::compare::MAX_ITEMS;
        if ui
            .add_enabled((2..=max).contains(&n), small(format!("{} Сравнить", icons::COMPARE)))
            .on_hover_text(format!("Открыть сравнение (2–{max} фото)"))
            .on_disabled_hover_text(format!("Сравнивать можно от 2 до {max} фото"))
            .clicked()
        {
            act = Some(Act::Compare);
        }
        if ui
            .add(small(format!("{} К сравнению", icons::PLUS)))
            .on_hover_text("Добавить в корзину сравнения")
            .clicked()
        {
            act = Some(Act::Basket);
        }
        if ui.add(small(format!("{} Теги", icons::TAG))).clicked() {
            act = Some(Act::Tags);
        }
        egui::containers::menu::MenuButton::from_button(small(icons::STAR.to_string())).ui(ui, |ui| {
            for r in 0..=5u8 {
                let label = if r == 0 {
                    "Без рейтинга".to_string()
                } else {
                    icons::STAR.repeat(r as usize)
                };
                if ui.button(label).clicked() {
                    act = Some(Act::Rate(r));
                }
            }
        });
        if ui.add(small(format!("{} Переместить…", icons::FOLDER))).clicked() {
            act = Some(Act::Move);
        }
        if ui.add(small(format!("{} Удалить", icons::TRASH))).clicked() {
            act = Some(Act::Trash);
        }
        if ui
            .add(small(format!("{} Снять выделение", icons::CLOSE)))
            .on_hover_text("Esc")
            .clicked()
        {
            self.selection.clear();
        }
        let Some(act) = act else { return };
        let ids = self.selected_in_order();
        let paths = || -> Vec<PathBuf> {
            ids.iter()
                .filter_map(|id| env.library.files.get(id).map(|f| f.path.clone()))
                .collect()
        };
        events.push(match act {
            Act::Compare => GalleryEvent::Compare(paths()),
            Act::Basket => GalleryEvent::AddToBasket(paths()),
            Act::Move => GalleryEvent::MoveTo(paths()),
            Act::Trash => GalleryEvent::Trash(paths()),
            Act::Tags => GalleryEvent::EditTags(ids),
            Act::Rate(r) => GalleryEvent::Rate(ids, r),
        });
    }

    fn keyboard(&mut self, ctx: &egui::Context, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
        if self.rename.is_some() || self.tag_rename.is_some() || env.modal {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        if !typing && !self.selection.is_empty() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.selection.clear();
        }
        let mut nav: Option<i64> = None;
        if !typing {
            ctx.input(|i| {
                let cols = self.layout.as_ref().map_or(1, |l| l.cols) as i64;
                if i.key_pressed(egui::Key::ArrowRight) {
                    nav = Some(1);
                } else if i.key_pressed(egui::Key::ArrowLeft) {
                    nav = Some(-1);
                } else if i.key_pressed(egui::Key::ArrowDown) {
                    nav = Some(cols);
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    nav = Some(-cols);
                }
            });
        }
        if let Some(d) = nav
            && !self.items().is_empty()
        {
            let cur = self.anchor.unwrap_or(0) as i64;
            let next = (cur + d).clamp(0, self.items().len() as i64 - 1) as usize;
            let id = self.items()[next];
            self.selection = HashSet::from([id]);
            self.anchor = Some(next);
            self.scroll_to = Some(id);
        }
        let triggers = input::collect_keys(ctx);
        for (action, _) in input::actions_for(&triggers, env.bindings) {
            let ids = self.selected_in_order();
            let paths: Vec<PathBuf> = ids
                .iter()
                .filter_map(|id| env.library.files.get(id).map(|f| f.path.clone()))
                .collect();
            match action {
                Action::OpenSelected => {
                    if let Some(first) = ids.first()
                        && let Some(index) = self.items().iter().position(|i| i == first)
                    {
                        events.push(GalleryEvent::Open {
                            ids: self.items().to_vec(),
                            index,
                        });
                    }
                }
                Action::SelectAll => self.selection = self.items().iter().copied().collect(),
                Action::Delete if !paths.is_empty() => events.push(GalleryEvent::Trash(paths)),
                Action::Rename => {
                    if let (Some(id), Some(p)) = (ids.first(), paths.first()) {
                        self.rename = Some((*id, RenameDialog::new(p.clone())));
                    }
                }
                Action::Find => self.focus_search = true,
                Action::NavBack => {
                    if let Some(prev) = self.nav_back.pop() {
                        let old = self.switch_to(prev);
                        self.nav_forward.push(NavEntry::Source(old));
                    }
                }
                Action::NavForward => match self.nav_forward.pop() {
                    Some(NavEntry::Source(next)) => {
                        let old = self.switch_to(next);
                        self.nav_back.push(old);
                    }
                    Some(NavEntry::Viewer { ids, id }) => {
                        if let Some(index) = ids.iter().position(|i| *i == id) {
                            events.push(GalleryEvent::Open { ids, index });
                        }
                    }
                    None => {}
                },
                Action::Settings => events.push(GalleryEvent::OpenSettings),
                Action::CompareSelected if !paths.is_empty() => events.push(GalleryEvent::Compare(paths)),
                Action::EditTags if !ids.is_empty() => events.push(GalleryEvent::EditTags(ids)),
                Action::ToggleFavorite if !ids.is_empty() => {
                    let all = ids
                        .iter()
                        .all(|id| env.library.files.get(id).is_some_and(|f| f.favorite));
                    events.push(GalleryEvent::Favorite(ids, !all));
                }
                Action::Rescan => events.push(GalleryEvent::Rescan),
                Action::RotateCw if !ids.is_empty() => events.push(GalleryEvent::Rotate(ids, true)),
                Action::RotateCcw if !ids.is_empty() => events.push(GalleryEvent::Rotate(ids, false)),
                Action::CopyPath if !paths.is_empty() => {
                    let text = paths
                        .iter()
                        .map(|p| platform::display_path(p))
                        .collect::<Vec<_>>()
                        .join("\n");
                    env.copy_text(text);
                }
                Action::CopyImage => {
                    if let Some(p) = paths.first() {
                        env.copy_image(p.clone());
                    }
                }
                Action::ShowInFolder => {
                    if let Some(p) = paths.first() {
                        let _ = platform::reveal_in_file_manager(p);
                    }
                }
                Action::ThumbsBigger => {
                    let g = &mut env.settings.gallery;
                    g.thumb_size = (g.thumb_size * 1.1).min(400.0);
                }
                Action::ThumbsSmaller => {
                    let g = &mut env.settings.gallery;
                    g.thumb_size = (g.thumb_size / 1.1).max(64.0);
                }
                other if !ids.is_empty() => {
                    if let Some(r) = other.rating() {
                        events.push(GalleryEvent::Rate(ids, r));
                    } else if let Some(slot) = other.quick_tag() {
                        events.push(GalleryEvent::QuickTag(ids, slot));
                    }
                }
                _ => {}
            }
        }
    }
}

fn sort_label(s: SortKey) -> &'static str {
    match s {
        SortKey::Name => "По имени",
        SortKey::Modified => "По дате изменения",
        SortKey::Taken => "По дате съёмки",
        SortKey::Size => "По размеру",
    }
}

fn group_label(g: Grouping) -> &'static str {
    match g {
        Grouping::Folder => "По папкам",
        Grouping::Date => "По месяцам",
        Grouping::None => "Без группировки",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_filter_logic() {
        let tags = [1, 2];
        assert!(tag_filter_matches(&tags, &[], false));
        assert!(tag_filter_matches(&tags, &[(1, true), (2, true)], false));
        assert!(!tag_filter_matches(&tags, &[(1, true), (3, true)], false));
        assert!(tag_filter_matches(&tags, &[(1, true), (3, true)], true));
        assert!(!tag_filter_matches(&tags, &[(2, false)], false));
        assert!(tag_filter_matches(&tags, &[(3, false)], true));
        assert!(!tag_filter_matches(&tags, &[(1, true), (2, false)], true));
    }
}
