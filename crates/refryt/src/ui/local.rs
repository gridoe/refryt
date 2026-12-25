//! The Library's Local tab: the music in the folders chosen in Settings, browsed by folder, by
//! album or as one list of songs.
//!
//! The whole scan already sits in memory (`local.rs`), so nothing here waits on a server. What
//! the tab shows where it is — the cards, the rows, the counts — is derived once per place and
//! kept in [`ViewCache`], since walking thousands of songs into folders and albums every frame
//! would be real work. A folder or an album opens with the playlist page's own header and rows,
//! so it reads as one of the app's pages rather than a file manager.

use std::sync::Arc;

use crate::app::{App, PlaylistSort};
use crate::model::Track;
use crate::ui::{ListClick, PAGE_ART_SIZE};
use crate::{theme, widgets};

/// How the tab is browsed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Folders,
    Albums,
    Songs,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::Folders, Mode::Albums, Mode::Songs];

    fn label(self) -> &'static str {
        match self {
            Mode::Folders => "Folders",
            Mode::Albums => "Albums",
            Mode::Songs => "Songs",
        }
    }
}

/// Where `--page local…` opens the tab (see `app::local_page`).
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    pub mode: Mode,
    /// A folder within the library: the one open, or in Albums the album's own.
    pub path: Vec<String>,
}

impl Start {
    /// The album to open: the one in `path` tagged with that folder's own name.
    pub(crate) fn album(&self) -> Option<AlbumKey> {
        let name = self.path.last()?.trim().to_lowercase();
        (self.mode == Mode::Albums).then(|| AlbumKey {
            name,
            folder: self.path.clone(),
        })
    }
}

/// One album of local files: its tag and the folder it sits in. The folder is part of it, so
/// two different records that happen to share a name ("Greatest Hits") stay apart.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AlbumKey {
    /// The album tag, lowercase and trimmed.
    name: String,
    /// The album's folder within the library, with a disc folder ("CD1", "Disc 2") taken off the
    /// end, so the discs of one album make one album.
    folder: Vec<String>,
}

/// Where the tab is.
#[derive(Clone, Debug, PartialEq)]
enum Place {
    Folder(Vec<String>),
    Albums,
    Album(AlbumKey),
    Songs,
}

impl Place {
    fn of(app: &App) -> Self {
        match app.local_mode {
            Mode::Folders => Place::Folder(app.local_browse_path.clone()),
            Mode::Albums => app.local_album.clone().map_or(Place::Albums, Place::Album),
            Mode::Songs => Place::Songs,
        }
    }

    fn is_top(&self) -> bool {
        match self {
            Place::Folder(path) => path.is_empty(),
            Place::Albums | Place::Songs => true,
            Place::Album(_) => false,
        }
    }
}

/// A [`View`] and what it was derived from.
pub struct ViewCache {
    generation: u64,
    folders: Vec<String>,
    place: Place,
    sort: PlaylistSort,
    view: Arc<View>,
}

/// What the tab shows where it is.
#[derive(Debug, Default)]
struct View {
    /// The open folder's or album's header. `None` at the top level, which has no name.
    heading: Option<Heading>,
    /// Every song at or below where the tab is, in the chosen order: what Play plays, what the
    /// header counts and what a search looks through.
    all: Vec<Track>,
    /// "12 songs • 47 minutes".
    meta: String,
    /// Subfolders, or albums.
    cards: Vec<Card>,
    /// The rows under the cards, where they are not `all`: in a folder only the songs right in
    /// it, since each subfolder's are a card away and a song should not show twice.
    rows: Option<Vec<Track>>,
    /// The configured folders that could not be found when this was derived.
    missing: Vec<String>,
}

#[derive(Debug)]
struct Heading {
    /// The type line: "Folder" or "Album".
    kind: &'static str,
    title: String,
    /// An album's artist, where its songs name one.
    artist: Option<crate::model::ArtistLink>,
    covers: Vec<Arc<str>>,
}

#[derive(Debug)]
struct Card {
    name: String,
    subtitle: String,
    covers: Vec<Arc<str>>,
    /// In the order the scan gave, for its Play and its menu.
    tracks: Vec<Track>,
    open: Open,
}

#[derive(Clone, Debug, PartialEq)]
enum Open {
    /// A subfolder, by name.
    Folder(String),
    Album(AlbumKey),
}

