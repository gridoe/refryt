//! The signed-in user's library: songs, artists, albums, playlists — and Local, which needs
//! neither a sign-in nor a server round trip (see `local.rs`'s own doc comment).

use crate::api::LibrarySection;
use crate::app::{App, LibrarySort, RailFilter, Route};
use crate::auth::AuthState;
use crate::theme;
use crate::ui::{ListClick, art_texture, card_is_visible, centered, failed, track_rows};
use crate::widgets;

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    // An open folder or album of local files is a page of its own, headed as a playlist is.
    if app.in_local_folder() {
        crate::ui::local::place_page(app, ui);
        return;
    }
    // The title scrolls away with the page rather than staying pinned over it.
    crate::ui::page_scroll(app, "library").show(ui, |ui| {
        crate::ui::page_title(ui, &app.palette, "Your library");
        // One section at a time, as the site does. Stacking all five down one page is what left
        // the sidebar duplicating them, and it made every section a scroll away from the sort.
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            for filter in RailFilter::ALL {
                if widgets::chip(ui, &app.palette, filter.label(), app.rail_filter == filter)
                    .clicked()
                {
                    picked = Some(filter);
                }
            }
        });
        if let Some(filter) = picked {
            app.rail_filter = filter;
        }
        ui.add_space(10.0);

        // Local needs no sign-in and no server round trip (see `local.rs`'s own doc comment),
        // so it has to be reachable before the auth check below — otherwise a signed-out user
        // could never see their own local files.
        if app.rail_filter == RailFilter::Local {
            crate::ui::local::tab(app, ui);
            return;
        }
        // Downloads are on disk, so they need neither sign-in nor a server round trip either.
        if app.rail_filter == RailFilter::Downloads {
            downloads_list(app, ui);
            return;
        }

        match &app.auth {
            AuthState::SignedIn { .. } => content(app, ui),
            AuthState::Checking => centered(app, ui, "Checking your saved session…"),
            // The session could not be checked for want of a connection — not signed out, so
            // no sign-in prompt; the banner above says why, and Downloads still works.
            AuthState::Failed(_) if app.offline => {
                centered(app, ui, "Your library loads once you're back online.")
            }
            _ => prompt(app, ui),
        }
    });
}

/// Placeholders in the shape of whichever section is selected.
fn skeletons(app: &App, ui: &mut egui::Ui) {
    match app.rail_filter {
        RailFilter::Songs => widgets::skeleton_rows(ui, &app.palette, 8),
        // Artists are round here, as their cards are.
        RailFilter::Artists => {
            widgets::skeleton_grid(ui, &app.palette, 3, widgets::ArtShape::Circle)
        }
        RailFilter::Playlists | RailFilter::Albums => {
            widgets::skeleton_grid(ui, &app.palette, 3, widgets::ArtShape::Square)
        }
        // Local never shows this: it has its own loading state (`app.local_scanning`), since
        // it isn't gated by `library_loading`/`library_loaded` at all.
        RailFilter::Local | RailFilter::Downloads => widgets::skeleton_rows(ui, &app.palette, 8),
    }
}

fn prompt(app: &mut App, ui: &mut egui::Ui) {
    ui.label(
        egui::RichText::new("Sign in to see your library.")
            .font(theme::regular(13.0))
            .color(app.palette.secondary),
    );
    ui.add_space(12.0);
    if widgets::pill_button(ui, &app.palette, "Sign in").clicked() {
        app.sign_in();
    }
}

fn content(app: &mut App, ui: &mut egui::Ui) {
    // Skeletons are shaped like the section the chips are already showing, since Songs is a
    // list and the other three are grids: a page that loads as rows and lands as cards jumps.
    if app.library_loading {
        skeletons(app, ui);
        return;
    }
    if let Some(err) = app.library_error.clone() {
        failed(app, ui, err, App::retry_route);
        return;
    }
    if !app.library_loaded {
        // The safety net in App will have fired the fetch; skeletons, not nothing.
        skeletons(app, ui);
        return;
    }

    let empty = app.library.songs.is_empty()
        && app.library.artists.is_empty()
        && app.library.albums.is_empty()
        && app.library.playlists.is_empty();
    if empty {
        centered(
            app,
            ui,
            "Nothing here yet: songs, albums and playlists you save on YouTube Music \
             will show up here.",
        );
        return;
    }

    match app.rail_filter {
        RailFilter::Songs => {
            if app.library.songs.is_empty() {
                nothing_yet(app, ui, "No saved songs yet.");
            } else {
                sort_row(app, ui);
                song_list(app, ui);
            }
        }
        RailFilter::Artists => {
            if app.library.artists.is_empty() {
                nothing_yet(app, ui, "No saved artists yet.");
            } else {
                artist_grid(app, ui);
            }
        }
        RailFilter::Albums => {
            if app.library.albums.is_empty() {
                nothing_yet(app, ui, "No saved albums yet.");
            } else {
                album_grid(app, ui);
            }
        }
        RailFilter::Playlists => {
            if app.library.playlists.is_empty() {
                nothing_yet(app, ui, "No playlists yet.");
            } else {
                playlist_grid(app, ui);
            }
        }
        // `page()` never calls `content()` for `Local` — handled by `ui::local::tab`
        // before the auth check `content()` sits behind, since Local needs neither.
        RailFilter::Local => unreachable!("Local is intercepted in page() before content()"),
        RailFilter::Downloads => {
            unreachable!("Downloads is intercepted in page() before content()")
        }
    }
}

