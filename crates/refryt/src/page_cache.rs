//! The album, playlist and artist pages visited lately, so going back to one shows it at once.
//!
//! The open page lives in the app's own fields; a page comes here when it is left and is taken
//! out again when it is opened, so there is only ever one copy of it to keep up to date.

use std::time::{Duration, Instant};

use crate::app::PlaylistSort;
use crate::innertube::Suggestions;
use crate::model::{Album, Artist, Playlist, Shelf};

/// Albums are small (a few dozen rows), so this is well under a megabyte.
pub const ALBUMS: usize = 16;
/// An artist page is a few shelves of cards; eight covers a long browse through related ones.
pub const ARTISTS: usize = 8;
/// Playlists kept, and the songs between them. A song is under a kilobyte, so the songs are
/// the bound that matters: about 5 MB at the most, and a list longer than that is not kept.
pub const PLAYLISTS: usize = 8;
pub const PLAYLIST_SONGS: usize = 5000;

/// How long a kept playlist that can't be read again behind itself is shown before it is
/// fetched afresh, as it may have been changed somewhere else.
pub const STANDS_FOR: Duration = Duration::from_secs(10 * 60);

/// The same for an album or an artist. They seldom change, but an app left in the tray for days
/// must still notice a new release.
pub const FRESH_FOR: Duration = Duration::from_secs(60 * 60);

/// The least recently left page goes first, once there are too many or they weigh too much.
pub struct RouteCache<V> {
    cap: usize,
    budget: usize,
    /// Oldest first. A handful of entries, so a scan is all the lookup it needs.
    entries: Vec<(String, V, usize)>,
}

impl<V> RouteCache<V> {
    pub fn new(cap: usize, budget: usize) -> Self {
        Self {
            cap,
            budget,
            entries: Vec::new(),
        }
    }

    pub fn put(&mut self, id: String, value: V, weight: usize) {
        self.entries.retain(|(k, _, _)| *k != id);
        if weight > self.budget {
            return;
        }
        self.entries.push((id, value, weight));
        while self.entries.len() > self.cap
            || self.entries.iter().map(|e| e.2).sum::<usize>() > self.budget
        {
            self.entries.remove(0);
        }
    }

    pub fn take(&mut self, id: &str) -> Option<V> {
        let at = self.entries.iter().position(|(k, _, _)| k == id)?;
        Some(self.entries.remove(at).1)
    }

    /// Forget every page `gone` picks out by its id.
    pub fn forget(&mut self, gone: impl Fn(&str) -> bool) {
        self.entries.retain(|(k, _, _)| !gone(k));
    }

    /// [`Self::take`], for a page that is not to be older than `limit` by its `read_at`.
    pub fn take_fresh(
        &mut self,
        id: &str,
        limit: Duration,
        read_at: impl Fn(&V) -> Instant,
    ) -> Option<V> {
        self.take(id).filter(|page| read_at(page).elapsed() < limit)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.entries.iter_mut().map(|(_, v, _)| v)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// A playlist page as it was left: the list, and what had been done to it.
pub struct KeptPlaylist {
    pub playlist: Playlist,
    pub sort: PlaylistSort,
    pub original_order: Option<Vec<String>>,
    pub suggestions: Option<Suggestions>,
    pub related: Vec<Shelf>,
    /// Later pages were loaded onto it.
    pub paged: bool,
    pub read_at: Instant,
}

impl KeptPlaylist {
    /// Whether it can be read again behind itself: a fresh read is the first page only, in the
    /// default order, so it must not take the place of a longer or a re-sorted list, and a mix
    /// comes back as a different list every time.
    pub fn can_reread(&self, default_sort: PlaylistSort) -> bool {
        !self.paged && !self.playlist.is_expanding() && self.sort == default_sort
    }
}

/// How the open playlist page stands with the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kept {
    /// Fetched for this visit.
    #[default]
    No,
    /// Shown from the cache, with a fresh read on its way to replace it.
    Rereading,
    /// Shown from the cache and staying: nothing may replace it until the next visit.
    Standing,
}

pub struct PageCache {
    /// With when each was read from YouTube.
    pub albums: RouteCache<(Album, Instant)>,
    pub artists: RouteCache<(Artist, Instant)>,
    pub playlists: RouteCache<KeptPlaylist>,
}

impl Default for PageCache {
    fn default() -> Self {
        Self {
            albums: RouteCache::new(ALBUMS, ALBUMS),
            artists: RouteCache::new(ARTISTS, ARTISTS),
            playlists: RouteCache::new(PLAYLISTS, PLAYLIST_SONGS),
        }
    }
}

impl PageCache {
    /// Drop everything: it all belongs to the account that was signed in.
    pub fn clear(&mut self) {
        self.albums.clear();
        self.artists.clear();
        self.playlists.clear();
    }

