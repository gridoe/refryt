//! Local audio files: walking a folder tree and turning what's found into `Track`s.
//!
//! This is the only place that touches the filesystem directly rather than YouTube's API — the
//! scan runs on a blocking thread (`Backend::scan_local_folders` hands it to
//! `tokio::task::spawn_blocking`) since directory walking and tag parsing are ordinary
//! synchronous I/O, not the async HTTP calls everything else in `backend.rs` makes.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lofty::file::TaggedFile;
use lofty::picture::{Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::Tag;

use crate::model::{ArtistLink, ChartTrend, LikeStatus, Track};

/// Allow-listed rather than deny-listed: an unrecognised extension is far more likely to be
/// artwork, a playlist file or a stray document sitting in a music folder than a format lofty
/// and mpv both happen to not support.
const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "flac", "ogg", "oga", "m4a", "m4b", "aac", "opus", "wma", "aif", "aiff",
    // What refryt's own downloads mostly are.
    "webm", "weba",
];

/// What a local track's `thumbnail` starts with, followed by an absolute path: an audio file
/// whose own tags hold the picture, or an image file. The image pipeline reads these from disk;
/// nothing else may treat one as a URL.
pub const COVER_SCHEME: &str = "local-cover:";

/// The file a `local-cover:` thumbnail points at, or `None` for any other kind of address.
pub fn cover_path(url: &str) -> Option<&Path> {
    url.strip_prefix(COVER_SCHEME).map(Path::new)
}

/// The picture a `local-cover:` path stands for, as the encoded bytes it was stored as.
/// Blocking file I/O.
pub fn cover_bytes(path: &Path) -> anyhow::Result<Vec<u8>> {
    if is_audio(path) {
        let tagged = lofty::probe::Probe::open(path)?
            .options(lofty::config::ParseOptions::new().read_properties(false))
            .read()?;
        embedded_picture(&tagged)
            .map(|picture| picture.data().to_vec())
            .ok_or_else(|| anyhow::anyhow!("{} has no cover in its tags", path.display()))
    } else {
        Ok(std::fs::read(path)?)
    }
}

/// File names, in order of preference, that hold an album's cover beside its songs.
const COVER_NAMES: &[&str] = &["cover", "folder", "front", "album"];
const COVER_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// One file found by the scan, with what its place in the list is decided by.
struct Found {
    track: Track,
    folder: Vec<NaturalKey>,
    /// `(0, disc, track)` for a numbered file and `(1, 0, 0)` otherwise, so numbered files come
    /// first in a folder and the rest follow by name.
    number: (u8, u32, u32),
    name: NaturalKey,
    /// A fingerprint of the picture in the file's tags, if it has one.
    art: Option<u64>,
}

/// What a scan found.
#[derive(Debug, Default)]
pub struct Scan {
    pub tracks: Vec<Track>,
    pub links: Vec<Link>,
    /// The folders as they were just before they were read (see [`stamp`]).
    pub stamp: u64,
}

/// A link met on the way: the songs behind it are known by their real paths, which say nothing
/// of where in the music folder they are listed.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// Where it leads, with no links left in it.
    pub real: PathBuf,
    /// Where it is, under one of the folders scanned.
    pub shown: PathBuf,
}

/// A number that changes when a file or a folder is added, renamed or taken away anywhere under
/// `roots`. Reads no file, only what the folders say of themselves.
pub fn stamp(roots: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for root in roots {
        let mut folders: Vec<(PathBuf, Option<std::time::SystemTime>)> =
            walkdir::WalkDir::new(root)
                .follow_links(true)
                .into_iter()
                .flatten()
                .filter(|entry| entry.file_type().is_dir())
                .map(|entry| {
                    let changed = entry.metadata().ok().and_then(|m| m.modified().ok());
                    (entry.into_path(), changed)
                })
                .collect();
        folders.sort();
        (root, folders).hash(&mut hasher);
    }
    hasher.finish()
}

