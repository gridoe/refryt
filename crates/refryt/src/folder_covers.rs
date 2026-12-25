//! Covers chosen for folders of local files whose songs carry none.
//!
//! The picture is copied into the app's own data folder rather than written beside the music:
//! the listener's folders are theirs, and may be read-only. Which folder wears which picture is
//! in the settings (`Settings::folder_covers`).

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::local::{COVER_SCHEME, cover_path};
use crate::model::Track;

/// Smaller than this is an icon, not a cover.
const MIN_SIDE: u32 = 64;

/// Where the copies are kept.
pub fn dir() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "refryt")
        .context("could not find a data directory")?;
    Ok(dirs.data_dir().join("folder-covers"))
}

/// A folder as the settings name it: by its real path, as songs are.
pub fn key(folder: &Path) -> String {
    std::fs::canonicalize(folder)
        .unwrap_or_else(|_| folder.to_owned())
        .to_string_lossy()
        .into_owned()
}

/// Copy `picture` into `dir` as a square cover, and return the copy. Its name is taken from
/// what is in it, so a changed cover is a new address and never an old one still in memory.
/// The errors are worded for the listener.
pub fn keep(picture: &Path, dir: &Path) -> Result<PathBuf> {
    let jpeg = crate::playlist_cover::read_at_least(picture, MIN_SIDE)?.jpeg;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    jpeg.hash(&mut hasher);
    let path = dir.join(format!("{:016x}.jpg", hasher.finish()));
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&path, &*jpeg))
        .context("The cover couldn't be saved")?;
    Ok(path)
}

/// Delete the copies in `dir` that no folder wears any more.
pub fn sweep(covers: &BTreeMap<String, String>, dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if !covers.values().any(|c| Path::new(c) == path)
            && let Err(e) = std::fs::remove_file(&path)
        {
            tracing::debug!(path = %path.display(), error = %e, "could not remove an old folder cover");
        }
    }
}

/// Give every song without a cover of its own the one chosen for the nearest folder above it, of
/// those in `on_songs`. The others keep theirs to themselves, and choosing one of those changes
/// nothing for the songs. Undoes what an earlier call gave.
pub fn dress(
    tracks: &mut [Track],
    covers: &BTreeMap<String, String>,
    on_songs: &BTreeSet<String>,
    dir: &Path,
) {
    let given: BTreeMap<&Path, Arc<str>> = covers
        .iter()
        .filter(|(folder, _)| on_songs.contains(*folder))
        .map(|(folder, cover)| {
            let url = format!("{COVER_SCHEME}{cover}").into();
            (Path::new(folder.as_str()), url)
        })
        .collect();
    for track in tracks {
        let own = track
            .thumbnail
            .as_deref()
            .is_some_and(|t| !cover_path(t).is_some_and(|p| p.starts_with(dir)));
        if own {
            continue;
        }
        track.thumbnail = track
            .local_path
            .as_deref()
            .into_iter()
            .flat_map(|p| p.ancestors().skip(1))
            .find_map(|folder| given.get(folder).cloned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("refryt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_chosen_picture_is_kept_square_and_swept_when_dropped() {
        let dir = temp("folder-covers");
        let picture = dir.join("photo.png");
        image::RgbImage::from_fn(1600, 1200, |x, _| image::Rgb([(x / 8) as u8, 0, 0]))
            .save(&picture)
            .unwrap();
        let kept_in = dir.join("kept");
        let kept = keep(&picture, &kept_in).unwrap();
        let size = image::image_dimensions(&kept).unwrap();
        assert_eq!(size, (1200, 1200));
        assert_eq!(keep(&picture, &kept_in).unwrap(), kept, "the same picture");

        let mut covers = BTreeMap::new();
        covers.insert("/m/a".to_owned(), kept.to_string_lossy().into_owned());
        sweep(&covers, &kept_in);
        assert!(kept.exists());
        sweep(&BTreeMap::new(), &kept_in);
        assert!(!kept.exists());
        assert!(picture.exists(), "the listener's own picture stays");

        std::fs::write(dir.join("notes.png"), "not a picture").unwrap();
        assert!(keep(&dir.join("notes.png"), &kept_in).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn songs_take_the_nearest_folders_cover_and_keep_their_own() {
        let song = |path: &str, cover: Option<&str>| Track {
            video_id: path.to_owned(),
            title: path.to_owned(),
            artists: Vec::new(),
            album: None,
            album_id: None,
            duration: None,
            plays: None,
            explicit: false,
            like: crate::model::LikeStatus::Indifferent,
            in_library: false,
            library_add: None,
            library_remove: None,
            set_video_id: None,
            thumbnail: cover.map(Arc::from),
            rank: None,
            trend: crate::model::ChartTrend::Unknown,
            wide: false,
            local_path: Some(Arc::from(Path::new(path))),
        };
        let mut tracks = [
            song("/m/a/1.mp3", None),
            song("/m/a/b/2.mp3", None),
            song("/m/a/3.mp3", Some("local-cover:/m/a/3.mp3")),
            song("/m/c/4.mp3", None),
        ];
        let covers: BTreeMap<String, String> = [("/m/a", "/data/x.png"), ("/m/a/b", "/data/y.png")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        let worn = |tracks: &[Track]| -> Vec<Option<String>> {
            tracks
                .iter()
                .map(|t| t.thumbnail.as_deref().map(str::to_owned))
                .collect()
        };
        let dir = Path::new("/data");
        dress(&mut tracks, &covers, &BTreeSet::new(), dir);
        assert_eq!(worn(&tracks)[..2], [None, None], "off until asked for");
        let both = covers.keys().cloned().collect();
        dress(&mut tracks, &covers, &both, dir);
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            worn(&tracks),
            [
                some("local-cover:/data/x.png"),
                some("local-cover:/data/y.png"),
                some("local-cover:/m/a/3.mp3"),
                None,
            ]
        );
        // A cover that is for its folder alone leaves the songs what the one above gives them.
        dress(&mut tracks, &covers, &["/m/a".to_owned()].into(), dir);
        let x = some("local-cover:/data/x.png");
        assert_eq!(worn(&tracks)[..2], [x.clone(), x]);
        dress(&mut tracks, &BTreeMap::new(), &BTreeSet::new(), dir);
        assert_eq!(
            worn(&tracks),
            [None, None, some("local-cover:/m/a/3.mp3"), None]
        );
    }
}
