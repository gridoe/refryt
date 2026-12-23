//! A playlist's songs as a grid: the columns its rows are laid out in, and the header over them
//! whose labels sort by their column.

use crate::app::PlaylistSort;
use crate::icons::Icon;
use crate::theme::{self, Palette};
use crate::widgets;

/// The header row, and the air between its hairline and the first song.
const HEADER_H: f32 = 30.0;
const HEADER_GAP: f32 = 4.0;
/// Where a row's duration is set from its right edge, as `widgets::track_row` sets it.
const RIGHT_PAD: f32 = 20.0;
/// Room kept at a row's end for the rating thumbs and the duration.
const LAST_W: f32 = 120.0;
/// Between one column's text and the next column.
const COL_GAP: f32 = 16.0;
/// The span, from the cover to the last column, that has room for an album column.
const ALBUM_MIN: f32 = 360.0;
/// A compact row's height.
pub(crate) const COMPACT_ROW_H: f32 = 34.0;
/// The compact grid's spans with room for the artist's column, and for the album's too.
const COMPACT_ARTIST_MIN: f32 = 300.0;
const COMPACT_ALBUM_MIN: f32 = 500.0;

/// Where the columns fall in a row, from its left edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Columns {
    /// The edge the song numbers are set against; `None` in a row too narrow to number.
    pub number_right: Option<f32>,
    /// Where the cover starts, or the room it would have had.
    pub art_x: f32,
    /// Where the "Title" label starts: over the covers, or over the titles without them.
    pub title_x: f32,
    /// Where the title and the credits under it stop.
    pub title_end: f32,
    /// Single-line rows without covers.
    pub compact: bool,
    /// The artist column's start and end, in a compact grid with room for it.
    pub artist: Option<(f32, f32)>,
    /// The album column's start and end, where there is room for one.
    pub album: Option<(f32, f32)>,
}

/// The columns of a row `width` wide: the title and the album at 6:4, or compact, the title,
/// artist and album at 6:4:4. The album and then the artist drop away where they would be
/// cramped, and there is no album column where next to no song has an album (`albums`
/// off, see [`has_albums`]).
pub(crate) fn columns(width: f32, compact: bool, albums: bool) -> Columns {
    let number_w = if widgets::narrow_row(width) {
        0.0
    } else {
        theme::ROW_NUMBER_W
    };
    let art_x = theme::ROW_LEFT_INSET + number_w;
    // `track_row` sets its text 12 pt past the cover, or past where the cover would be.
    let title_x = if compact { art_x + 12.0 } else { art_x };
    let end = width - RIGHT_PAD - LAST_W;
    let span = (end - title_x).max(0.0);
    // Where a column starting `parts` of `of` along the span falls.
    let at = |parts: f32, of: f32| title_x + span * parts / of;
    let (artist, album) = if !compact {
        let album = (albums && span >= ALBUM_MIN).then_some((at(6.0, 10.0), end - COL_GAP));
        (None, album)
    } else if albums && span >= COMPACT_ALBUM_MIN {
        let artist = (at(6.0, 14.0), at(10.0, 14.0) - COL_GAP);
        (Some(artist), Some((at(10.0, 14.0), end - COL_GAP)))
    } else if span >= COMPACT_ARTIST_MIN {
        (Some((at(6.0, 10.0), end - COL_GAP)), None)
    } else {
        (None, None)
    };
    Columns {
        number_right: (number_w > 0.0)
            .then_some(theme::ROW_LEFT_INSET + number_w - theme::ROW_NUMBER_GAP),
        art_x,
        title_x,
        title_end: artist.or(album).map_or(end, |(x, _)| x - COL_GAP),
        compact,
        artist,
        album,
    }
}

/// Whether enough of these songs have an album to give albums a column: one in ten. A chart of
/// videos may have a single one among a hundred.
pub(crate) fn has_albums(tracks: &[crate::model::Track]) -> bool {
    let with = tracks.iter().filter(|t| t.album.is_some()).count();
    with > 0 && with * 10 >= tracks.len()
}

/// What a row in the grid draws besides what every row does.
#[derive(Clone, Copy)]
pub(crate) struct Cells<'a> {
    pub columns: Columns,
    /// The artist column's text (compact rows, which have no credits line).
    pub artist: widgets::Subtitle<'a>,
    /// The album column's text, a link where the album has a page.
    pub album: widgets::Subtitle<'a>,
    /// Whether the list is in its own order, so a drag can move a song within it.
    pub movable: bool,
}

/// The artists of `t` as their column shows them.
pub(crate) fn artist_cell(t: &crate::model::Track) -> widgets::Subtitle<'_> {
    let mut out = widgets::no_subtitle();
    super::fill_artists(&mut out, &t.artists);
    out
}

/// The album of `t` as its column shows it.
pub(crate) fn album_cell(t: &crate::model::Track) -> widgets::Subtitle<'_> {
    let mut out = widgets::no_subtitle();
    out[0] = t.album.as_deref().map(|name| match t.album_id.as_deref() {
        Some(id) => widgets::Part::link(name, widgets::LinkTarget::Album(id)),
        None => widgets::Part::plain(name),
    });
    out
}

