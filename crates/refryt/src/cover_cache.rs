//! Covers kept on disk, so a launch draws them from there rather than downloading each again.
//!
//! A file holds a cover's bytes as they were served, named by a hash of the address they came
//! from. The address carries the size and crop, so each of those is a file of its own.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

/// The folder's size past which the oldest covers go, and what it is cut back to.
const MAX_BYTES: u64 = 100 * 1024 * 1024;
const KEEP_BYTES: u64 = 75 * 1024 * 1024;
/// How long a cover is used before it is asked for again: a video's still can change under the
/// same address.
const FRESH_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// A cover found on disk.
pub struct Kept {
    pub bytes: Vec<u8>,
    /// Old enough to download again, though still better than nothing without a connection.
    pub stale: bool,
}

#[derive(Clone)]
pub struct CoverCache {
    dir: Option<PathBuf>,
}

impl CoverCache {
    /// The cache in the app's cache folder.
    pub fn in_cache_folder() -> Self {
        Self::with(
            directories::ProjectDirs::from("", "", "refryt")
                .map(|dirs| dirs.cache_dir().join("covers")),
        )
    }

    fn with(dir: Option<PathBuf>) -> Self {
        let dir = dir.filter(|dir| {
            std::fs::create_dir_all(dir)
                .inspect_err(|e| tracing::warn!(error = %e, "covers won't be kept on disk"))
                .is_ok()
        });
        Self { dir }
    }

    fn path(&self, url: &str) -> Option<PathBuf> {
        let digest = Sha256::digest(url.as_bytes());
        let name: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
        Some(self.dir.as_ref()?.join(name))
    }

    pub async fn get(&self, url: &str) -> Option<Kept> {
        let path = self.path(url)?;
        let bytes = tokio::fs::read(&path).await.ok()?;
        let age = tokio::fs::metadata(&path)
            .await
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.elapsed().ok());
        Some(Kept {
            bytes,
            stale: age.is_some_and(|age| age > FRESH_FOR),
        })
    }

    /// Keep a cover, under a name of its own until it is whole: two sizes of the window can ask
    /// for the same one at once, and a quit can land mid-write.
    pub async fn put(&self, url: &str, bytes: &[u8]) {
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let Some(path) = self.path(url) else { return };
        let part = path.with_extension(format!(
            "{}-{}.part",
            std::process::id(),
            WRITES.fetch_add(1, Ordering::Relaxed)
        ));
        let written = match tokio::fs::write(&part, bytes).await {
            Ok(()) => tokio::fs::rename(&part, &path).await,
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            tracing::debug!(error = %e, "could not keep a cover");
            let _ = tokio::fs::remove_file(&part).await;
        }
    }

    /// Forget a cover that would not decode.
    pub async fn remove(&self, url: &str) {
        if let Some(path) = self.path(url) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }

    /// Cut the folder back to size. Lists and stats every file, so off the UI thread.
    pub fn prune(&self) {
        if let Some(dir) = &self.dir {
            prune(dir, MAX_BYTES, KEEP_BYTES);
        }
    }
}

fn prune(dir: &Path, max: u64, keep: u64) {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(|m| m.is_file())?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    // A write cut short by a quit; one still going is seconds old.
    files.retain(|(at, _, path)| {
        let abandoned = path.extension().is_some_and(|x| x == "part")
            && at
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(3600));
        !(abandoned && std::fs::remove_file(path).is_ok())
    });
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= max {
        return;
    }
    files.sort_by_key(|(at, _, _)| *at);
    for (_, len, path) in files {
        if total <= keep {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("refryt-covers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn age(path: &Path, by: Duration) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - by).unwrap();
    }

    #[tokio::test]
    async fn a_kept_cover_comes_back_and_each_size_is_its_own() {
        let dir = scratch("get");
        let cache = CoverCache::with(Some(dir.clone()));
        cache.put("https://x/y=w64-h64", b"small").await;
        let kept = cache.get("https://x/y=w64-h64").await.expect("kept");
        assert_eq!((kept.bytes.as_slice(), kept.stale), (&b"small"[..], false));
        assert!(cache.get("https://x/y=w256-h256").await.is_none());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "a .part stayed"
        );

        cache.remove("https://x/y=w64-h64").await;
        assert!(cache.get("https://x/y=w64-h64").await.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_old_cover_is_stale_but_still_there() {
        let dir = scratch("stale");
        let cache = CoverCache::with(Some(dir.clone()));
        cache.put("u", b"old").await;
        age(
            &cache.path("u").unwrap(),
            FRESH_FOR + Duration::from_secs(60),
        );
        assert!(cache.get("u").await.expect("kept").stale);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn past_the_limit_the_oldest_covers_go_first() {
        let dir = scratch("prune");
        std::fs::create_dir_all(&dir).unwrap();
        for (i, name) in ["oldest", "older", "newer", "newest"].iter().enumerate() {
            let path = dir.join(name);
            std::fs::write(&path, [0u8; 10]).unwrap();
            age(&path, Duration::from_secs(400 - 100 * i as u64));
        }
        prune(&dir, 40, 20);
        assert!(dir.join("oldest").exists(), "pruned within the limit");
        prune(&dir, 39, 20);
        assert!(!dir.join("oldest").exists() && !dir.join("older").exists());
        assert!(dir.join("newer").exists() && dir.join("newest").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
