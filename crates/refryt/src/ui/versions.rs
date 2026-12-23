//! The versions behind one card on an artist page: gathered once per page, counted on the cover,
//! and listed from there.

use std::sync::Arc;

use egui::{Rect, Sense, vec2};

use crate::editions::{Edition, Grouped};
use crate::model::{Entry, Shelf};
use crate::theme::{self, Palette};
use crate::widgets::{self, Hint as _};

/// An artist's shelves with their versions gathered.
pub(crate) struct ArtistShelves {
    /// What this was worked out from. Held, so its address cannot be handed to a new list.
    of: Arc<Vec<Shelf>>,
    /// One per shelf, in order; `None` where every release stands alone.
    pub(crate) grouped: Vec<Option<Grouped>>,
}

/// Grouping reads every title, so it is kept until the shelves change.
pub(crate) fn artist_shelves(
    ctx: &egui::Context,
    shelves: &Arc<Vec<Shelf>>,
    artist: &str,
) -> Arc<ArtistShelves> {
    let id = egui::Id::new("artist-versions");
    if let Some(kept) = ctx.data(|d| d.get_temp::<Arc<ArtistShelves>>(id))
        && Arc::ptr_eq(&kept.of, shelves)
    {
        return kept;
    }
    let fresh = Arc::new(ArtistShelves {
        of: Arc::clone(shelves),
        grouped: shelves
            .iter()
            .map(|s| crate::editions::group(s, artist))
            .collect(),
    });
    ctx.data_mut(|d| d.insert_temp(id, Arc::clone(&fresh)));
    fresh
}

fn album_id(entry: &Entry) -> Option<&str> {
    match entry {
        Entry::Album(a) => Some(&a.id),
        _ => None,
    }
}

/// The count in the corner of a cover, and the list it opens. Returns the id of the album
/// picked from the list.
pub(crate) fn badge(
    ui: &mut egui::Ui,
    palette: &Palette,
    art: Rect,
    editions: &[Edition],
) -> Option<String> {
    let first = album_id(&editions.first()?.entry)?;
    let text = format!("{} versions", editions.len());
    let font = theme::medium(11.0);
    let size = vec2(widgets::text_width(ui, &text, &font) + 14.0, 20.0);
    let rect = Rect::from_min_size(art.right_top() + vec2(-size.x - 6.0, 6.0), size);
    let response = ui.interact(rect, ui.id().with(("versions", first)), Sense::click());

    let base = if palette.dark {
        palette.surface
    } else {
        palette.overlay
    };
    // Opaque whatever the window's transparency: it sits on a cover.
    let fill = if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        palette.surface_hover.to_opaque()
    } else {
        base.to_opaque()
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(theme::radii().item), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        &text,
        font,
        palette.text,
    );

    let mut picked = None;
    egui::Popup::menu(&response)
        .frame(widgets::menu_frame(ui, palette))
        .width(widgets::MENU_WIDTH)
        .show(|ui| {
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for edition in editions {
                        let Entry::Album(album) = &edition.entry else {
                            continue;
                        };
                        let row = widgets::menu_item_plain(
                            ui,
                            palette,
                            &edition.label,
                            album.year.as_deref(),
                        )
                        .hint(album.title.clone());
                        if row.clicked() {
                            picked = Some(album.id.clone());
                            ui.close();
                        }
                    }
                });
        });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AlbumRef;

    fn edition(label: &str, id: &str) -> Edition {
        Edition {
            label: label.to_owned(),
            entry: Entry::Album(AlbumRef {
                id: id.to_owned(),
                title: "Night Drive".to_owned(),
                artist: String::new(),
                year: Some("2020".to_owned()),
                kind: Some("Album".to_owned()),
                thumbnail: None,
            }),
        }
    }

    #[test]
    fn a_version_is_picked_by_mouse_without_opening_the_card() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let palette = Palette::dark();
        let editions = [edition("Standard", "a"), edition("Deluxe", "b")];
        let art = Rect::from_min_size(egui::pos2(20.0, 20.0), vec2(160.0, 160.0));
        let mut card = false;
        let mut picked = None;
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                // The card underneath, as the grid draws it.
                card |= ui
                    .interact(art, ui.id().with("card"), Sense::click())
                    .clicked();
                picked = badge(ui, &palette, art, &editions).or(picked.take());
            });
            out.textures_delta.clear();
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ]
        };
        let on_badge = art.right_top() + vec2(-20.0, 16.0);
        frame(Vec::new());
        frame(click(on_badge));
        frame(Vec::new());
        // The second row of the list: the badge's foot, the frame's margin and one row.
        let second = on_badge + vec2(-20.0, 10.0 + 6.0 + 32.0 + 20.0);
        frame(click(second));
        frame(Vec::new());
        assert_eq!(picked.as_deref(), Some("b"));
        assert!(!card, "the card under the badge was clicked too");
    }
}
