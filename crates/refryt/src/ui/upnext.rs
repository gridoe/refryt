//! The queue: what is playing, and what follows.
//!
//! Reuses `spec_rows` so virtualisation, links and art budgets apply unchanged.
//!
//! No rating thumbs here (`show_rating: false`). This is a list of what happens next, and a
//! column of controls repeated down it is noise; rating a queued song is one right-click away.

use crate::app::App;
use crate::theme;
use crate::ui::{ListClick, RowSpec, centered, is_active, spec_rows, track_subtitle_no_album};
use crate::widgets::Hint;
use crate::widgets::{self, ArtShape};

pub fn panel(app: &mut App, ui: &mut egui::Ui) {
    // The card's own rect, before the list consumes the ui: the corner repaint at the end
    // needs its rounded edges. Taken before the empty queue returns, so that card has its edge
    // too. Not in the fullscreen drawer, which is no card (see the notches below).
    let card = widgets::card_rect(ui.available_rect_before_wrap(), theme::CARD_INSET);
    let _edge = (!app.fs.open).then(|| widgets::CardEdge::new(ui, card, &app.palette));
    // What plays after the track playing, in the order it will: the rest of the list, or the
    // shuffle's order, which is drawn when shuffle goes on and then holds.
    if app
        .q
        .remaining(app.repeat, app.radio.as_ref().map(|r| &r.chosen))
        == 0
    {
        centered(app, ui, "Empty queue");
        return;
    }
    widgets::clip_card_content(ui, card, theme::CARD_INSET_X, &app.palette);

    let mut area = egui::ScrollArea::vertical()
        .id_salt("upnext")
        .auto_shrink([false, false]);
    if app.queue_scroll_reset {
        area = area.vertical_scroll_offset(0.0);
        app.queue_scroll_reset = false;
    }
    let from = widgets::painted_so_far(ui);
    let mut out = area.show(ui, |ui| {
        // The list runs to the card's top edge now; this is the header's own breathing room,
        // and it scrolls away with it — the same distance the content has from the sides.
        ui.add_space(8.0);
        // The now-playing view may show the song at the drawer's head already (its cover, when
        // there is no room beside the lyrics); a row saying it again under it would be noise.
        if !(app.fs.open && app.fs.cover_in_drawer) {
            now_playing(app, ui);
        }
        // Snapshot the upcoming indices *after* `now_playing` (whose menu can edit the queue)
        // and defer header actions until after `rows` finishes: mutating `app.q` while `mine`
        // and `radio` still hold indices from before the edit would index past `q.tracks()`.
        let upcoming = app
            .q
            .upcoming(app.repeat, app.radio.as_ref().map(|r| &r.chosen));
        if upcoming.is_empty() {
            return;
        }
        // The listener's own songs still to come, then the radio after them under its own
        // "Autoplay" header, as the site splits them. With none of theirs left — a mix, a song's
        // radio, a playlist played out — only that header shows.
        let own = app
            .q
            .chosen_before_radio(app.repeat, app.radio.as_ref().map(|r| &r.chosen))
            .min(upcoming.len());
        let (mine, radio) = upcoming.split_at(own);
        let mut header_action = None;
        let mut picks = Vec::new();
        if mine.is_empty() {
            header_action = header_action.or(next_up(app, ui, "Autoplay", true, false));
            picks.push((rows(app, ui, radio), radio));
        } else {
            header_action = header_action.or(next_up(app, ui, "Next up", false, true));
            picks.push((rows(app, ui, mine), mine));
            if !radio.is_empty() {
                header_action = header_action.or(next_up(app, ui, "Autoplay", true, false));
                // Its own id space: both lists number their rows from 0.
                let out = ui.push_id("autoplay", |ui| rows(app, ui, radio)).inner;
                picks.push((out, radio));
            }
        }
        match header_action {
            Some(HeaderAction::Filter(i)) => {
                app.filter_radio(i);
                return;
            }
            Some(HeaderAction::Clear) => {
                app.clear_up_next();
                return;
            }
            None => {}
        }
        let mut acted = false;
        let mut click = None;
        for (out, list) in picks {
            // Forwarded before the click: a menu choice arrives with no row click.
            if let Some(action) = out.action {
                app.row_action(action);
                acted = true;
            }
            click = click.or(out.click.map(|c| (c, list)));
        }
        if acted {
            return;
        }
        let i = match click {
            Some((ListClick::Row(i), list)) => list[i],
            Some((ListClick::Link(route), _)) => {
                app.navigate(route);
                return;
            }
            None => return,
        };
        // Jumping sets `current`; the `Playing` event's `prefetch_next` follows, same as
        // every other way of moving through the queue. Clicking the row already playing just
        // pauses/resumes it (see `play_index`) — nothing new to show, so the scroll position
        // is left alone rather than jumping to the top under you.
        let already_here = app.q.current() == Some(i);
        app.play_from_queue(i);
        if !already_here {
            app.queue_scroll_reset = true;
        }
    });
    // Where the list is scrolled to, for the fullscreen view's edge fades: they only belong where
    // there is more to scroll to.
    app.fs.queue_scroll = (
        out.state.offset.y,
        out.content_size.y,
        out.inner_rect.height(),
    );
    // The card fades its list at an end with more of it past that end. Not in the fullscreen
    // drawer, which fades the whole panel itself: twice would double it.
    if !app.fs.open {
        widgets::fade_scroll_edges(ui, from, &out, widgets::scroll_fade(&app.settings));
        crate::ui::scrollbar::show(
            ui,
            &app.palette,
            &mut out,
            card,
            theme::CARD_INSET_X,
            true,
            app.settings.scrollbars,
        );
    }
    // The card's rounded corners, over everything the queue drew: the list runs to the card's
    // top and bottom edges now.
    // Not in the fullscreen drawer: it is a card on a tinted background, held in from its own
    // rounded ends, and the gutter colour would show as a notch at each corner.
    if !app.fs.open {
        widgets::paint_corner_notches(ui, card, theme::CARD_INSET_X, &app.palette);
    }
}