/// How a folder sits with the music folders there already are.
#[derive(Debug, PartialEq, Eq)]
pub enum Beside {
    /// It is one of them, maybe by another way in.
    Same,
    /// It is inside this one, as the settings have it.
    Inside(String),
    Apart,
}

pub fn beside(folders: &[String], new: &str) -> Beside {
    let real = |f: &str| Path::new(f).canonicalize().unwrap_or_else(|_| f.into());
    let new = real(new);
    let holding = folders
        .iter()
        .map(|f| (f, real(f)))
        .filter(|(_, f)| new.starts_with(f))
        .max_by_key(|(_, f)| f.components().count());
    match holding {
        Some((_, f)) if f == new => Beside::Same,
        Some((folder, _)) => Beside::Inside(folder.clone()),
        None => Beside::Apart,
    }
}

/// A path as other programs take it. Windows' own full form of one (`\\?\C:\Music`), which is how
/// the scan knows songs there, is refused by the shell; the plain form is only good up to a
/// length.
pub fn plain_path(path: &Path) -> PathBuf {
    if cfg!(windows)
        && let Some(plain) = path.to_str().and_then(without_verbatim)
    {
        return PathBuf::from(plain);
    }
    path.to_owned()
}

fn without_verbatim(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    let plain = match rest.strip_prefix(r"UNC\") {
        Some(share) => format!(r"\\{share}"),
        None if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        None => return None,
    };
    (plain.encode_utf16().count() < 260).then_some(plain)
}

/// Walks every root recursively and finds one `Track` per audio file, ordered by
/// folder, then disc and track number, then file name. Best-effort: a file lofty can't read its
/// tags for still becomes a track (titled from its filename, with no duration) rather than being
/// dropped, and a directory entry `walkdir` can't read (permissions, a broken symlink) is skipped
/// rather than failing the whole scan.
pub fn scan(roots: &[String]) -> Scan {
    let stamp = stamp(roots);
    // Two folders, one inside the other, or a link to a file already seen, would otherwise list
    // the same song twice.
    let mut seen = HashSet::new();
    let mut folder_covers = HashMap::new();
    let mut found: Vec<Found> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    for root in roots {
        let entries = walkdir::WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_map(|entry| match entry {
                Ok(entry) => Some(entry),
                Err(e) => {
                    tracing::debug!(error = %e, "could not read a directory entry while scanning local music");
                    None
                }
            });
        for entry in entries {
            if entry.depth() > 0
                && entry.path_is_symlink()
                && let Ok(real) = entry.path().canonicalize()
            {
                links.push(Link {
                    real,
                    shown: entry.path().to_path_buf(),
                });
            }
            if !entry.file_type().is_file() || !is_audio(entry.path()) {
                continue;
            }
            let canonical = entry
                .path()
                .canonicalize()
                .unwrap_or_else(|_| entry.path().to_path_buf());
            if !seen.insert(canonical.clone()) {
                continue;
            }
            found.push(read_file(canonical, &mut folder_covers));
        }
    }
    found.sort_by(|a, b| {
        a.folder
            .cmp(&b.folder)
            .then(a.number.cmp(&b.number))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.track.video_id.cmp(&b.track.video_id))
    });

    // Songs of one album usually carry the same picture: pointing them all at the first file
    // that has it means the picture is decoded and uploaded once rather than per song.
    let mut first_with_art: HashMap<u64, Arc<str>> = HashMap::new();
    let tracks = found
        .into_iter()
        .map(|mut found| {
            if let Some(art) = found.art
                && let Some(path) = found.track.local_path.as_deref().and_then(Path::to_str)
            {
                let url = first_with_art
                    .entry(art)
                    .or_insert_with(|| Arc::from(format!("{COVER_SCHEME}{path}")));
                found.track.thumbnail = Some(Arc::clone(url));
            }
            found.track
        })
        .collect();
    Scan {
        tracks,
        links,
        stamp,
    }
}