/// A column the header can sort by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Column {
    Title,
    Artist,
    Album,
    Duration,
}

impl Column {
    /// The column's two orders, ascending first.
    fn orders(self) -> (PlaylistSort, PlaylistSort) {
        match self {
            Column::Title => (PlaylistSort::TitleAsc, PlaylistSort::TitleDesc),
            Column::Artist => (PlaylistSort::ArtistAsc, PlaylistSort::ArtistDesc),
            Column::Album => (PlaylistSort::AlbumAsc, PlaylistSort::AlbumDesc),
            Column::Duration => (PlaylistSort::DurationAsc, PlaylistSort::DurationDesc),
        }
    }

    /// What a click on this column's label asks for: ascending, then descending, then back to
    /// the list's own order.
    fn next(self, current: PlaylistSort) -> PlaylistSort {
        let (up, down) = self.orders();
        if current == up {
            down
        } else if current == down {
            PlaylistSort::Default
        } else {
            up
        }
    }
}

/// The header over the grid: "#", "Title", "Artist" (compact), "Album" and a clock over the durations, each where
/// its column starts in the rows below. `sort` is the order in use, or `None` for a list that
/// cannot be sorted, whose labels are only text. `clock` is off where the rows give the
/// duration's corner to the thumbs. Returns the order a clicked label asks for.
pub(crate) fn header(
    ui: &mut egui::Ui,
    palette: &Palette,
    sort: Option<PlaylistSort>,
    clock: bool,
    compact: bool,
    albums: bool,
) -> Option<PlaylistSort> {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, HEADER_H), egui::Sense::hover());
    ui.add_space(HEADER_GAP);
    let cols = columns(width, compact, albums);
    let cy = rect.center().y - 2.0;
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, palette.outline.gamma_multiply(0.55)),
    );
    if let Some(right) = cols.number_right {
        ui.painter().text(
            egui::pos2(rect.left() + right, cy),
            egui::Align2::RIGHT_CENTER,
            "#",
            theme::regular(12.0),
            palette.dim,
        );
    }
    let mut asked = None;
    let title_w = cols.title_end - cols.title_x;
    let mut labels = vec![(Column::Title, "Title", cols.title_x, title_w)];
    if let Some((x, end)) = cols.artist {
        labels.push((Column::Artist, "Artist", x, end - x));
    }
    if let Some((x, end)) = cols.album {
        labels.push((Column::Album, "Album", x, end - x));
    }
    for (column, text, x, max_w) in labels {
        let font = theme::regular(12.0);
        let shown = widgets::truncate_to(ui, text, font.clone(), max_w.max(0.0));
        let text_w = widgets::text_width(ui, &shown, &font);
        let area = egui::Rect::from_min_size(
            egui::pos2(rect.left() + x, cy - 11.0),
            egui::vec2(text_w + CARET_ROOM, 22.0),
        );
        let (colour, direction, clicked) = label_state(ui, palette, sort, column, area);
        if clicked {
            asked = sort.map(|current| column.next(current));
        }
        ui.painter().text(
            egui::pos2(area.left(), cy),
            egui::Align2::LEFT_CENTER,
            shown,
            font,
            colour,
        );
        if let Some(up) = direction {
            caret(ui, egui::pos2(area.left() + text_w + 9.0, cy), up, colour);
        }
    }
    if clock {
        let side = 14.0;
        let icon = egui::Rect::from_min_size(
            egui::pos2(rect.right() - RIGHT_PAD - side, cy - side / 2.0),
            egui::vec2(side, side),
        );
        let area = egui::Rect::from_min_max(
            egui::pos2(icon.left() - CARET_ROOM, cy - 11.0),
            egui::pos2(icon.right() + 4.0, cy + 11.0),
        );
        let (colour, direction, clicked) = label_state(ui, palette, sort, Column::Duration, area);
        if clicked {
            asked = sort.map(|current| Column::Duration.next(current));
        }
        Icon::Clock.image(colour, side).paint_at(ui, icon);
        if let Some(up) = direction {
            caret(ui, egui::pos2(icon.left() - 8.0, cy), up, colour);
        }
    }
    asked
}

/// The room a label's click area keeps for its caret.
const CARET_ROOM: f32 = 16.0;