/// A small caps-ish section label, as the reference uses above each block. `gap` is the space
/// above it: sections that follow a row carry 8, the first block under the panel's top carries
/// none — the queue is dismissed from the player bar's list button, so there is no header row
/// to clear.
fn section(app: &App, ui: &mut egui::Ui, gap: f32, label: &str) {
    ui.add_space(gap);
    ui.label(
        egui::RichText::new(label)
            .font(theme::semibold(12.0))
            .color(app.palette.secondary),
    );
    ui.add_space(4.0);
}

/// An action clicked on one of the section headers, returned so [`panel`] applies it only after
/// the upcoming rows have finished rendering against the current queue snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderAction {
    Filter(usize),
    Clear,
}

/// A section label — "Next up", "Autoplay" — with the radio's filter at its right end
/// ("All ▾") when `filter` asks for it: the site's chip row, folded into the label of the part
/// it changes. Only while there is a radio to filter — Autoplay on and a radio that came with
/// filters. `clear` puts a quiet ✕ there instead, which clears the listener's own songs.
///
/// Takes `&App` rather than `&mut App` so a click cannot mutate `app.q` before [`rows`] finishes
/// indexing it on the same frame.
fn next_up(
    app: &App,
    ui: &mut egui::Ui,
    label: &str,
    filter: bool,
    clear: bool,
) -> Option<HeaderAction> {
    let filters = app
        .radio
        .as_ref()
        .filter(|_| filter && app.settings.autoplay)
        .filter(|r| !r.filters.is_empty())
        .map(|r| (r.filters.as_slice(), r.filtering.is_some()));
    if filters.is_none() && !clear {
        section(app, ui, 8.0, label);
        return None;
    }
    next_up_controls(ui, &app.palette, label, filters, clear).0
}