pub(crate) fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| AUDIO_EXTENSIONS.iter().any(|a| a.eq_ignore_ascii_case(ext)))
}

/// What a file's tags say, with every tag block it has consulted.
#[derive(Default)]
struct Tags {
    title: Option<String>,
    artists: Vec<String>,
    album: Option<String>,
    disc: Option<u32>,
    track: Option<u32>,
    art: Option<u64>,
    duration: Option<u64>,
}

fn read_tags(tagged: &TaggedFile) -> Tags {
    // The primary block first; any other (an ID3v1 behind an ID3v2, RIFF INFO in a WAV, APE in
    // an MP3) fills in what it lacks.
    let primary = tagged.primary_tag_type();
    let tags: Vec<&Tag> = tagged
        .primary_tag()
        .into_iter()
        .chain(tagged.tags().iter().filter(|t| t.tag_type() != primary))
        .collect();
    let text = |key: ItemKey| {
        tags.iter()
            .find_map(|t| t.get_string(key).and_then(non_empty))
    };
    // From one block only: the same artist in an ID3v2 and its ID3v1 copy is not two artists.
    let artists = [
        ItemKey::TrackArtist,
        ItemKey::TrackArtists,
        ItemKey::AlbumArtist,
    ]
    .into_iter()
    .find_map(|key| {
        tags.iter().find_map(|t| {
            let mut names: Vec<String> = Vec::new();
            for name in t
                .get_strings(key)
                .flat_map(|s| s.split('\0'))
                .filter_map(non_empty)
            {
                if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                    names.push(name);
                }
            }
            (!names.is_empty()).then_some(names)
        })
    })
    .unwrap_or_default();
    Tags {
        title: text(ItemKey::TrackTitle),
        artists,
        album: text(ItemKey::AlbumTitle),
        disc: tags.iter().find_map(|t| t.disk()),
        track: tags.iter().find_map(|t| t.track()),
        art: embedded_picture(tagged).map(|picture| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            picture.data().hash(&mut hasher);
            hasher.finish()
        }),
        duration: Some(tagged.properties().duration().as_secs()),
    }
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// The front cover among a file's pictures, or its first picture when none is marked as one.
fn embedded_picture(tagged: &TaggedFile) -> Option<&Picture> {
    let pictures = || tagged.tags().iter().flat_map(|t| t.pictures());
    pictures()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures().next())
}

fn read_file(canonical: PathBuf, folder_covers: &mut HashMap<PathBuf, Option<PathBuf>>) -> Found {
    // The real file's name, not a link's: which of the two the walk met first is chance.
    let stem = canonical
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| canonical.to_string_lossy().into_owned());

    let tags = match lofty::probe::read_from_path(&canonical) {
        Ok(tagged) => read_tags(&tagged),
        Err(e) => {
            tracing::debug!(
                path = %canonical.display(),
                error = %e,
                "could not read tags, falling back to the filename"
            );
            Tags::default()
        }
    };

    let (title, artists) = match tags.title {
        Some(title) => (title, tags.artists),
        None => {
            let (title, named_artist) = parse_file_name(&stem);
            match (named_artist, tags.artists.is_empty()) {
                (Some(artist), true) => (title, vec![artist]),
                // The tags name someone else, so the dash was likely part of the title.
                (Some(artist), false)
                    if !tags.artists.iter().any(|a| a.eq_ignore_ascii_case(&artist)) =>
                {
                    (strip_track_number(&stem).to_owned(), tags.artists)
                }
                _ => (title, tags.artists),
            }
        }
    };
    let folder = canonical.parent().unwrap_or(Path::new(""));
    let thumbnail = if tags.art.is_some() {
        // Filled in by `scan` once every file is known, to share one picture per album.
        None
    } else {
        folder_covers
            .entry(folder.to_path_buf())
            .or_insert_with(|| folder_cover(folder))
            .as_deref()
            .and_then(Path::to_str)
            .map(|cover| Arc::from(format!("{COVER_SCHEME}{cover}")))
    };

    let number = match tags.track {
        Some(track) => (0, tags.disc.unwrap_or(1), track),
        None => (1, 0, 0),
    };
    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();

    Found {
        folder: folder
            .components()
            .map(|c| natural_key(&c.as_os_str().to_string_lossy()))
            .collect(),
        number,
        name: natural_key(&name),
        art: tags.art,
        track: Track {
            video_id: canonical.to_string_lossy().into_owned(),
            title,
            artists: artists.into_iter().map(ArtistLink::plain).collect(),
            album: tags.album,
            album_id: None,
            duration: tags.duration,
            plays: None,
            explicit: false,
            like: LikeStatus::Indifferent,
            in_library: false,
            library_add: None,
            library_remove: None,
            set_video_id: None,
            thumbnail,
            wide: false,
            rank: None,
            trend: ChartTrend::Unknown,
            local_path: Some(Arc::from(canonical.as_path())),
        },
    }
}

