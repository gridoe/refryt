//! The first resolver in the chain: YouTube's own `player` endpoint, asked as a guest.
//!
//! Borrowed from Sonora's `ytmusic-rs` (2026-09, updated 2026-12):
//! - **`VISIONOS`** (client 101) answers with direct Opus/AAC stream URLs — no signature cipher,
//!   no `n` challenge, no PO token — so there is no JavaScript to run and nothing to spawn.
//! - **`IOS_PRODUCER`** (YouTube Studio iOS, client 92) also answers with direct, tokenless
//!   stream URLs (128 kbps AAC) without JavaScript. Used when `VISIONOS` refuses a video (such
//!   as "Made for kids") or after YouTube cuts a `VISIONOS` stream off mid-playback past the
//!   first megabyte with `403 Forbidden`.
//!
//! YouTube's "Sign in to confirm you're not a bot" is tied to the *visitor* as much as to the
//! address: the refusal itself carries a fresh `visitorData`, and asking again as that visitor
//! goes through (measured 2026-09-23 on an address where every anonymous yt-dlp run was
//! refused). The visitor is kept, and saved when a path is given, so the handshake is paid once
//! rather than on every launch.
//!
//! These URLs are throttled when fetched in one unranged GET, which is how mpv asks; the streams
//! this returns are marked [`AudioStream::needs_ranged`] and played through
//! [`crate::StreamProxy`], which fetches them in ranges.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use url::Url;

use crate::{AudioStream, Codec, StreamResolver, VideoId, parse_expiry, score};

/// `AudioStream::resolved_by` label for the visionOS guest client.
pub const VISIONOS_RESOLVER: &str = "guest:visionos";
const IOS_PRODUCER_RESOLVER: &str = "guest:ios_producer";

const VISIONOS_NAME: &str = "VISIONOS";
const VISIONOS_ID: &str = "101";
const VISIONOS_VERSION: &str = "1.02";
/// Sent with the visionOS `player` request and, by the proxy, with every range of its stream.
pub const GUEST_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) \
AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

const IOS_PRODUCER_NAME: &str = "IOS_PRODUCER";
const IOS_PRODUCER_ID: &str = "92";
const IOS_PRODUCER_VERSION: &str = "0.147.945";
/// Sent with the iOS Studio `player` request and, by the proxy, with every range of its stream.
pub const IOS_PRODUCER_USER_AGENT: &str =
    "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";

/// How long `VISIONOS` is skipped after YouTube refuses a stream mid-playback (403 past 1 MiB).
const VISIONOS_COOLDOWN: Duration = Duration::from_secs(30 * 60);

const API_BASE: &str = "https://www.youtube.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuestClient {
    VisionOs,
    IosProducer,
}

impl GuestClient {
    fn id(self) -> &'static str {
        match self {
            Self::VisionOs => VISIONOS_ID,
            Self::IosProducer => IOS_PRODUCER_ID,
        }
    }

    fn version(self) -> &'static str {
        match self {
            Self::VisionOs => VISIONOS_VERSION,
            Self::IosProducer => IOS_PRODUCER_VERSION,
        }
    }

    fn user_agent(self) -> &'static str {
        match self {
            Self::VisionOs => GUEST_USER_AGENT,
            Self::IosProducer => IOS_PRODUCER_USER_AGENT,
        }
    }

    fn resolved_by(self) -> &'static str {
        match self {
            Self::VisionOs => VISIONOS_RESOLVER,
            Self::IosProducer => IOS_PRODUCER_RESOLVER,
        }
    }
}

/// Which of the offered audio streams to take, mirroring the Audio Quality setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GuestQuality {
    /// The best stream: Opus over AAC, then bitrate.
    #[default]
    Best,
    /// The best stream at or under this many kbps, else the smallest.
    AtMost(u32),
    /// The smallest stream of at least 48 kbps, else the smallest.
    Smallest,
}

impl GuestQuality {
    /// Read the yt-dlp selector the app already keeps for the setting, so one value drives both
    /// resolvers.
    pub fn from_ytdlp_format(format: &str) -> Self {
        if format.starts_with("worstaudio") {
            Self::Smallest
        } else if let Some(rest) = format.split("abr<=").nth(1) {
            rest.split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse().ok())
                .map_or(Self::Best, Self::AtMost)
        } else {
            Self::Best
        }
    }
}