fn next_up_controls(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    label: &str,
    filters: Option<(&[crate::innertube::QueueFilter], bool)>,
    clear: bool,
) -> (Option<HeaderAction>, Option<egui::Rect>) {
    ui.add_space(8.0);
    let mut picked = None;
    let mut cleared = false;
    let mut clear_rect = None;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .font(theme::semibold(12.0))
                .color(palette.secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Near the card's edge, where the pointer arrives from the rows' right end.
            ui.add_space(2.0);
            if clear {
                let response = widgets::label_x(ui, palette).hint("Clear queue");
                clear_rect = Some(response.rect);
                cleared = response.clicked();
            }
            if let Some((filters, busy)) = filters {
                let current = filters
                    .iter()
                    .find(|f| f.selected)
                    .map_or("All", |f| f.label.as_str());
                let labels: Vec<&str> = filters.iter().map(|f| f.label.as_str()).collect();
                picked = widgets::text_dropdown(
                    ui,
                    palette,
                    egui::Id::new("upnext-radio-filter"),
                    current,
                    &labels,
                    busy,
                );
            }
        });
    });
    ui.add_space(4.0);
    let action = cleared
        .then_some(HeaderAction::Clear)
        .or_else(|| picked.map(HeaderAction::Filter));
    (action, clear_rect)
}

/// One run of Up next's rows: `list` holds queue indices, in play order.
fn rows(app: &mut App, ui: &mut egui::Ui, list: &[usize]) -> crate::ui::ListOutcome {
    let signed_in = app.signed_in();
    // Where the algorithm's tracks begin, for the "Radio" tail those rows carry. Computed
    // before the destructure below, which borrows `app`'s fields.
    let radio_tail = app.q.tail_start(app.radio.as_ref().map(|r| &r.chosen));
    let App {
        palette,
        images,
        backend,
        stats,
        liked,
        now,
        q,
        library,
        ..
    } = app;
    spec_rows(
        ui,
        palette,
        images,
        backend,
        stats,
        liked,
        list.len(),
        |i| {
            let index = list[i];
            let t = &q.tracks()[index];
            // No album names: this is what happens next, not where each song is from.
            let subtitle = track_subtitle_no_album(t);
            RowSpec {
                number: None,
                rank: t.rank.as_deref(),
                trend: t.trend,
                title: &t.title,
                album_id: t.album_id.as_deref(),
                subtitle,
                duration: t.duration,
                // The subtitle's tail slot: the algorithm's tracks read "Radio" where the
                // listener's own keep their play count.
                plays: if radio_tail.is_some_and(|tail| index >= tail) {
                    Some("Radio")
                } else {
                    t.plays.as_deref()
                },
                explicit: t.explicit,
                active: is_active(now, &t.video_id),
                playing: is_active(now, &t.video_id) && !now.paused,
                badge: None,
                // Square: the queue shows the cover, not a cropped 16:9 still.
                shape: ArtShape::Square,
                hide_art: false,
                tight: true,
                thumbnail: t.thumbnail.as_ref(),
                menu: Some(widgets::RowMenu {
                    track: t,
                    playlist_id: None,
                    playlists: &library.playlists.items,
                    signed_in,
                    queue_index: Some(index),
                }),
                like: t.like,
                // The queue is a list of what happens next, not a place to rate things: a
                // column of thumbs repeated down it is noise. Rating a queued song is one
                // click away on the player bar.
                show_rating: false,
                quiet_like: false,
                add_to: None,
                compact: false,
                movable: true,
            }
        },
    )
}

/// The panel's own title, a hair right of the rows below it by eye.
fn header(app: &App, ui: &mut egui::Ui, label: &str) {
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(label)
                .font(theme::semibold(12.0))
                .color(app.palette.secondary),
        );
    });
    ui.add_space(4.0);
}

