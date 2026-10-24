//! The gallery's view model: filtering, sorting and grouping the library, and the grid
//! layout derived from it (rows, cell positions, hit tests).
use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ViewKey {
    pub(super) revision: u64,
    pub(super) source: Source,
    pub(super) search: String,
    pub(super) kind: Option<FileKind>,
    pub(super) min_rating: u8,
    pub(super) favorites: bool,
    /// (tag, include) pairs, sorted.
    pub(super) tags: Vec<(TagId, bool)>,
    pub(super) tags_any: bool,
    pub(super) sort: SortKey,
    pub(super) desc: bool,
    pub(super) grouping: Grouping,
}

pub(super) struct Group {
    pub(super) title: String,
    pub(super) start: usize,
    pub(super) len: usize,
}

pub(super) struct ViewCache {
    pub(super) key: ViewKey,
    pub(super) items: Vec<FileId>,
    pub(super) groups: Vec<Group>,
}

#[derive(Clone, Copy)]
pub(super) enum RowKind {
    Header(usize),
    Cells { start: usize, end: usize },
}

#[derive(Clone, Copy)]
pub(super) struct Row {
    pub(super) y: f32,
    pub(super) h: f32,
    pub(super) kind: RowKind,
}

pub(super) struct Layout {
    pub(super) key: (u64, u32, u32, u32, u32),
    pub(super) rows: Vec<Row>,
    pub(super) total_h: f32,
    pub(super) cols: usize,
    pub(super) cell: Vec2,
    pub(super) spacing: f32,
    /// y of each item's row and its column, for hit tests and scrolling.
    pub(super) item_pos: Vec<(f32, usize)>,
}

pub(super) const HEADER_H: f32 = 30.0;

pub(super) const CAPTION_LINE: f32 = 16.0;

pub(super) const MONTHS: [&str; 12] = [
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

pub(super) fn file_date(f: &FileRec) -> i64 {
    f.taken.unwrap_or(f.mtime)
}

pub(super) fn month_title(ts: i64) -> String {
    let (y, m, _) = civil_from_days(ts.div_euclid(86_400));
    format!("{} {y}", MONTHS[(m as usize).saturating_sub(1).min(11)])
}

pub(super) fn month_key(ts: i64) -> (i64, u32) {
    let (y, m, _) = civil_from_days(ts.div_euclid(86_400));
    (y, m)
}

impl Gallery {
    pub(super) fn view_key(&self, env: &Env<'_>) -> ViewKey {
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

    pub(super) fn rebuild_view(&mut self, model: &LibraryModel, key: ViewKey) {
        let started = std::time::Instant::now();
        let mut ids: Vec<FileId> = match key.source {
            Source::All => model.files.keys().copied().collect(),
            Source::Folder(id) => model
                .subtree(id)
                .iter()
                .filter_map(|f| model.by_folder.get(f))
                .flatten()
                .copied()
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

        // Everything the comparison needs is computed once per file: comparing natural
        // names or folder paths inside the sort would redo that work ~n·log n times.
        let folder_rank = match key.grouping {
            Grouping::Folder => {
                let mut folders: Vec<(Box<[u8]>, String, FolderId)> = model
                    .folders
                    .values()
                    .map(|d| {
                        let shown = platform::display_path(&d.path);
                        (natural_key(&shown), shown, d.id)
                    })
                    .collect();
                folders.sort_unstable();
                folders
                    .into_iter()
                    .enumerate()
                    .map(|(i, (_, _, id))| (id, i as i64))
                    .collect()
            }
            _ => std::collections::HashMap::new(),
        };
        struct Entry<'a> {
            group: i64,
            primary: i64,
            name: Box<[u8]>,
            rec: &'a FileRec,
        }
        let mut entries: Vec<Entry> = ids
            .iter()
            .map(|id| {
                let rec = &model.files[id];
                let group = match key.grouping {
                    Grouping::None => 0,
                    Grouping::Folder => folder_rank.get(&rec.folder).copied().unwrap_or(i64::MAX),
                    Grouping::Date => {
                        let (y, m) = month_key(file_date(rec));
                        let k = y * 12 + m as i64;
                        if key.desc { -k } else { k }
                    }
                };
                let primary = match key.sort {
                    SortKey::Name => 0,
                    SortKey::Modified => rec.mtime,
                    SortKey::Taken => file_date(rec),
                    SortKey::Size => rec.size as i64,
                };
                Entry {
                    group,
                    primary,
                    name: natural_key(&rec.name),
                    rec,
                }
            })
            .collect();
        entries.sort_unstable_by(|a, b| {
            let within = a
                .primary
                .cmp(&b.primary)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.rec.name.cmp(&b.rec.name))
                .then(a.rec.id.cmp(&b.rec.id));
            a.group
                .cmp(&b.group)
                .then(if key.desc { within.reverse() } else { within })
        });

        let mut groups: Vec<Group> = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            match groups.last_mut() {
                Some(g) if entries[g.start].group == e.group => g.len += 1,
                _ => groups.push(Group {
                    title: match key.grouping {
                        Grouping::None => String::new(),
                        Grouping::Folder => model
                            .folders
                            .get(&e.rec.folder)
                            .map(|d| platform::display_path(&d.path))
                            .unwrap_or_default(),
                        Grouping::Date => month_title(file_date(e.rec)),
                    },
                    start: i,
                    len: 1,
                }),
            }
        }
        if groups.is_empty() && key.grouping == Grouping::None {
            groups.push(Group {
                title: String::new(),
                start: 0,
                len: 0,
            });
        }
        let items: Vec<FileId> = entries.iter().map(|e| e.rec.id).collect();
        self.selection.retain(|id| model.files.contains_key(id));
        tracing::debug!(
            "gallery view: {} items in {:.1} ms",
            items.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.view = Some(ViewCache { key, items, groups });
        self.built_at = std::time::Instant::now();
        self.layout = None;
    }

    pub(super) fn caption_lines(env: &Env<'_>) -> u32 {
        let g = &env.settings.gallery;
        [g.show_name, g.show_size, g.show_date, g.show_tags]
            .iter()
            .filter(|b| **b)
            .count() as u32
    }

    pub(super) fn ensure_layout(&mut self, width: f32, env: &Env<'_>) {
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

    pub(super) fn cell_rect(l: &Layout, origin: Pos2, idx: usize) -> Rect {
        let (y, col) = l.item_pos[idx];
        Rect::from_min_size(
            origin + vec2(l.spacing + col as f32 * (l.cell.x + l.spacing), y),
            l.cell,
        )
    }

    pub(super) fn hit(&self, origin: Pos2, p: Pos2) -> Option<usize> {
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
}
