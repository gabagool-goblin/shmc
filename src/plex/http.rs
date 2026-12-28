use super::models::MediaContainer;
use anyhow::{bail, Context, Result};
use url::Url;

pub const PRODUCT: &str = "shmc";

/// The longest wait for a write, or for more of a read.
const QUIET_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);

/// Writes are not retried, so they must not reuse a connection that may have died.
const WRITE_IDLE: std::time::Duration = std::time::Duration::from_secs(5);

/// A 4 MB page at 300 kbit/s.
const READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// A body cut short is worth asking for again; one that timed out is not.
fn retryable(e: &anyhow::Error) -> bool {
    e.downcast_ref::<reqwest::Error>()
        .is_some_and(|e| !(e.is_timeout() && (e.is_body() || e.is_decode())))
}

const MAX_REDIRECTS: usize = 10;

/// reqwest keeps `X-Plex-Token` on a redirect to another host, so only same-origin ones follow.
fn may_follow(previous: &Url, next: &Url) -> bool {
    if previous.host_str() != next.host_str() {
        return false;
    }
    let previous_port = previous.port_or_known_default();
    let next_port = next.port_or_known_default();
    if previous.scheme() == next.scheme() {
        return previous_port == next_port;
    }
    previous.scheme() == "http"
        && next.scheme() == "https"
        && (next_port == previous_port || next_port == Some(443))
}

fn location(resp: &reqwest::Response) -> Option<Url> {
    let location = resp.headers().get(reqwest::header::LOCATION)?.to_str().ok()?;
    resp.url().join(location).ok()
}

/// Where to send the request again. A 303 asks for a GET, so a write stops there.
fn redirected(resp: &reqwest::Response, method: &reqwest::Method) -> Option<Url> {
    use reqwest::StatusCode as S;
    let resend = [S::MOVED_PERMANENTLY, S::FOUND, S::TEMPORARY_REDIRECT, S::PERMANENT_REDIRECT];
    let get_again = resp.status() == S::SEE_OTHER && method == reqwest::Method::GET;
    if !resend.contains(&resp.status()) && !get_again {
        return None;
    }
    location(resp).filter(|next| may_follow(resp.url(), next))
}

/// The same request for another address; the server's login is already a header.
fn resent(request: &reqwest::Request, mut next: Url) -> Option<reqwest::Request> {
    let _ = next.set_username("");
    let _ = next.set_password(None);
    let mut request = request.try_clone()?;
    *request.url_mut() = next;
    Some(request)
}

/// Redirects by hand: reqwest drops the login when the port changes, as from http to https,
/// and turns a redirected POST into a GET.
pub(super) async fn send_following(
    request: reqwest::RequestBuilder,
) -> reqwest::Result<reqwest::Response> {
    let (client, request) = request.build_split();
    let mut request = request?;
    let mut redirects = 0;
    loop {
        let sent = request.try_clone();
        let resp = client.execute(request).await?;
        let next = sent
            .filter(|_| redirects < MAX_REDIRECTS)
            .and_then(|sent| resent(&sent, redirected(&resp, sent.method())?));
        match next {
            Some(next) => request = next,
            None => return Ok(resp),
        }
        redirects += 1;
    }
}

/// Names only the origin: a proxy can echo the query string, token included, in `Location`.
pub(super) fn redirect_error(resp: &reqwest::Response) -> Option<String> {
    if !resp.status().is_redirection() {
        return None;
    }
    let next = location(resp)?;
    if may_follow(resp.url(), &next) {
        return None;
    }
    Some(format!(
        "Plex redirected to another address ({}); set server to that address",
        crate::redact::escape_field(&next.origin().ascii_serialization())
    ))
}

/// Ceiling for an XML response; a 2,500-track page is ~4 MB.
pub(super) const MAX_XML_BYTES: u64 = 32 * 1024 * 1024;

/// Ceiling for an image download; a cover is a few hundred kilobytes.
pub(super) const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

/// The error quotes the reply, which can hold control codes.
pub(super) fn parse_xml<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    quick_xml::de::from_reader(bytes)
        .map_err(|e| anyhow::anyhow!(crate::redact::escape_field(&e.to_string())))
}

