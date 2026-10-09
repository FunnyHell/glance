//! The comparison basket: a small floating panel collecting up to four images.

use crate::cache::ThumbCache;
use crate::compare::MAX_ITEMS;
use crate::icons;
use crate::loader::{JobKey, JobKind, Loader, prio};
use eframe::egui::{self, Color32, RichText, Sense, vec2};
use glance_core::platform;
use std::path::PathBuf;

/// Files dragged from the gallery.
#[derive(Clone, Debug)]
pub struct DraggedFiles(pub Vec<PathBuf>);

pub enum BasketAction {
    None,
    Compare,
}

/// Adds paths (no duplicates, at most [`MAX_ITEMS`]). Returns how many were added.
pub fn add(basket: &mut Vec<PathBuf>, paths: impl IntoIterator<Item = PathBuf>) -> usize {
    let mut added = 0;
    for p in paths {
        if basket.len() >= MAX_ITEMS {
            break;
        }
        if !basket.iter().any(|b| platform::paths_equal(b, &p)) {
            basket.push(p);
            added += 1;
        }
    }
    added
}

/// Draws the basket in the bottom-right corner. It is shown when it has items or while files
/// are being dragged (as a drop target).
pub fn ui(ctx: &egui::Context, basket: &mut Vec<PathBuf>, thumbs: &mut ThumbCache, loader: &Loader) -> BasketAction {
    let dragging = egui::DragAndDrop::has_payload_of_type::<DraggedFiles>(ctx);
    if basket.is_empty() && !dragging {
        return BasketAction::None;
    }
    let mut action = BasketAction::None;
    let mut remove: Option<usize> = None;
    egui::Area::new(egui::Id::new("compare_basket"))
        .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-16.0, -40.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let frame = egui::Frame::popup(ui.style()).inner_margin(8.0);
            let (_, dropped) = ui.dnd_drop_zone::<DraggedFiles, ()>(frame, |ui| {
                ui.set_min_width(220.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} Сравнение {}/{MAX_ITEMS}", icons::COMPARE, basket.len())).strong(),
                    );
                });
                if basket.is_empty() {
                    ui.label(RichText::new("Перетащите сюда миниатюры").color(Color32::GRAY));
                }
                ui.horizontal(|ui| {
                    for (i, p) in basket.iter().enumerate() {
                        let size = vec2(56.0, 42.0);
                        let resp = match thumbs.get(p) {
                            Some(t) => ui.add(egui::Image::new(&t.tex).fit_to_exact_size(size).sense(Sense::click())),
                            None => {
                                loader.request(
                                    JobKey {
                                        path: p.clone(),
                                        kind: JobKind::Thumb { size: 128 },
                                    },
                                    prio::THUMB_VISIBLE,
                                );
                                ui.add_sized(size, egui::Spinner::new())
                            }
                        };
                        if resp
                            .on_hover_text(format!("{}\nЩелчок — убрать", platform::display_name(p)))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(basket.len() >= 2, egui::Button::new("Сравнить"))
                        .clicked()
                    {
                        action = BasketAction::Compare;
                    }
                    if ui.button("Очистить").clicked() {
                        basket.clear();
                    }
                });
            });
            if let Some(files) = dropped {
                add(basket, files.0.iter().cloned());
            }
        });
    if let Some(i) = remove
        && i < basket.len()
    {
        basket.remove(i);
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basket_limits_and_dedups() {
        let mut b = Vec::new();
        assert_eq!(
            add(&mut b, [PathBuf::from("a"), PathBuf::from("a"), PathBuf::from("b")]),
            2
        );
        assert_eq!(add(&mut b, (0..5).map(|i| PathBuf::from(i.to_string()))), 2);
        assert_eq!(b.len(), MAX_ITEMS);
    }
}