/// The Local tab, drawn into the Library page under its section chips.
pub(crate) fn tab(app: &mut App, ui: &mut egui::Ui) {
    if app.settings.local_folders.is_empty() {
        if note_with_button(
            app,
            ui,
            "Add a folder of your music to see it here.",
            "Add folder",
        ) {
            let ctx = ui.ctx().clone();
            crate::ui::settings::add_local_folder(app, &ctx);
        }
        return;
    }
    if app.local_scanning {
        skeleton(app, ui);
        return;
    }
    if let Some(err) = app.local_scan_error.clone() {
        crate::ui::failed(app, ui, err, App::rescan_local);
        return;
    }
    if app.local_tracks.is_empty() {
        let missing = missing_folders(&app.settings.local_folders);
        let text = if missing.len() == app.settings.local_folders.len() {
            "Your music folder can't be found. If it's on a drive, plug it in, then rescan."
        } else {
            "No music found in your folders."
        };
        if note_with_button(app, ui, text, "Rescan") {
            app.rescan_local();
        }
        return;
    }
    let Some(view) = view(app) else {
        if note_with_button(
            app,
            ui,
            "Your music folder can't be found. If it's on a drive, plug it in, then rescan.",
            "Rescan",
        ) {
            app.rescan_local();
        }
        return;
    };
    let place = Place::of(app);

    if place.is_top() {
        mode_chips(app, ui);
        for folder in &view.missing {
            ui.label(
                egui::RichText::new(format!(
                    "Can't find {folder}. If it's on a drive, plug it in, then rescan."
                ))
                .font(theme::regular(12.0))
                .color(app.palette.dim),
            );
        }
    } else {
        breadcrumb(app, ui, &view);
    }
    header(app, ui, &view, &place);

    let needle = app.local_search.needle();
    let opened = cards(app, ui, &view, needle.as_deref());
    let shown_rows = rows(app, ui, &view, &place);
    if needle.is_some() && !opened.any_shown && shown_rows == 0 {
        quiet_line(app, ui, "Nothing matches your search.");
    } else if needle.is_none() && matches!(place, Place::Albums) && view.cards.is_empty() {
        quiet_line(
            app,
            ui,
            "No albums yet: albums come from the songs' album tags.",
        );
    }
    if let Some(open) = opened.open {
        go(app, open);
    }
}

/// Into a subfolder or an album.
fn go(app: &mut App, open: Open) {
    match open {
        Open::Folder(name) => app.local_browse_path.push(name),
        Open::Album(key) => app.local_album = Some(key),
    }
    left_place(app);
}

/// The tab moved somewhere else: what was typed searched the old place, and the new one starts
/// at its top.
fn left_place(app: &mut App) {
    app.local_search.reset();
    app.scroll_to_top = true;
}

/// The cached [`View`] for where the tab is, rebuilt when the scan, the folders, the place or
/// the order change. A folder or album that a rescan took away falls back to the nearest place
/// still there. `None` when no configured folder can be found.
fn view(app: &mut App) -> Option<Arc<View>> {
    let place = Place::of(app);
    if let Some(cache) = &app.local_view_cache
        && cache.generation == app.local_tracks_generation
        && cache.folders == app.settings.local_folders
        && cache.place == place
        && cache.sort == app.local_sort
    {
        return Some(Arc::clone(&cache.view));
    }
    let roots: Vec<std::path::PathBuf> = app
        .settings
        .local_folders
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect();
    if roots.is_empty() {
        return None;
    }
    let entries = entries(&roots, &app.local_tracks);
    let place = match place {
        Place::Folder(path) => {
            let kept = deepest_present(&entries, &path);
            if kept.len() != path.len() {
                app.local_browse_path = kept.clone();
            }
            Place::Folder(kept)
        }
        Place::Album(key)
            if !entries
                .iter()
                .any(|e| album_key(&app.local_tracks, e).as_ref() == Some(&key)) =>
        {
            app.local_album = None;
            Place::Albums
        }
        other => other,
    };
    let mut view = build(&app.local_tracks, &entries, &place, app.local_sort);
    view.missing = missing_folders(&app.settings.local_folders);
    let view = Arc::new(view);
    app.local_view_cache = Some(ViewCache {
        generation: app.local_tracks_generation,
        folders: app.settings.local_folders.clone(),
        place,
        sort: app.local_sort,
        view: Arc::clone(&view),
    });
    Some(view)
}

/// Every local song's folder within the library (its path under whichever configured folder
/// holds it, as segments, the file name left off), with its place in `tracks`.
fn entries(roots: &[std::path::PathBuf], tracks: &[Track]) -> Vec<(Vec<String>, usize)> {
    tracks
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let path = t.local_path.as_ref()?;
            let root = roots.iter().find(|r| path.starts_with(r))?;
            let rel = path.strip_prefix(root).ok()?;
            let mut segs: Vec<String> = rel
                .iter()
                .map(|c| c.to_string_lossy().into_owned())
                .collect();
            segs.pop();
            Some((segs, i))
        })
        .collect()
}

/// The configured folders that are not there: a drive unplugged, a folder moved.
fn missing_folders(folders: &[String]) -> Vec<String> {
    folders
        .iter()
        .filter(|f| !std::path::Path::new(f).is_dir())
        .cloned()
        .collect()
}

/// The longest start of `path` that still holds songs.
fn deepest_present(entries: &[(Vec<String>, usize)], path: &[String]) -> Vec<String> {
    let mut keep = path.len();
    while keep > 0
        && !entries
            .iter()
            .any(|(segs, _)| segs.starts_with(&path[..keep]))
    {
        keep -= 1;
    }
    path[..keep].to_vec()
}