/// How one label looks this frame and whether it was clicked: its colour, the caret's direction
/// when its column is the one in use (`true` is ascending), and the click.
fn label_state(
    ui: &mut egui::Ui,
    palette: &Palette,
    sort: Option<PlaylistSort>,
    column: Column,
    area: egui::Rect,
) -> (egui::Color32, Option<bool>, bool) {
    let Some(current) = sort else {
        return (palette.dim, None, false);
    };
    let response = ui.interact(
        area,
        ui.id().with(("song-column", column as u8)),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let (up, down) = column.orders();
    let direction = (current == up || current == down).then_some(current == up);
    let colour = if direction.is_some() {
        palette.text
    } else {
        widgets::mix(palette.dim, palette.text, widgets::lit(ui, &response))
    };
    (colour, direction, response.clicked())
}

/// A small chevron, pointing up for ascending and down for descending.
fn caret(ui: &egui::Ui, centre: egui::Pos2, up: bool, colour: egui::Color32) {
    let dy = if up { -1.75 } else { 1.75 };
    ui.painter().add(egui::Shape::line(
        vec![
            centre + egui::vec2(-3.5, -dy),
            centre + egui::vec2(0.0, dy),
            centre + egui::vec2(3.5, -dy),
        ],
        egui::Stroke::new(1.5, colour),
    ));
}

/// The grid while it loads: the real header, inert, over grey rows with a bar in each column.
pub(crate) fn skeleton(ui: &mut egui::Ui, palette: &Palette, rows: usize, compact: bool) {
    let width = ui.available_width();
    if widgets::skeleton_visible(ui) {
        header(ui, palette, None, true, compact, true);
    } else {
        ui.allocate_exact_size(egui::vec2(width, HEADER_H), egui::Sense::hover());
        ui.add_space(HEADER_GAP);
    }
    let left = ui.cursor().left();
    let top = ui.cursor().top();
    let cols = columns(width, compact, true);
    let row_h = if compact {
        COMPACT_ROW_H
    } else {
        widgets::skeleton_track_rows(ui, palette, rows, false);
        theme::ROW_HEIGHT
    };
    let pitch = row_h + ui.spacing().item_spacing.y;
    let bar = |ui: &egui::Ui, x: f32, centre: f32, w: f32| {
        widgets::skeleton_fill(
            ui,
            egui::Rect::from_min_size(egui::pos2(left + x, centre - 4.0), egui::vec2(w, 8.0)),
            egui::CornerRadius::same(theme::radii().small),
            palette,
        );
    };
    for i in 0..rows {
        let centre = top + i as f32 * pitch + row_h / 2.0;
        let part = [0.7, 0.45, 0.6, 0.8, 0.5][i % 5];
        for (x, end) in cols.artist.into_iter().chain(cols.album) {
            bar(ui, x, centre, (end - x) * part);
        }
        if compact {
            ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
            // The row's number is known before its song is, so it is real.
            if let Some(right) = cols.number_right
                && widgets::skeleton_visible(ui)
            {
                ui.painter().text(
                    egui::pos2(left + right, centre),
                    egui::Align2::RIGHT_CENTER,
                    (i + 1).to_string(),
                    theme::regular(12.0),
                    palette.dim,
                );
            }
            let text_w = (cols.title_end - cols.title_x).max(0.0);
            bar(ui, cols.title_x, centre, (text_w * part).min(260.0));
            bar(ui, width - RIGHT_PAD - 34.0, centre, 34.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_album_column_drops_away_as_the_row_narrows() {
        let wide = columns(1000.0, false, true);
        let (x, end) = wide.album.expect("an album column");
        assert!(wide.title_end < x && x < end && end <= 1000.0 - RIGHT_PAD - LAST_W);
        assert!(columns(480.0, false, true).album.is_none());
        assert!(columns(300.0, false, true).number_right.is_none());
        // With no albums to show, the titles have the room.
        let none = columns(1000.0, false, false);
        assert!(none.album.is_none() && none.title_end > end);
    }

    #[test]
    fn compact_columns_drop_the_album_then_the_artist() {
        let shown = |width| {
            let c = columns(width, true, true);
            (c.artist.is_some(), c.album.is_some())
        };
        assert_eq!(shown(1000.0), (true, true));
        assert_eq!(shown(600.0), (true, false));
        assert_eq!(shown(420.0), (false, false));
    }

    #[test]
    fn a_column_goes_up_then_down_then_back() {
        let mut sort = PlaylistSort::Default;
        for want in [
            PlaylistSort::AlbumAsc,
            PlaylistSort::AlbumDesc,
            PlaylistSort::Default,
        ] {
            sort = Column::Album.next(sort);
            assert_eq!(sort, want);
        }
        // From another column's order, or one no column has, it starts ascending.
        assert_eq!(
            Column::Title.next(PlaylistSort::Reverse),
            PlaylistSort::TitleAsc
        );
    }

    #[test]
    fn clicking_a_label_asks_for_its_order() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let palette = Palette::dark();
        let at = std::cell::Cell::new(egui::Pos2::ZERO);
        let mut t = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            t += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 200.0),
                )),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut asked = None;
            let mut out = ctx.run_ui(input, |ui| {
                let top = ui.cursor().min;
                let cols = columns(ui.available_width(), false, true);
                asked = header(ui, &palette, Some(PlaylistSort::Default), true, false, true);
                at.set(top + egui::vec2(cols.art_x + 8.0, HEADER_H / 2.0 - 2.0));
            });
            out.textures_delta.clear();
            asked
        };
        frame(Vec::new());
        let pos = at.get();
        frame(vec![egui::Event::PointerMoved(pos)]);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![button(true)]);
        assert_eq!(frame(vec![button(false)]), Some(PlaylistSort::TitleAsc));
    }
}
