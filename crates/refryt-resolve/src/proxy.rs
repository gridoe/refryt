//! A loopback HTTP server that feeds mpv a YouTube stream fetched in ranges.
//!
//! The guest resolver's URLs are throttled when read in one unranged GET — 0.1 MiB in 4 s,
//! measured 2026-09-23 — and that is exactly how mpv reads a URL (`Range: bytes=0-`). Asked in
//! ranges the same URL gives ~1.5 MB/s on a warm connection. So mpv is handed
//! `http://127.0.0.1:PORT/…` instead, and this answers its (ranged or not) requests by fetching
//! the upstream in ranges: a small first one so sound starts early, then 1 MiB ones, always one
//! ahead of what mpv is reading. Unlike Sonora, which downloads the whole file before decoding,
//! playback starts on the first range and memory stays at about two ranges per stream.
//!
//! Two more things fall out of sitting in the middle:
//! - **Prefetched heads.** [`StreamProxy::warm`] pulls the first 256 KiB of the *next* track
//!   while this one plays, which also leaves a pooled connection to its host open, so switching
//!   starts from memory.
//! - **Expiry without a gap.** A 403/410 from the host (the URL expired, typically after ~6 h
//!   paused) re-resolves the video and retries the same range; mpv never sees it.
//! - **Keeping songs.** With [`StreamProxy::record_to`] set, every byte handed to mpv is also
//!   written to a file at its place. Once a file holds the whole stream it is finished and
//!   reported, so a song can play again with no connection and no second download.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io::{Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use crate::{AudioStream, GUEST_USER_AGENT, VideoId};

/// The first range after a (re)start of reading: small, so the first sound waits on as little
/// as possible.
const FIRST_RANGE: u64 = 64 * 1024;
/// Every range after the first.
const RANGE: u64 = 1024 * 1024;
/// What [`StreamProxy::warm`] fetches ahead for the next track.
const HEAD: u64 = 256 * 1024;
/// Streams kept registered: the current track, the prefetched next, and a few behind for a quick
/// "previous". Older ones are forgotten; a connection still reading one keeps it alive.
const MAX_ENTRIES: usize = 6;

/// Resolve a video again, past any cache, when its URL has stopped working.
pub type Refresh =
    Arc<dyn Fn(VideoId) -> Pin<Box<dyn Future<Output = Result<AudioStream>> + Send>> + Send + Sync>;

/// Told about each finished file: the video, where it is and its size.
pub type Recorded = Arc<dyn Fn(VideoId, PathBuf, u64) + Send + Sync>;

/// Called once when a ranged stream is cut off mid-playback (403/410 even after refresh, or a
/// refresh that returned a different file/itag). Receives the video id and the `resolved_by`
/// label of the stream that was cut off.
pub type Cutoff = Arc<dyn Fn(VideoId, &'static str) + Send + Sync>;

/// Where finished files go, and who hears about them.
struct Recording {
    dir: PathBuf,
    done: Recorded,
}

struct Entry {
    id: VideoId,
    url: Mutex<Url>,
    user_agent: Mutex<&'static str>,
    itag: u32,
    resolved_by: &'static str,
    length: u64,
    mime: String,
    head: Mutex<Option<Arc<Vec<u8>>>>,
    record: Mutex<Option<Recorder>>,
    /// Set once a range still returns 403/410 after refresh (or refresh changed streams). Later
    /// reconnects on this entry immediately get 503 instead of looping refreshes.
    abandoned: AtomicBool,
}

impl Entry {
    /// Keep `bytes`, which start at `offset`, if this stream is being kept.
    fn keep(&self, offset: u64, bytes: &[u8]) {
        let mut slot = self.record.lock().unwrap();
        let Some(recorder) = slot.as_mut() else {
            return;
        };
        match recorder.write(offset, bytes, self.length) {
            Ok(false) => {}
            Ok(true) => {
                if let Some(recorder) = slot.take() {
                    recorder.finish(&self.id, self.length);
                }
            }
            Err(e) => {
                tracing::debug!(id = %self.id, error = %format!("{e:#}"), "stream proxy: stopped keeping a song");
                *slot = None;
            }
        }
    }
}

/// A file being filled in as a stream is read, in whatever order its parts arrive.
struct Recorder {
    file: std::fs::File,
    partial: PathBuf,
    finished: PathBuf,
    recording: Arc<Recording>,
    /// The spans written so far, as sorted, merged `start..end` pairs.
    covered: Vec<(u64, u64)>,
}

impl Recorder {
    fn start(recording: &Arc<Recording>, id: &VideoId, mime: &str) -> std::io::Result<Self> {
        let extension = match mime.split(';').next().unwrap_or_default().trim() {
            "audio/webm" => "webm",
            "audio/mp4" => "m4a",
            _ => "audio",
        };
        let partial = recording.dir.join(format!(".{id}.part"));
        Ok(Self {
            file: std::fs::File::create(&partial)?,
            partial,
            finished: recording.dir.join(format!("{id}.{extension}")),
            recording: Arc::clone(recording),
            covered: Vec::new(),
        })
    }

    /// Write `bytes` at `offset`. True once the file holds all `length` bytes.
    fn write(&mut self, offset: u64, bytes: &[u8], length: u64) -> std::io::Result<bool> {
        if bytes.is_empty() {
            return Ok(false);
        }
        // Ignore range reads that run past the known length. A mirror failover inside
        // `fetch_range` (or a short upstream answer padded by a proxy range) can hand back
        // bytes beyond EOF; writing them at their true offset would extend the partial
        // past `length`, so `covered == [(0, length)]` could never become true and the
        // song would pin the UI in a perpetual "downloading next track" state.
        let end = offset.saturating_add(bytes.len() as u64);
        if end > length {
            let keep = length.saturating_sub(offset) as usize;
            if keep == 0 {
                tracing::debug!(
                    offset,
                    len = bytes.len() as u64,
                    length,
                    "stream proxy: ignoring bytes past end of stream"
                );
                return Ok(false);
            }
            tracing::debug!(
                offset,
                len = bytes.len() as u64,
                length,
                "stream proxy: truncating bytes past end of stream"
            );
            self.file.seek(SeekFrom::Start(offset))?;
            self.file.write_all(&bytes[..keep])?;
            cover(&mut self.covered, offset, offset + keep as u64);
            return Ok(self.covered == [(0, length)]);
        }
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(bytes)?;
        cover(&mut self.covered, offset, offset + bytes.len() as u64);
        Ok(self.covered == [(0, length)])
    }

    fn finish(mut self, id: &VideoId, length: u64) {
        let finished = std::mem::take(&mut self.finished);
        let renamed = self
            .file
            .flush()
            .and_then(|()| std::fs::rename(&self.partial, &finished));
        match renamed {
            Ok(()) => {
                self.partial = PathBuf::new();
                (self.recording.done)(id.clone(), finished, length);
            }
            Err(e) => {
                tracing::debug!(%id, error = %e, "stream proxy: could not finish a kept song");
            }
        }
    }
}

impl Drop for Recorder {
    /// A stream let go of before it was all read leaves nothing behind.
    fn drop(&mut self) {
        if !self.partial.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.partial);
        }
    }
}