/// The Library's Downloads tab: the songs saved to `~/Music/refryt`, played from disk. A row's
/// own ••• menu offers Remove download (the menu reads the downloaded set published each frame).
fn downloads_list(app: &mut App, ui: &mut egui::Ui) {
    if app.downloads.entries.is_empty() {
        centered(
            app,
            ui,
            "Nothing downloaded yet. Use a song's ••• menu to save it for offline listening.",
        );
        return;
    }
    let tracks = std::sync::Arc::clone(&app.downloaded_tracks);
    let signed_in = app.signed_in();
    let out = {
        let App {
            palette,
            images,
            backend,
            now,
            library,
            stats,
            liked,
            ..
        } = app;
        crate::ui::track_rows(
            ui,
            palette,
            images,
            backend,
            stats,
            liked,
            now,
            &tracks,
            false,
            None,
            &library.playlists.items,
            signed_in,
            false,
            false,
        )
    };
    if let Some(action) = out.action {
        app.row_action(action);
    }
    match out.click {
        Some(crate::ui::ListClick::Row(i)) => app.start_from(tracks.to_vec(), i),
        Some(crate::ui::ListClick::Link(route)) => app.navigate(route),
        None => {}
    }
}

fn nothing_yet(app: &App, ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .font(theme::regular(13.0))
            .color(app.palette.dim),
    );
}

/// Latest (server order) by default; the rest ask YouTube to resort the whole library. Same
/// plain-icon control as the playlist page's own sort, for the same reason: none of these
/// orders has a colour to show, so a swatch dot would only ever invent one.
fn sort_row(app: &mut App, ui: &mut egui::Ui) {
    const OPTIONS: &[LibrarySort] = &[
        LibrarySort::Latest,
        LibrarySort::NameAsc,
        LibrarySort::NameDesc,
    ];
    ui.horizontal(|ui| {
        let labels: Vec<&'static str> = OPTIONS.iter().map(|s| s.label()).collect();
        if let Some(i) = widgets::icon_dropdown(
            ui,
            &app.palette,
            ui.id().with("library-sort-dropdown"),
            crate::icons::Icon::ArrowUpDown,
            false,
            app.library_sort.label(),
            &labels,
        ) {
            app.sort_library(OPTIONS[i]);
        }
        if app.library_loading {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("…")
                    .font(theme::regular(11.0))
                    .color(app.palette.dim),
            );
        }
    });
    ui.add_space(4.0);
}

fn song_list(app: &mut App, ui: &mut egui::Ui) {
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
        track_rows(
            ui,
            palette,
            images,
            backend,
            stats,
            liked,
            now,
            &library.songs.items,
            false,
            None,
            &library.playlists.items,
            signed_in,
            false,
            false,
        )
    };
    // Ask for the next page once the viewport reaches the end of what we have. Nothing loads that
    // has not been scrolled to, so a 10,000-song library costs the same as a 25-song one until it
    // is looked at.
    if clicked.at_end {
        app.load_more_library(LibrarySection::Songs);
    }
    match clicked.click {
        Some(ListClick::Row(i)) => {
            let songs = app.library.songs.items.clone();
            app.start_from(songs, i);
        }
        Some(ListClick::Link(route)) => app.navigate(route),
        None => {}
    }
    if let Some(action) = clicked.action {
        app.row_action(action);
    }
}