/// Whether a folder is one disc of an album: "CD1", "CD 2", "Disc 1", "disk-03".
fn is_disc_folder(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    let Some(rest) = ["disc", "disk", "cd"]
        .iter()
        .find_map(|p| lower.strip_prefix(p))
    else {
        return false;
    };
    let digits = rest.trim_start_matches([' ', '.', '_', '-']);
    !digits.is_empty() && digits.len() <= 3 && digits.chars().all(|c| c.is_ascii_digit())
}

/// The album a song belongs to, or `None` for a song with no album tag.
fn album_key(tracks: &[Track], (segs, i): &(Vec<String>, usize)) -> Option<AlbumKey> {
    let name = tracks.get(*i)?.album.as_deref()?.trim().to_lowercase();
    if name.is_empty() {
        return None;
    }
    let mut folder = segs.clone();
    if folder.last().is_some_and(|f| is_disc_folder(f)) {
        folder.pop();
    }
    Some(AlbumKey { name, folder })
}

/// The songs at `indices`, in the order asked for. `Default` keeps the order they came in.
fn ordered(tracks: &[Track], indices: &[usize], sort: PlaylistSort) -> Vec<Track> {
    let mut out: Vec<Track> = indices
        .iter()
        .filter_map(|&i| tracks.get(i).cloned())
        .collect();
    match sort {
        PlaylistSort::Default => {}
        PlaylistSort::Reverse => out.reverse(),
        other => other.apply(&mut out),
    }
    out
}

/// One run of a name, for ordering names as people read them.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum NamePart {
    Number(u64),
    Text(String),
}

/// A name's ordering key: "Disc 2" before "Disc 10", and case ignored.
fn natural_key(name: &str) -> Vec<NamePart> {
    let mut parts = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(&c) = chars.peek() {
        let digit = c.is_ascii_digit();
        let mut run = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() != digit {
                break;
            }
            run.push(c);
            chars.next();
        }
        parts.push(match run.parse() {
            Ok(n) if digit => NamePart::Number(n),
            _ => NamePart::Text(run.to_lowercase()),
        });
    }
    parts
}

/// "1 song", "12 songs".
fn count_text(n: usize) -> String {
    if n == 1 {
        "1 song".to_owned()
    } else {
        format!("{n} songs")
    }
}

/// The header's count and length: "12 songs • 47 minutes".
fn meta_text(tracks: &[Track]) -> String {
    let count = count_text(tracks.len());
    match crate::ui::total_length(tracks) {
        Some(length) => format!("{count} • {length}"),
        None => count,
    }
}

/// An album's artist: the one its songs name, or "Various artists" where they name several.
fn album_artist(tracks: &[Track]) -> Option<String> {
    let mut names = tracks
        .iter()
        .filter_map(|t| t.artists.first().map(|a| a.name.trim()))
        .filter(|n| !n.is_empty());
    let first = names.next()?;
    Some(if names.all(|n| n.eq_ignore_ascii_case(first)) {
        first.to_owned()
    } else {
        "Various artists".to_owned()
    })
}