/// Add `start..end` to sorted, merged spans.
fn cover(spans: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    let (mut start, mut end) = (start, end);
    spans.retain(|&(s, e)| {
        if s <= end && start <= e {
            start = start.min(s);
            end = end.max(e);
            false
        } else {
            true
        }
    });
    let at = spans.partition_point(|&(s, _)| s < start);
    spans.insert(at, (start, end));
}

pub struct StreamProxy {
    addr: SocketAddr,
    /// A per-run path prefix, so another local process cannot guess stream paths.
    secret: String,
    http: reqwest::Client,
    refresh: Refresh,
    cutoff: Mutex<Option<Cutoff>>,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    order: Mutex<VecDeque<String>>,
    recording: Mutex<Option<Arc<Recording>>>,
}

impl StreamProxy {
    /// Bind to a free loopback port and start serving on `runtime`.
    pub fn start(
        runtime: &tokio::runtime::Handle,
        http: reqwest::Client,
        refresh: Refresh,
    ) -> Result<Arc<Self>> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")
            .context("could not open the stream proxy's port")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let proxy = Arc::new(Self {
            addr,
            secret: secret(),
            http,
            refresh,
            cutoff: Mutex::new(None),
            entries: Mutex::new(HashMap::new()),
            order: Mutex::new(VecDeque::new()),
            recording: Mutex::new(None),
        });
        let serving = Arc::clone(&proxy);
        runtime.spawn(async move {
            let listener = match tokio::net::TcpListener::from_std(listener) {
                Ok(listener) => listener,
                Err(e) => {
                    tracing::error!(error = %e, "stream proxy: could not listen");
                    return;
                }
            };
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    continue;
                };
                let proxy = Arc::clone(&serving);
                tokio::spawn(async move {
                    if let Err(e) = proxy.serve(socket).await {
                        tracing::debug!(error = %format!("{e:#}"), "stream proxy: connection ended");
                    }
                });
            }
        });
        Ok(proxy)
    }

    /// Keep each stream read from now on in `dir`, telling `done` as each file is finished. `None`
    /// stops, and drops what is half kept.
    pub fn record_to(&self, to: Option<(PathBuf, Recorded)>) {
        let recording = to.map(|(dir, done)| Arc::new(Recording { dir, done }));
        *self.recording.lock().unwrap() = recording.clone();
        for entry in self.entries.lock().unwrap().values() {
            let mut slot = entry.record.lock().unwrap();
            *slot = recording
                .as_ref()
                .and_then(|r| Recorder::start(r, &entry.id, &entry.mime).ok());
        }
    }

    /// Register a callback invoked once when a stream is cut off mid-playback (403/410 even after
    /// refresh, or refresh returning a different stream).
    pub fn on_cutoff(&self, cb: Cutoff) {
        *self.cutoff.lock().unwrap() = Some(cb);
    }

    /// Register `stream` for `id` and return the URL mpv should load. Re-registering a video
    /// keeps its prefetched head when the stream is the same file (same length, itag and
    /// resolver).
    pub fn url_for(&self, id: &VideoId, stream: &AudioStream) -> Result<Url> {
        let length = stream
            .content_length
            .context("a ranged stream needs a known length")?;
        let ua = stream.user_agent.unwrap_or(GUEST_USER_AGENT);
        let key = id.as_str().to_owned();
        let mut entries = self.entries.lock().unwrap();
        match entries.get(&key) {
            Some(entry)
                if entry.length == length
                    && entry.itag == stream.itag
                    && entry.resolved_by == stream.resolved_by =>
            {
                *entry.url.lock().unwrap() = stream.url.clone();
                *entry.user_agent.lock().unwrap() = ua;
                entry.abandoned.store(false, Ordering::Release);
                // Played again: keep it this time, if it wasn't kept the first time.
                let mut slot = entry.record.lock().unwrap();
                if slot.is_none()
                    && let Some(recording) = self.recording.lock().unwrap().as_ref()
                {
                    *slot = Recorder::start(recording, id, &entry.mime).ok();
                }
            }
            _ => {
                let mime = stream
                    .mime
                    .clone()
                    .unwrap_or_else(|| "application/octet-stream".to_owned());
                let record = self
                    .recording
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|r| Recorder::start(r, id, &mime).ok());
                entries.insert(
                    key.clone(),
                    Arc::new(Entry {
                        id: id.clone(),
                        url: Mutex::new(stream.url.clone()),
                        user_agent: Mutex::new(ua),
                        itag: stream.itag,
                        resolved_by: stream.resolved_by,
                        length,
                        mime,
                        head: Mutex::new(None),
                        record: Mutex::new(record),
                        abandoned: AtomicBool::new(false),
                    }),
                );
            }
        }
        let mut order = self.order.lock().unwrap();
        order.retain(|k| k != &key);
        order.push_back(key.clone());
        while order.len() > MAX_ENTRIES {
            if let Some(old) = order.pop_front() {
                entries.remove(&old);
            }
        }
        Url::parse(&format!("http://{}/{}/{key}", self.addr, self.secret))
            .context("could not build the proxy URL")
    }

    /// Fetch the first 256 KiB of a registered stream ahead of time. Also opens, and so warms, a
    /// pooled connection to its host.
    pub async fn warm(&self, id: &VideoId) {
        let Some(entry) = self.entries.lock().unwrap().get(id.as_str()).cloned() else {
            return;
        };
        if entry.head.lock().unwrap().is_some() {
            return;
        }
        let end = HEAD.min(entry.length) - 1;
        match self.fetch(&entry, 0, end).await {
            Ok(bytes) => *entry.head.lock().unwrap() = Some(Arc::new(bytes)),
            Err(e) => tracing::debug!(%id, error = %format!("{e:#}"), "stream proxy: warm failed"),
        }
    }

    /// Answer one request, then close: ffmpeg opens a new connection for each seek anyway.
    async fn serve(&self, mut socket: tokio::net::TcpStream) -> Result<()> {
        let request = read_request(&mut socket).await?;
        let Some(entry) = request
            .path
            .strip_prefix(&format!("/{}/", self.secret))
            .and_then(|key| self.entries.lock().unwrap().get(key).cloned())
        else {
            socket
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await?;
            return Ok(());
        };
        if entry.abandoned.load(Ordering::Acquire) {
            socket
                .write_all(
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await?;
            return Ok(());
        }
        let Some((start, end)) = span(request.range.as_deref(), entry.length) else {
            let header = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                entry.length
            );
            socket.write_all(header.as_bytes()).await?;
            return Ok(());
        };
        let header = if request.range.is_some() {
            format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                entry.mime,
                entry.length,
                end - start + 1
            )
        } else {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                entry.mime, entry.length
            )
        };
        socket.write_all(header.as_bytes()).await?;
        if request.head_only {
            return Ok(());
        }
        self.stream_body(&mut socket, &entry, start, end).await
    }

    /// Write bytes `start..=end`: the prefetched head where it covers them, then upstream ranges,
    /// each fetched while the one before it is being written.
    async fn stream_body(
        &self,
        socket: &mut tokio::net::TcpStream,
        entry: &Arc<Entry>,
        start: u64,
        end: u64,
    ) -> Result<()> {
        let mut pos = start;
        let head = entry.head.lock().unwrap().clone();
        if let Some(head) = head
            && pos < head.len() as u64
        {
            let until = (end + 1).min(head.len() as u64);
            let part = &head[pos as usize..until as usize];
            entry.keep(pos, part);
            socket.write_all(part).await?;
            pos = until;
        }
        if pos > end {
            return Ok(());
        }
        let mut next = Some(self.spawn_fetch(entry, pos, (pos + FIRST_RANGE - 1).min(end)));
        while let Some(task) = next.take() {
            let bytes = task.await.context("range task did not finish")??;
            if bytes.is_empty() {
                bail!("the stream host sent an empty range at {pos}");
            }
            entry.keep(pos, &bytes);
            pos += bytes.len() as u64;
            if pos <= end {
                next = Some(self.spawn_fetch(entry, pos, (pos + RANGE - 1).min(end)));
            }
            if let Err(e) = socket.write_all(&bytes).await {
                // mpv went away (a seek, a skip): stop fetching for it.
                if let Some(task) = next.take() {
                    task.abort();
                }
                return Err(e.into());
            }
        }
        Ok(())
    }

    fn spawn_fetch(
        &self,
        entry: &Arc<Entry>,
        start: u64,
        end: u64,
    ) -> tokio::task::JoinHandle<Result<Vec<u8>>> {
        let (http, refresh, cutoff, entry) = (
            self.http.clone(),
            Arc::clone(&self.refresh),
            self.cutoff.lock().unwrap().clone(),
            Arc::clone(entry),
        );
        tokio::spawn(async move {
            fetch_range(&http, &refresh, cutoff.as_ref(), &entry, start, end).await
        })
    }

    async fn fetch(&self, entry: &Arc<Entry>, start: u64, end: u64) -> Result<Vec<u8>> {
        let cutoff = self.cutoff.lock().unwrap().clone();
        fetch_range(
            &self.http,
            &self.refresh,
            cutoff.as_ref(),
            entry,
            start,
            end,
        )
        .await
    }
}