fn artist_grid(app: &mut App, ui: &mut egui::Ui) {
    let mut clicked = None;
    let mut last_visible = false;
    ui.horizontal_wrapped(|ui| {
        let card_w = crate::ui::grid_card_w(ui);
        let count = app.library.artists.len();
        for (i, a) in app.library.artists.items.iter().enumerate() {
            let visible = card_is_visible(ui, card_w, widgets::ArtShape::Circle);
            // The last card being on screen is what "scrolled to the end" means for a grid.
            if visible && i + 1 == count {
                last_visible = true;
            }
            let art = visible
                .then(|| {
                    art_texture(
                        &mut app.images,
                        &app.backend,
                        ui.ctx(),
                        a.thumbnail.as_ref(),
                        card_w - 16.0,
                    )
                })
                .flatten();
            if widgets::art_card(
                ui,
                &app.palette,
                card_w,
                art,
                &a.name,
                a.subscribers.as_deref().unwrap_or(""),
                // Round here too, so an artist looks the same wherever it appears.
                widgets::ArtShape::Circle,
                None,
                false,
                false,
            )
            .response
            .clicked()
            {
                clicked = Some(i);
            }
        }
    });
    if last_visible {
        app.load_more_library(LibrarySection::Artists);
    }
    if let Some(i) = clicked
        && let Some(artist) = app.library.artists.items.get(i)
    {
        let id = artist.id.clone();
        app.navigate(Route::Artist(id));
    }
}

fn album_grid(app: &mut App, ui: &mut egui::Ui) {
    let mut clicked = None;
    let mut played = None;
    let mut last_visible = false;
    ui.horizontal_wrapped(|ui| {
        let card_w = crate::ui::grid_card_w(ui);
        let count = app.library.albums.len();
        for (i, al) in app.library.albums.items.iter().enumerate() {
            let visible = card_is_visible(ui, card_w, widgets::ArtShape::Square);
            // The last card being on screen is what "scrolled to the end" means for a grid.
            if visible && i + 1 == count {
                last_visible = true;
            }
            let art = visible
                .then(|| {
                    art_texture(
                        &mut app.images,
                        &app.backend,
                        ui.ctx(),
                        al.thumbnail.as_ref(),
                        card_w - 16.0,
                    )
                })
                .flatten();
            let mut sub = al.artist.clone();
            if let Some(y) = &al.year {
                sub.push_str(" • ");
                sub.push_str(y);
            }
            let playing = crate::ui::album_active(&app.now, &al.id) && !app.now.paused;
            let card = widgets::art_card(
                ui,
                &app.palette,
                card_w,
                art,
                &al.title,
                &sub,
                widgets::ArtShape::Square,
                None,
                playing,
                false,
            );
            // The corner button plays the album; a click anywhere else opens it.
            if card.play {
                played = Some(i);
            } else if card.response.clicked() {
                clicked = Some(i);
            }
        }
    });
    if last_visible {
        app.load_more_library(LibrarySection::Albums);
    }
    if let Some(i) = played
        && let Some(album) = app.library.albums.items.get(i)
    {
        let id = album.id.clone();
        app.play_album(id);
    }
    if let Some(i) = clicked
        && let Some(album) = app.library.albums.items.get(i)
    {
        let id = album.id.clone();
        app.navigate(Route::Album(id));
    }
}

fn playlist_grid(app: &mut App, ui: &mut egui::Ui) {
    let mut clicked = None;
    let mut played = None;
    let mut last_visible = false;
    ui.horizontal_wrapped(|ui| {
        let card_w = crate::ui::grid_card_w(ui);
        let count = app.library.playlists.len();
        for (i, pl) in app.library.playlists.items.iter().enumerate() {
            let visible = card_is_visible(ui, card_w, widgets::ArtShape::Square);
            // The last card being on screen is what "scrolled to the end" means for a grid.
            if visible && i + 1 == count {
                last_visible = true;
            }
            let art = visible
                .then(|| {
                    art_texture(
                        &mut app.images,
                        &app.backend,
                        ui.ctx(),
                        pl.thumbnail.as_ref(),
                        card_w - 16.0,
                    )
                })
                .flatten();
            // Name only. These are all your own playlists, so the line underneath was either
            // your own account name or a track count — the same shape under all 25 cards, and
            // nothing you pick a playlist by.
            let card = widgets::art_card(
                ui,
                &app.palette,
                card_w,
                art,
                &pl.title,
                "",
                widgets::ArtShape::Square,
                None,
                crate::ui::playlist_active(&app.now, &pl.id) && !app.now.paused,
                false,
            );
            // The corner button plays the playlist; a click anywhere else opens it.
            if card.play {
                played = Some(i);
            } else if card.response.clicked() {
                clicked = Some(i);
            }
        }
    });
    if last_visible {
        app.load_more_library(LibrarySection::Playlists);
    }
    if let Some(i) = played
        && let Some(pl) = app.library.playlists.items.get(i)
    {
        let id = pl.id.clone();
        app.play_playlist(id);
    }
    if let Some(i) = clicked
        && let Some(pl) = app.library.playlists.items.get(i)
    {
        let id = pl.id.clone();
        app.navigate(Route::Playlist(id));
    }
}
