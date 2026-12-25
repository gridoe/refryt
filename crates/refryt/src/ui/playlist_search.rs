//! "Search in playlist": a magnifier at the end of a playlist's controls that grows into a field,
//! and the songs it leaves showing.

use crate::icons::Icon;
use crate::model::Track;
use crate::theme::{self, Palette};
use crate::widgets::{self, Hint as _};

/// How long the field takes to open or close.
const OPEN_SECS: f32 = 0.15;
/// The open field's width, where the row has room for it.
const WIDTH: f32 = 220.0;
/// Where the search's right edge sits, in from the card's: under the clock over the durations.
pub(crate) const INSET: f32 = 11.0;
/// The magnifier's button, which the field grows out of.
pub(crate) const BUTTON: f32 = 32.0;
const HEIGHT: f32 = 32.0;
const GLYPH: f32 = 16.0;

/// The open playlist's search. Reset when another playlist opens.
#[derive(Default)]
pub(crate) struct Search {
    open: bool,
    query: String,
    /// Asked for from the keyboard: take the caret when next drawn.
    focus: bool,
    /// A later page could not be fetched: stop asking, and say the search is partial.
    pub(crate) failed: bool,
    /// The last answer and what it was for, so a long list is matched once rather than every
    /// frame.
    found: Vec<usize>,
    found_for: Option<(String, u64)>,
}

impl Search {
    /// Whether the list is being filtered.
    pub(crate) fn filtering(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The places in `tracks` of the songs that answer the query, or `None` with no query.
    pub(crate) fn matches(&mut self, tracks: &[Track]) -> Option<&[usize]> {
        if !self.filtering() {
            return None;
        }
        let needle = self.query.trim().to_lowercase();
        let key = (needle, fingerprint(tracks));
        if self.found_for.as_ref() != Some(&key) {
            self.found = tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| answers(t, &key.0))
                .map(|(i, _)| i)
                .collect();
            self.found_for = Some(key);
        }
        Some(&self.found)
    }

    /// The query as matched: trimmed and lowercase. `None` with no query.
    pub(crate) fn needle(&self) -> Option<String> {
        self.filtering().then(|| self.query.trim().to_lowercase())
    }

    /// Empty the field and shut it, as when the list it searched is left.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Open the field with the caret in it, and what it holds selected.
    pub(crate) fn focus(&mut self) {
        self.open = true;
        self.focus = true;
    }

    fn clear(&mut self) {
        self.query.clear();
        self.failed = false;
    }

