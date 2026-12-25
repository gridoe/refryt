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
use crate::icons::Icon;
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
    const ALL: [Mode; 3] = [Mode::Folders, Mode::Songs, Mode::Albums];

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
    /// A folder within the library: the one open, or in Albums the album's own. As typed until
    /// [`Start::within`], then headed by the music folder holding it, as `Place::Folder` is.
    pub path: Vec<String>,
}

impl Start {
    /// The same place, its path headed by whichever of the configured `folders` holds it. The
    /// path may also name a configured folder itself.
    pub(crate) fn within(mut self, folders: &[String]) -> Self {
        let Some(first) = self.path.first().cloned() else {
            return self;
        };
        let inside: std::path::PathBuf = self.path.iter().collect();
        if let Some(root) = folders
            .iter()
            .find(|f| std::path::Path::new(f).join(&inside).is_dir())
        {
            self.path.insert(0, root.clone());
        } else if let Some(root) = folders.iter().find(|f| folder_name(f) == first) {
            self.path[0] = root.clone();
        }
        self
    }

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
    /// A music folder as the settings have it, then a segment per folder inside it. Empty is
    /// the list of the music folders.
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
    /// The cover chosen for the open folder, if it has one.
    chosen_cover: Option<widgets::ChosenCover>,
    /// The music folders, on the list of them.
    roots: Vec<Root>,
    /// The configured folders that could not be found when this was derived.
    missing: Vec<String>,
}

/// One of the music folders chosen in Settings, with what the scan found in it.
#[derive(Debug)]
struct Root {
    /// Its path as the settings have it.
    folder: String,
    /// The same path as it is shown.
    shown: String,
    glyph: Icon,
    /// The cover chosen for it, which goes before the glyph.
    cover: Option<(Arc<str>, widgets::ChosenCover)>,
    found: bool,
    meta: String,
    tracks: Vec<Track>,
    /// The folders right inside it.
    cards: Vec<Card>,
}

#[derive(Debug)]
struct Heading {
    /// The type line: "Folder" or "Album".
    kind: &'static str,
    title: String,
    /// An album's artist, where its songs name one.
    artist: Option<crate::model::ArtistLink>,
    covers: Vec<Arc<str>>,
    glyph: Icon,
}

#[derive(Debug)]
struct Card {
    name: String,
    subtitle: String,
    covers: Vec<Arc<str>>,
    /// What stands in for a cover where there is none.
    glyph: Icon,
    /// Whether the cover was chosen for this folder rather than found in it.
    chosen_cover: Option<widgets::ChosenCover>,
    /// In the order the scan gave, for its Play and its menu.
    tracks: Vec<Track>,
    open: Open,
}

#[derive(Clone, Debug, PartialEq)]
enum Open {
    /// A folder, by its whole path (see [`Place::Folder`]).
    Folder(Vec<String>),
    Album(AlbumKey),
}

/// Whether the place on screen has a search: the list of music folders has none.
pub(crate) fn searchable(app: &App) -> bool {
    !app.local_tracks.is_empty() && Place::of(app) != Place::Folder(Vec::new())
}

/// A music folder's own name, for its path in the settings: the whole path where it has none.
pub(crate) fn folder_name(folder: &str) -> &str {
    std::path::Path::new(folder)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(folder)
}

/// Whether a folder or an album is open, rather than the tab's top level.
pub(crate) fn inside(app: &App) -> bool {
    !Place::of(app).is_top() && !app.local_tracks.is_empty()
}

/// Out of the open folder into the one holding it, or out of the open album.
pub(crate) fn up(app: &mut App) {
    match app.local_mode {
        Mode::Folders => {
            app.local_browse_path.pop();
        }
        Mode::Albums | Mode::Songs => app.local_album = None,
    }
    left_place(app);
}

/// Back to the tab's top level, if it is anywhere else.
pub(crate) fn leave(app: &mut App) {
    if inside(app) {
        app.local_browse_path.clear();
        app.local_album = None;
        left_place(app);
    }
}