/// The cover image kept beside a folder's songs, or beside the album when the folder is one of
/// its discs.
fn folder_cover(folder: &Path) -> Option<PathBuf> {
    cover_in(folder).or_else(|| {
        let name = folder.file_name()?.to_str()?;
        is_disc_folder(name)
            .then(|| folder.parent().and_then(cover_in))
            .flatten()
    })
}

fn cover_in(folder: &Path) -> Option<PathBuf> {
    let rank = |path: &Path| {
        let stem = path.file_stem()?.to_str()?;
        let ext = path.extension()?.to_str()?;
        let name = COVER_NAMES
            .iter()
            .position(|n| n.eq_ignore_ascii_case(stem))?;
        let ext = COVER_EXTENSIONS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(ext))?;
        Some((name, ext))
    };
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| Some((rank(&path)?, path)))
        .filter(|(_, path)| path.is_file())
        .min()
        .map(|(_, path)| path)
}

/// "CD1", "CD 2", "Disc 2", "disk_03": a folder that holds one disc of an album.
pub(crate) fn is_disc_folder(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    let Some(rest) = ["cd", "disc", "disk"]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
    else {
        return false;
    };
    let rest = rest.trim_start_matches([' ', '_', '-', '.']);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    (1..=2).contains(&digits)
        && rest[digits..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric())
}

/// A file name read as a title, and an artist when it has exactly the "Artist - Title" shape.
/// Only for files with no title tag. Anything that does not clearly match stays as it is: "1979"
/// and "99 Problems" are titles, not track numbers.
fn parse_file_name(stem: &str) -> (String, Option<String>) {
    let name = strip_track_number(stem);
    let mut parts = name.split(" - ");
    if let (Some(artist), Some(title), None) = (parts.next(), parts.next(), parts.next()) {
        let (artist, title) = (artist.trim(), title.trim());
        if !artist.is_empty() && !title.is_empty() {
            return (title.to_owned(), Some(artist.to_owned()));
        }
    }
    (name.to_owned(), None)
}

/// "02. Title", "02 - Title", "2_Title", "02 Title" → "Title". A bare number followed by a space
/// is taken only with a leading zero, since "7 rings" is a title and "07 Rings" is a track.
fn strip_track_number(stem: &str) -> &str {
    let digits = stem.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&digits) {
        return stem;
    }
    let after = &stem[digits..];
    let spaced = after.trim_start_matches(' ');
    let rest = match spaced.chars().next() {
        Some(c @ ('.' | '-' | '_' | ')')) => {
            let rest = &spaced[c.len_utf8()..];
            let trimmed = rest.trim_start_matches(' ');
            // "1-800" or "2.5" is a name of its own, not a number and a separator.
            if trimmed.len() == rest.len() && rest.starts_with(|c: char| c.is_ascii_digit()) {
                return stem;
            }
            trimmed
        }
        Some(_) if spaced.len() < after.len() && digits >= 2 && stem.starts_with('0') => spaced,
        _ => return stem,
    };
    if rest.trim().is_empty() {
        stem
    } else {
        rest.trim_end()
    }
}

