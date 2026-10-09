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
use glance_core::natsort::natural_cmp;
use glance_core::platform;
use glance_core::settings::{Grouping, SortKey, WatchedFolder};
use glance_imaging::exif_info::{civil_from_days, format_timestamp};
use glance_imaging::formats::FileKind;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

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

#[derive(Clone, PartialEq, Eq)]
struct ViewKey {
    revision: u64,
    source: Source,
    search: String,
    kind: Option<FileKind>,
    min_rating: u8,
    favorites: bool,
    /// (tag, include) pairs, sorted.
    tags: Vec<(TagId, bool)>,
    tags_any: bool,
    sort: SortKey,
    desc: bool,
    grouping: Grouping,
}

struct Group {
    title: String,
    start: usize,
    len: usize,
}

struct ViewCache {
    key: ViewKey,
    items: Vec<FileId>,
    groups: Vec<Group>,
}

#[derive(Clone, Copy)]
enum RowKind {
    Header(usize),
    Cells { start: usize, end: usize },
}

#[derive(Clone, Copy)]
struct Row {
    y: f32,
    h: f32,
    kind: RowKind,
}

struct Layout {
    key: (u64, u32, u32, u32, u32),
    rows: Vec<Row>,
    total_h: f32,
    cols: usize,
    cell: Vec2,
    spacing: f32,
    /// y of each item's row and its column, for hit tests and scrolling.
    item_pos: Vec<(f32, usize)>,
}

const HEADER_H: f32 = 30.0;
const CAPTION_LINE: f32 = 16.0;
const MONTHS: [&str; 12] = [
    "Январь",
    "Февраль",
    "Март",
    "Апрель",
    "Май",
    "Июнь",
    "Июль",
    "Август",
    "Сентябрь",
    "Октябрь",
    "Ноябрь",
    "Декабрь",
];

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

fn file_date(f: &FileRec) -> i64 {
    f.taken.unwrap_or(f.mtime)
}

fn month_title(ts: i64) -> String {
    let (y, m, _) = civil_from_days(ts.div_euclid(86_400));
    format!("{} {y}", MONTHS[(m as usize).saturating_sub(1).min(11)])
}

fn month_key(ts: i64) -> (i64, u32) {
    let (y, m, _) = civil_from_days(ts.div_euclid(86_400));
    (y, m)
}

impl Gallery {
    /// The current list in display order.
    pub fn items(&self) -> &[FileId] {
        self.view.as_ref().map(|v| v.items.as_slice()).unwrap_or(&[])
    }

    fn view_key(&self, env: &Env<'_>) -> ViewKey {
        let g = &env.settings.gallery;
        ViewKey {
            revision: env.library.revision,
            source: self.source,
            search: self.search.trim().to_lowercase(),
            kind: self.kind_filter,
            min_rating: self.min_rating,
            favorites: self.favorites_only,
            tags: {
                let mut v: Vec<(TagId, bool)> = self.tag_filter.iter().map(|(k, v)| (*k, *v)).collect();
                v.sort();
                v
            },
            tags_any: self.tags_any,
            sort: g.sort,
            desc: g.sort_descending,
            grouping: g.grouping,
        }
    }