pub struct GuestResolver {
    http: reqwest::Client,
    base: String,
    visitor: Mutex<Option<String>>,
    visitor_file: Option<PathBuf>,
    quality: Mutex<GuestQuality>,
    /// Until when `VISIONOS` is skipped in favour of `IOS_PRODUCER` after a mid-stream 403.
    visionos_cooldown_until: Mutex<Option<Instant>>,
    /// Ask the stream for its first byte before handing it on; see [`crate::probe_first_byte`].
    probe: bool,
}

impl GuestResolver {
    /// `http` is shared with the stream proxy, so the connections a resolve opens are the ones
    /// the first ranges of the stream then reuse.
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            base: API_BASE.to_owned(),
            visitor: Mutex::new(None),
            visitor_file: None,
            quality: Mutex::new(GuestQuality::default()),
            visionos_cooldown_until: Mutex::new(None),
            probe: true,
        }
    }

    /// Keep the visitor across launches in `path`, loading whatever is already there.
    pub fn with_visitor_file(mut self, path: PathBuf) -> Self {
        if let Ok(saved) = std::fs::read_to_string(&path) {
            let saved = saved.trim();
            if !saved.is_empty() {
                *self.visitor.lock().unwrap() = Some(saved.to_owned());
            }
        }
        self.visitor_file = Some(path);
        self
    }

    /// Tests point the requests at a local server whose canned streams live on googlevideo, so
    /// the first-byte check is off unless a test turns it back on.
    #[cfg(test)]
    pub(crate) fn with_base(mut self, base: &str) -> Self {
        self.probe = false;
        base.clone_into(&mut self.base);
        self
    }

    pub fn set_quality(&self, quality: GuestQuality) {
        if let Ok(mut q) = self.quality.lock() {
            *q = quality;
        }
    }

    /// Put `VISIONOS` in cooldown for [`VISIONOS_COOLDOWN`] and drop any saved visitor token so
    /// subsequent resolves go straight to `IOS_PRODUCER` and later `VISIONOS` tries start fresh.
    pub fn note_visionos_cutoff(&self) {
        let already_in_cooldown = self.visionos_in_cooldown();
        if let Ok(mut until) = self.visionos_cooldown_until.lock() {
            *until = Some(Instant::now() + VISIONOS_COOLDOWN);
        }
        if let Ok(mut held) = self.visitor.lock() {
            *held = None;
        }
        if let Some(path) = &self.visitor_file {
            let _ = std::fs::remove_file(path);
        }
        if !already_in_cooldown {
            tracing::warn!(
                minutes = VISIONOS_COOLDOWN.as_secs() / 60,
                "guest: visionOS stream refused mid-playback; falling back to iOS Studio"
            );
        }
    }

    fn visionos_in_cooldown(&self) -> bool {
        let Ok(mut until) = self.visionos_cooldown_until.lock() else {
            return false;
        };
        match *until {
            Some(at) if Instant::now() < at => true,
            Some(_) => {
                *until = None;
                tracing::info!("guest: visionOS cooldown elapsed; trying visionOS again");
                false
            }
            None => false,
        }
    }

    fn visitor(&self) -> Option<String> {
        self.visitor.lock().ok()?.clone()
    }

    fn adopt_visitor(&self, visitor: &str) {
        if let Ok(mut held) = self.visitor.lock() {
            *held = Some(visitor.to_owned());
        }
        if let Some(path) = &self.visitor_file
            && let Err(e) = std::fs::write(path, visitor)
        {
            tracing::debug!(error = %e, "guest: could not save the visitor");
        }
    }

    async fn player(
        &self,
        id: &VideoId,
        client: GuestClient,
        visitor: Option<&str>,
    ) -> Result<Value> {
        let mut request = self
            .http
            .post(format!(
                "{}/youtubei/v1/player?prettyPrint=false&alt=json",
                self.base
            ))
            .header("Content-Type", "application/json")
            .header("User-Agent", client.user_agent())
            .header("X-Youtube-Client-Name", client.id())
            .header("X-Youtube-Client-Version", client.version())
            .timeout(Duration::from_secs(15))
            .body(player_body(id.as_str(), client, visitor).to_string());
        // Native app clients (IOS_PRODUCER) do not send an Origin header; browser-shaped
        // clients (VISIONOS) do.
        if client == GuestClient::VisionOs {
            request = request.header("Origin", "https://www.youtube.com");
        }
        if let Some(visitor) = visitor {
            request = request.header("X-Goog-Visitor-Id", visitor);
        }
        let response = request.send().await.context("cannot reach YouTube")?;
        let status = response.status();
        if !status.is_success() {
            bail!("the guest player request failed with {status}");
        }
        let body = response
            .bytes()
            .await
            .context("the guest player response was cut short")?;
        serde_json::from_slice(&body).context("the guest player response is not JSON")
    }

    async fn resolve_via(&self, id: &VideoId, client: GuestClient) -> Result<AudioStream> {
        let held = self.visitor();
        let mut response = self.player(id, client, held.as_deref()).await?;
        if status(&response).0 == "LOGIN_REQUIRED"
            && let Some(issued) = response
                .pointer("/responseContext/visitorData")
                .and_then(Value::as_str)
                .filter(|issued| Some(*issued) != held.as_deref())
                .map(str::to_owned)
        {
            let retried = self.player(id, client, Some(&issued)).await?;
            // Kept only when it worked: an age gate also answers LOGIN_REQUIRED, and no visitor
            // fixes that, so a good visitor must not be traded away for it.
            if status(&retried).0 == "OK" {
                tracing::info!("guest: YouTube refused the visitor; now using the one it issued");
                self.adopt_visitor(&issued);
            }
            response = retried;
        }
        let (status, reason) = status(&response);
        if status != "OK" {
            // Worded like yt-dlp's refusals, so the chain's breaker treats a gated or missing
            // video as that video's problem rather than this resolver's.
            bail!(
                "guest player for {id}: {status}: {}",
                reason.unwrap_or_default()
            );
        }
        let quality = self.quality.lock().map(|q| *q).unwrap_or_default();
        let mut stream = pick(&response, quality, client)
            .with_context(|| format!("no direct audio stream for {id}"))?;
        if self.probe {
            // The media server now and then hands out a URL its own host will not serve, or
            // on a node this machine cannot reach; found here, the chain still falls through
            // to the next client or yt-dlp, where found in mpv the song would simply fail. A
            // dead node is healed in place by the mirror failover inside the probe — not a
            // resolver failure, so the breaker must not hear of it when a mirror answers. The
            // connection the probe opens is the one the proxy's first range then reuses, as
            // for the `player` request.
            crate::probe_first_byte_with_ua(&self.http, &mut stream.url, client.user_agent())
                .await
                .with_context(|| format!("guest stream for {id}"))?;
        }
        Ok(stream)
    }
}