/// A name cut into runs of digits and of everything else, so that sorting compares the numbers
/// as numbers ("CD2" before "CD10") and the words without regard to case.
type NaturalKey = Vec<Chunk>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Chunk {
    /// Leading zeros dropped, then compared by length and digit by digit, which is numeric order
    /// for any length without parsing.
    Number(usize, String),
    Text(String),
}

fn natural_key(name: &str) -> NaturalKey {
    let mut key = Vec::new();
    let mut rest = name;
    while let Some(first) = rest.chars().next() {
        let digit = first.is_ascii_digit();
        let end = rest
            .find(|c: char| c.is_ascii_digit() != digit)
            .unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        key.push(if digit {
            let n = run.trim_start_matches('0');
            Chunk::Number(n.len(), n.to_owned())
        } else {
            Chunk::Text(run.to_lowercase())
        });
        rest = tail;
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn natural_cmp(a: &str, b: &str) -> Ordering {
        natural_key(a).cmp(&natural_key(b)).then_with(|| a.cmp(b))
    }

    /// A fresh, empty folder of the test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("refryt-local-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn scan_dir(dir: &Path) -> Vec<Track> {
        scan(&[dir.to_string_lossy().into_owned()]).tracks
    }

    fn titles(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|t| t.title.as_str()).collect()
    }

    /// A short, silent WAV that lofty can read and tag.
    fn wav(path: &Path) {
        let data = [0u8; 400];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&16000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&data);
        std::fs::write(path, bytes).unwrap();
    }

    /// A tagged WAV, with the tag block of the given type.
    fn tagged_wav(path: &Path, kind: lofty::tag::TagType, fill: impl FnOnce(&mut Tag)) {
        wav(path);
        let mut tag = Tag::new(kind);
        fill(&mut tag);
        tag.save_to_path(path, lofty::config::WriteOptions::default())
            .unwrap();
    }

    fn picture(data: &[u8]) -> Picture {
        Picture::unchecked(data.to_vec())
            .pic_type(PictureType::CoverFront)
            .mime_type(lofty::picture::MimeType::Png)
            .build()
    }

    /// Not a real audio file — lofty will refuse to read tags from it — but the scan still has
    /// to produce a track, titled from the filename, rather than dropping the file entirely.
    #[test]
    fn a_file_lofty_cannot_read_still_becomes_a_track_titled_from_its_name() {
        let dir = scratch("unreadable");
        std::fs::write(dir.join("Not Actually Audio.mp3"), b"not a real mp3").unwrap();

        let tracks = scan_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Not Actually Audio");
        assert!(tracks[0].local_path.is_some());
        assert!(tracks[0].duration.is_none());
        assert!(tracks[0].thumbnail.is_none());
    }

    /// Allow-listed, not deny-listed: cover art and stray text files sitting next to the music
    /// must not turn into bogus rows.
    #[test]
    fn non_audio_files_are_skipped() {
        let dir = scratch("non-audio");
        std::fs::write(dir.join("cover.jpg"), b"not audio").unwrap();
        std::fs::write(dir.join("notes.txt"), b"not audio").unwrap();

        let tracks = scan_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();

        assert!(tracks.is_empty());
    }

    /// A file nested a couple of folders deep is still found — the whole point of walking
    /// recursively rather than reading just the top level.
    #[test]
    fn nested_folders_are_walked_recursively() {
        let dir = scratch("nested");
        let nested = dir.join("Rock").join("Album");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("track.flac"), b"not real either").unwrap();

        let tracks = scan_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "track");
    }

    #[test]
    fn natural_order_reads_numbers_as_numbers_and_ignores_case() {
        let mut names = vec!["CD10", "cd2", "Track 10", "track 9", "b", "A", "CD1"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            ["A", "b", "CD1", "cd2", "CD10", "track 9", "Track 10"]
        );
        assert_eq!(natural_cmp("02", "2"), Ordering::Less);
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
    }

    #[test]
    fn files_sort_by_folder_then_disc_and_track_then_name() {
        let dir = scratch("order");
        let (cd1, cd2, cd10) = (dir.join("CD1"), dir.join("CD2"), dir.join("CD10"));
        for d in [&cd1, &cd2, &cd10] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Names that would sort the wrong way, to show the tags decide.
        let numbered = |path: &Path, title: &str, disc: u32, track: u32| {
            tagged_wav(path, lofty::tag::TagType::Id3v2, |t| {
                t.set_title(title.into());
                if disc > 0 {
                    t.set_disk(disc);
                }
                t.set_track(track);
            });
        };
        numbered(&dir.join("z.wav"), "Two-One", 2, 1);
        numbered(&dir.join("y.wav"), "One-Ten", 1, 10);
        numbered(&dir.join("x.wav"), "One-Two", 1, 2);
        numbered(&dir.join("w.wav"), "No disc, three", 0, 3);
        // No numbers: name order, "10" after "2", and after every numbered file.
        std::fs::write(dir.join("10 - Ten.mp3"), b"x").unwrap();
        std::fs::write(dir.join("2 - Two.mp3"), b"x").unwrap();
        std::fs::write(cd10.join("a.mp3"), b"x").unwrap();
        std::fs::write(cd2.join("a.mp3"), b"x").unwrap();
        std::fs::write(cd1.join("a.mp3"), b"x").unwrap();

        let tracks = scan_dir(&dir);
        let folders: Vec<String> = tracks
            .iter()
            .map(|t| {
                let parent = t.local_path.as_deref().unwrap().parent().unwrap();
                parent.file_name().unwrap().to_string_lossy().into_owned()
            })
            .collect();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(
            titles(&tracks)[..6],
            [
                "One-Two",
                "No disc, three",
                "One-Ten",
                "Two-One",
                "Two",
                "Ten"
            ]
        );
        assert_eq!(folders[6..], ["CD1", "CD2", "CD10"]);
    }

    #[test]
    fn file_names_lose_their_track_number_and_split_on_one_dash() {
        let cases = [
            ("02. M83 - Midnight City", "Midnight City", Some("M83")),
            ("02 - Midnight City", "Midnight City", None),
            ("2_Midnight City", "Midnight City", None),
            ("02 Midnight City", "Midnight City", None),
            ("1) Intro", "Intro", None),
            ("Daft Punk - Voyager", "Voyager", Some("Daft Punk")),
            // Whole, every one.
            ("1979", "1979", None),
            ("7 rings", "7 rings", None),
            ("99 Problems", "99 Problems", None),
            ("02", "02", None),
            ("1-800-273-8255", "1-800-273-8255", None),
            ("2.5 Men", "2.5 Men", None),
            ("2020 Vision", "2020 Vision", None),
            ("A - B - C", "A - B - C", None),
            ("Song-Remix", "Song-Remix", None),
            (
                "random_download_final (1)",
                "random_download_final (1)",
                None,
            ),
        ];
        for (stem, title, artist) in cases {
            assert_eq!(
                parse_file_name(stem),
                (title.to_owned(), artist.map(str::to_owned)),
                "{stem}"
            );
        }
    }

    #[test]
    fn disc_folders_are_recognised() {
        for name in [
            "CD1",
            "cd 2",
            "Disc 2",
            "disk_03",
            "CD1 (Bonus)",
            "Disc 1 - Live",
        ] {
            assert!(is_disc_folder(name), "{name}");
        }
        for name in ["CDs", "Discography", "CD123", "Disco 1", "Album"] {
            assert!(!is_disc_folder(name), "{name}");
        }
    }

    #[test]
    fn a_folder_is_scanned_once_however_it_is_reached() {
        let dir = scratch("dedupe");
        let inner = dir.join("Album");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("song.mp3"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(inner.join("song.mp3"), dir.join("link.mp3")).unwrap();

        let tracks = scan(&[
            dir.to_string_lossy().into_owned(),
            inner.to_string_lossy().into_owned(),
            dir.to_string_lossy().into_owned(),
        ])
        .tracks;
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(titles(&tracks), ["song"]);
    }

    /// Adding, renaming or removing a song anywhere changes the stamp; playing one does not.
    #[test]
    fn a_changed_folder_is_noticed() {
        let dir = scratch("stamp");
        let album = dir.join("Album");
        std::fs::create_dir_all(&album).unwrap();
        let roots = [dir.to_string_lossy().into_owned()];
        let before = scan(&roots).stamp;
        assert_eq!(stamp(&roots), before);
        // Some file systems only keep whole seconds or so.
        std::fs::write(album.join("song.webm"), b"x").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::open(&album)
            .and_then(|f| f.set_modified(later))
            .ok();
        let after = scan(&roots);
        std::fs::remove_dir_all(&dir).ok();
        #[cfg(unix)]
        assert_ne!(after.stamp, before);
        assert_eq!(titles(&after.tracks), ["song"], "refryt's own downloads");
    }

    #[test]
    fn a_folder_is_told_from_the_ones_there() {
        let dir = scratch("beside");
        let inner = dir.join("Album");
        std::fs::create_dir_all(&inner).unwrap();
        let name = |p: &Path| p.to_string_lossy().into_owned();
        let folders = [name(&dir)];
        let same = beside(&folders, &format!("{}/Album/..", name(&dir)));
        let inside = beside(&folders, &name(&inner));
        let apart = beside(&[name(&inner)], &name(&dir));
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(same, Beside::Same);
        assert_eq!(inside, Beside::Inside(name(&dir)));
        assert_eq!(apart, Beside::Apart);
    }

    #[test]
    fn a_windows_path_loses_its_long_form() {
        let plain = |p: &str| without_verbatim(p);
        assert_eq!(plain(r"\\?\C:\Music\a").as_deref(), Some(r"C:\Music\a"));
        assert_eq!(plain(r"\\?\UNC\nas\a").as_deref(), Some(r"\\nas\a"));
        assert_eq!(plain(r"C:\Music"), None);
        assert_eq!(plain(&format!(r"\\?\C:\{}", "a".repeat(300))), None);
    }

    #[test]
    fn a_folder_image_is_found_beside_the_songs_or_above_a_disc_folder() {
        let dir = scratch("folder-cover");
        let album = dir.join("Album");
        let disc = album.join("Disc 1");
        let other = dir.join("Other");
        for d in [&disc, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(album.join("Folder.JPG"), b"img").unwrap();
        std::fs::write(album.join("cover.png"), b"img").unwrap();
        std::fs::write(album.join("back.jpg"), b"img").unwrap();
        std::fs::write(album.join("song.mp3"), b"x").unwrap();
        std::fs::write(disc.join("song.mp3"), b"x").unwrap();
        std::fs::write(other.join("song.mp3"), b"x").unwrap();
        std::fs::write(other.join("cover.txt"), b"not an image").unwrap();

        let tracks = scan_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();

        let cover = format!(
            "{COVER_SCHEME}{}",
            album
                .canonicalize()
                .unwrap_or(album)
                .join("cover.png")
                .display()
        );
        assert_eq!(tracks.len(), 3);
        // "cover" beats "folder", and a disc folder borrows its album's.
        assert_eq!(tracks[0].thumbnail.as_deref(), Some(cover.as_str()));
        assert_eq!(tracks[1].thumbnail.as_deref(), Some(cover.as_str()));
        assert_eq!(tracks[2].thumbnail, None);
    }

    #[test]
    fn embedded_art_wins_and_one_picture_is_shared_by_the_songs_that_carry_it() {
        let dir = scratch("embedded");
        std::fs::write(dir.join("cover.jpg"), b"img").unwrap();
        for (name, art) in [
            ("1.wav", &b"same"[..]),
            ("2.wav", b"same"),
            ("3.wav", b"other"),
        ] {
            tagged_wav(&dir.join(name), lofty::tag::TagType::Id3v2, |t| {
                t.push_picture(picture(art));
            });
        }
        wav(&dir.join("4.wav"));

        let tracks = scan_dir(&dir);
        let path = |i: usize| {
            format!(
                "{COVER_SCHEME}{}",
                tracks[i].local_path.as_deref().unwrap().display()
            )
        };
        let thumbs: Vec<Option<&str>> = tracks.iter().map(|t| t.thumbnail.as_deref()).collect();
        let (first, third) = (path(0), path(2));
        let folder = format!(
            "{COVER_SCHEME}{}",
            dir.canonicalize().unwrap().join("cover.jpg").display()
        );
        assert_eq!(
            thumbs,
            [
                Some(first.as_str()),
                Some(first.as_str()),
                Some(third.as_str()),
                Some(folder.as_str())
            ]
        );
        let bytes = cover_bytes(cover_path(thumbs[1].unwrap()).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(bytes, b"same");
    }

    #[test]
    fn a_tag_outside_the_primary_block_is_still_read() {
        let dir = scratch("fallback");
        // A WAV's primary block is ID3v2; this one only has RIFF INFO.
        let file = dir.join("02. Wrong - Name.wav");
        tagged_wav(&file, lofty::tag::TagType::RiffInfo, |t| {
            t.set_title("  Right Title ".into());
            t.set_artist("Right Artist".into());
            t.set_album("Right Album".into());
        });

        let tracks = scan_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(tracks[0].title, "Right Title");
        assert_eq!(tracks[0].artist_line(), "Right Artist");
        assert_eq!(tracks[0].album.as_deref(), Some("Right Album"));
    }

    #[test]
    fn several_artists_each_become_a_credit() {
        let dir = scratch("artists");
        tagged_wav(&dir.join("a.wav"), lofty::tag::TagType::Id3v2, |t| {
            t.set_title("Song".into());
            t.push(lofty::tag::TagItem::new(
                ItemKey::TrackArtist,
                lofty::tag::ItemValue::Text("One".into()),
            ));
            t.push(lofty::tag::TagItem::new(
                ItemKey::TrackArtist,
                lofty::tag::ItemValue::Text("Two".into()),
            ));
        });

        let tracks = scan_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();

        let names: Vec<&str> = tracks[0].artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["One", "Two"]);
    }

    #[test]
    fn a_title_tag_keeps_the_file_name_out_and_a_name_fills_in_a_missing_artist() {
        let dir = scratch("name-artist");
        tagged_wav(
            &dir.join("01 - Someone - Tagged.wav"),
            lofty::tag::TagType::Id3v2,
            |t| t.set_title("Tagged".into()),
        );
        tagged_wav(
            &dir.join("02 - M83 - Midnight City.wav"),
            lofty::tag::TagType::Id3v2,
            |t| t.set_artist("M83".into()),
        );
        tagged_wav(
            &dir.join("03 - Song - Live.wav"),
            lofty::tag::TagType::Id3v2,
            |t| t.set_artist("Band".into()),
        );

        let tracks = scan_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();

        let rows: Vec<(&str, String)> = tracks
            .iter()
            .map(|t| (t.title.as_str(), t.artist_line()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Tagged", String::new()),
                ("Midnight City", "M83".into()),
                ("Song - Live", "Band".into()),
            ]
        );
    }
}