    fn rebuild_view(&mut self, model: &LibraryModel, key: ViewKey) {
        let started = std::time::Instant::now();
        let mut ids: Vec<FileId> = match key.source {
            Source::All => model.files.keys().copied().collect(),
            Source::Folder(id) => model
                .subtree(id)
                .iter()
                .flat_map(|f| model.by_folder.get(f).cloned().unwrap_or_default())
                .collect(),
        };
        ids.retain(|id| {
            let Some(f) = model.files.get(id) else { return false };
            (key.search.is_empty() || f.name.to_lowercase().contains(&key.search))
                && key.kind.is_none_or(|k| f.kind == k)
                && f.rating >= key.min_rating
                && (!key.favorites || f.favorite)
                && tag_filter_matches(&f.tags, &key.tags, key.tags_any)
        });
        let cmp_files = |a: &FileRec, b: &FileRec| {
            let ord = match key.sort {
                SortKey::Name => natural_cmp(&a.name, &b.name),
                SortKey::Modified => a.mtime.cmp(&b.mtime),
                SortKey::Taken => file_date(a).cmp(&file_date(b)),
                SortKey::Size => a.size.cmp(&b.size),
            };
            let ord = ord.then_with(|| natural_cmp(&a.name, &b.name)).then(a.id.cmp(&b.id));
            if key.desc { ord.reverse() } else { ord }
        };
        let get = |id: &FileId| &model.files[id];
        let mut groups = Vec::new();
        match key.grouping {
            Grouping::None => {
                ids.sort_by(|a, b| cmp_files(get(a), get(b)));
                groups.push(Group {
                    title: String::new(),
                    start: 0,
                    len: ids.len(),
                });
            }
            Grouping::Folder => {
                // Rank folders once; comparing paths inside the sort would be far too slow.
                let mut folders: Vec<(String, FolderId)> = model
                    .folders
                    .values()
                    .map(|d| (platform::display_path(&d.path), d.id))
                    .collect();
                folders.sort_by(|a, b| natural_cmp(&a.0, &b.0).then(a.1.cmp(&b.1)));
                let rank: std::collections::HashMap<FolderId, usize> =
                    folders.iter().enumerate().map(|(i, (_, id))| (*id, i)).collect();
                let rank_of = |f: &FileRec| rank.get(&f.folder).copied().unwrap_or(usize::MAX);
                ids.sort_by(|a, b| {
                    let (fa, fb) = (get(a), get(b));
                    rank_of(fa).cmp(&rank_of(fb)).then_with(|| cmp_files(fa, fb))
                });
                let mut start = 0;
                while start < ids.len() {
                    let folder = get(&ids[start]).folder;
                    let end = ids[start..]
                        .iter()
                        .position(|id| get(id).folder != folder)
                        .map_or(ids.len(), |p| start + p);
                    groups.push(Group {
                        title: model
                            .folders
                            .get(&folder)
                            .map(|d| platform::display_path(&d.path))
                            .unwrap_or_default(),
                        start,
                        len: end - start,
                    });
                    start = end;
                }
            }
            Grouping::Date => {
                ids.sort_by(|a, b| {
                    let (fa, fb) = (get(a), get(b));
                    let ord = month_key(file_date(fa)).cmp(&month_key(file_date(fb)));
                    let ord = if key.desc { ord.reverse() } else { ord };
                    ord.then_with(|| cmp_files(fa, fb))
                });
                let mut start = 0;
                while start < ids.len() {
                    let m = month_key(file_date(get(&ids[start])));
                    let end = ids[start..]
                        .iter()
                        .position(|id| month_key(file_date(get(id))) != m)
                        .map_or(ids.len(), |p| start + p);
                    groups.push(Group {
                        title: month_title(file_date(get(&ids[start]))),
                        start,
                        len: end - start,
                    });
                    start = end;
                }
            }
        }
        self.selection.retain(|id| model.files.contains_key(id));
        tracing::debug!(
            "gallery view: {} items in {:.1} ms",
            ids.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.view = Some(ViewCache {
            key,
            items: ids,
            groups,
        });
        self.layout = None;
    }

    fn caption_lines(env: &Env<'_>) -> u32 {
        let g = &env.settings.gallery;
        [g.show_name, g.show_size, g.show_date, g.show_tags]
            .iter()
            .filter(|b| **b)
            .count() as u32
    }

    fn ensure_layout(&mut self, width: f32, env: &Env<'_>) {
        let g = &env.settings.gallery;
        let lines = Self::caption_lines(env);
        let Some(view) = &self.view else { return };
        let key = (
            env.library.revision ^ (view.items.len() as u64).rotate_left(32),
            width.to_bits(),
            g.thumb_size.to_bits(),
            g.spacing.to_bits() ^ lines,
            view.groups.len() as u32,
        );
        if self.layout.as_ref().is_some_and(|l| l.key == key) {
            return;
        }
        let spacing = g.spacing;
        let cell = vec2(
            g.thumb_size,
            g.thumb_size + lines as f32 * CAPTION_LINE + if lines > 0 { 4.0 } else { 0.0 },
        );
        let cols = (((width - spacing) / (cell.x + spacing)).floor() as usize).max(1);
        let mut rows = Vec::new();
        let mut item_pos = vec![(0.0, 0); view.items.len()];
        let mut y = spacing;
        let show_headers = !(view.groups.len() == 1 && view.groups[0].title.is_empty());
        for (gi, grp) in view.groups.iter().enumerate() {
            if show_headers {
                rows.push(Row {
                    y,
                    h: HEADER_H,
                    kind: RowKind::Header(gi),
                });
                y += HEADER_H;
            }
            let mut i = grp.start;
            while i < grp.start + grp.len {
                let end = (i + cols).min(grp.start + grp.len);
                rows.push(Row {
                    y,
                    h: cell.y,
                    kind: RowKind::Cells { start: i, end },
                });
                for (c, pos) in item_pos.iter_mut().enumerate().take(end).skip(i) {
                    *pos = (y, c - i);
                }
                y += cell.y + spacing;
                i = end;
            }
        }
        self.layout = Some(Layout {
            key,
            rows,
            total_h: y + spacing,
            cols,
            cell,
            spacing,
            item_pos,
        });
    }

    fn cell_rect(l: &Layout, origin: Pos2, idx: usize) -> Rect {
        let (y, col) = l.item_pos[idx];
        Rect::from_min_size(
            origin + vec2(l.spacing + col as f32 * (l.cell.x + l.spacing), y),
            l.cell,
        )
    }

    fn hit(&self, origin: Pos2, p: Pos2) -> Option<usize> {
        let l = self.layout.as_ref()?;
        let local = p - origin;
        let ri = l.rows.partition_point(|r| r.y + r.h < local.y);
        let row = l.rows.get(ri)?;
        if local.y < row.y {
            return None;
        }
        if let RowKind::Cells { start, end } = row.kind {
            let x = local.x - l.spacing;
            if x < 0.0 {
                return None;
            }
            let col = (x / (l.cell.x + l.spacing)) as usize;
            let in_cell = x - col as f32 * (l.cell.x + l.spacing) <= l.cell.x;
            let idx = start + col;
            if in_cell && idx < end {
                return Some(idx);
            }
        }
        None
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) -> Vec<GalleryEvent> {
        let mut events = Vec::new();
        let key = self.view_key(env);
        if self.view.as_ref().is_none_or(|v| v.key != key) {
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

        let bg = env.settings.gallery.background;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, Color32::from_rgb(bg[0], bg[1], bg[2]));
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

    fn roots_of<'s>(env: &'s Env<'_>) -> &'s [WatchedFolder] {
        &env.settings.library.folders
    }

    fn tree_panel(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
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

    fn tags_section(&mut self, ui: &mut egui::Ui, env: &Env<'_>, events: &mut Vec<GalleryEvent>) {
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

    fn folder_node(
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

    fn folder_menu(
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

    fn toolbar(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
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
                        ui.color_edit_button_srgb(&mut g.background);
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
                                Color32::from_gray(200),
                            );
                            painter.line_segment(
                                [r.left_bottom() - vec2(0.0, 3.0), r.right_bottom() - vec2(0.0, 3.0)],
                                Stroke::new(1.0, Color32::from_gray(55)),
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
                            let hover_t = ctx.animate_bool_with_time(ui.id().with(("hover", id)), hovered, 0.12);
                            if let Some(r) = draw_cell(&painter, env, f, rect, selected, hover_t) {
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
                let ids: Vec<FileId> = self.selected_in_order();
                let paths: Vec<PathBuf> = ids
                    .iter()
                    .filter_map(|id| env.library.files.get(id).map(|f| f.path.clone()))
                    .collect();
                resp.context_menu(|ui| self.context_menu(ui, env, events, idx, &ids, &paths));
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

    /// Buttons for the selected pictures in the status bar.
    fn selection_actions(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<GalleryEvent>) {
        let ids = self.selected_in_order();
        let paths: Vec<PathBuf> = ids
            .iter()
            .filter_map(|id| env.library.files.get(id).map(|f| f.path.clone()))
            .collect();
        let n = ids.len();
        ui.separator();
        if ui
            .add_enabled(
                (2..=crate::compare::MAX_ITEMS).contains(&n),
                egui::Button::new(format!("{} Сравнить", icons::COMPARE)).small(),
            )
            .on_hover_text(format!("Открыть сравнение (2–{} фото)", crate::compare::MAX_ITEMS))
            .on_disabled_hover_text(format!("Сравнивать можно от 2 до {} фото", crate::compare::MAX_ITEMS))
            .clicked()
        {
            events.push(GalleryEvent::Compare(paths.clone()));
        }
        if ui
            .add(egui::Button::new(format!("{} К сравнению", icons::PLUS)).small())
            .on_hover_text("Добавить в корзину сравнения")
            .clicked()
        {
            events.push(GalleryEvent::AddToBasket(paths.clone()));
        }
        if ui
            .add(egui::Button::new(format!("{} Теги", icons::TAG)).small())
            .clicked()
        {
            events.push(GalleryEvent::EditTags(ids.clone()));
        }
        egui::containers::menu::MenuButton::from_button(egui::Button::new(icons::STAR).small()).ui(ui, |ui| {
            for r in 0..=5u8 {
                let label = if r == 0 {
                    "Без рейтинга".to_string()
                } else {
                    icons::STAR.repeat(r as usize)
                };
                if ui.button(label).clicked() {
                    events.push(GalleryEvent::Rate(ids.clone(), r));
                }
            }
        });
        if ui
            .add(egui::Button::new(format!("{} Переместить…", icons::FOLDER)).small())
            .clicked()
        {
            events.push(GalleryEvent::MoveTo(paths.clone()));
        }
        if ui
            .add(egui::Button::new(format!("{} Удалить", icons::TRASH)).small())
            .clicked()
        {
            events.push(GalleryEvent::Trash(paths));
        }
        if ui
            .add(egui::Button::new(format!("{} Снять выделение", icons::CLOSE)).small())
            .on_hover_text("Esc")
            .clicked()
        {
            self.selection.clear();
        }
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

fn root_menu(r: &egui::Response, root: &WatchedFolder, events: &mut Vec<GalleryEvent>) {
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

/// Lays out one line of text, cut with an ellipsis to `width`.
fn elided(painter: &egui::Painter, text: &str, width: f32, color: Color32, size: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// Draws one cell; returns the screen rectangle of the picture, if it has one.
/// The selection tick in the top-left corner of a cell.
fn check_rect(cell: Rect) -> Rect {
    Rect::from_min_size(cell.min + vec2(6.0, 6.0), vec2(22.0, 22.0))
}

fn draw_check(painter: &egui::Painter, r: Rect, selected: bool, hovered: bool, opacity: f32) {
    let a = |v: u8| (v as f32 * opacity) as u8;
    let c = r.center();
    if selected {
        painter.circle_filled(c, 10.0, Color32::from_rgba_unmultiplied(60, 130, 240, a(255)));
    } else {
        let fill = if hovered { 120 } else { 70 };
        painter.circle_filled(c, 10.0, Color32::from_black_alpha(a(fill)));
        painter.circle_stroke(c, 10.0, Stroke::new(1.5, Color32::from_white_alpha(a(220))));
    }
    if selected || hovered {
        let stroke = Stroke::new(2.0, Color32::from_white_alpha(a(if selected { 255 } else { 150 })));
        painter.line_segment([c + vec2(-4.5, 0.0), c + vec2(-1.5, 3.5)], stroke);
        painter.line_segment([c + vec2(-1.5, 3.5), c + vec2(5.0, -3.5)], stroke);
    }
}

fn draw_cell(
    painter: &egui::Painter,
    env: &mut Env<'_>,
    f: &FileRec,
    rect: Rect,
    selected: bool,
    hover: f32,
) -> Option<Rect> {
    let mut picture = None;
    let g = &env.settings.gallery;
    let img_rect = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width()));
    if selected {
        painter.rect_filled(
            rect.expand(2.0),
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(60, 120, 230, 90),
        );
    } else if hover > 0.0 {
        painter.rect_filled(
            rect.expand(2.0),
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(255, 255, 255, (22.0 * hover) as u8),
        );
    }
    let quarters = f.rotation % 4;
    if let Some(t) = env.thumbs.get(&f.path) {
        let tex_size = t.tex.size_vec2();
        let rotated = if quarters % 2 == 1 {
            vec2(tex_size.y, tex_size.x)
        } else {
            tex_size
        };
        let (dest, uv) = if g.square_thumbs {
            // Fill the square, cropping the centre of the texture.
            let side = tex_size.x.min(tex_size.y);
            let uv = Rect::from_center_size(
                pos2(0.5, 0.5),
                vec2(side / tex_size.x.max(1.0), side / tex_size.y.max(1.0)),
            );
            (img_rect.shrink(2.0), uv)
        } else {
            // Bottom-aligned, so landscape pictures sit right above their captions.
            let scale = (img_rect.width() - 4.0) / rotated.x.max(rotated.y).max(1.0);
            let size = rotated * scale;
            let min = pos2(img_rect.center().x - size.x / 2.0, img_rect.bottom() - 2.0 - size.y);
            (
                Rect::from_min_size(min, size),
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            )
        };
        let fade = t.fade();
        if fade < 1.0 {
            painter.ctx().request_repaint();
        }
        paint_quad_uv(
            painter,
            t.tex.id(),
            dest,
            uv,
            quarters,
            Color32::from_white_alpha((fade * 255.0) as u8),
        );
        picture = Some(dest);
    } else if let Some(reason) = env.thumbs.failure(&f.path) {
        painter.rect_filled(img_rect.shrink(6.0), 4.0, Color32::from_rgb(45, 32, 32));
        painter.text(
            img_rect.center() - vec2(0.0, 8.0),
            Align2::CENTER_CENTER,
            icons::WARNING,
            FontId::proportional(22.0),
            Color32::from_rgb(220, 140, 80),
        );
        let gal = elided(
            painter,
            reason,
            img_rect.width() - 16.0,
            Color32::from_rgb(220, 160, 140),
            11.0,
        );
        painter.galley(
            pos2(img_rect.center().x - gal.size().x / 2.0, img_rect.center().y + 12.0),
            gal,
            Color32::WHITE,
        );
    } else {
        painter.rect_filled(img_rect.shrink(6.0), 4.0, Color32::from_gray(36));
    }
    if f.favorite {
        painter.text(
            img_rect.right_top() + vec2(-8.0, 8.0),
            Align2::RIGHT_TOP,
            icons::HEART,
            FontId::proportional(14.0),
            Color32::from_rgb(240, 90, 110),
        );
    }
    if f.rating > 0 {
        painter.text(
            img_rect.left_bottom() + vec2(6.0, -6.0),
            Align2::LEFT_BOTTOM,
            icons::STAR.repeat(f.rating as usize),
            FontId::proportional(12.0),
            Color32::from_rgb(250, 200, 60),
        );
    }
    let mut y = img_rect.bottom() + 2.0;
    let w = rect.width();
    let mut line = |text: &str, color: Color32| {
        let gal = elided(painter, text, w, color, 12.0);
        painter.galley(pos2(rect.center().x - gal.size().x / 2.0, y), gal, color);
        y += CAPTION_LINE;
    };
    if g.show_name {
        line(&f.name, Color32::from_gray(210));
    }
    if g.show_size {
        line(
            &format!("{}×{} · {}", f.width, f.height, human_size(f.size)),
            Color32::GRAY,
        );
    }
    if g.show_date {
        let d = format_timestamp(file_date(f));
        line(d.split(' ').next().unwrap_or(&d), Color32::GRAY);
    }
    if g.show_tags {
        let names: Vec<&str> = f
            .tags
            .iter()
            .filter_map(|t| env.library.tag(*t).map(|t| t.name.as_str()))
            .collect();
        line(&names.join(", "), Color32::from_rgb(140, 180, 230));
    }
    picture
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