/// What the tab shows at `place`.
fn build(
    tracks: &[Track],
    entries: &[(Vec<String>, usize)],
    place: &Place,
    sort: PlaylistSort,
) -> View {
    match place {
        Place::Folder(path) => {
            let depth = path.len();
            let mut under = Vec::new();
            let mut direct = Vec::new();
            let mut subfolders: Vec<(String, Vec<usize>)> = Vec::new();
            for (segs, i) in entries {
                if !segs.starts_with(path) {
                    continue;
                }
                under.push(*i);
                match segs.get(depth) {
                    None => direct.push(*i),
                    Some(name) => match subfolders.iter_mut().find(|(n, _)| n == name) {
                        Some((_, inside)) => inside.push(*i),
                        None => subfolders.push((name.clone(), vec![*i])),
                    },
                }
            }
            subfolders.sort_by_cached_key(|(name, _)| natural_key(name));
            let cards = subfolders
                .into_iter()
                .map(|(name, inside)| {
                    let tracks = ordered(tracks, &inside, PlaylistSort::Default);
                    Card {
                        subtitle: count_text(tracks.len()),
                        covers: crate::ui::covers(&tracks),
                        open: Open::Folder(name.clone()),
                        name,
                        tracks,
                    }
                })
                .collect();
            let all = ordered(tracks, &under, sort);
            let heading = path.last().map(|name| Heading {
                kind: "Folder",
                title: name.clone(),
                artist: None,
                covers: crate::ui::covers(&ordered(tracks, &under, PlaylistSort::Default)),
            });
            View {
                heading,
                meta: meta_text(&all),
                rows: Some(ordered(tracks, &direct, sort)),
                all,
                cards,
                missing: Vec::new(),
            }
        }
        Place::Albums => {
            let mut albums: Vec<(AlbumKey, Vec<usize>)> = Vec::new();
            let mut at: std::collections::HashMap<AlbumKey, usize> =
                std::collections::HashMap::new();
            for entry in entries {
                let Some(key) = album_key(tracks, entry) else {
                    continue;
                };
                match at.get(&key) {
                    Some(&k) => albums[k].1.push(entry.1),
                    None => {
                        at.insert(key.clone(), albums.len());
                        albums.push((key, vec![entry.1]));
                    }
                }
            }
            albums.sort_by_cached_key(|(key, _)| (natural_key(&key.name), key.folder.clone()));
            let cards: Vec<Card> = albums
                .into_iter()
                .map(|(key, inside)| {
                    let tracks = ordered(tracks, &inside, PlaylistSort::Default);
                    let name = album_title(&tracks, &key);
                    Card {
                        subtitle: album_artist(&tracks).unwrap_or_else(|| count_text(tracks.len())),
                        covers: crate::ui::covers(&tracks),
                        open: Open::Album(key),
                        name,
                        tracks,
                    }
                })
                .collect();
            let every: Vec<usize> = entries.iter().map(|(_, i)| *i).collect();
            let all = ordered(tracks, &every, sort);
            let albums = match cards.len() {
                1 => "1 album".to_owned(),
                n => format!("{n} albums"),
            };
            View {
                heading: None,
                meta: format!("{albums} • {}", meta_text(&all)),
                rows: Some(Vec::new()),
                all,
                cards,
                missing: Vec::new(),
            }
        }
        Place::Album(key) => {
            let inside: Vec<usize> = entries
                .iter()
                .filter(|e| album_key(tracks, e).as_ref() == Some(key))
                .map(|(_, i)| *i)
                .collect();
            let given = ordered(tracks, &inside, PlaylistSort::Default);
            let all = ordered(tracks, &inside, sort);
            View {
                heading: Some(Heading {
                    kind: "Album",
                    title: album_title(&given, key),
                    artist: album_artist(&given)
                        .map(|name| crate::model::ArtistLink { name, id: None }),
                    covers: crate::ui::covers(&given),
                }),
                meta: meta_text(&all),
                rows: None,
                all,
                cards: Vec::new(),
                missing: Vec::new(),
            }
        }
        Place::Songs => {
            let every: Vec<usize> = entries.iter().map(|(_, i)| *i).collect();
            let all = ordered(tracks, &every, sort);
            View {
                heading: None,
                meta: meta_text(&all),
                rows: None,
                all,
                cards: Vec::new(),
                missing: Vec::new(),
            }
        }
    }
}

/// An album's name as its first song's tag writes it, rather than the lowercase key.
fn album_title(tracks: &[Track], key: &AlbumKey) -> String {
    tracks
        .iter()
        .find_map(|t| t.album.as_deref().map(str::trim))
        .unwrap_or(&key.name)
        .to_owned()
}

/// Placeholders in the shape of what the mode shows.
fn skeleton(app: &App, ui: &mut egui::Ui) {
    match app.local_mode {
        Mode::Songs => widgets::skeleton_track_rows(ui, &app.palette, 8, false),
        Mode::Folders | Mode::Albums => {
            widgets::skeleton_grid(ui, &app.palette, 2, widgets::ArtShape::Square)
        }
    }
}

/// A short line a third of the way down, with one button under it. Returns whether it was
/// clicked.
fn note_with_button(app: &App, ui: &mut egui::Ui, text: &str, button: &str) -> bool {
    ui.add_space((ui.available_height() * 0.25).max(24.0));
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        ui.set_max_width(ui.available_width().min(460.0));
        ui.label(
            egui::RichText::new(text)
                .font(theme::regular(13.0))
                .color(app.palette.secondary),
        );
        ui.add_space(12.0);
        clicked = widgets::outline_button(ui, &app.palette, button).clicked();
    });
    clicked
}

/// A quiet line at the rows' inset, for what a list has to say about itself.
fn quiet_line(app: &App, ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(theme::ROW_LEFT_INSET);
        ui.label(
            egui::RichText::new(text)
                .font(theme::regular(12.0))
                .color(app.palette.dim),
        );
    });
    ui.add_space(6.0);
}

fn mode_chips(app: &mut App, ui: &mut egui::Ui) {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        for mode in Mode::ALL {
            if widgets::chip(ui, &app.palette, mode.label(), app.local_mode == mode).clicked() {
                picked = Some(mode);
            }
        }
    });
    if let Some(mode) = picked
        && mode != app.local_mode
    {
        app.local_mode = mode;
        app.local_album = None;
        left_place(app);
    }
    ui.add_space(4.0);
}

/// The crumbs before the last, each opening the place it names: `Local` is the top.
fn crumbs(app: &App, view: &View) -> Vec<String> {
    let mut parts = vec!["Local".to_owned()];
    match app.local_mode {
        Mode::Folders => parts.extend(app.local_browse_path.iter().cloned()),
        Mode::Albums | Mode::Songs => {
            if let Some(h) = &view.heading {
                parts.push(h.title.clone());
            }
        }
    }
    parts
}

/// Where clicking crumb `i` of a folder path goes: `0` is the top, `1` the first folder, and so
/// on — into the folder named, not out of it.
fn crumb_target(path: &[String], i: usize) -> Vec<String> {
    path[..i.min(path.len())].to_vec()
}