/// Mark `entry` abandoned and notify the app once so it can reload on a fallback client while
/// stopping mpv's curl reconnects from hammering refreshes.
fn abandon(entry: &Entry, cutoff: Option<&Cutoff>) {
    if !entry.abandoned.swap(true, Ordering::AcqRel)
        && let Some(cb) = cutoff
    {
        cb(entry.id.clone(), entry.resolved_by);
    }
}

/// One upstream range. A refusal that means the URL has lapsed re-resolves the video and
/// tries the same range once more; a host that will not take the connection at all is
/// failover, not expiry, so the range is retried on the next node in `mn=` and the entry
/// kept on the one that answers — the remaining ranges then reuse that host without paying
/// for the dead node again.
async fn fetch_range(
    http: &reqwest::Client,
    refresh: &Refresh,
    cutoff: Option<&Cutoff>,
    entry: &Entry,
    start: u64,
    end: u64,
) -> Result<Vec<u8>> {
    // Bound each attempt through response headers, including DNS/TCP/TLS and pooled
    // connections. Body reads rely on the client's stall `read_timeout` rather than this
    // short header deadline, since a healthy 1 MiB range on a slow link can take longer
    // than STREAM_DEADLINE overall while still making progress.
    let get = |url: Url, ua: &'static str| async move {
        Ok::<_, anyhow::Error>(
            tokio::time::timeout(
                crate::STREAM_DEADLINE,
                http.get(url)
                    .header("Range", format!("bytes={start}-{end}"))
                    .header("User-Agent", ua)
                    .header("Accept-Encoding", "identity")
                    .send(),
            )
            .await
            .with_context(|| {
                format!(
                    "the stream host did not answer within {} seconds",
                    crate::STREAM_DEADLINE.as_secs()
                )
            })??,
        )
    };
    let url = entry.url.lock().unwrap().clone();
    let ua = *entry.user_agent.lock().unwrap();
    let mut response = match get(url.clone(), ua).await {
        Ok(response) => response,
        Err(e) => {
            // Transport failures and the header deadline try mirrors; HTTP refusals are
            // handled below.
            let mut reached = Err(e);
            for node in crate::mn_mirrors(&url) {
                let Some(mirrored) = crate::mirror_url(&url, &node) else {
                    continue;
                };
                // A mirror that answers 5xx is no better than the dead node; 403/410 stay
                // usable so the expiry path below still re-resolves.
                if let Ok(answered) = get(mirrored.clone(), ua).await
                    && (answered.status().is_success()
                        || matches!(answered.status().as_u16(), 403 | 410))
                {
                    tracing::info!(
                        id = %entry.id,
                        host = mirrored.host_str().unwrap_or_default(),
                        "stream proxy: host unreachable; reading from a mirror"
                    );
                    *entry.url.lock().unwrap() = mirrored;
                    reached = Ok(answered);
                    break;
                }
            }
            match reached {
                Ok(response) => response,
                Err(lost) => return Err(lost).context("cannot reach the stream host"),
            }
        }
    };
    if matches!(response.status().as_u16(), 403 | 410) {
        if entry.abandoned.load(Ordering::Acquire) {
            bail!("the stream was cut off by the host at bytes {start}-{end}");
        }
        tracing::info!(id = %entry.id, status = %response.status(), "stream proxy: URL lapsed; resolving again");
        let fresh = refresh(entry.id.clone()).await?;
        let same_stream = fresh.content_length == Some(entry.length)
            && (entry.itag == 0 || fresh.itag == 0 || fresh.itag == entry.itag);
        if !same_stream {
            tracing::warn!(
                id = %entry.id,
                old_itag = entry.itag,
                new_itag = fresh.itag,
                "stream proxy: refresh returned a different stream; requesting reload"
            );
            abandon(entry, cutoff);
            bail!(
                "stream changed on refresh (itag {} -> {}); reloading",
                entry.itag,
                fresh.itag
            );
        }
        let fresh_ua = fresh.user_agent.unwrap_or(GUEST_USER_AGENT);
        *entry.url.lock().unwrap() = fresh.url.clone();
        *entry.user_agent.lock().unwrap() = fresh_ua;
        response = get(fresh.url, fresh_ua)
            .await
            .context("cannot reach the stream host")?;
        if matches!(response.status().as_u16(), 403 | 410) {
            tracing::warn!(
                id = %entry.id,
                status = %response.status(),
                start,
                "stream proxy: stream still refused after refresh; abandoning entry"
            );
            abandon(entry, cutoff);
        }
    }
    let status = response.status();
    if !status.is_success() {
        bail!("the stream host answered {status} for bytes {start}-{end}");
    }
    if status == reqwest::StatusCode::OK && start > 0 {
        bail!("the stream host ignored the range request at {start}");
    }
    let mut bytes = match response.bytes().await {
        Ok(bytes) => bytes.to_vec(),
        Err(first_err) => {
            // The host answered headers then stalled (read_timeout) or dropped mid-range:
            // fail over to a mirror so later ranges do not stay pinned to the stalled node.
            let current = entry.url.lock().unwrap().clone();
            let current_ua = *entry.user_agent.lock().unwrap();
            let mut recovered = None;
            for node in crate::mn_mirrors(&current) {
                let Some(mirrored) = crate::mirror_url(&current, &node) else {
                    continue;
                };
                if let Ok(answered) = get(mirrored.clone(), current_ua).await
                    && answered.status().is_success()
                    && !(answered.status() == reqwest::StatusCode::OK && start > 0)
                    && let Ok(bytes) = answered.bytes().await
                {
                    tracing::info!(
                        id = %entry.id,
                        host = mirrored.host_str().unwrap_or_default(),
                        "stream proxy: host stalled mid-range; reading from a mirror"
                    );
                    *entry.url.lock().unwrap() = mirrored;
                    recovered = Some(bytes.to_vec());
                    break;
                }
            }
            match recovered {
                Some(bytes) => bytes,
                None => return Err(first_err).context("the stream host stopped mid-range"),
            }
        }
    };
    let expected = (end - start + 1) as usize;
    if bytes.len() > expected {
        tracing::debug!(
            id = %entry.id,
            start,
            end,
            got = bytes.len(),
            expected,
            "stream proxy: truncating upstream range past requested end"
        );
        bytes.truncate(expected);
    }
    Ok(bytes)
}