#[async_trait::async_trait]
impl StreamResolver for GuestResolver {
    fn name(&self) -> &'static str {
        "guest"
    }

    async fn resolve(&self, id: &VideoId) -> Result<AudioStream> {
        if self.visionos_in_cooldown() {
            return self.resolve_via(id, GuestClient::IosProducer).await;
        }
        match self.resolve_via(id, GuestClient::VisionOs).await {
            Ok(stream) => Ok(stream),
            // Premium-only tracks cannot be played by any guest client; let the chain jump
            // straight to signed-in yt-dlp without paying a second anonymous round trip.
            Err(e) if crate::is_premium_gate(&e) => Err(e),
            Err(vision_err) => {
                tracing::debug!(
                    %id,
                    error = %format!("{vision_err:#}"),
                    "guest: visionOS failed; trying iOS Studio"
                );
                self.resolve_via(id, GuestClient::IosProducer)
                    .await
                    .map_err(|ios_err| {
                        anyhow::anyhow!("visionOS: {vision_err:#}; iOS Studio: {ios_err:#}")
                    })
            }
        }
    }
}

/// The request body: the video and the client context, as Sonora's `context.rs` and `yt-dlp`
/// send them.
fn player_body(video_id: &str, client_kind: GuestClient, visitor: Option<&str>) -> Value {
    let mut client = match client_kind {
        GuestClient::VisionOs => json!({
            "hl": "en",
            "gl": "US",
            "clientName": VISIONOS_NAME,
            "clientVersion": VISIONOS_VERSION,
            "userAgent": GUEST_USER_AGENT,
            "deviceMake": "Apple",
            "deviceModel": "RealityDevice17,1",
            "osName": "visionOS",
            "osVersion": "26.5.23O471",
            "utcOffsetMinutes": 0,
        }),
        GuestClient::IosProducer => json!({
            "hl": "en",
            "gl": "US",
            "clientName": IOS_PRODUCER_NAME,
            "clientVersion": IOS_PRODUCER_VERSION,
            "userAgent": IOS_PRODUCER_USER_AGENT,
            "deviceMake": "Apple",
            "deviceModel": "iPhone16,2",
            "osName": "iPhone",
            "osVersion": "18.3.2.22D82",
            "utcOffsetMinutes": 0,
        }),
    };
    if let Some(visitor) = visitor {
        client["visitorData"] = json!(visitor);
    }
    json!({
        "videoId": video_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
        "playbackContext": {
            "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS" }
        },
        "context": {
            "client": client,
            "user": { "lockedSafetyMode": false },
            "request": { "useSsl": true },
        },
    })
}