/// The page of an open folder or album: the tab's content under the wash of its cover's colour,
/// without the Library's title and chips, as a playlist's page is.
pub(crate) fn place_page(app: &mut App, ui: &mut egui::Ui) {
    let cover = view(app)
        .heading
        .as_ref()
        .and_then(|h| h.covers.first().cloned());
    let tint = crate::ui::header_tint(app, &ui.ctx().clone(), cover.as_ref());
    crate::ui::page_scroll(app, "library").show(ui, |ui| {
        let top = ui.cursor().min.y;
        crate::ui::header_wash(ui, &app.palette, app.content_rect, top, &tint);
        // The breadcrumb is a line of text, which needs more air than a cover does.
        ui.add_space(12.0);
        tab(app, ui);
    });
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
            app.backend.pick_music_folder();
        }
        return;
    }
    if Place::of(app) == Place::Folder(Vec::new()) {
        music_folders(app, ui);
        return;
    }
    // First, whatever there is to show: it is the way back to the folders.
    if Place::of(app).is_top() {
        mode_line(app, ui);
    }
    // A rescan keeps what the last one found on screen until it is done.
    if app.local_scanning && app.local_tracks.is_empty() {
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
    let view = view(app);
    let place = Place::of(app);
    if place == Place::Folder(Vec::new()) {
        // The folder that was open went away with the last scan: the list, from the next frame.
        ui.ctx().request_repaint();
        return;
    }

    if place.is_top() {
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
    if place == Place::Albums {
        albums_line(app, ui, &view);
    } else {
        header(app, ui, &view, &place);
    }

    let needle = app.local_search.needle();
    let opened = cards(app, ui, &view.cards, needle.as_deref());
    // The albums are the whole list; the songs in them are the Songs view's.
    let shown_rows = if place == Place::Albums && needle.is_none() {
        0
    } else {
        rows(app, ui, &view, &place)
    };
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
        Open::Folder(path) => app.local_browse_path = path,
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
/// still there.
fn view(app: &mut App) -> Arc<View> {
    let place = Place::of(app);
    if let Some(cache) = &app.local_view_cache
        && cache.generation == app.local_tracks_generation
        && cache.folders == app.settings.local_folders
        && cache.place == place
        && cache.sort == app.local_sort
    {
        return Arc::clone(&cache.view);
    }
    let shelves = shelves(&app.settings.local_folders, &app.local_links);
    let entries = entries(&shelves, &app.local_tracks);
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
    let mut view = if place == Place::Folder(Vec::new()) {
        View {
            roots: app
                .settings
                .local_folders
                .iter()
                .map(|f| {
                    let found = shelves.values().any(|at| at[..] == [f.clone()]);
                    root(&app.local_tracks, &entries, f, found)
                })
                .collect(),
            ..View::default()
        }
    } else {
        build(&app.local_tracks, &entries, &place, app.local_sort)
    };
    view.missing = missing_folders(&app.settings.local_folders);
    wear(
        &mut view,
        &place,
        &worn(&shelves, &app.settings),
        &app.local_tracks,
        &entries,
    );
    let view = Arc::new(view);
    app.local_view_cache = Some(ViewCache {
        generation: app.local_tracks_generation,
        folders: app.settings.local_folders.clone(),
        place,
        sort: app.local_sort,
        view: Arc::clone(&view),
    });
    view
}

/// Where in the tab the real folders on disk are: each music folder, and what the links inside
/// them lead to.
type Shelves = std::collections::HashMap<std::path::PathBuf, Vec<String>>;

fn shelves(folders: &[String], links: &[crate::local::Link]) -> Shelves {
    let mut shelves: Shelves = folders
        .iter()
        .filter_map(|f| Some((std::fs::canonicalize(f).ok()?, vec![f.clone()])))
        .collect();
    let linked: Vec<_> = links
        .iter()
        // One that leads somewhere in the music folders is already listed there.
        .filter(|link| place_in(&shelves, &link.real).is_none())
        .filter_map(|link| {
            let (folder, inside) = folders
                .iter()
                .filter_map(|f| Some((f, link.shown.strip_prefix(f).ok()?)))
                .min_by_key(|(_, inside)| inside.components().count())?;
            Some((link.real.clone(), below(folder, inside)))
        })
        .collect();
    for (real, place) in linked {
        shelves.entry(real).or_insert(place);
    }
    shelves
}

/// Every local song's folder within the library (the music folder holding it, then its path in
/// there as segments, the file name left off), with its place in `tracks`. Where one music
/// folder is inside another, a song counts for the inner one alone.
fn entries(shelves: &Shelves, tracks: &[Track]) -> Vec<(Vec<String>, usize)> {
    tracks
        .iter()
        .enumerate()
        .filter_map(|(i, t)| Some((folder_of(shelves, t.local_path.as_deref()?)?, i)))
        .collect()
}

/// A folder on disk as the tab names it: the music folder holding it, then a segment per folder.
fn place_in(shelves: &Shelves, path: &std::path::Path) -> Option<Vec<String>> {
    // The nearest one: a music folder can be inside another.
    let (at, place) = path
        .ancestors()
        .find_map(|at| Some((at, shelves.get(at)?)))?;
    let mut segs = place.clone();
    segs.extend(names(path.strip_prefix(at).ok()?));
    Some(segs)
}

/// The place of the folder a file is listed in. The file may be a link's target itself, so it is
/// placed whole and then taken off.
fn folder_of(shelves: &Shelves, file: &std::path::Path) -> Option<Vec<String>> {
    let mut place = place_in(shelves, file)?;
    place.pop();
    (!place.is_empty()).then_some(place)
}

fn below(folder: &str, inside: &std::path::Path) -> Vec<String> {
    std::iter::once(folder.to_owned())
        .chain(names(inside))
        .collect()
}

fn names(path: &std::path::Path) -> impl Iterator<Item = String> + '_ {
    path.iter().map(|c| c.to_string_lossy().into_owned())
}

/// Open the folder `file` is in, on the Library's Local tab. False where it is in none of the
/// music folders.
pub(crate) fn show_folder_of(app: &mut App, file: &std::path::Path) -> bool {
    let shelves = shelves(&app.settings.local_folders, &app.local_links);
    let Some(place) = folder_of(&shelves, file) else {
        return false;
    };
    app.navigate(crate::app::Route::Library);
    app.rail_filter = crate::app::RailFilter::Local;
    app.local_mode = Mode::Folders;
    app.local_album = None;
    app.local_browse_path = place;
    left_place(app);
    true
}

/// What a folder shows whatever is in it.
enum Worn {
    /// The cover the listener chose for it.
    Chosen(Arc<str>, widgets::ChosenCover),
    /// refryt's logo where others have the folder glyph: the folder it downloads into.
    Logo,
}

/// The folders with something of their own to show, by their place in the tab (see
/// [`Place::Folder`]).
type WornBy = std::collections::HashMap<Vec<String>, Worn>;

fn worn(shelves: &Shelves, settings: &crate::settings::Settings) -> WornBy {
    let downloads = crate::downloads::dir()
        .and_then(|d| Ok(std::fs::canonicalize(d)?))
        .ok()
        .and_then(|d| place_in(shelves, &d))
        .map(|place| (place, Worn::Logo));
    let chosen = settings.folder_covers.iter().filter_map(|(folder, cover)| {
        let url = Arc::from(format!("{}{cover}", crate::local::COVER_SCHEME));
        let on_songs = settings.folder_covers_on_songs.contains(folder);
        Some((
            place_in(shelves, std::path::Path::new(folder.as_str()))?,
            Worn::Chosen(url, widgets::ChosenCover { on_songs }),
        ))
    });
    // A chosen cover comes last, over the logo.
    downloads.into_iter().chain(chosen).collect()
}

/// The covers a folder takes from its `songs`. A song without one wears the cover chosen for its
/// folder, but that cover is that folder's alone: neither the ones it is in nor the ones inside
/// it show it as theirs.
fn covers_in<'a>(songs: impl Iterator<Item = &'a Track>, worn: &WornBy) -> Vec<Arc<str>> {
    let chosen = |url: &Arc<str>| {
        worn.values()
            .any(|w| matches!(w, Worn::Chosen(c, _) if c == url))
    };
    crate::ui::covers(songs.filter(|t| !t.thumbnail.as_ref().is_some_and(chosen)))
}