    /// Draw the magnifier, or the field it has grown into, with its right edge at `right` and no
    /// wider than `room`. `hint` names what is searched: "Search in playlist".
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        right: f32,
        centre_y: f32,
        room: f32,
        hint: &str,
    ) {
        let id = ui.id().with("playlist-search");
        let field_id = id.with("field");
        let secs = if widgets::reduced_motion() {
            0.0
        } else {
            OPEN_SECS
        };
        if std::mem::take(&mut self.focus) {
            use egui::text::{CCursor, CCursorRange};
            let all = CCursorRange::two(CCursor::new(0), CCursor::new(self.query.chars().count()));
            let mut state =
                egui::text_edit::TextEditState::load(ui.ctx(), field_id).unwrap_or_default();
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), field_id);
            ui.memory_mut(|m| m.request_focus(field_id));
            ui.ctx().request_repaint();
        }
        let open = self.open || !self.query.is_empty();
        let t = ui.ctx().animate_bool_with_time_and_easing(
            id,
            open,
            secs,
            egui::emath::easing::cubic_out,
        );
        if !open && t <= 0.0 {
            let rect = egui::Rect::from_min_size(
                egui::pos2(right - BUTTON, centre_y - HEIGHT / 2.0),
                egui::vec2(BUTTON, HEIGHT),
            );
            let mut button = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            if widgets::icon_button(&mut button, palette, Icon::Search, BUTTON - 14.0, false)
                .hint(crate::ui::tips::with_find_key(hint))
                .clicked()
            {
                self.open = true;
                ui.memory_mut(|m| m.request_focus(field_id));
                ui.ctx().request_repaint();
            }
            return;
        }
        let full = WIDTH.min(room).max(BUTTON);
        let width = BUTTON + (full - BUTTON) * t;
        let rect = egui::Rect::from_min_size(
            egui::pos2(right - width, centre_y - HEIGHT / 2.0),
            egui::vec2(width, HEIGHT),
        );
        // Under the text field, so a click on the magnifier or the padding is still a click in
        // the search.
        let backdrop = ui.interact(rect, id.with("backdrop"), egui::Sense::click());
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(theme::radii().control),
            palette.glass(palette.surface).gamma_multiply(t),
        );
        let focused = ui.memory(|m| m.has_focus(field_id));
        let colour = if focused {
            palette.text
        } else {
            palette.secondary
        };
        let magnifier = egui::Rect::from_center_size(
            egui::pos2(rect.left() + BUTTON / 2.0, centre_y),
            egui::vec2(GLYPH, GLYPH),
        );
        Icon::Search.image(colour, GLYPH).paint_at(ui, magnifier);

        let cross_w = if self.query.is_empty() { 8.0 } else { 28.0 };
        let text = egui::Rect::from_min_max(
            egui::pos2(magnifier.right() + 8.0, rect.top()),
            egui::pos2(rect.right() - cross_w, rect.bottom()),
        );
        let mut field = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        field.set_clip_rect(text.intersect(ui.clip_rect()));
        field.set_opacity(t);
        let response = field.add(
            egui::TextEdit::singleline(&mut self.query)
                .id(field_id)
                .hint_text(egui::RichText::new(hint).color(palette.dim))
                .text_color(palette.text)
                .desired_width(text.width().max(0.0))
                .frame(egui::Frame::NONE)
                .font(theme::regular(13.0)),
        );
        if response.changed() {
            self.failed = false;
        }
        if !self.query.is_empty() {
            let cross = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 15.0, centre_y),
                egui::vec2(22.0, 22.0),
            );
            let x = ui.interact(cross, id.with("clear"), egui::Sense::click());
            let lit = widgets::lit(ui, &x);
            widgets::paint_x(
                ui.painter(),
                cross.center(),
                3.5,
                widgets::mix(palette.secondary, palette.text, lit),
            );
            if x.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if x.clicked() {
                self.clear();
                ui.memory_mut(|m| m.request_focus(field_id));
            }
        }

        if backdrop.clicked() {
            ui.memory_mut(|m| m.request_focus(field_id));
        } else if response.lost_focus() {
            // An open menu takes Esc for itself.
            let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape))
                && !egui::Popup::is_any_open(ui.ctx());
            if escaped {
                self.clear();
                self.open = false;
            } else if self.query.is_empty() {
                self.open = false;
            }
        }
    }
}

/// Whether a song answers a search: by its title, an artist's name or its album's, and a local
/// file by its own name and its folder's too, as many have no tags. `needle` is already lowercase.
fn answers(t: &Track, needle: &str) -> bool {
    let has = |s: &str| s.to_lowercase().contains(needle);
    has(&t.title)
        || t.artists.iter().any(|a| has(&a.name))
        || t.album.as_deref().is_some_and(has)
        || t.local_path.as_deref().is_some_and(|file| {
            let folder = file.parent().and_then(std::path::Path::file_name);
            [file.file_name(), folder]
                .into_iter()
                .flatten()
                .any(|name| has(&name.to_string_lossy()))
        })
}