/// "Local › Radiohead › In Rainbows": quiet text, every part but the last a link.
fn breadcrumb(app: &mut App, ui: &mut egui::Ui, view: &View) {
    let parts = crumbs(app, view);
    let p = app.palette;
    let font = theme::regular(13.0);
    // A long folder name is cut rather than left to push the rest of the trail off the card.
    let widest = (ui.available_width() * 0.5).clamp(80.0, 260.0);
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let last = parts.len() - 1;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                ui.label(egui::RichText::new("›").font(font.clone()).color(p.dim));
            }
            let shown = widgets::truncate_to(ui, part, font.clone(), widest);
            if i == last {
                ui.label(egui::RichText::new(shown).font(font.clone()).color(p.text));
                continue;
            }
            let r = ui.add(
                egui::Label::new(
                    egui::RichText::new(shown)
                        .font(font.clone())
                        .color(p.secondary),
                )
                .sense(egui::Sense::click()),
            );
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter().hline(
                    r.rect.x_range(),
                    r.rect.bottom() - 1.0,
                    egui::Stroke::new(1.0, p.secondary),
                );
            }
            if r.clicked() {
                clicked = Some(i);
            }
        }
    });
    if let Some(i) = clicked {
        match app.local_mode {
            Mode::Folders => app.local_browse_path = crumb_target(&app.local_browse_path, i),
            Mode::Albums | Mode::Songs => app.local_album = None,
        }
        left_place(app);
    }
    ui.add_space(4.0);
}

/// The top level's Play: the player bar's size, since there it heads a list rather than a page.
const COMPACT_PLAY_PT: f32 = 40.0;

/// The open folder's or album's header, as a playlist's; at the top level just its controls and
/// the count, so the folders start near the top.
fn header(app: &mut App, ui: &mut egui::Ui, view: &View, place: &Place) {
    let shuffled = app.q.is_shuffled();
    let playing = app.is_playing_any(&view.all);
    // Sorting is for songs: the albums grid keeps its alphabetical order.
    let sortable = !matches!(place, Place::Albums);
    let search_hint = match place {
        Place::Folder(path) if !path.is_empty() => "Search in folder",
        Place::Album(_) => "Search in album",
        _ => "Search your music",
    };
    let save_name = view
        .heading
        .as_ref()
        .map_or("Local files", |h| h.title.as_str())
        .to_owned();
    let signed_in = app.signed_in();
    let (play, shuffle, sort, menu_action, anchor) = {
        let App {
            palette,
            images,
            backend,
            library,
            ..
        } = &mut *app;
        let p = *palette;
        let buttons = crate::ui::HeaderButtons {
            play_size: Some(if view.heading.is_some() {
                crate::ui::DETAIL_PLAY_PT
            } else {
                COMPACT_PLAY_PT
            }),
            playing,
            shuffle: Some(shuffled),
            save_in_library: None,
            sort: sortable.then_some(crate::icons::Icon::ArrowUpDown),
            dots: true,
        };
        let (row, anchor) = match &view.heading {
            Some(h) => {
                let top = ui.cursor().top();
                let out = crate::ui::page_header(
                    ui,
                    &p,
                    images,
                    backend,
                    crate::ui::PageHeader {
                        art_url: h.covers.first(),
                        art_size: PAGE_ART_SIZE,
                        circle: false,
                        kind_label: h.kind,
                        title: &h.title,
                        description: None,
                        artists: h.artist.as_slice(),
                        second_plain: None,
                        meta: Some(&view.meta),
                        owner: None,
                        credit_air: 4.0,
                        credit_pt: 13.0,
                        play_size: buttons.play_size,
                        shuffle: buttons.shuffle,
                        sort: buttons.sort,
                        playing,
                        save_in_library: None,
                        dots: true,
                        salt: "local-header",
                    },
                );
                if h.covers.len() == 4 {
                    crate::ui::paint_tiled_cover(ui, images, &p, backend, out.art_rect, &h.covers);
                } else if h.covers.is_empty() {
                    widgets::paint_folder_art(ui, &p, out.art_rect);
                }
                ui.add_space(out.art_bottom - top + 12.0);
                let anchor = out.controls_end.unwrap_or(out.art_rect.right_center());
                ((out.play, out.shuffle, out.sort, out.dots), anchor)
            }
            None => {
                let top_left = ui.cursor().min + egui::vec2(0.0, 6.0);
                let row = crate::ui::header_controls(
                    ui,
                    &p,
                    top_left,
                    ui.available_width() - 8.0,
                    buttons,
                );
                // Cut short rather than run under the search at a narrow width.
                let meta_x = row.end.x + 12.0;
                let room = ui.max_rect().right()
                    - crate::ui::playlist_search::INSET
                    - crate::ui::playlist_search::BUTTON
                    - 12.0
                    - meta_x;
                let meta =
                    widgets::truncate_to(ui, &view.meta, theme::regular(13.0), room.max(0.0));
                let meta_end = ui
                    .painter()
                    .text(
                        egui::pos2(meta_x, row.end.y),
                        egui::Align2::LEFT_CENTER,
                        meta,
                        theme::regular(13.0),
                        p.secondary,
                    )
                    .right();
                ui.add_space(row.rect.height() + 6.0 + 10.0);
                let anchor = egui::pos2(meta_end, row.end.y);
                ((row.play, row.shuffle, row.sort, row.dots), anchor)
            }
        };
        let (play, shuffle, sort, dots) = row;
        let menu_action = dots.as_ref().and_then(|dots| {
            widgets::page_menu(
                ui,
                &p,
                dots,
                widgets::PageMenu {
                    page_id: "local",
                    tracks: &view.all,
                    artist_id: None,
                    playlists: &library.playlists.items,
                    signed_in,
                    share_url: String::new(),
                    has_info: false,
                    manage: false,
                    remove_from_library: false,
                    context_only: false,
                    radio_id: None,
                    save_as_new: Some(&save_name),
                    tracks_pending: None,
                    rescan: true,
                },
            )
        });
        (play, shuffle, sort, menu_action, anchor)
    };

    let right = ui.max_rect().right() - crate::ui::playlist_search::INSET;
    app.local_search.show(
        ui,
        &app.palette,
        right,
        anchor.y,
        right - anchor.x - 12.0,
        search_hint,
    );
    if play {
        if app.queue_matches(&view.all) {
            app.toggle_playback();
        } else {
            app.play_collection(view.all.clone());
        }
    }
    if shuffle {
        app.toggle_shuffle();
    }
    if let Some(button) = &sort {
        let (picked, _) = crate::ui::sort_menu::show(
            ui,
            &app.palette,
            ui.id().with("local-sort-dropdown"),
            button,
            Some(app.local_sort),
            None,
        );
        if let Some(sort) = picked {
            app.local_sort = sort;
        }
    }
    if let Some(action) = menu_action {
        app.row_action(action);
    }
}