/// That goes before whatever the songs inside have.
fn wear(
    view: &mut View,
    place: &Place,
    worn: &WornBy,
    tracks: &[Track],
    entries: &[(Vec<String>, usize)],
) {
    let put = |worn: &Worn, covers: &mut Vec<Arc<str>>, glyph: &mut Icon| match worn {
        Worn::Chosen(url, chosen) => {
            *covers = vec![Arc::clone(url)];
            Some(*chosen)
        }
        Worn::Logo => {
            covers.clear();
            *glyph = Icon::Logo;
            None
        }
    };
    let cards = view
        .roots
        .iter_mut()
        .flat_map(|r| &mut r.cards)
        .chain(&mut view.cards);
    for card in cards {
        if let Open::Folder(path) = &card.open {
            match worn.get(path) {
                Some(worn) => {
                    card.chosen_cover = put(worn, &mut card.covers, &mut card.glyph);
                }
                None => card.covers = covers_in(card.tracks.iter(), worn),
            }
        }
    }
    if let Place::Folder(path) = place
        && let Some(heading) = &mut view.heading
    {
        match worn.get(path) {
            Some(worn) => {
                view.chosen_cover = put(worn, &mut heading.covers, &mut heading.glyph);
            }
            None => {
                let songs = entries
                    .iter()
                    .filter(|(segs, _)| segs.starts_with(path))
                    .filter_map(|(_, i)| tracks.get(*i));
                heading.covers = covers_in(songs, worn);
            }
        }
    }
    for root in &mut view.roots {
        match worn.get(std::slice::from_ref(&root.folder)) {
            Some(Worn::Logo) => root.glyph = Icon::Logo,
            Some(Worn::Chosen(url, chosen)) => root.cover = Some((Arc::clone(url), *chosen)),
            None => {}
        }
    }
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

/// The album a song belongs to, or `None` for a song with no album tag.
fn album_key(tracks: &[Track], (segs, i): &(Vec<String>, usize)) -> Option<AlbumKey> {
    let name = tracks.get(*i)?.album.as_deref()?.trim().to_lowercase();
    if name.is_empty() {
        return None;
    }
    let mut folder = segs.clone();
    if folder
        .last()
        .is_some_and(|f| crate::local::is_disc_folder(f))
    {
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

/// What a folder holds: "628 songs • 2 folders", the folders being those right inside it.
fn holds_text(songs: usize, folders: usize) -> String {
    match folders {
        0 => count_text(songs),
        1 => format!("{} • 1 folder", count_text(songs)),
        n => format!("{} • {n} folders", count_text(songs)),
    }
}

/// [`holds_text`] and how long the songs last.
fn holding_meta(tracks: &[Track], folders: usize) -> String {
    let holds = holds_text(tracks.len(), folders);
    match crate::ui::total_length(tracks) {
        Some(length) => format!("{holds} • {length}"),
        None => holds,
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

/// A music folder's row in the list of them, and the folders right inside it.
fn root(tracks: &[Track], entries: &[(Vec<String>, usize)], folder: &str, found: bool) -> Root {
    let path = [folder.to_owned()];
    let inside: Vec<usize> = entries
        .iter()
        .filter(|(segs, _)| segs.starts_with(&path))
        .map(|(_, i)| *i)
        .collect();
    let inside = ordered(tracks, &inside, PlaylistSort::Default);
    let cards = subfolders(tracks, entries, &path);
    Root {
        folder: folder.to_owned(),
        shown: short_path(
            folder,
            directories::BaseDirs::new()
                .as_ref()
                .and_then(|d| d.home_dir().to_str()),
        ),
        glyph: Icon::Folder,
        cover: None,
        found,
        meta: if inside.is_empty() {
            "No music in it".to_owned()
        } else {
            holding_meta(&inside, cards.len())
        },
        tracks: inside,
        cards,
    }
}

/// The folders right inside `path`, each a card carrying everything below it.
fn subfolders(tracks: &[Track], entries: &[(Vec<String>, usize)], path: &[String]) -> Vec<Card> {
    // Each with its songs, and the names of the folders right inside it.
    type Inside<'a> = (Vec<usize>, std::collections::HashSet<&'a str>);
    let mut found: Vec<(String, Inside<'_>)> = Vec::new();
    let mut at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (segs, i) in entries.iter().filter(|(segs, _)| segs.starts_with(path)) {
        let Some(name) = segs.get(path.len()) else {
            continue;
        };
        let k = *at.entry(name).or_insert_with(|| {
            found.push((name.clone(), Inside::default()));
            found.len() - 1
        });
        let (songs, folders) = &mut found[k].1;
        songs.push(*i);
        folders.extend(segs.get(path.len() + 1).map(String::as_str));
    }
    found.sort_by_cached_key(|(name, _)| natural_key(name));
    found
        .into_iter()
        .map(|(name, (inside, folders))| {
            let tracks = ordered(tracks, &inside, PlaylistSort::Default);
            let mut to = path.to_vec();
            to.push(name.clone());
            Card {
                subtitle: holds_text(tracks.len(), folders.len()),
                covers: crate::ui::covers(&tracks),
                glyph: Icon::Folder,
                chosen_cover: None,
                open: Open::Folder(to),
                name,
                tracks,
            }
        })
        .collect()
}

/// What the tab shows at `place`, but for the list of music folders.
fn build(
    tracks: &[Track],
    entries: &[(Vec<String>, usize)],
    place: &Place,
    sort: PlaylistSort,
) -> View {
    match place {
        Place::Folder(path) => {
            let under: Vec<usize> = entries
                .iter()
                .filter(|(segs, _)| segs.starts_with(path))
                .map(|(_, i)| *i)
                .collect();
            let all = ordered(tracks, &under, sort);
            // A music folder's own are on the list it was opened from; here, its songs.
            let cards = if path.len() > 1 {
                subfolders(tracks, entries, path)
            } else {
                Vec::new()
            };
            let heading = path.last().map(|name| Heading {
                kind: "Folder",
                title: folder_name(name).to_owned(),
                artist: None,
                covers: crate::ui::covers(&ordered(tracks, &under, PlaylistSort::Default)),
                glyph: Icon::Folder,
            });
            View {
                heading,
                meta: holding_meta(&all, cards.len()),
                all,
                cards,
                ..View::default()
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
                        glyph: Icon::Folder,
                        chosen_cover: None,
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
                meta: if cards.is_empty() {
                    albums
                } else {
                    let inside: Vec<Track> =
                        cards.iter().flat_map(|c| &c.tracks).cloned().collect();
                    format!("{albums} • {}", meta_text(&inside))
                },
                all,
                cards,
                ..View::default()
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
                    glyph: Icon::Folder,
                }),
                meta: meta_text(&all),
                all,
                ..View::default()
            }
        }
        Place::Songs => {
            let every: Vec<usize> = entries.iter().map(|(_, i)| *i).collect();
            let all = ordered(tracks, &every, sort);
            View {
                heading: None,
                meta: meta_text(&all),
                all,
                ..View::default()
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

/// The music folders themselves: where they are looked after. Each is a row saying where it is
/// and what was found there, over the folders inside it. No Play, no sort: there is no list of
/// songs here for them to act on, and opening a folder brings both.
fn music_folders(app: &mut App, ui: &mut egui::Ui) {
    mode_line(app, ui);
    if let Some(err) = app.local_scan_error.clone() {
        crate::ui::failed(app, ui, err, App::rescan_local);
        return;
    }
    let view = view(app);
    let mut open = None;
    for (i, root) in view.roots.iter().enumerate() {
        if i > 0 {
            ui.add_space(12.0);
        }
        if root_row(app, ui, root) {
            open = Some(Open::Folder(vec![root.folder.clone()]));
        }
        // Nothing under the row, not even the space for it, or the rows sit unevenly.
        if root.cards.is_empty() || app.settings.local_collapsed.contains(&root.folder) {
            continue;
        }
        ui.add_space(8.0);
        ui.push_id(("local-root", &root.folder), |ui| {
            if let Some(o) = cards(app, ui, &root.cards, None).open {
                open = Some(o);
            }
        });
    }
    if let Some(open) = open {
        go(app, open);
    }
}

const ROOT_ROW_H: f32 = 56.0;
const ROOT_COVER: f32 = 36.0;

/// A path as people write it: `~/Music` for a folder in the home folder.
fn short_path(path: &str, home: Option<&str>) -> String {
    home.filter(|h| !h.is_empty())
        .and_then(|h| std::path::Path::new(path).strip_prefix(h).ok())
        .map_or_else(
            || path.to_owned(),
            |rest| format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        )
}

/// One music folder: its name, where it is and what is in it, a button that shows it in the
/// file manager and a ••• menu. Returns whether it was clicked open.
fn root_row(app: &mut App, ui: &mut egui::Ui, root: &Root) -> bool {
    use widgets::Hint as _;
    let p = app.palette;
    let signed_in = app.signed_in();
    let openable = !root.tracks.is_empty();
    let sense = if openable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width() - 8.0, ROOT_ROW_H), sense);
    let lit = openable && response.contains_pointer();
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(theme::radii().popup),
        p.glass(if lit { p.surface_hover } else { p.surface }),
    );
    if lit {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // Folds the folders inside it away; the row itself opens it.
    let mut fold = false;
    if !root.cards.is_empty() {
        let collapsed = app.settings.local_collapsed.contains(&root.folder);
        let mut at = ui.new_child(
            egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(
                egui::pos2(rect.left() + 24.0, rect.center().y),
                egui::vec2(30.0, 30.0),
            )),
        );
        let (icon, hint) = if collapsed {
            (Icon::ChevronRight, "Expand")
        } else {
            (Icon::ChevronDown, "Collapse")
        };
        fold = widgets::icon_button(&mut at, &p, icon, 16.0, false)
            .hint(hint)
            .clicked();
    }
    let icon_at = |side: f32| {
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + 54.0, rect.center().y),
            egui::vec2(side, side),
        )
    };
    if let Some((url, _)) = &root.cover {
        let texture = crate::ui::art_texture(
            &mut app.images,
            &app.backend,
            ui.ctx(),
            Some(url),
            ROOT_COVER,
        );
        let shape = widgets::ArtShape::Square;
        widgets::paint_art(ui, &p, icon_at(ROOT_COVER), texture, shape);
    } else {
        root.glyph
            .image(if root.found { p.secondary } else { p.dim }, 20.0)
            .paint_at(ui, icon_at(20.0));
    }

    let mut buttons = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(12.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let dots = widgets::icon_button(&mut buttons, &p, Icon::Ellipsis, 18.0, false);
    let show = root.found
        && widgets::icon_button(&mut buttons, &p, Icon::FolderOpen, 18.0, false)
            .hint("Open in file manager")
            .clicked();

    let text_x = rect.left() + 54.0 + ROOT_COVER / 2.0 + 10.0;
    let room = (buttons.min_rect().left() - 12.0 - text_x).max(0.0);
    let state = if !root.found {
        "Can't be found. If it's on a drive, plug it in, then rescan."
    } else if app.local_scanning {
        "Scanning…"
    } else {
        root.meta.as_str()
    };
    let name = widgets::truncate_to(ui, folder_name(&root.folder), theme::medium(14.0), room);
    crate::emoji::paint_line(
        ui,
        egui::pos2(text_x, rect.center().y - 9.0),
        &name,
        theme::medium(14.0),
        if root.found { p.text } else { p.secondary },
    );
    let line = format!("{state} • {}", root.shown);
    let line = widgets::truncate_to(ui, &line, theme::regular(12.0), room);
    crate::emoji::paint_line(
        ui,
        egui::pos2(text_x, rect.center().y + 9.0),
        &line,
        theme::regular(12.0),
        p.secondary,
    );

    // The same menu from the button and from a right-click on the row, under an id each: two
    // popups with one id shut each other.
    let row_id = format!("{}:row", root.folder);
    let mut action = show.then(|| crate::ui::RowAction::OpenFolder((&root.folder).into()));
    for (from, context_only) in [(&dots, false), (&response, true)] {
        let picked = widgets::page_menu(
            ui,
            &p,
            from,
            widgets::PageMenu {
                page_id: if context_only { &row_id } else { &root.folder },
                tracks: &root.tracks,
                artist_id: None,
                playlists: &app.library.playlists.items,
                signed_in,
                share_url: String::new(),
                has_info: false,
                manage: false,
                remove_from_library: false,
                context_only,
                radio_id: None,
                save_as_new: openable.then(|| folder_name(&root.folder)),
                tracks_pending: None,
                local: widgets::LocalMenu {
                    // The button beside the ••• does it.
                    open: (context_only && root.found).then(|| (&root.folder).into()),
                    cover: root.found.then(|| {
                        (
                            (&root.folder).into(),
                            root.cover.as_ref().map(|(_, chosen)| *chosen),
                        )
                    }),
                    remove: Some(root.folder.clone()),
                    ..Default::default()
                },
            },
        );
        action = action.or(picked);
    }
    if let Some(action) = action {
        app.row_action(action);
    }
    if fold {
        let ctx = ui.ctx().clone();
        app.update_settings(&ctx, |s| {
            match s.local_collapsed.iter().position(|f| *f == root.folder) {
                Some(i) => {
                    s.local_collapsed.remove(i);
                }
                None => s.local_collapsed.push(root.folder.clone()),
            }
        });
    }
    response.clicked()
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

/// "Folders  Songs  Albums", as quiet text where an open folder has its breadcrumb: a second row
/// of chips under the Library's own would read as more sections of it.
fn mode_line(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    let folders = app.local_mode == Mode::Folders;
    let (mut picked, mut add, mut rescan) = (None, false, false);
    ui.horizontal(|ui| {
        // The buttons' height in every mode, so the content does not move between them.
        ui.set_min_height(32.0);
        ui.spacing_mut().item_spacing.x = 16.0;
        for mode in Mode::ALL {
            if app.local_mode == mode {
                ui.label(
                    egui::RichText::new(mode.label())
                        .font(theme::medium(13.0))
                        .color(p.text),
                );
            } else if text_link(ui, &p, mode.label(), theme::medium(13.0)) {
                picked = Some(mode);
            }
        }
        if folders {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // In line with the rows under them.
                ui.add_space(8.0);
                add = widgets::chip(ui, &p, "Add folder", false).clicked();
                rescan = widgets::chip(ui, &p, "Rescan", false).clicked();
            });
        }
    });
    if add {
        app.backend.pick_music_folder();
    }
    if rescan && !app.local_scanning {
        app.rescan_local();
    }
    if let Some(mode) = picked {
        app.local_mode = mode;
        app.local_album = None;
        left_place(app);
    }
    ui.add_space(4.0);
}

/// Quiet text that underlines under the pointer. Returns whether it was clicked.
fn text_link(ui: &mut egui::Ui, p: &theme::Palette, text: &str, font: egui::FontId) -> bool {
    let r = ui.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(p.secondary))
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
    r.clicked()
}

/// The crumbs before the last, each opening the place it names: `Local` is the top.
fn crumbs(app: &App, view: &View) -> Vec<String> {
    let mut parts = vec!["Local".to_owned()];
    match app.local_mode {
        Mode::Folders => parts.extend(
            app.local_browse_path
                .iter()
                .map(|f| folder_name(f).to_owned()),
        ),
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
            if text_link(ui, &p, &shown, font.clone()) {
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

/// Over the albums: how many there are, and the search. Playing and sorting wait for a list of
/// songs, which an open album or the Songs view is.
fn albums_line(app: &mut App, ui: &mut egui::Ui, view: &View) {
    let p = app.palette;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::hover());
    let right = ui.max_rect().right() - crate::ui::playlist_search::INSET;
    let meta = if app.local_scanning {
        "Scanning your folders…"
    } else {
        view.meta.as_str()
    };
    let room = right - crate::ui::playlist_search::BUTTON - 12.0 - rect.left();
    let meta = widgets::truncate_to(ui, meta, theme::regular(13.0), room.max(0.0));
    let end = ui
        .painter()
        .text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            meta,
            theme::regular(13.0),
            p.secondary,
        )
        .right();
    app.local_search.show(
        ui,
        &p,
        right,
        rect.center().y,
        right - end - 12.0,
        "Search your music",
    );
    ui.add_space(6.0);
}

/// The Songs view's Play: the player bar's size, since there it heads a list rather than a page.
const COMPACT_PLAY_PT: f32 = 40.0;

/// The open folder's or album's header, as a playlist's; at the top level just its controls and
/// the count, so the folders start near the top.
fn header(app: &mut App, ui: &mut egui::Ui, view: &View, place: &Place) {
    let shuffled = app.q.is_shuffled();
    let playing = app.is_playing_any(&view.all);
    let search_hint = match place {
        Place::Folder(path) if !path.is_empty() => "Search in folder",
        Place::Album(_) => "Search in album",
        _ => "Search your music",
    };
    let meta = if app.local_scanning {
        "Scanning your folders…"
    } else {
        view.meta.as_str()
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
            sort: Some(Icon::ArrowUpDown),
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
                        meta: Some(meta),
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
                    widgets::paint_folder_art(ui, &p, out.art_rect, h.glyph);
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
                let meta = widgets::truncate_to(ui, meta, theme::regular(13.0), room.max(0.0));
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
                    local: widgets::LocalMenu {
                        open: match place {
                            Place::Folder(path) => Some(path.iter().collect()),
                            Place::Album(key) => Some(key.folder.iter().collect()),
                            Place::Albums | Place::Songs => None,
                        },
                        cover: match place {
                            Place::Folder(path) if !path.is_empty() => {
                                Some((path.iter().collect(), view.chosen_cover))
                            }
                            _ => None,
                        },
                        rescan: true,
                        remove: None,
                    },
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
fn cards(app: &mut App, ui: &mut egui::Ui, cards: &[Card], needle: Option<&str>) -> CardsOutcome {
    let shown: Vec<&Card> = cards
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
                    widgets::FolderArt::Glyph(card.glyph)
                } else {
                    widgets::FolderArt::One(textures[0].as_ref())
                };
                let playing = live
                    .as_deref()
                    .is_some_and(|id| card.tracks.iter().any(|t| t.video_id == id));
                let id = match &card.open {
                    Open::Folder(path) => format!("local-folder:{}", path.join("/")),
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
                        local: widgets::LocalMenu {
                            open: match &card.open {
                                Open::Folder(path) => Some(path.iter().collect()),
                                Open::Album(key) => Some(key.folder.iter().collect()),
                            },
                            cover: match &card.open {
                                Open::Folder(path) => {
                                    Some((path.iter().collect(), card.chosen_cover))
                                }
                                Open::Album(_) => None,
                            },
                            ..Default::default()
                        },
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

/// Every song at or below where the tab is, through the rows every list in the app uses.
/// Returns how many were drawn.
fn rows(app: &mut App, ui: &mut egui::Ui, view: &View, place: &Place) -> usize {
    let filtering = app.local_search.filtering();
    let list: &[Track] = &view.all;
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
    fn a_path_at_home_is_shortened() {
        let home = Some("/home/me");
        assert_eq!(short_path("/home/me/Music", home), "~/Music");
        assert_eq!(short_path("/home/mellow/Music", home), "/home/mellow/Music");
        assert_eq!(short_path("/mnt/Music", None), "/mnt/Music");
    }

    #[test]
    fn names_are_ordered_as_read() {
        let mut names = ["Album 10", "album 9", "Album 1", "B"];
        names.sort_by_cached_key(|n| natural_key(n));
        assert_eq!(names, ["Album 1", "album 9", "Album 10", "B"]);
    }

    /// A folder lists every song at any depth below it, and its subfolders are sorted cards
    /// carrying everything inside them. A music folder's own cards are on the list of music
    /// folders, not on its page.
    #[test]
    fn a_folder_lists_everything_below_it() {
        let tracks = vec![
            track("loose", None, None, 60),
            track("zeta", None, None, 60),
            track("alpha", None, None, 60),
            track("deep", None, None, 3600),
            track("elsewhere", None, None, 60),
        ];
        let entries = vec![
            (segs(&["/m", "Music"]), 0),
            (segs(&["/m", "Music", "Zeta"]), 1),
            (segs(&["/m", "Music", "alpha"]), 2),
            (segs(&["/m", "Music", "alpha", "Deep"]), 3),
            (segs(&["/m", "Other"]), 4),
        ];
        let view = build(
            &tracks,
            &entries,
            &Place::Folder(segs(&["/m", "Music"])),
            PlaylistSort::Default,
        );
        assert_eq!(titles(&view.all), ["loose", "zeta", "alpha", "deep"]);
        assert_eq!(view.meta, "4 songs • 2 folders • 1 hour, 3 minutes");
        let names: Vec<&str> = view.cards.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta"]);
        assert_eq!(titles(&view.cards[0].tracks), ["alpha", "deep"]);
        assert_eq!(view.cards[0].subtitle, "2 songs • 1 folder");
        assert_eq!(view.cards[1].subtitle, "1 song");
        assert_eq!(view.heading.as_ref().unwrap().title, "Music");
        assert_eq!(
            view.cards[1].open,
            Open::Folder(segs(&["/m", "Music", "Zeta"]))
        );

        let page = build(
            &tracks,
            &entries,
            &Place::Folder(segs(&["/m"])),
            PlaylistSort::Default,
        );
        assert_eq!((page.all.len(), page.cards.len()), (5, 0));
        assert_eq!(page.heading.unwrap().title, "m");
        let row = root(&tracks, &entries, "/m", true);
        assert_eq!(row.meta, "5 songs • 2 folders • 1 hour, 4 minutes");
        let names: Vec<&str> = row.cards.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Music", "Other"]);
        let empty = root(&tracks, &entries, "/other", true);
        assert_eq!(
            (empty.meta.as_str(), empty.tracks.len()),
            ("No music in it", 0)
        );
    }

    fn chosen(url: &str) -> Worn {
        Worn::Chosen(Arc::from(url), widgets::ChosenCover { on_songs: true })
    }

    /// A cover given to a folder goes before its songs' own, on its card and its page.
    #[test]
    fn a_folder_wears_the_cover_given_to_it() {
        let song = Track {
            thumbnail: Some(Arc::from("song")),
            ..track("a", None, None, 1)
        };
        let entries = vec![(segs(&["/m", "X", "Y"]), 0)];
        let worn = [
            (segs(&["/m", "X"]), chosen("mine")),
            (segs(&["/m", "X", "Y"]), Worn::Logo),
        ]
        .into();
        let place = Place::Folder(segs(&["/m", "X"]));
        let songs = [song];
        let mut view = build(&songs, &entries, &place, PlaylistSort::Default);
        assert_eq!(&*view.heading.as_ref().unwrap().covers[0], "song");
        wear(&mut view, &place, &worn, &songs, &entries);
        assert_eq!(&*view.heading.as_ref().unwrap().covers[0], "mine");
        assert!(view.chosen_cover.is_some());
        assert!(view.cards[0].covers.is_empty());
        assert_eq!(view.cards[0].glyph, Icon::Logo);
        assert!(view.cards[0].chosen_cover.is_none(), "nothing to remove");
    }

    /// A cover chosen for a folder shows on that folder: not on the ones it is in, which keep
    /// the covers their other songs have, and not on the ones inside it.
    #[test]
    fn a_chosen_cover_stays_on_its_own_folder() {
        let song = |cover: &str| Track {
            thumbnail: Some(Arc::from(cover)),
            ..track("a", None, None, 1)
        };
        // The songs in Y and Z have no cover of their own, so they wear Y's.
        let songs = [song("mine"), song("mine"), song("other")];
        let entries = [
            (segs(&["/m", "X", "Y"]), 0),
            (segs(&["/m", "X", "Y", "Z"]), 1),
            (segs(&["/m", "W"]), 2),
        ];
        let shown = |path: &[&str]| {
            let worn = [(segs(&["/m", "X", "Y"]), chosen("mine"))].into();
            let place = Place::Folder(segs(path));
            let mut view = build(&songs, &entries, &place, PlaylistSort::Default);
            wear(&mut view, &place, &worn, &songs, &entries);
            let name = |covers: Vec<Arc<str>>| covers.iter().map(|c| c.to_string()).collect();
            let cards = view.cards.into_iter().map(|c| name(c.covers)).collect();
            (name(view.heading.unwrap().covers), cards)
        };
        let mine = || vec!["mine".to_owned()];
        assert_eq!(shown(&["/m"]).0, ["other"]);
        assert_eq!(shown(&["/m", "X"]), (vec![], vec![mine()]));
        assert_eq!(shown(&["/m", "X", "Y"]), (mine(), vec![vec![]]));
    }

    /// A music folder can wear one too, in its row and on its page.
    #[test]
    fn a_music_folder_wears_the_cover_given_to_it() {
        let songs = [track("a", None, None, 1)];
        let entries = [(segs(&["/m"]), 0)];
        let worn = [(segs(&["/m"]), chosen("mine"))].into();
        let top = Place::Folder(Vec::new());
        let mut list = View {
            roots: vec![root(&songs, &entries, "/m", true)],
            ..View::default()
        };
        wear(&mut list, &top, &worn, &songs, &entries);
        assert_eq!(&*list.roots[0].cover.as_ref().unwrap().0, "mine");
        let page = Place::Folder(segs(&["/m"]));
        let mut view = build(&songs, &entries, &page, PlaylistSort::Default);
        wear(&mut view, &page, &worn, &songs, &entries);
        assert_eq!(&*view.heading.unwrap().covers[0], "mine");
        assert!(view.chosen_cover.is_some());
    }

    /// With one music folder inside another, a song is listed under the inner one only.
    #[test]
    fn a_song_belongs_to_the_innermost_music_folder() {
        let file = |path: &str| Track {
            local_path: Some(Arc::from(std::path::Path::new(path))),
            ..track(path, None, None, 1)
        };
        let tracks = [file("/m/a.mp3"), file("/m/live/x/b.mp3"), file("/n/c.mp3")];
        let shelves = ["/m", "/m/live"].map(|r| (r.into(), segs(&[r]))).into();
        assert_eq!(
            entries(&shelves, &tracks),
            [(segs(&["/m"]), 0), (segs(&["/m/live", "x"]), 1)]
        );
    }

    /// A link out of a music folder lists what is behind it where the link is.
    #[cfg(unix)]
    #[test]
    fn songs_behind_a_link_are_listed_where_the_link_is() {
        let dir = std::env::temp_dir().join(format!("refryt-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (music, away) = (dir.join("music"), dir.join("away/Jazz"));
        std::fs::create_dir_all(music.join("Sub")).unwrap();
        std::fs::create_dir_all(away.join("Live")).unwrap();
        for file in ["Live/a.mp3", "b.mp3"] {
            std::fs::write(away.join(file), b"x").unwrap();
        }
        std::fs::write(dir.join("away/c.mp3"), b"x").unwrap();
        std::os::unix::fs::symlink(&away, music.join("Sub/My jazz")).unwrap();
        std::os::unix::fs::symlink(dir.join("away/c.mp3"), music.join("c.mp3")).unwrap();
        let folders = [music.to_string_lossy().into_owned()];
        let scan = crate::local::scan(&folders);
        let shelves = shelves(&folders, &scan.links);
        let mut found = entries(&shelves, &scan.tracks);
        std::fs::remove_dir_all(&dir).ok();
        found.sort();
        let at = |inside: &[&str]| -> Vec<String> {
            std::iter::once(folders[0].as_str())
                .chain(inside.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        let places: Vec<_> = found.into_iter().map(|(place, _)| place).collect();
        assert_eq!(
            places,
            [
                at(&[]),
                at(&["Sub", "My jazz"]),
                at(&["Sub", "My jazz", "Live"])
            ]
        );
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
