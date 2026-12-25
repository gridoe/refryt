//! "Liked songs" by one artist: the songs of that artist that are in the liked index.
//!
//! The list comes from [`crate::liked::Index`] — a background page-through of Liked Music,
//! cached to disk. There is no liked-by-artist endpoint to fetch, so this page renders what the
//! index knows; `ensure_route_loaded` only has to make sure the right artist is loaded for the
//! name, which is also what Back/Forward and `--page artistliked:<id>` ride.
//!
//! Laid out as a playlist, because that is what it is: a square cover — four of the songs' own
//! covers, the way YouTube tiles a playlist's — "Liked songs" over the artist's linked name and
//! the count, then Play, Shuffle and sort, and rows whose thumbs stay out of sight until
//! hovered, as on Liked Music. Sorting needs no snapshot to get back to Default: the index
//! always holds the served order, and the rows are rebuilt from it every frame.

use crate::app::{App, PlaylistSort};
use crate::ui::{ListClick, PAGE_ART_SIZE, failed, track_rows_quiet};
use crate::widgets;

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    if app.artist_loading {
        crate::ui::skeleton_page_header(
            ui,
            &app.palette,
            crate::ui::HeaderSkeleton {
                kind: crate::ui::HeaderKind::None,
                title: Some("Liked songs"),
                description: false,
                credit_line: false,
                credit_air: 4.0,
                controls: crate::ui::HeaderControls::ShuffleAndSort,
            },
        );
        ui.add_space(10.0);
        widgets::skeleton_track_rows(ui, &app.palette, 8, false);
        return;
    }
    if let Some(err) = app.artist_error.clone() {
        failed(app, ui, err, App::retry_route);
        return;
    }
    let Some(id) = app.artist_id().map(str::to_owned) else {
        return;
    };
    let Some(name) = app.artist.as_ref().map(|a| a.name.clone()) else {
        return;
    };
    let tracks = sorted_tracks(app, &id);
    if tracks.is_empty() {
        let message = if app.liked_scanning {
            "Still reading your liked songs…".to_owned()
        } else {
            format!("No liked songs by {name}.")
        };
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(message)
                    .font(crate::theme::regular(13.0))
                    .color(app.palette.secondary),
            );
        });
        return;
    }

    let covers = crate::ui::covers(&tracks);
    let tint = crate::ui::header_tint(app, &ui.ctx().clone(), covers.first());
    crate::ui::page_scroll(app, "artist-liked").show(ui, |ui| {
        // Tinted from the songs' own covers, as a playlist's header is from its art.
        let top = ui.cursor().min.y;
        crate::ui::header_wash(ui, &app.palette, app.content_rect, top, &tint);
        header(app, ui, &tracks, &covers);
        ui.add_space(10.0);
        track_list(app, ui, &tracks);
    });
}

/// The artist's liked songs in the page's current order. `Default` is the index's own order —
/// recently saved first — and `Reverse` flips it; the rest re-sort by title or duration.
fn sorted_tracks(app: &App, id: &str) -> Vec<crate::model::Track> {
    let mut tracks = app.liked.tracks_for_artist(id);
    match app.artist_liked_sort {
        PlaylistSort::Reverse => tracks.reverse(),
        sort => sort.apply(&mut tracks),
    }
    tracks
}

fn header(
    app: &mut App,
    ui: &mut egui::Ui,
    tracks: &[crate::model::Track],
    covers: &[std::sync::Arc<str>],
) {
    let playing = app.is_playing_any(tracks);
    let shuffled = app.q.is_shuffled();
    let out = {
        let crate::app::App {
            palette,
            images,
            backend,
            artist,
            ..
        } = app;
        let p = *palette;
        let Some(a) = artist.as_ref() else {
            return;
        };
        // The artist rides the meta line as a link, the way a playlist names its owner.
        let owner = crate::model::ArtistLink {
            name: a.name.clone(),
            id: Some(a.id.clone()),
        };
        let mut meta = if tracks.len() == 1 {
            "1 song".to_owned()
        } else {
            format!("{} songs", tracks.len())
        };
        if let Some(length) = crate::ui::total_length(tracks) {
            meta = format!("{meta} • {length}");
        }
        let art_top = ui.cursor().top();
        let out = crate::ui::page_header(
            ui,
            &p,
            images,
            backend,
            crate::ui::PageHeader {
                art_url: covers.first(),
                art_size: PAGE_ART_SIZE,
                circle: false,
                kind_label: "",
                title: "Liked songs",
                description: None,
                artists: &[],
                second_plain: None,
                meta: Some(&meta),
                owner: Some(&owner),
                credit_air: 4.0,
                credit_pt: 13.0,
                play_size: Some(crate::ui::DETAIL_PLAY_PT),
                shuffle: Some(shuffled),
                sort: Some(crate::icons::Icon::ArrowUpDown),
                playing,
                save_in_library: None,
                dots: false,
                salt: "artist-liked-name",
            },
        );
        if covers.len() == 4 {
            crate::ui::paint_tiled_cover(ui, images, &p, backend, out.art_rect, covers);
        }
        ui.add_space(out.art_bottom - art_top + 12.0);
        out
    };
    if let Some(button) = &out.sort {
        let (sort, _) = crate::ui::sort_menu::show(
            ui,
            &app.palette,
            ui.id().with("artist-liked-sort-dropdown"),
            button,
            Some(app.artist_liked_sort),
            None,
        );
        if let Some(sort) = sort {
            app.artist_liked_sort = sort;
        }
    }
    if out.play {
        // Already on this list: the button showed Pause, so this is resume/pause, not a restart.
        if app.queue_matches(tracks) {
            app.toggle_playback();
        } else {
            app.play_collection(tracks.to_vec());
        }
    }
    if out.shuffle {
        app.toggle_shuffle();
    }
    if let Some(route) = out.link {
        app.navigate(route);
    }
}

fn track_list(app: &mut App, ui: &mut egui::Ui, tracks: &[crate::model::Track]) {
    let signed_in = app.signed_in();
    let clicked = {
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
        track_rows_quiet(
            ui,
            palette,
            images,
            backend,
            stats,
            liked,
            now,
            tracks,
            true,
            None,
            &library.playlists.items,
            signed_in,
            false,
            // Songs from across the artist's albums, so each row keeps its own cover.
            false,
            // Every row here is liked; the thumb shows under the pointer, as on Liked Music.
            true,
        )
    };
    match clicked.click {
        Some(ListClick::Row(i)) => app.start_from(tracks.to_vec(), i),
        Some(ListClick::Link(route)) => app.navigate(route),
        None => {}
    }
    if let Some(action) = clicked.action {
        app.row_action(action);
    }
}