pub(super) async fn read_capped(
    mut resp: reqwest::Response,
    max_bytes: u64,
    url: &str,
) -> Result<Vec<u8>> {
    let too_big = || {
        anyhow::anyhow!(
            "response from {} is larger than {} MiB; refusing it",
            crate::redact::shown_url(url),
            max_bytes / (1024 * 1024)
        )
    };
    if resp.content_length().is_some_and(|n| n > max_bytes) {
        return Err(too_big());
    }
    let mut body = Vec::new();
    while let Some(chunk) =
        resp.chunk().await.with_context(|| format!("reading {}", crate::redact::shown_url(url)))?
    {
        if body.len() as u64 + chunk.len() as u64 > max_bytes {
            return Err(too_big());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[derive(Clone)]
pub struct PlexClient {
    http: reqwest::Client,
    writes: reqwest::Client,
    base: String,
    token: String,
}

/// A write got no answer; Plex may still have applied it.
#[derive(Debug)]
pub(super) struct NoReply(reqwest::Error);

impl NoReply {
    pub(super) fn new(e: reqwest::Error) -> Self {
        Self(e.without_url())
    }
}

impl std::fmt::Display for NoReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "request failed: {}", self.0)
    }
}

impl std::error::Error for NoReply {}

/// A 404 from a read, so a caller can tell a missing item from a failure.
#[derive(Debug)]
pub(crate) struct NotFound(pub(super) String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Plex returned HTTP 404 Not Found for {}", self.0)
    }
}

impl std::error::Error for NotFound {}

impl PlexClient {
    pub fn new(base: &str, token: &str) -> Self {
        Self::with_quiet_limit(base, token, QUIET_LIMIT)
    }