/// Changes whenever the list does — a page arriving, a sort, a removal — without copying it.
/// Each title is its own allocation, so where they sit, in order, stands for the list.
fn fingerprint(tracks: &[Track]) -> u64 {
    tracks.iter().fold(tracks.len() as u64, |h, t| {
        (h ^ t.title.as_ptr() as u64).wrapping_mul(0x100000001b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn track(title: &str, artist: &str, album: Option<&str>) -> Track {
        Track {
            video_id: title.to_owned(),
            title: title.to_owned(),
            artists: vec![crate::model::ArtistLink::plain(artist)],
            album: album.map(str::to_owned),
            album_id: None,
            duration: None,
            plays: None,
            explicit: false,
            like: crate::model::LikeStatus::Indifferent,
            in_library: false,
            library_add: None,
            library_remove: None,
            set_video_id: None,
            thumbnail: None,
            rank: None,
            trend: crate::model::ChartTrend::Unknown,
            wide: false,
            local_path: None,
        }
    }

    #[test]
    fn titles_artists_and_albums_match_whatever_the_case() {
        let mut tracks = vec![
            track("Nova", "Ada", None),
            track("Intro", "Björk", None),
            track("Outro", "Cy", Some("Supernova")),
        ];
        let mut search = Search::default();
        assert_eq!(search.matches(&tracks), None);
        search.query = " NOVA ".to_owned();
        assert_eq!(search.matches(&tracks), Some(&[0, 2][..]));
        // The same length in another order is matched afresh.
        tracks.reverse();
        assert_eq!(search.matches(&tracks), Some(&[0, 2][..]));
        tracks.swap(0, 1);
        assert_eq!(search.matches(&tracks), Some(&[1, 2][..]));
        search.query = "björk".to_owned();
        assert_eq!(search.matches(&tracks), Some(&[0][..]));
    }

    /// Drives the field with real input: it opens on a click, keeps what is typed when the
    /// pointer goes elsewhere, and Escape or a click away from an empty one shuts it.
    #[test]
    fn the_field_opens_types_and_closes() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let palette = Palette::dark();
        let search = std::cell::RefCell::new(Search::default());
        let t = Cell::new(0.0);
        let frame = |events: Vec<egui::Event>| {
            t.set(t.get() + 0.5);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 200.0),
                )),
                time: Some(t.get()),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                search
                    .borrow_mut()
                    .show(ui, &palette, 500.0, 40.0, 300.0, "Search in playlist");
            });
            out.textures_delta.clear();
        };
        let click = |x: f32, y: f32| {
            let pos = egui::pos2(x, y);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(pos)]);
            frame(vec![button(true)]);
            frame(vec![button(false)]);
            frame(Vec::new());
        };
        let escape = || {
            frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            frame(Vec::new());
        };
        let open = || search.borrow().open;
        let magnifier = (500.0 - BUTTON / 2.0, 40.0);

        frame(Vec::new());
        click(magnifier.0, magnifier.1);
        assert!(open());
        frame(vec![egui::Event::Text("abc".to_owned())]);
        assert_eq!(search.borrow().query, "abc");
        click(50.0, 150.0);
        assert!(open(), "a query keeps the field open");
        assert_eq!(search.borrow().query, "abc");
        // The ✕, then a click away from the empty field.
        click(485.0, 40.0);
        assert_eq!(search.borrow().query, "");
        assert!(open(), "clearing leaves the field open");
        click(50.0, 150.0);
        assert!(!open(), "clicking away shuts an empty field");

        click(magnifier.0, magnifier.1);
        frame(vec![egui::Event::Text("x".to_owned())]);
        escape();
        assert!(!open());
        assert_eq!(search.borrow().query, "");

        // Ctrl+F opens it ready to type in, and pressed again selects what is there.
        search.borrow_mut().focus();
        frame(Vec::new());
        frame(vec![egui::Event::Text("one".to_owned())]);
        assert_eq!(search.borrow().query, "one");
        search.borrow_mut().focus();
        frame(Vec::new());
        frame(vec![egui::Event::Text("two".to_owned())]);
        assert_eq!(search.borrow().query, "two");
    }
}