    /// A playlist changed somewhere: its kept copy, under either form of its id, is out of date.
    pub fn forget_playlist(&mut self, id: &str) {
        let id = crate::model::bare_playlist_id(id);
        self.playlists
            .forget(|k| crate::model::bare_playlist_id(k) == id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_goes_first_and_a_visit_renews() {
        let mut c = RouteCache::new(2, 2);
        c.put("a".into(), 1, 1);
        c.put("b".into(), 2, 1);
        // Visiting takes a page out; leaving it puts it back as the newest.
        let a = c.take("a").unwrap();
        c.put("a".into(), a, 1);
        c.put("c".into(), 3, 1);
        assert_eq!(c.take("b"), None);
        assert_eq!(c.take("a"), Some(1));
        assert_eq!(c.take("c"), Some(3));
    }

    #[test]
    fn weight_bounds_what_is_kept() {
        let mut c = RouteCache::new(8, 100);
        c.put("a".into(), 'a', 60);
        c.put("b".into(), 'b', 30);
        c.put("c".into(), 'c', 40);
        assert_eq!(c.take("a"), None, "made room");
        c.put("huge".into(), 'h', 101);
        assert_eq!(c.take("huge"), None);
        assert_eq!(c.take("b"), Some('b'), "an oversize page evicts nothing");
        // The same page again replaces itself rather than weighing twice.
        c.put("c".into(), 'C', 90);
        assert_eq!(c.take("c"), Some('C'));
    }

    #[test]
    fn a_page_read_too_long_ago_is_not_shown() {
        let mut c = RouteCache::new(2, 2);
        let now = Instant::now();
        c.put("a".into(), ('a', now), 1);
        assert_eq!(c.take_fresh("a", FRESH_FOR, |p| p.1), Some(('a', now)));
        c.put("a".into(), ('a', now), 1);
        assert_eq!(c.take_fresh("a", Duration::ZERO, |p| p.1), None);
    }

    fn playlist(id: &str) -> Playlist {
        Playlist {
            id: id.to_owned(),
            title: String::new(),
            description: None,
            author: String::new(),
            author_id: None,
            year: None,
            duration_text: None,
            track_count: None,
            thumbnail: None,
            privacy: None,
            editable: false,
            cover_edit: crate::model::CoverEdit::No,
            in_library: false,
            library_add: None,
            library_remove: None,
            saveable: false,
            tracks: Default::default(),
            source: crate::model::PlaylistSource::YouTube,
            extras: None,
        }
    }

    #[test]
    fn reread_only_an_untouched_first_page() {
        let kept = |id: &str, paged, sort| KeptPlaylist {
            playlist: playlist(id),
            sort,
            original_order: None,
            suggestions: None,
            related: Vec::new(),
            paged,
            read_at: Instant::now(),
        };
        let d = PlaylistSort::Default;
        assert!(kept("VLPLx", false, d).can_reread(d));
        assert!(!kept("VLPLx", true, d).can_reread(d), "paged");
        assert!(!kept("VLRDAMPLx", false, d).can_reread(d), "a mix");
        assert!(!kept("VLPLx", false, PlaylistSort::TitleAsc).can_reread(d));
        assert!(kept("VLPLx", false, PlaylistSort::TitleAsc).can_reread(PlaylistSort::TitleAsc));
    }

    #[test]
    fn a_playlist_is_forgotten_under_either_id() {
        let mut c = PageCache::default();
        let kept = KeptPlaylist {
            playlist: playlist("PLabc"),
            sort: PlaylistSort::Default,
            original_order: None,
            suggestions: None,
            related: Vec::new(),
            paged: false,
            read_at: Instant::now(),
        };
        c.playlists.put("VLPLabc".into(), kept, 1);
        c.forget_playlist("PLabc");
        assert!(c.playlists.take("VLPLabc").is_none());
    }
}