struct Request {
    path: String,
    range: Option<String>,
    head_only: bool,
}

/// Read a request's line and headers; mpv's requests carry no body.
async fn read_request(socket: &mut tokio::net::TcpStream) -> Result<Request> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            bail!("the client closed before sending a request");
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > 16 * 1024 {
            bail!("request headers too large");
        }
    }
    parse_request(&String::from_utf8_lossy(&buf))
}

fn parse_request(text: &str) -> Result<Request> {
    let mut lines = text.lines();
    let mut first = lines.next().context("empty request")?.split_whitespace();
    let method = first.next().context("no method")?;
    let path = first.next().context("no path")?.to_owned();
    if method != "GET" && method != "HEAD" {
        bail!("unsupported method {method}");
    }
    let range = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("range")
            .then(|| value.trim().to_owned())
    });
    Ok(Request {
        path,
        range,
        head_only: method == "HEAD",
    })
}

/// The inclusive byte span a `Range` header asks for, clamped to the file; the whole file
/// without one. `None` when it asks for nothing that exists.
fn span(range: Option<&str>, length: u64) -> Option<(u64, u64)> {
    if length == 0 {
        return None;
    }
    let last = length - 1;
    let Some(range) = range else {
        return Some((0, last));
    };
    let spec = range
        .trim()
        .strip_prefix("bytes=")?
        .split(',')
        .next()?
        .trim();
    let (from, to) = spec.split_once('-')?;
    let (start, end) = match (from.trim(), to.trim()) {
        ("", suffix) => {
            let n: u64 = suffix.parse().ok()?;
            (length.saturating_sub(n), last)
        }
        (from, "") => (from.parse().ok()?, last),
        (from, to) => (from.parse().ok()?, to.parse::<u64>().ok()?.min(last)),
    };
    (start <= end && start <= last).then_some((start, end))
}