/// What the card grid reports.
struct CardsOutcome {
    open: Option<Open>,
    /// Whether any card was left by the search.
    any_shown: bool,
}

/// The subfolders or albums, as cards with the art inside them.
fn cards(app: &mut App, ui: &mut egui::Ui, view: &View, needle: Option<&str>) -> CardsOutcome {
    let shown: Vec<&Card> = view
        .cards
        .iter()
        .filter(|c| {
            needle.is_none_or(|n| {
                c.name.to_lowercase().contains(n) || c.subtitle.to_lowercase().contains(n)
            })
        })
        .collect();
    let mut outcome = CardsOutcome {
        open: None,
        any_shown: !shown.is_empty(),
    };
    if shown.is_empty() {
        return outcome;
    }
    // The song playing, if it is: a card holding it shows Pause.
    let live = app
        .now
        .track
        .as_ref()
        .filter(|t| app.is_playing_any(std::slice::from_ref(*t)))
        .map(|t| t.video_id.clone());
    let signed_in = app.signed_in();
    let mut play = None;
    let mut action = None;
    {
        let App {
            palette,
            images,
            backend,
            library,
            ..
        } = &mut *app;
        ui.horizontal_wrapped(|ui| {
            let card_w = crate::ui::grid_card_w(ui);
            let art_w = card_w - 16.0;
            for card in &shown {
                let visible = crate::ui::card_is_visible(ui, card_w, widgets::ArtShape::Square);
                // Fetched only for cards on screen: a library of a thousand albums must not ask
                // for a thousand covers at once.
                let mut textures: [Option<egui::TextureHandle>; 4] = Default::default();
                let tiled = card.covers.len() == 4;
                if visible {
                    let size = if tiled { art_w / 2.0 } else { art_w };
                    for (slot, url) in textures.iter_mut().zip(&card.covers) {
                        *slot = crate::ui::art_texture(images, backend, ui.ctx(), Some(url), size)
                            .cloned();
                    }
                }
                let art = if tiled {
                    widgets::FolderArt::Tiles(textures.each_ref().map(Option::as_ref))
                } else if card.covers.is_empty() {
                    widgets::FolderArt::Glyph
                } else {
                    widgets::FolderArt::One(textures[0].as_ref())
                };
                let playing = live
                    .as_deref()
                    .is_some_and(|id| card.tracks.iter().any(|t| t.video_id == id));
                let id = match &card.open {
                    Open::Folder(name) => format!("local-folder:{name}"),
                    Open::Album(key) => {
                        format!("local-album:{}:{}", key.folder.join("/"), key.name)
                    }
                };
                let click = widgets::folder_card(
                    ui,
                    palette,
                    card_w,
                    &card.name,
                    &card.subtitle,
                    art,
                    playing,
                    widgets::PageMenu {
                        page_id: &id,
                        tracks: &card.tracks,
                        artist_id: None,
                        playlists: &library.playlists.items,
                        signed_in,
                        share_url: String::new(),
                        has_info: false,
                        manage: false,
                        remove_from_library: false,
                        context_only: true,
                        radio_id: None,
                        save_as_new: Some(card.name.as_str()),
                        tracks_pending: None,
                        rescan: false,
                    },
                );
                if click.play {
                    play = Some(card.tracks.clone());
                } else if click.response.clicked() {
                    outcome.open = Some(card.open.clone());
                }
                if let Some(a) = click.action {
                    action = Some(a);
                }
            }
        });
    }
    ui.add_space(8.0);
    if let Some(tracks) = play {
        if app.queue_matches(&tracks) {
            app.toggle_playback();
        } else {
            app.play_collection(tracks);
        }
    }
    if let Some(action) = action {
        app.row_action(action);
    }
    outcome
}