fn status(response: &Value) -> (&str, Option<&str>) {
    let playability = response.get("playabilityStatus");
    (
        playability
            .and_then(|p| p.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("UNKNOWN"),
        playability
            .and_then(|p| p.get("reason"))
            .and_then(Value::as_str),
    )
}

/// One offered audio stream with a direct URL and a known length (the proxy needs the length to
/// answer ranges; a stream without one is skipped rather than played unranged and throttled).
struct Offer {
    stream: AudioStream,
}

fn offers(response: &Value, client: GuestClient) -> Vec<Offer> {
    let loudness_db = loudness_above_target(response);
    let Some(formats) = response
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    formats
        .iter()
        .filter_map(|format| {
            let mime = format.get("mimeType")?.as_str()?;
            if !mime.starts_with("audio/") {
                return None;
            }
            // A `signatureCipher` stream needs the player JS; this path takes only direct URLs.
            let url = Url::parse(format.get("url")?.as_str()?).ok()?;
            let content_length = format.get("contentLength")?.as_str()?.parse::<u64>().ok()?;
            let codec = Codec::from_codec_str(mime);
            let bitrate = format.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
            Some(Offer {
                stream: AudioStream {
                    itag: format.get("itag").and_then(Value::as_u64).unwrap_or(0) as u32,
                    codec,
                    bitrate_kbps: (bitrate / 1000) as u32,
                    content_length: Some(content_length),
                    duration: format
                        .get("approxDurationMs")
                        .and_then(Value::as_str)
                        .and_then(|ms| ms.parse().ok())
                        .map(Duration::from_millis),
                    expires_at: parse_expiry(&url),
                    loudness_db,
                    mime: Some(mime.split(';').next().unwrap_or(mime).trim().to_owned()),
                    needs_ranged: true,
                    user_agent: Some(client.user_agent()),
                    url,
                    resolved_by: client.resolved_by(),
                },
            })
        })
        .collect()
}

/// How many dB the track sits above YouTube's loudness target — what `loudness_db` means to the
/// player, which turns it down (or up) by that much. The web clients send it as `loudnessDb`;
/// VISIONOS sends the track's absolute loudness and the target instead (2026-09-23).
fn loudness_above_target(response: &Value) -> Option<f32> {
    let audio = response.pointer("/playerConfig/audioConfig")?;
    let number = |key: &str| audio.get(key).and_then(Value::as_f64);
    let db = number("loudnessDb")
        .or_else(|| Some(number("trackAbsoluteLoudnessLkfs")? - number("loudnessTargetLkfs")?))?;
    Some(db as f32)
}

fn pick(response: &Value, quality: GuestQuality, client: GuestClient) -> Option<AudioStream> {
    let offers = offers(response, client);
    let best = |candidates: &mut dyn Iterator<Item = &Offer>| {
        candidates
            .max_by_key(|o| score(o.stream.codec, o.stream.bitrate_kbps))
            .map(|o| o.stream.clone())
    };
    let smallest = |floor: u32| {
        offers
            .iter()
            .filter(|o| o.stream.bitrate_kbps >= floor)
            .min_by_key(|o| o.stream.bitrate_kbps)
            .or_else(|| offers.iter().min_by_key(|o| o.stream.bitrate_kbps))
            .map(|o| o.stream.clone())
    };
    match quality {
        GuestQuality::Best => best(&mut offers.iter()),
        GuestQuality::AtMost(kbps) => {
            best(&mut offers.iter().filter(|o| o.stream.bitrate_kbps <= kbps))
                .or_else(|| smallest(0))
        }
        GuestQuality::Smallest => smallest(48),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a real VISIONOS answer (2026-09-23), trimmed: two Opus and one AAC stream
    /// with direct URLs, one ciphered stream, and a video stream.
    fn response() -> Value {
        let format = |itag: u64, mime: &str, bitrate: u64, url: bool| {
            let mut f = json!({
                "itag": itag,
                "mimeType": mime,
                "bitrate": bitrate,
                "contentLength": "2900000",
                "approxDurationMs": "180000",
            });
            if url {
                f["url"] = json!(format!(
                    "https://rr1.googlevideo.com/videoplayback?itag={itag}&expire=4102444800"
                ));
            } else {
                f["signatureCipher"] = json!("s=abc&url=https%3A%2F%2Fx");
            }
            f
        };
        json!({
            "playabilityStatus": { "status": "OK" },
            "playerConfig": { "audioConfig": {
                "trackAbsoluteLoudnessLkfs": -7.97,
                "loudnessTargetLkfs": -14.0,
            } },
            "streamingData": { "adaptiveFormats": [
                format(137, "video/mp4; codecs=\"avc1\"", 4_000_000, true),
                format(140, "audio/mp4; codecs=\"mp4a.40.2\"", 131_081, true),
                format(250, "audio/webm; codecs=\"opus\"", 85_257, true),
                format(251, "audio/webm; codecs=\"opus\"", 164_789, true),
                format(999, "audio/webm; codecs=\"opus\"", 400_000, false),
            ]}
        })
    }

    #[test]
    fn picks_the_best_direct_opus_and_carries_what_the_player_needs() {
        let s = pick(&response(), GuestQuality::Best, GuestClient::VisionOs).unwrap();
        assert_eq!(s.itag, 251, "the ciphered 400 kbps stream is not reachable");
        assert_eq!(s.codec, Codec::Opus);
        assert_eq!(s.content_length, Some(2_900_000));
        // 6 dB above the -14 LKFS target, as VISIONOS reports it.
        assert!(
            (s.loudness_db.unwrap() - 6.03).abs() < 0.01,
            "{:?}",
            s.loudness_db
        );
        assert_eq!(
            loudness_above_target(
                &json!({ "playerConfig": { "audioConfig": { "loudnessDb": -3.5 } } })
            ),
            Some(-3.5),
            "the web clients' own figure wins"
        );
        assert_eq!(s.mime.as_deref(), Some("audio/webm"));
        assert!(s.needs_ranged);
        assert_eq!(s.user_agent, Some(GUEST_USER_AGENT));
        assert_eq!(s.resolved_by, VISIONOS_RESOLVER);
        assert!(s.expires_at.is_some());
    }

    #[test]
    fn quality_follows_the_setting() {
        assert_eq!(
            pick(
                &response(),
                GuestQuality::AtMost(128),
                GuestClient::VisionOs
            )
            .unwrap()
            .itag,
            250
        );
        assert_eq!(
            pick(&response(), GuestQuality::Smallest, GuestClient::VisionOs)
                .unwrap()
                .itag,
            250
        );
        assert_eq!(
            GuestQuality::from_ytdlp_format("bestaudio[acodec=opus]/bestaudio"),
            GuestQuality::Best
        );
        assert_eq!(
            GuestQuality::from_ytdlp_format("bestaudio[abr<=128]/bestaudio"),
            GuestQuality::AtMost(128)
        );
        assert_eq!(
            GuestQuality::from_ytdlp_format("worstaudio[abr>=48]/worstaudio/bestaudio"),
            GuestQuality::Smallest
        );
    }

    #[test]
    fn the_body_carries_the_client_context_and_visitor() {
        let body = player_body("dQw4w9WgXcQ", GuestClient::VisionOs, Some("CgtWSVM"));
        assert_eq!(body["videoId"], "dQw4w9WgXcQ");
        assert_eq!(body["context"]["client"]["clientName"], "VISIONOS");
        assert_eq!(body["context"]["client"]["clientVersion"], "1.02");
        assert_eq!(body["context"]["client"]["visitorData"], "CgtWSVM");
        assert!(
            player_body("dQw4w9WgXcQ", GuestClient::VisionOs, None)["context"]["client"]
                .get("visitorData")
                .is_none()
        );
        let ios = player_body("dQw4w9WgXcQ", GuestClient::IosProducer, None);
        assert_eq!(ios["context"]["client"]["clientName"], "IOS_PRODUCER");
        assert_eq!(ios["context"]["client"]["clientVersion"], "0.147.945");
        assert_eq!(
            ios["context"]["client"]["userAgent"],
            IOS_PRODUCER_USER_AGENT
        );
    }

    /// A minimal HTTP server answering each connection with the next canned body, recording
    /// the requests it saw.
    async fn fake_youtube(bodies: Vec<Value>) -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
        fake_server(|_| bodies.into_iter().map(|b| (200, b)).collect()).await
    }

    /// [`fake_youtube`] with a status per reply, the replies built from the server's own address
    /// so a canned stream URL can point back at it.
    async fn fake_server(
        replies: impl FnOnce(&str) -> Vec<(u16, Value)>,
    ) -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let replies = replies(&base);
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&seen);
        tokio::spawn(async move {
            for (code, body) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 8192];
                // Headers, then the body by its Content-Length.
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    request.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&request).to_string());
                let body = body.to_string();
                let reply = format!(
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (base, seen)
    }

    /// YouTube's bot check on a fresh visitor: the refusal's own `visitorData` is adopted, saved,
    /// and the request goes through as that visitor.
    #[tokio::test]
    async fn a_refused_visitor_is_replaced_by_the_one_youtube_issues() {
        let refused = json!({
            "playabilityStatus": { "status": "LOGIN_REQUIRED", "reason": "Sign in to confirm you’re not a bot" },
            "responseContext": { "visitorData": "ISSUED" },
        });
        let (base, seen) = fake_youtube(vec![refused, response()]).await;
        let file = std::env::temp_dir().join(format!("refryt-visitor-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let guest = GuestResolver::new(reqwest::Client::new())
            .with_base(&base)
            .with_visitor_file(file.clone());

        let stream = guest
            .resolve(&VideoId::new("dQw4w9WgXcQ").unwrap())
            .await
            .unwrap();
        assert_eq!(stream.itag, 251);
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 2);
        assert!(
            !requests[0]
                .to_ascii_lowercase()
                .contains("x-goog-visitor-id")
        );
        assert!(requests[1].contains("ISSUED"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "ISSUED");

        // A new resolver, as after a restart, starts as the saved visitor.
        let restarted = GuestResolver::new(reqwest::Client::new()).with_visitor_file(file.clone());
        assert_eq!(restarted.visitor().as_deref(), Some("ISSUED"));
        let _ = std::fs::remove_file(&file);
    }

    /// A stream the media server refuses is an error the chain falls through on; one that hands
    /// out its first byte goes through, asked for as a range.
    #[tokio::test]
    async fn a_refused_stream_is_found_before_it_is_handed_on() {
        for (code, plays) in [(403, false), (206, true)] {
            let (base, seen) = fake_server(|base| {
                let mut answer = response();
                for f in answer["streamingData"]["adaptiveFormats"]
                    .as_array_mut()
                    .unwrap()
                {
                    if let Some(url) = f["url"].as_str() {
                        f["url"] = json!(url.replace("https://rr1.googlevideo.com", base));
                    }
                }
                if plays {
                    vec![(200, answer), (code, json!({}))]
                } else {
                    // Both visionOS and iOS Studio fail their first-byte probes.
                    vec![
                        (200, answer.clone()),
                        (code, json!({})),
                        (200, answer),
                        (code, json!({})),
                    ]
                }
            })
            .await;
            let mut guest = GuestResolver::new(reqwest::Client::new()).with_base(&base);
            guest.probe = true;
            let stream = guest.resolve(&VideoId::new("dQw4w9WgXcQ").unwrap()).await;
            assert_eq!(stream.is_ok(), plays, "{code}: {stream:?}");
            let requests = seen.lock().unwrap().clone();
            assert!(
                requests[1]
                    .to_ascii_lowercase()
                    .contains("range: bytes=0-0"),
                "{code}"
            );
        }
    }

    /// When visionOS fails (e.g. a refused probe or a Made-for-kids refusal), GuestResolver falls
    /// back to IOS_PRODUCER and tags the stream with its own User-Agent.
    #[tokio::test]
    async fn falls_back_to_ios_producer_when_visionos_fails() {
        let refused = json!({ "playabilityStatus": { "status": "UNPLAYABLE", "reason": "Blocked on visionOS" } });
        let ios_answer = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": { "adaptiveFormats": [{
                "itag": 140,
                "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                "bitrate": 131081,
                "contentLength": "3445377",
                "approxDurationMs": "212749",
                "url": "https://rr1.googlevideo.com/videoplayback?itag=140&expire=4102444800",
            }]}
        });
        let (base, seen) = fake_youtube(vec![refused, ios_answer]).await;
        let guest = GuestResolver::new(reqwest::Client::new()).with_base(&base);
        let stream = guest
            .resolve(&VideoId::new("dQw4w9WgXcQ").unwrap())
            .await
            .unwrap();
        assert_eq!(stream.itag, 140);
        assert_eq!(stream.resolved_by, IOS_PRODUCER_RESOLVER);
        assert_eq!(stream.user_agent, Some(IOS_PRODUCER_USER_AGENT));
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("\"VISIONOS\""));
        assert!(requests[1].contains("\"IOS_PRODUCER\""));
    }

    /// After a mid-stream 403 cutoff, visionOS is skipped during cooldown and the persisted
    /// visitor file is removed so it cannot poison future requests.
    #[tokio::test]
    async fn visionos_cooldown_skips_visionos_and_clears_saved_visitor() {
        let ios_answer = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": { "adaptiveFormats": [{
                "itag": 140,
                "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                "bitrate": 131081,
                "contentLength": "3445377",
                "approxDurationMs": "212749",
                "url": "https://rr1.googlevideo.com/videoplayback?itag=140&expire=4102444800",
            }]}
        });
        let (base, seen) = fake_youtube(vec![ios_answer]).await;
        let file =
            std::env::temp_dir().join(format!("refryt-visitor-cutoff-{}", std::process::id()));
        std::fs::write(&file, "STALE_VISITOR").unwrap();
        let guest = GuestResolver::new(reqwest::Client::new())
            .with_base(&base)
            .with_visitor_file(file.clone());
        assert_eq!(guest.visitor().as_deref(), Some("STALE_VISITOR"));

        guest.note_visionos_cutoff();
        assert!(guest.visitor().is_none());
        assert!(!file.exists(), "saved visitor file should be removed");

        let stream = guest
            .resolve(&VideoId::new("dQw4w9WgXcQ").unwrap())
            .await
            .unwrap();
        assert_eq!(stream.resolved_by, IOS_PRODUCER_RESOLVER);
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 1, "must skip visionOS during cooldown");
        assert!(requests[0].contains("\"IOS_PRODUCER\""));
    }

    /// Anything but OK is an error the chain can fall through on, worded so a gate stays the
    /// video's problem.
    #[tokio::test]
    async fn an_unplayable_answer_is_an_error() {
        let gone =
            json!({ "playabilityStatus": { "status": "ERROR", "reason": "Video unavailable" } });
        let (base, _) = fake_youtube(vec![gone.clone(), gone]).await;
        let guest = GuestResolver::new(reqwest::Client::new()).with_base(&base);
        let err = guest
            .resolve(&VideoId::new("dQw4w9WgXcQ").unwrap())
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("Video unavailable"), "{err:#}");
    }
}