/// An unguessable-enough path prefix for this run, from the standard library's own random
/// hashing keys (no extra dependency for one value).
fn secret() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn ranges_are_read_the_way_ffmpeg_and_mpv_send_them() {
        assert_eq!(span(None, 1000), Some((0, 999)));
        assert_eq!(span(Some("bytes=0-"), 1000), Some((0, 999)));
        assert_eq!(span(Some("bytes=500-"), 1000), Some((500, 999)));
        assert_eq!(span(Some("bytes=10-19"), 1000), Some((10, 19)));
        assert_eq!(span(Some("bytes=990-5000"), 1000), Some((990, 999)));
        assert_eq!(span(Some("bytes=-100"), 1000), Some((900, 999)));
        assert_eq!(span(Some("bytes=1000-"), 1000), None);
        assert_eq!(span(Some("items=0-1"), 1000), None);
    }

    /// A fake stream host serving `data` in ranges, counting requests, and refusing with 403 the
    /// first `refuse` of them.
    async fn fake_host(
        data: Arc<Vec<u8>>,
        refuse: usize,
    ) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let paths = Arc::new(Mutex::new(Vec::new()));
        let (seen, seen_paths) = (Arc::clone(&count), Arc::clone(&paths));
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let data = Arc::clone(&data);
                let n = seen.fetch_add(1, Ordering::SeqCst);
                let paths = Arc::clone(&seen_paths);
                tokio::spawn(async move {
                    let request = read_request(&mut socket).await.unwrap();
                    paths.lock().unwrap().push(request.path.clone());
                    if n < refuse {
                        let _ = socket
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let (start, end) = span(request.range.as_deref(), data.len() as u64).unwrap();
                    let body = &data[start as usize..=end as usize];
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                });
            }
        });
        (base, count, paths)
    }

    fn stream(url: &str, length: usize) -> AudioStream {
        AudioStream {
            url: Url::parse(url).unwrap(),
            itag: 251,
            codec: crate::Codec::Opus,
            bitrate_kbps: 160,
            content_length: Some(length as u64),
            duration: None,
            expires_at: None,
            loudness_db: None,
            resolved_by: crate::VISIONOS_RESOLVER,
            mime: Some("audio/webm".to_owned()),
            needs_ranged: true,
            user_agent: Some(GUEST_USER_AGENT),
        }
    }

    fn data(len: usize) -> Arc<Vec<u8>> {
        Arc::new((0..len).map(|i| (i % 251) as u8).collect())
    }

    fn no_refresh() -> Refresh {
        Arc::new(|_| Box::pin(async { bail!("no refresh in this test") }))
    }

    async fn get(url: &Url, range: Option<&str>) -> (u16, Vec<u8>) {
        let mut request = reqwest::Client::new().get(url.clone());
        if let Some(range) = range {
            request = request.header("Range", range);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.bytes().await.unwrap().to_vec())
    }

    fn id() -> VideoId {
        VideoId::new("dQw4w9WgXcQ").unwrap()
    }

    /// mpv's plain request is answered in full, but upstream it is several ranged requests —
    /// never the one unranged read YouTube throttles.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_unranged_read_is_served_from_ranged_upstream_requests() {
        let body = data(2_500_000);
        let (base, count, _) = fake_host(Arc::clone(&body), 0).await;
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();

        let (status, bytes) = get(&url, None).await;
        assert_eq!(status, 200);
        assert_eq!(bytes, *body);
        // 64 KiB, then 1 MiB ranges: 64K + 1M + 1M + the rest.
        assert_eq!(count.load(Ordering::SeqCst), 4);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seek_gets_exactly_its_bytes() {
        let body = data(3_000_000);
        let (base, _, _) = fake_host(Arc::clone(&body), 0).await;
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();

        let (status, bytes) = get(&url, Some("bytes=1500000-")).await;
        assert_eq!(status, 206);
        assert_eq!(bytes, body[1_500_000..]);
    }

    /// A warmed head answers the start of the stream with no request to the host at all.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_warmed_head_is_served_from_memory() {
        let body = data(1_000_000);
        let (base, count, _) = fake_host(Arc::clone(&body), 0).await;
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();
        proxy.warm(&id()).await;
        let after_warm = count.load(Ordering::SeqCst);

        let (_, bytes) = get(&url, Some("bytes=0-100000")).await;
        assert_eq!(bytes, body[..=100_000]);
        assert_eq!(
            count.load(Ordering::SeqCst),
            after_warm,
            "served from the head"
        );
    }

    /// An expired URL is re-resolved and the same range fetched again; the reader just gets its
    /// bytes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_lapsed_url_is_resolved_again_without_the_reader_noticing() {
        let body = data(200_000);
        let (base, _, paths) = fake_host(Arc::clone(&body), 1).await;
        let fresh = format!("{base}/fresh");
        let refreshed = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&refreshed);
        let len = body.len();
        let refresh: Refresh = Arc::new(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            let fresh = fresh.clone();
            Box::pin(async move { Ok(stream(&fresh, len)) })
        });
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            refresh,
        )
        .unwrap();
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/stale"), len))
            .unwrap();

        let (status, bytes) = get(&url, None).await;
        assert_eq!(status, 200);
        assert_eq!(bytes, *body);
        assert_eq!(refreshed.load(Ordering::SeqCst), 1);
        let paths = paths.lock().unwrap();
        assert_eq!(paths[0], "/stale");
        assert!(paths[1..].iter().all(|p| p == "/fresh"), "{paths:?}");
    }

    #[tokio::test]
    async fn proxy_skips_broken_mirrors_and_keeps_the_working_mirror_for_later_ranges() {
        use crate::tests::mirror_fixture::{FAILED, LIVE, MirrorHost, PRIMARY, REFUSED};
        use std::time::Duration;

        tokio::time::timeout(Duration::from_secs(10), async {
            let body = data(300_000);
            let host = MirrorHost::start(
                &[
                    (PRIMARY, None),
                    (FAILED, None),
                    (REFUSED, Some(503)),
                    (LIVE, Some(206)),
                ],
                Arc::clone(&body),
            )
            .await;
            let http = host.http.clone();
            let proxy = StreamProxy::start(
                &tokio::runtime::Handle::current(),
                http.clone(),
                no_refresh(),
            )
            .unwrap();
            let upstream = host.url(
                PRIMARY,
                "mn=sn-primary,sn-failed,sn-refused,sn-live&sig=A%2Fb%2BC",
            );
            let url = proxy
                .url_for(&id(), &stream(upstream.as_str(), body.len()))
                .unwrap();

            // The first seek spans several upstream reads; the second is a new player request.
            for (start, end) in [(17_001, 180_019), (210_013, 220_091)] {
                let response = http
                    .get(url.clone())
                    .header("Range", format!("bytes={start}-{end}"))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status().as_u16(), 206);
                assert_eq!(
                    response.headers()["content-range"].to_str().unwrap(),
                    format!("bytes {start}-{end}/{}", body.len())
                );
                assert_eq!(response.bytes().await.unwrap().as_ref(), &body[start..=end]);
            }

            let seen = host.finish().await;
            let hosts: Vec<_> = seen.iter().map(|r| r.host.as_str()).collect();
            assert!(hosts.starts_with(&[PRIMARY, FAILED, REFUSED]), "{hosts:?}");
            assert!(hosts.len() > 3, "{hosts:?}");
            assert!(hosts[3..].iter().all(|host| *host == LIVE), "{hosts:?}");
        })
        .await
        .expect("proxy mirror recovery did not finish");
    }

    /// Missing response headers must reach the mirror deadline, not a fixture-generated EOF.
    #[tokio::test]
    async fn proxy_recovers_when_the_primary_keeps_the_connection_open_without_headers() {
        use crate::tests::mirror_fixture::{LIVE, MirrorHost, PRIMARY};
        use std::time::Duration;

        tokio::time::timeout(Duration::from_secs(15), async {
            let body = data(200_000);
            let host = MirrorHost::start_hanging_primary(Arc::clone(&body)).await;
            let proxy = StreamProxy::start(
                &tokio::runtime::Handle::current(),
                host.http.clone(),
                no_refresh(),
            )
            .unwrap();
            let upstream = host.url(PRIMARY, "mn=sn-primary,sn-live&sig=held-open");
            let url = proxy
                .url_for(&id(), &stream(upstream.as_str(), body.len()))
                .unwrap();

            let response = host
                .http
                .get(url)
                .header("Range", "bytes=12345-16321")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), 206);
            assert_eq!(
                response.bytes().await.unwrap().as_ref(),
                &body[12_345..=16_321]
            );
            assert_eq!(
                host.held_connections(),
                1,
                "the primary socket must stay open until explicit teardown"
            );

            let seen = host.finish().await;
            assert_eq!(
                seen.iter().map(|r| r.host.as_str()).collect::<Vec<_>>(),
                [PRIMARY, LIVE]
            );
        })
        .await
        .expect("proxy did not recover from missing primary headers");
    }

    #[tokio::test]
    async fn an_expired_mirror_refreshes_once_and_retries_the_players_exact_range() {
        use crate::tests::mirror_fixture::{FRESH, LIVE, MirrorHost, PRIMARY, REFUSED};
        use std::time::Duration;

        tokio::time::timeout(Duration::from_secs(10), async {
            for status in [403, 410] {
                let body = data(200_000);
                let host = MirrorHost::start(
                    &[
                        (PRIMARY, None),
                        (REFUSED, Some(status)),
                        (LIVE, Some(206)),
                        (FRESH, Some(206)),
                    ],
                    Arc::clone(&body),
                )
                .await;
                let refreshed = Arc::new(AtomicUsize::new(0));
                let calls = Arc::clone(&refreshed);
                let fresh = host.url(FRESH, "sig=fresh").to_string();
                let length = body.len();
                let refresh: Refresh = Arc::new(move |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let fresh = fresh.clone();
                    Box::pin(async move { Ok(stream(&fresh, length)) })
                });
                let http = host.http.clone();
                let proxy =
                    StreamProxy::start(&tokio::runtime::Handle::current(), http.clone(), refresh)
                        .unwrap();
                let upstream = host.url(PRIMARY, "mn=sn-primary,sn-refused,sn-live&sig=expired");
                let url = proxy
                    .url_for(&id(), &stream(upstream.as_str(), length))
                    .unwrap();

                let response = http
                    .get(url)
                    .header("Range", "bytes=12345-16321")
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status().as_u16(), 206);
                assert_eq!(
                    response.bytes().await.unwrap().as_ref(),
                    &body[12_345..=16_321]
                );
                assert_eq!(
                    refreshed.load(Ordering::SeqCst),
                    1,
                    "mirror status {status}"
                );
                let seen = host.finish().await;
                assert_eq!(
                    seen.iter().map(|r| r.host.as_str()).collect::<Vec<_>>(),
                    [PRIMARY, REFUSED, FRESH],
                    "mirror status {status}"
                );
            }
        })
        .await
        .expect("mirror expiry refresh did not finish");
    }

    fn spans(list: &[(u64, u64)]) -> Vec<(u64, u64)> {
        let mut spans = Vec::new();
        for &(s, e) in list {
            cover(&mut spans, s, e);
        }
        spans
    }

    #[test]
    fn covered_spans_merge_in_any_order() {
        assert_eq!(spans(&[(0, 10), (10, 20)]), [(0, 20)]);
        assert_eq!(spans(&[(10, 20), (0, 10)]), [(0, 20)]);
        assert_eq!(spans(&[(0, 5), (15, 20), (5, 15)]), [(0, 20)]);
        assert_eq!(spans(&[(0, 5), (15, 20)]), [(0, 5), (15, 20)]);
        assert_eq!(spans(&[(0, 20), (5, 10)]), [(0, 20)]);
    }

    type Kept = Arc<Mutex<Vec<(String, PathBuf, u64)>>>;

    fn keeping(dir: &std::path::Path) -> (Kept, Option<(PathBuf, Recorded)>) {
        let kept: Kept = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&kept);
        let done: Recorded = Arc::new(move |id, path, len| {
            seen.lock()
                .unwrap()
                .push((id.as_str().to_owned(), path, len));
        });
        (kept, Some((dir.to_owned(), done)))
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("refryt-proxy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stream read to the end is left as a whole file, which is reported once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_read_to_the_end_is_kept() {
        let dir = scratch("whole");
        let body = data(2_500_000);
        let (base, count, _) = fake_host(Arc::clone(&body), 0).await;
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let (kept, to) = keeping(&dir);
        proxy.record_to(to);
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();
        let fetched = count.load(Ordering::SeqCst);

        let (_, bytes) = get(&url, None).await;
        assert_eq!(bytes, *body);
        let kept = kept.lock().unwrap().clone();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "dQw4w9WgXcQ");
        assert_eq!(kept[0].2, body.len() as u64);
        assert_eq!(kept[0].1, dir.join("dQw4w9WgXcQ.webm"));
        assert_eq!(std::fs::read(&kept[0].1).unwrap(), *body);
        assert_eq!(
            count.load(Ordering::SeqCst) - fetched,
            4,
            "no extra requests for keeping it"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Regression: bytes arriving past the known length must neither extend the partial past
    /// EOF (which would prevent `covered == [(0, length)]` from ever firing) nor overflow the
    /// HTTP response sent to mpv.
    #[test]
    fn recorder_clips_and_ignores_bytes_past_length() {
        let dir = scratch("recorder-past-eof");
        let kept = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&kept);
        let recording = Arc::new(Recording {
            dir: dir.clone(),
            done: Arc::new(move |id, path, len| seen.lock().unwrap().push((id, path, len))),
        });
        let vid = id();
        let mut recorder = Recorder::start(&recording, &vid, "audio/webm").unwrap();
        let length = 100u64;

        // Entire chunk past EOF is ignored without completing or growing the file.
        assert!(!recorder.write(100, &[0xaa; 20], length).unwrap());
        assert!(recorder.covered.is_empty());

        // First half covers 0..64.
        assert!(!recorder.write(0, &[1u8; 64], length).unwrap());
        // Straddling chunk covers 64..100 and drops the trailing 28 bytes.
        let mut tail = vec![2u8; 36];
        tail.extend([3u8; 28]);
        assert!(recorder.write(64, &tail, length).unwrap());
        assert_eq!(recorder.covered, vec![(0, length)]);

        recorder.finish(&vid, length);
        let kept = kept.lock().unwrap().clone();
        assert_eq!(kept.len(), 1);
        let on_disk = std::fs::read(&kept[0].1).unwrap();
        assert_eq!(on_disk.len(), length as usize);
        assert_eq!(&on_disk[..64], &[1u8; 64]);
        assert_eq!(&on_disk[64..], &[2u8; 36]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn upstream_bytes_past_requested_range_are_clipped_and_kept() {
        let dir = scratch("past-eof-proxy");
        let body = data(120_000);
        let extra_body = Arc::clone(&body);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&extra_body);
                tokio::spawn(async move {
                    let request = read_request(&mut socket).await.unwrap();
                    let (start, end) = span(request.range.as_deref(), data.len() as u64).unwrap();
                    let mut chunk = data[start as usize..=end as usize].to_vec();
                    // Over-deliver past the requested end (and past EOF on the last range).
                    chunk.extend([0xff; 64]);
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        chunk.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&chunk).await;
                });
            }
        });
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let (kept, to) = keeping(&dir);
        proxy.record_to(to);
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();

        let (status, got) = get(&url, None).await;
        assert_eq!(status, 200);
        assert_eq!(got, *body);
        assert_eq!(kept.lock().unwrap().len(), 1, "kept after clipped read");

        let files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(std::fs::read(&files[0]).unwrap(), *body);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn upstream_ignoring_range_on_nonzero_offset_is_rejected() {
        let body = data(120_000);
        let server_body = Arc::clone(&body);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&server_body);
                tokio::spawn(async move {
                    let _ = read_request(&mut socket).await.unwrap();
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&data).await;
                });
            }
        });
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();

        let resp = reqwest::Client::new()
            .get(url)
            .header("Range", "bytes=1000-")
            .send()
            .await
            .unwrap();
        let got = resp.bytes().await.unwrap_or_default();
        assert!(
            got.is_empty(),
            "must not splice offset-0 bytes at offset 1000"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn proxy_recovers_on_mirror_when_primary_stalls_mid_body() {
        use std::time::Duration;

        const PRIMARY: &str = "rr1---sn-primary.googlevideo.com";
        const MIRROR: &str = "rr1---sn-mirror.googlevideo.com";

        let body = data(100_000);
        let server_body = Arc::clone(&body);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen_hosts = Arc::new(Mutex::new(Vec::<String>::new()));
        let hosts_log = Arc::clone(&seen_hosts);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&server_body);
                let hosts_log = Arc::clone(&hosts_log);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 1024];
                    loop {
                        let Ok(n) = socket.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let raw = String::from_utf8_lossy(&buf);
                    let host = raw
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("host")
                                .then(|| v.trim().split(':').next().unwrap_or("").to_owned())
                        })
                        .unwrap_or_default();
                    let req = parse_request(&raw).unwrap();
                    hosts_log.lock().unwrap().push(host.clone());
                    let (start, end) = span(req.range.as_deref(), data.len() as u64).unwrap();
                    let chunk = &data[start as usize..=end as usize];
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        chunk.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    if host == PRIMARY {
                        // Send headers and a partial slice, then hang so read_timeout fires.
                        let _ = socket.write_all(&chunk[..16.min(chunk.len())]).await;
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        return;
                    }
                    let _ = socket.write_all(chunk).await;
                });
            }
        });

        let http = reqwest::Client::builder()
            .read_timeout(Duration::from_millis(300))
            .resolve(PRIMARY, addr)
            .resolve(MIRROR, addr)
            .build()
            .unwrap();
        let proxy =
            StreamProxy::start(&tokio::runtime::Handle::current(), http, no_refresh()).unwrap();
        let upstream = format!(
            "http://{PRIMARY}:{}/videoplayback?mn=sn-primary,sn-mirror",
            addr.port()
        );
        let url = proxy
            .url_for(&id(), &stream(&upstream, body.len()))
            .unwrap();

        let (status, got) = tokio::time::timeout(Duration::from_secs(5), get(&url, None))
            .await
            .expect("stalled body should time out and fail over to mirror");
        assert_eq!(status, 200);
        assert_eq!(got, *body);
        let hosts = seen_hosts.lock().unwrap().clone();
        assert!(hosts.len() >= 2, "{hosts:?}");
        assert_eq!(hosts[0], PRIMARY);
        assert!(hosts[1..].iter().all(|h| h == MIRROR), "{hosts:?}");
    }

    /// Read in pieces and out of order, as a seek does, it is still finished once all is there.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_read_out_of_order_is_kept_once_complete() {
        let dir = scratch("pieces");
        let body = data(1_500_000);
        let (base, _, _) = fake_host(Arc::clone(&body), 0).await;
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let (kept, to) = keeping(&dir);
        proxy.record_to(to);
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();

        get(&url, Some("bytes=1000000-")).await;
        assert!(kept.lock().unwrap().is_empty(), "only the end so far");
        get(&url, Some("bytes=0-999999")).await;
        let kept = kept.lock().unwrap().clone();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(&kept[0].1).unwrap(), *body);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Part of a stream, then stopping, leaves no file behind.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_left_part_read_leaves_nothing() {
        let dir = scratch("part");
        let body = data(1_500_000);
        let (base, _, _) = fake_host(Arc::clone(&body), 0).await;
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let (kept, to) = keeping(&dir);
        proxy.record_to(to);
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();

        get(&url, Some("bytes=0-99999")).await;
        assert!(kept.lock().unwrap().is_empty());
        proxy.record_to(None);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "partial removed"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Off, nothing is written.
    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_is_kept_unless_asked() {
        let body = data(300_000);
        let (base, _, _) = fake_host(Arc::clone(&body), 0).await;
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/a"), body.len()))
            .unwrap();
        get(&url, None).await;
        assert!(
            proxy.entries.lock().unwrap()["dQw4w9WgXcQ"]
                .record
                .lock()
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_unknown_path_is_not_found() {
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            no_refresh(),
        )
        .unwrap();
        let url = Url::parse(&format!("http://{}/nope/dQw4w9WgXcQ", proxy.addr)).unwrap();
        assert_eq!(get(&url, None).await.0, 404);
    }

    /// A host that serves bytes below `cutoff_at` and refuses everything from `cutoff_at` onward
    /// with 403 — the exact failure signature of YouTube's visionOS ~1 MiB cutoff (#48).
    async fn cutoff_host(data: Arc<Vec<u8>>, cutoff_at: u64) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let data = Arc::clone(&data);
                tokio::spawn(async move {
                    let request = read_request(&mut socket).await.unwrap();
                    let (start, end) = span(request.range.as_deref(), data.len() as u64).unwrap();
                    if start >= cutoff_at {
                        let _ = socket
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let body = &data[start as usize..=end as usize];
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                });
            }
        });
        base
    }

    /// Regression for #48: when a visionOS stream 403s past 1 MiB even after refresh, the proxy
    /// invokes `on_cutoff` once, marks the entry abandoned, and rejects later reconnects with 503
    /// instead of looping refreshes 18 times.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_persistent_midstream_403_fires_cutoff_once_and_stops_refresh_loops() {
        let body = data(1_500_000);
        // Serve the first 64 KiB + 1 MiB, then refuse ranges starting at or past 1_114_112.
        let base = cutoff_host(Arc::clone(&body), FIRST_RANGE + RANGE).await;
        let refreshes = Arc::new(AtomicUsize::new(0));
        let refresh_calls = Arc::clone(&refreshes);
        let len = body.len();
        let fresh_url = format!("{base}/refreshed");
        let refresh: Refresh = Arc::new(move |_| {
            refresh_calls.fetch_add(1, Ordering::SeqCst);
            let u = fresh_url.clone();
            Box::pin(async move { Ok(stream(&u, len)) })
        });
        let cutoffs: Arc<Mutex<Vec<(String, &'static str)>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_cutoffs = Arc::clone(&cutoffs);

        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            refresh,
        )
        .unwrap();
        proxy.on_cutoff(Arc::new(move |vid, by| {
            seen_cutoffs
                .lock()
                .unwrap()
                .push((vid.as_str().to_owned(), by));
        }));
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/initial"), len))
            .unwrap();

        // First read hits 403 past 1 MiB, refreshes once, still gets 403, and cuts the response.
        let resp = reqwest::Client::new()
            .get(url.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let _ = resp.bytes().await;

        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(
            *cutoffs.lock().unwrap(),
            vec![("dQw4w9WgXcQ".to_owned(), crate::VISIONOS_RESOLVER)]
        );

        // Subsequent reconnects from mpv immediately get 503 without calling refresh again.
        let (status, _) = get(&url, Some("bytes=1114112-")).await;
        assert_eq!(status, 503);
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(cutoffs.lock().unwrap().len(), 1);
    }

    /// If a refresh returns a different file (e.g. iOS Studio AAC itag 140 replacing visionOS Opus
    /// itag 251), the proxy does not splice mismatched bytes into the open stream; it fires
    /// `on_cutoff` so the app reloads cleanly.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refresh_that_changes_itag_or_length_fires_cutoff_instead_of_splicing() {
        let body = data(200_000);
        let (base, _, _) = fake_host(Arc::clone(&body), 1).await;
        let cutoffs = Arc::new(AtomicUsize::new(0));
        let seen_cutoffs = Arc::clone(&cutoffs);
        let fresh_url = format!("{base}/ios");
        let refresh: Refresh = Arc::new(move |_| {
            let mut s = stream(&fresh_url, 150_000);
            s.itag = 140;
            s.codec = crate::Codec::Aac;
            s.mime = Some("audio/mp4".to_owned());
            s.resolved_by = "guest:ios_producer";
            Box::pin(async move { Ok(s) })
        });
        let proxy = StreamProxy::start(
            &tokio::runtime::Handle::current(),
            reqwest::Client::new(),
            refresh,
        )
        .unwrap();
        proxy.on_cutoff(Arc::new(move |_, _| {
            seen_cutoffs.fetch_add(1, Ordering::SeqCst);
        }));
        let url = proxy
            .url_for(&id(), &stream(&format!("{base}/visionos"), body.len()))
            .unwrap();

        let resp = reqwest::Client::new()
            .get(url.clone())
            .send()
            .await
            .unwrap();
        let bytes = resp.bytes().await.unwrap_or_default();
        assert!(bytes.is_empty(), "must not splice mismatched itag bytes");
        assert_eq!(cutoffs.load(Ordering::SeqCst), 1);
        assert_eq!(get(&url, None).await.0, 503);
    }

    /// End-to-end fallback test for #48: wires a real `StreamCache<ChainResolver>` (`GuestResolver`
    /// + `YtDlpResolver`) and `StreamProxy` against a local server that enforces YouTube's
    /// visionOS 1 MiB 403 cutoff while serving `IOS_PRODUCER` cleanly in full. Verifies that:
    /// 1. The first play starts on `VISIONOS` (`itag=251`), hits 403 at 1 MiB, refreshes once,
    ///    still hits 403, fires `on_cutoff` once, and returns 503 on later reconnects.
    /// 2. `on_cutoff` trips `note_visionos_cutoff()` and clears `StreamCache`.
    /// 3. Reloading the same track resolves straight via `IOS_PRODUCER` (`itag=140`) without
    ///    asking `VISIONOS` again, registers a fresh entry with `IOS_PRODUCER_USER_AGENT`, and
    ///    streams both full reads and mid-track seeks cleanly to EOF.
    #[tokio::test(flavor = "multi_thread")]
    async fn end_to_end_visionos_1mib_cutoff_falls_back_to_ios_producer_and_reloads_cleanly() {
        use crate::{ChainResolver, GuestResolver, StreamCache, StreamResolver, YtDlpResolver};

        let vision_body = data(1_500_000);
        let ios_body = data(1_300_000);
        let cutoff_at = FIRST_RANGE + RANGE;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen_clients: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_ios_uas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let (log_clients, log_uas) = (Arc::clone(&seen_clients), Arc::clone(&seen_ios_uas));
        let (v_data, i_data, srv_base) = (
            Arc::clone(&vision_body),
            Arc::clone(&ios_body),
            base.clone(),
        );

        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let (v_data, i_data, srv_base) =
                    (Arc::clone(&v_data), Arc::clone(&i_data), srv_base.clone());
                let (log_clients, log_uas) = (Arc::clone(&log_clients), Arc::clone(&log_uas));
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 8192];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
                    let content_len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap();
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let path = head.split_whitespace().nth(1).unwrap_or("");
                    let header_val = |name: &str| {
                        head.lines().find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
                        })
                    };

                    if path.starts_with("/youtubei/v1/player") {
                        let req_json: serde_json::Value =
                            serde_json::from_slice(&raw[header_end..]).unwrap();
                        let cname = req_json["context"]["client"]["clientName"]
                            .as_str()
                            .unwrap()
                            .to_owned();
                        log_clients.lock().unwrap().push(cname.clone());
                        let answer = if cname == "VISIONOS" {
                            serde_json::json!({
                                "playabilityStatus": { "status": "OK" },
                                "streamingData": { "adaptiveFormats": [{
                                    "itag": 251,
                                    "mimeType": "audio/webm; codecs=\"opus\"",
                                    "bitrate": 160000,
                                    "contentLength": v_data.len().to_string(),
                                    "url": format!("{srv_base}/visionos?expire=4102444800"),
                                }]}
                            })
                        } else {
                            serde_json::json!({
                                "playabilityStatus": { "status": "OK" },
                                "streamingData": { "adaptiveFormats": [{
                                    "itag": 140,
                                    "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                                    "bitrate": 131000,
                                    "contentLength": i_data.len().to_string(),
                                    "url": format!("{srv_base}/ios?expire=4102444800"),
                                }]}
                            })
                        };
                        let body = answer.to_string();
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(reply.as_bytes()).await;
                    } else if path.starts_with("/visionos") {
                        let (start, end) =
                            span(header_val("range").as_deref(), v_data.len() as u64).unwrap();
                        if start >= cutoff_at {
                            let _ = socket
                                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                            return;
                        }
                        let chunk = &v_data[start as usize..=end as usize];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            chunk.len()
                        );
                        let _ = socket.write_all(hdr.as_bytes()).await;
                        let _ = socket.write_all(chunk).await;
                    } else if path.starts_with("/ios") {
                        if let Some(ua) = header_val("user-agent") {
                            log_uas.lock().unwrap().push(ua);
                        }
                        let (start, end) =
                            span(header_val("range").as_deref(), i_data.len() as u64).unwrap();
                        let chunk = &i_data[start as usize..=end as usize];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            chunk.len()
                        );
                        let _ = socket.write_all(hdr.as_bytes()).await;
                        let _ = socket.write_all(chunk).await;
                    }
                });
            }
        });

        let http = reqwest::Client::new();
        let guest = GuestResolver::new(http.clone()).with_base(&base);
        let resolver = Arc::new(StreamCache::new(ChainResolver::default_order(
            guest,
            YtDlpResolver::new(),
        )));

        let refreshing = Arc::clone(&resolver);
        let refresh: Refresh = Arc::new(move |vid| {
            let r = Arc::clone(&refreshing);
            Box::pin(async move { r.refresh(&vid).await })
        });
        let proxy = StreamProxy::start(&tokio::runtime::Handle::current(), http, refresh).unwrap();

        let cutoff_resolver = Arc::clone(&resolver);
        let cutoff_seen = Arc::new(AtomicUsize::new(0));
        let cutoff_flag = Arc::clone(&cutoff_seen);
        proxy.on_cutoff(Arc::new(move |_vid, by| {
            if by == crate::VISIONOS_RESOLVER {
                cutoff_resolver.inner().note_visionos_cutoff();
                cutoff_resolver.clear();
            }
            cutoff_flag.fetch_add(1, Ordering::SeqCst);
        }));

        // 1. Initial resolve picks VISIONOS (itag 251).
        let initial = resolver.resolve(&id()).await.unwrap();
        assert_eq!(initial.itag, 251);
        assert_eq!(initial.resolved_by, crate::VISIONOS_RESOLVER);
        let url1 = proxy.url_for(&id(), &initial).unwrap();

        // 2. Streaming hits 403 past 1 MiB, refreshes once on VISIONOS, still gets 403, fires cutoff.
        let resp = reqwest::Client::new()
            .get(url1.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let _ = resp.bytes().await;
        assert_eq!(cutoff_seen.load(Ordering::SeqCst), 1);

        // 3. Reconnect on abandoned entry immediately gets 503 with zero extra player requests.
        assert_eq!(get(&url1, Some("bytes=1114112-")).await.0, 503);
        assert_eq!(
            *seen_clients.lock().unwrap(),
            vec!["VISIONOS", "VISIONOS"],
            "initial + 1 refresh only"
        );

        // 4. Cutoff reload resolves straight through IOS_PRODUCER (itag 140), skipping VISIONOS.
        let fallback = resolver.refresh(&id()).await.unwrap();
        assert_eq!(fallback.itag, 140);
        assert_eq!(fallback.resolved_by, "guest:ios_producer");
        assert_eq!(fallback.user_agent, Some(crate::IOS_PRODUCER_USER_AGENT));
        assert_eq!(
            *seen_clients.lock().unwrap(),
            vec!["VISIONOS", "VISIONOS", "IOS_PRODUCER"]
        );

        // 5. Re-registering in StreamProxy streams the full track AND mid-track seeks cleanly.
        let url2 = proxy.url_for(&id(), &fallback).unwrap();
        let (st_full, bytes_full) = get(&url2, None).await;
        assert_eq!(st_full, 200);
        assert_eq!(bytes_full, *ios_body);

        let (st_seek, bytes_seek) = get(&url2, Some("bytes=500000-")).await;
        assert_eq!(st_seek, 206);
        assert_eq!(bytes_seek, ios_body[500_000..]);

        // Every upstream IOS_PRODUCER range fetch carried IOS_PRODUCER_USER_AGENT.
        let uas = seen_ios_uas.lock().unwrap();
        assert!(!uas.is_empty());
        assert!(
            uas.iter().all(|ua| ua == crate::IOS_PRODUCER_USER_AGENT),
            "{uas:?}"
        );
    }
}