    fn with_quiet_limit(base: &str, token: &str, quiet: std::time::Duration) -> Self {
        Self {
            http: reqwest::Client::builder()
                .read_timeout(quiet)
                .timeout(READ_LIMIT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("reqwest client"),
            writes: reqwest::Client::builder()
                .timeout(quiet)
                .pool_idle_timeout(WRITE_IDLE)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("reqwest client"),
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    /// Server paths are untrusted: absolute ones and `@evil.example/x` are refused.
    pub(super) fn url_for(&self, path: &str) -> Result<Url> {
        let base = Url::parse(&self.base).context("parsing server URL")?;
        if base[url::Position::BeforePath..].contains('@') {
            bail!("plex.server: write /, ? and # in the password as %2F, %3F and %23");
        }
        // A "://" in the query is not an origin change.
        let path_only = path.split('?').next().unwrap_or(path);
        if path_only.starts_with("//") || path_only.contains("://") {
            bail!("refusing a URL outside the Plex server: {}", crate::redact::escape_field(path));
        }
        let joined = Url::parse(&format!("{}{}", self.base, path))
            .with_context(|| format!("building a URL from {path:?}"))?;
        if joined.origin() != base.origin() {
            bail!("refusing a URL outside the Plex server: {}", crate::redact::escape_field(path));
        }
        Ok(joined)
    }

    pub(super) async fn get_xml(&self, path: &str) -> Result<MediaContainer> {
        let url = self.url_for(path)?;
        let bytes = self.send(url.as_str(), "application/xml", MAX_XML_BYTES).await?;
        parse_xml(&bytes)
            .with_context(|| format!("parsing XML from {}", crate::redact::shown_url(url.as_str())))
    }

    pub(super) fn request(
        &self,
        method: reqwest::Method,
        url: &str,
        accept: &str,
    ) -> reqwest::RequestBuilder {
        self.with_headers(self.http.request(method, url), accept)
    }

    fn with_headers(
        &self,
        request: reqwest::RequestBuilder,
        accept: &str,
    ) -> reqwest::RequestBuilder {
        request
            .header("X-Plex-Token", &self.token)
            .header("X-Plex-Product", PRODUCT)
            .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
            .header("Accept", accept)
    }

    pub(super) async fn send(&self, url: &str, accept: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let mut attempt = 1u32;
        loop {
            // Server-supplied paths: escaped so a newline cannot forge a log line.
            tracing::debug!(
                url = %crate::redact::shown_url(url),
                attempt,
                "plex GET"
            );
            match self.send_once(url, accept, max_bytes).await {
                Err(e) if attempt < 3 && retryable(&e) => tracing::warn!(
                    attempt,
                    "transport error, retrying: {}",
                    crate::redact::escape_field(&format!("{e:#}"))
                ),
                result => return result,
            }
            tokio::time::sleep(std::time::Duration::from_millis(300 * attempt as u64)).await;
            attempt += 1;
        }
    }

    async fn send_once(&self, url: &str, accept: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let resp = send_following(self.request(reqwest::Method::GET, url, accept))
            .await
            .with_context(|| format!("GET {}", crate::redact::shown_url(url)))?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            bail!("Plex rejected the token (HTTP {status}); check token in the config");
        }
        if !status.is_success() {
            if let Some(msg) = redirect_error(&resp) {
                bail!(msg);
            }
            let url = crate::redact::shown_url(url);
            if status == reqwest::StatusCode::NOT_FOUND {
                return Err(NotFound(url.to_string()).into());
            }
            bail!("Plex returned HTTP {status} for {url}");
        }
        read_capped(resp, max_bytes, url).await
    }

    pub(super) async fn write_request(
        &self,
        method: reqwest::Method,
        url: &Url,
        client_id: Option<&str>,
    ) -> Result<reqwest::Response> {
        tracing::debug!(
            url = %crate::redact::shown_url(url.as_str()),
            %method,
            "plex write"
        );
        let request = self.writes.request(method, url.clone());
        let mut request = self.with_headers(request, "application/xml");
        if let Some(id) = client_id {
            request = request.header("X-Plex-Client-Identifier", id);
        }
        Ok(send_following(request).await.map_err(NoReply::new)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{playlist_xml, serve_redirecting};
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).expect("test url")
    }

    #[test]
    fn redirects_on_the_same_origin_are_followed() {
        assert!(may_follow(&url("https://plex:32400/a"), &url("https://plex:32400/b")));
        assert!(may_follow(&url("http://plex:32400/a"), &url("http://plex:32400/b")));
        // plain HTTP redirecting to TLS is a real setup
        assert!(may_follow(&url("http://plex:32400/a"), &url("https://plex:32400/a")));
        assert!(may_follow(&url("http://plex/a"), &url("https://plex/a")));
    }

    #[test]
    fn redirects_off_the_origin_are_stopped() {
        assert!(!may_follow(&url("https://plex:32400/a"), &url("http://plex:32400/a")));
        assert!(!may_follow(&url("https://plex:32400/a"), &url("https://evil.example/a")));
        assert!(!may_follow(&url("https://plex:32400/a"), &url("https://evil.example:32400/a")));
        assert!(!may_follow(&url("https://plex:32400/a"), &url("https://plex:8443/a")));
        assert!(!may_follow(&url("http://plex/a"), &url("http://plex:32400/a")));
    }

    #[tokio::test]
    async fn errors_leave_out_the_login_in_the_server_address() {
        let client = PlexClient::new("http://me:hunter2@127.0.0.1:1", "faketoken-login");
        let error = format!("{:#}", client.identity().await.unwrap_err());
        assert!(error.contains("127.0.0.1:1/identity") && !error.contains("hunter2"), "{error}");

        let client = PlexClient::new("http://me:12#abc@127.0.0.1:1", "faketoken-login");
        let error = format!("{:#}", client.identity().await.unwrap_err());
        assert!(error.contains("%23") && !error.contains("abc"), "{error}");
    }

    #[test]
    fn other_origin_url_refused() {
        let client = PlexClient::new("http://plex:32400", "tok");
        assert!(client.url_for("/library/sections").is_ok());
        assert!(client.url_for("http://evil.example/x").is_err());
        assert!(client.url_for("//evil.example/x").is_err());
        // Concatenation would read this as userinfo.
        assert!(client.url_for("@evil.example/x").is_err());
    }

    #[test]
    fn proxied_base_path_survives() {
        let client = PlexClient::new("http://host/plex", "tok");
        let joined = client.url_for("/library/metadata/1").unwrap();
        assert_eq!(joined.as_str(), "http://host/plex/library/metadata/1");

        let paged = client.url_for("/library/sections?type=8&limit=500").unwrap();
        assert_eq!(paged.as_str(), "http://host/plex/library/sections?type=8&limit=500");
    }

    /// One canned response: the raw `head`, then `body_len` zero bytes.
    async fn serve_once(head: String, body_len: usize) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(head.as_bytes()).await;
            let block = vec![0u8; 16 * 1024];
            let mut sent = 0;
            while sent < body_len {
                let n = block.len().min(body_len - sent);
                if sock.write_all(&block[..n]).await.is_err() {
                    break;
                }
                sent += n;
            }
        });
        base
    }

    #[tokio::test]
    async fn redirect_to_another_host_names_only_its_origin() {
        let head = "HTTP/1.1 301 Moved\r\nLocation: http://other.example/library?X-Plex-Token=faketoken123\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let base = serve_once(head.into(), 0).await;
        let err = PlexClient::new(&base, "faketoken-bbbb").playlists().await.unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("other.example"), "{text}");
        assert!(!text.contains("faketoken123") && !text.contains("X-Plex-Token"), "{text}");
    }

    /// Sends each reply's chunks `gap` apart, under a length of `length` bytes.
    async fn serve_chunks(
        gap: std::time::Duration,
        reply: impl Fn(usize) -> (usize, Vec<String>) + Send + 'static,
    ) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut n = 0;
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let _ = sock.read(&mut [0u8; 4096]).await;
                let (length, chunks) = reply(n);
                n += 1;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(head.as_bytes()).await;
                for chunk in chunks {
                    let _ = sock.write_all(chunk.as_bytes()).await;
                    tokio::time::sleep(gap).await;
                }
            }
        });
        base
    }

    #[tokio::test]
    async fn a_slow_page_loads_while_data_keeps_arriving() {
        let quiet = std::time::Duration::from_millis(400);
        let body = playlist_xml(0, 50, None, |i| i.to_string());
        let base = serve_chunks(quiet / 8, move |_| {
            let chunks = body.as_bytes().chunks(body.len() / 16 + 1);
            (body.len(), chunks.map(|c| String::from_utf8(c.to_vec()).unwrap()).collect())
        })
        .await;
        let client = PlexClient::with_quiet_limit(&base, "faketoken-slow", quiet);
        assert_eq!(client.playlist_page("9", 0, 50).await.unwrap().tracks.len(), 50);
    }

    #[tokio::test]
    async fn a_reply_cut_short_is_asked_for_again() {
        let body = playlist_xml(0, 50, None, |i| i.to_string());
        let base = serve_chunks(std::time::Duration::ZERO, move |n| {
            let sent = if n == 0 { &body[..body.len() / 2] } else { &body[..] };
            (body.len(), vec![sent.to_string()])
        })
        .await;
        let client = PlexClient::new(&base, "faketoken-cut");
        assert_eq!(client.playlist_page("9", 0, 50).await.unwrap().tracks.len(), 50);
    }

    #[tokio::test]
    async fn oversized_response_refused_without_token() {
        let token = "faketoken-aaaa";
        let limit = 64 * 1024;

        let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string();
        let base = serve_once(head, 10 * limit as usize).await;
        let err = PlexClient::new(&base, token)
            .send(&format!("{base}/x"), "*/*", limit)
            .await
            .expect_err("a body past the ceiling fails");
        assert!(!format!("{err:#}").contains(token));

        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            100 * limit
        );
        let base = serve_once(head, 0).await;
        let err = PlexClient::new(&base, token)
            .send(&format!("{base}/x"), "*/*", limit)
            .await
            .expect_err("a lying length fails");
        assert!(format!("{err:#}").contains("larger than"), "{err:#}");

        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            limit / 2
        );
        let base = serve_once(head, limit as usize / 2).await;
        let body =
            PlexClient::new(&base, token).send(&format!("{base}/x"), "*/*", limit).await.unwrap();
        assert_eq!(body.len() as u64, limit / 2);
    }

    #[tokio::test]
    async fn a_redirected_write_keeps_the_login_in_the_server_address() {
        let (base, _, full) = serve_redirecting(|_| (200, String::new())).await;
        let base = base.replace("http://", "http://me:fakepass@");
        PlexClient::new(&base, "faketoken-rate").rate("42", Some(8)).await.unwrap();
        let full = full.lock().unwrap();
        assert_eq!(full.len(), 2);
        assert!(full.iter().all(|r| r.to_lowercase().contains("authorization: basic")), "{full:?}");
    }

    /// `http` to `https` on the default ports, the usual proxy setup, changes the port.
    #[test]
    fn a_redirect_to_https_keeps_the_login() {
        let client = PlexClient::new("http://me:fakepass@plex", "faketoken-login");
        let first = client.url_for("/library/sections").unwrap();
        let read = client.request(reqwest::Method::GET, first.as_str(), "*/*").build().unwrap();
        let again = resent(&read, url("https://plex/library/sections")).unwrap();
        assert_eq!(again.url().as_str(), "https://plex/library/sections");
        assert!(again.headers().contains_key("authorization"));
        assert_eq!(again.headers()["x-plex-token"], "faketoken-login");
    }
}
