//! What every client that talks to YouTube starts from.

use std::time::Duration;

/// A client builder that gives up on a dead connection instead of waiting on it.
///
/// A VPN switched on or off, or a change of network, leaves the pooled connections dead without
/// saying so, and a request sent on one waits for an answer that can't come. The ping finds those
/// out in seconds, before the next request where it can. The rest are bounds: `read_timeout` is
/// on silence, not on the whole reply, so a slow link still gets a large page.
pub fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .use_rustls_tls()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20))
        .tcp_keepalive(Duration::from_secs(15))
        .http2_keep_alive_interval(Duration::from_secs(10))
        .http2_keep_alive_timeout(Duration::from_secs(5))
        .http2_keep_alive_while_idle(true)
}