/// The songs, through the rows every list in the app uses. A search looks through everything
/// at or below where the tab is, not only the rows showing. Returns how many rows were drawn.
fn rows(app: &mut App, ui: &mut egui::Ui, view: &View, place: &Place) -> usize {
    let filtering = app.local_search.filtering();
    let list: &[Track] = if filtering {
        &view.all
    } else {
        view.rows.as_deref().unwrap_or(&view.all)
    };
    // An album's rows are all the header's own cover and album, as on an album page.
    let in_album = matches!(place, Place::Album(_));
    let signed_in = app.signed_in();
    let (outcome, shown, hits) = {
        let App {
            palette,
            images,
            backend,
            stats,
            liked,
            now,
            library,
            local_search,
            ..
        } = &mut *app;
        let hits: Option<Vec<usize>> = if filtering {
            local_search.matches(list).map(<[usize]>::to_vec)
        } else {
            None
        };
        let shown = hits.as_ref().map_or(list.len(), Vec::len);
        if shown == 0 {
            return 0;
        }
        let place_of = |k: usize| hits.as_ref().map_or(k, |h| h[k]);
        let playlists = &library.playlists.items;
        let outcome = ui
            .push_id("local-rows", |ui| {
                crate::ui::spec_rows(ui, palette, images, backend, stats, liked, shown, |k| {
                    let i = place_of(k);
                    crate::ui::track_spec(
                        &list[i],
                        Some(i + 1),
                        now,
                        None,
                        playlists,
                        signed_in,
                        in_album,
                        in_album,
                        false,
                    )
                })
            })
            .inner;
        (outcome, shown, hits)
    };
    match outcome.click {
        Some(ListClick::Row(k)) => {
            let i = hits.as_ref().map_or(k, |h| h[k]);
            app.start_from(list.to_vec(), i);
        }
        Some(ListClick::Link(route)) => app.navigate(route),
        None => {}
    }
    if let Some(action) = outcome.action {
        app.row_action(action);
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, album: Option<&str>, artist: Option<&str>, secs: u64) -> Track {
        Track {
            video_id: title.to_owned(),
            title: title.to_owned(),
            artists: artist
                .map(|a| vec![crate::model::ArtistLink::plain(a)])
                .unwrap_or_default(),
            album: album.map(str::to_owned),
            album_id: None,
            duration: Some(secs),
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

    fn segs(path: &[&str]) -> Vec<String> {
        path.iter().map(|s| (*s).to_owned()).collect()
    }

    fn titles(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn a_crumb_goes_into_the_folder_it_names() {
        let path = segs(&["Radiohead", "In Rainbows"]);
        assert_eq!(
            crumb_target(&path, 0),
            Vec::<String>::new(),
            "Local is the top"
        );
        assert_eq!(crumb_target(&path, 1), segs(&["Radiohead"]));
    }

    #[test]
    fn names_are_ordered_as_read() {
        let mut names = ["Album 10", "album 9", "Album 1", "B"];
        names.sort_by_cached_key(|n| natural_key(n));
        assert_eq!(names, ["Album 1", "album 9", "Album 10", "B"]);
    }

    #[test]
    fn disc_folders_are_told_from_others() {
        for disc in ["CD1", "cd 2", "Disc 1", "disc-03", "Disk 2"] {
            assert!(is_disc_folder(disc), "{disc}");
        }
        for other in ["CDs", "Discovery", "Disc", "In Rainbows", "cd 1999 live x"] {
            assert!(!is_disc_folder(other), "{other}");
        }
    }

    /// A folder's songs are counted at every depth below it, its subfolders are sorted cards
    /// carrying everything inside them, and only its own songs are rows.
    #[test]
    fn a_folder_counts_everything_below_and_lists_only_its_own() {
        let tracks = vec![
            track("loose", None, None, 60),
            track("zeta", None, None, 60),
            track("alpha", None, None, 60),
            track("deep", None, None, 3600),
            track("elsewhere", None, None, 60),
        ];
        let entries = vec![
            (segs(&["Music"]), 0),
            (segs(&["Music", "Zeta"]), 1),
            (segs(&["Music", "alpha"]), 2),
            (segs(&["Music", "alpha", "Deep"]), 3),
            (segs(&["Other"]), 4),
        ];
        let view = build(
            &tracks,
            &entries,
            &Place::Folder(segs(&["Music"])),
            PlaylistSort::Default,
        );
        assert_eq!(titles(&view.all), ["loose", "zeta", "alpha", "deep"]);
        assert_eq!(view.meta, "4 songs • 1 hour, 3 minutes");
        assert_eq!(titles(view.rows.as_deref().unwrap()), ["loose"]);
        let names: Vec<&str> = view.cards.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta"]);
        assert_eq!(titles(&view.cards[0].tracks), ["alpha", "deep"]);
        assert_eq!(view.cards[0].subtitle, "2 songs");
        assert_eq!(view.heading.as_ref().unwrap().title, "Music");
    }

    /// The discs of one album are one album; the same name in another folder is another album,
    /// and a song with no album tag is in none.
    #[test]
    fn albums_join_their_disc_folders() {
        let tracks = vec![
            track("Airbag", Some("OK Computer"), Some("Radiohead"), 60),
            track("Polyethylene", Some("OK Computer"), Some("Radiohead"), 60),
            track("Hits A", Some("Greatest Hits"), Some("A"), 60),
            track("Hits B", Some("Greatest Hits"), Some("B"), 60),
            track("Untagged", None, None, 60),
        ];
        let entries = vec![
            (segs(&["Radiohead", "OK Computer", "CD1"]), 0),
            (segs(&["Radiohead", "OK Computer", "CD2"]), 1),
            (segs(&["A"]), 2),
            (segs(&["B"]), 3),
            (segs(&[]), 4),
        ];
        let view = build(&tracks, &entries, &Place::Albums, PlaylistSort::Default);
        let names: Vec<(&str, &str)> = view
            .cards
            .iter()
            .map(|c| (c.name.as_str(), c.subtitle.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Greatest Hits", "A"),
                ("Greatest Hits", "B"),
                ("OK Computer", "Radiohead"),
            ]
        );
        assert_eq!(titles(&view.cards[2].tracks), ["Airbag", "Polyethylene"]);
        assert_eq!(view.all.len(), 5, "Play at the top plays everything");

        let Open::Album(key) = view.cards[2].open.clone() else {
            panic!("an album card opens an album");
        };
        let album = build(&tracks, &entries, &Place::Album(key), PlaylistSort::Default);
        let heading = album.heading.unwrap();
        assert_eq!(
            (heading.kind, heading.title.as_str()),
            ("Album", "OK Computer")
        );
        assert_eq!(heading.artist.unwrap().name, "Radiohead");
        assert_eq!(album.meta, "2 songs • 2 minutes");
    }

    #[test]
    fn an_album_of_many_artists_says_so() {
        let tracks = [
            track("a", Some("X"), Some("One"), 1),
            track("b", Some("X"), Some("Two"), 1),
        ];
        assert_eq!(album_artist(&tracks).as_deref(), Some("Various artists"));
        assert_eq!(album_artist(&tracks[..1]).as_deref(), Some("One"));
        assert_eq!(album_artist(&[track("c", Some("X"), None, 1)]), None);
    }

    /// A card shows one cover, or four from four different albums tiled.
    #[test]
    fn a_card_takes_up_to_four_covers_of_different_albums() {
        let with_cover = |album: &str, url: &str| Track {
            thumbnail: Some(Arc::from(url)),
            ..track(album, Some(album), None, 1)
        };
        let one_album = [with_cover("A", "a1"), with_cover("A", "a2")];
        assert_eq!(crate::ui::covers(&one_album).len(), 1);
        let five = [
            with_cover("A", "a"),
            with_cover("B", "b"),
            with_cover("B", "b2"),
            with_cover("C", "c"),
            with_cover("D", "d"),
            with_cover("E", "e"),
        ];
        let covers = crate::ui::covers(&five);
        let covers: Vec<&str> = covers.iter().map(|c| &**c).collect();
        assert_eq!(covers, ["a", "b", "c", "d"]);
        assert!(crate::ui::covers(&[track("x", None, None, 1)]).is_empty());
    }

    /// A folder a rescan took away falls back to the nearest one still there.
    #[test]
    fn a_vanished_folder_falls_back_to_its_nearest_ancestor() {
        let entries = vec![(segs(&["A", "B"]), 0)];
        assert_eq!(
            deepest_present(&entries, &segs(&["A", "Gone", "X"])),
            segs(&["A"])
        );
        assert_eq!(
            deepest_present(&entries, &segs(&["A", "B"])),
            segs(&["A", "B"])
        );
        assert!(deepest_present(&entries, &segs(&["Gone"])).is_empty());
    }

    #[test]
    fn the_sort_keeps_or_changes_the_given_order() {
        let tracks = vec![
            track("b", None, None, 1),
            track("a", None, None, 1),
            track("c", None, None, 1),
        ];
        let entries = vec![(segs(&[]), 0), (segs(&[]), 1), (segs(&[]), 2)];
        let given = build(&tracks, &entries, &Place::Songs, PlaylistSort::Default);
        assert_eq!(titles(&given.all), ["b", "a", "c"]);
        let by_title = build(&tracks, &entries, &Place::Songs, PlaylistSort::TitleAsc);
        assert_eq!(titles(&by_title.all), ["a", "b", "c"]);
        let reversed = build(&tracks, &entries, &Place::Songs, PlaylistSort::Reverse);
        assert_eq!(titles(&reversed.all), ["c", "a", "b"]);
    }
}