/// The track the transport is on, above the list of what follows it.
fn now_playing(app: &mut App, ui: &mut egui::Ui) {
    let Some(track) = app.q.current_track().cloned() else {
        return;
    };
    header(app, ui, "Now playing");
    // Namespaced under its own id: this row and "Next up"'s first row both start their own
    // `spec_rows` call at index 0, so without this their title/artist links resolve to the
    // exact same widget id (`ui.id()` is the same parent for both — they're sequential calls on
    // the same `Ui`, not separately salted children) and neither one's link reliably works.
    let signed_in = app.signed_in();
    let clicked = ui
        .push_id("now-playing", |ui| {
            let App {
                palette,
                images,
                backend,
                stats,
                liked,
                now,
                library,
                ..
            } = app;
            let subtitle = track_subtitle_no_album(&track);
            spec_rows(ui, palette, images, backend, stats, liked, 1, |_| RowSpec {
                number: None,
                rank: track.rank.as_deref(),
                trend: track.trend,
                title: &track.title,
                album_id: track.album_id.as_deref(),
                subtitle,
                duration: track.duration,
                plays: None,
                explicit: track.explicit,
                active: is_active(now, &track.video_id),
                playing: is_active(now, &track.video_id) && !now.paused,
                badge: None,
                // Square: the cover, not a cropped 16:9 still.
                shape: ArtShape::Square,
                hide_art: false,
                tight: true,
                thumbnail: track.thumbnail.as_ref(),
                // The same menu as the rows below, without Remove from Queue: the playing track
                // is not removed from under itself.
                menu: Some(widgets::RowMenu {
                    track: &track,
                    playlist_id: None,
                    playlists: &library.playlists.items,
                    signed_in,
                    queue_index: None,
                }),
                like: track.like,
                show_rating: false,
                quiet_like: false,
                add_to: None,
                compact: false,
                movable: true,
            })
        })
        .inner;
    if let Some(action) = clicked.action {
        app.row_action(action);
    }
    match clicked.click {
        Some(ListClick::Link(route)) => app.navigate(route),
        // Elsewhere on the row: it's already what's playing, so a click means pause/resume,
        // same as clicking it anywhere else it appears.
        Some(ListClick::Row(_)) => app.toggle_playback(),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::app::RepeatMode;
    use crate::model::{ArtistLink, ChartTrend, LikeStatus, Track};
    use crate::queue::PlayQueue;

    fn track(id: &str) -> Track {
        Track {
            video_id: id.to_owned(),
            title: id.to_owned(),
            artists: vec![ArtistLink::plain("Someone")],
            album: None,
            album_id: None,
            duration: None,
            plays: None,
            explicit: false,
            like: LikeStatus::Indifferent,
            in_library: false,
            library_add: None,
            library_remove: None,
            set_video_id: None,
            thumbnail: None,
            rank: None,
            trend: ChartTrend::Unknown,
            wide: false,
            local_path: None,
        }
    }

    /// Regression for #42: clicking the Clear queue ✕ in the "Next up" header used to mutate
    /// `app.q` immediately, shrinking `q.tracks()` before the stale `mine`/`radio` slices were
    /// indexed on the same frame (`index out of bounds: the len is 43 but the index is 43`).
    #[test]
    fn clearing_up_next_defers_queue_mutation_until_after_rows_index_the_snapshot() {
        use egui::{Event, PointerButton, Pos2, vec2};

        let mut tracks = vec![track("playing"), track("chosen")];
        for i in 0..42 {
            tracks.push(track(&format!("radio-{i}")));
        }
        let chosen: HashSet<String> = ["playing", "chosen"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut q = PlayQueue::new(7);
        q.restore_session(tracks, Some(0), None, false, Some(&chosen));
        assert_eq!(q.tracks().len(), 44);

        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let palette = crate::theme::Palette::dark();

        let mut t = 0.0;
        let clear_rect = std::cell::Cell::new(None);
        let mut action = None;
        let mut pass = |events: Vec<Event>, q: &PlayQueue| {
            t += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let upcoming = q.upcoming(RepeatMode::Off, Some(&chosen));
                let own = q
                    .chosen_before_radio(RepeatMode::Off, Some(&chosen))
                    .min(upcoming.len());
                let (mine, radio) = upcoming.split_at(own);
                let (picked, rect) = next_up_controls(ui, &palette, "Next up", None, true);
                clear_rect.set(rect);
                action = picked;
                // Both slices still index `q.tracks()` cleanly on the click frame (including 43).
                for &index in mine.iter().chain(radio.iter()) {
                    let _ = &q.tracks()[index];
                }
            })
            .drop_without_applying_deltas();
        };

        pass(vec![], &q);
        let pos = clear_rect.get().expect("clear button laid out").center();
        pass(
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &q,
        );
        assert_eq!(action, Some(HeaderAction::Clear));
        assert_eq!(
            q.tracks().len(),
            44,
            "queue must not shrink before rows finish"
        );

        // Deferred action runs after the rows finish.
        assert_eq!(q.clear_up_next(RepeatMode::Off, Some(&chosen)), 1);
        assert_eq!(q.tracks().len(), 43);
    }
}
