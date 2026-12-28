/// Playlist entries `from..to`, each with its own `playlistItemID`.
pub(crate) fn playlist_xml(
    from: usize,
    to: usize,
    total: Option<usize>,
    rating_key: impl Fn(usize) -> String,
) -> String {
    let total = total.map(|t| format!(" totalSize=\"{t}\"")).unwrap_or_default();
    let items: String = (from..to)
        .map(|i| {
            format!(
                "<Track ratingKey=\"{k}\" key=\"/library/metadata/{k}\" title=\"T{i}\" playlistItemID=\"{i}\"><Media><Part id=\"{i}\" key=\"/library/parts/{i}/f.mp3\"/></Media></Track>",
                k = rating_key(i)
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?><MediaContainer size=\"{}\"{total}>{items}</MediaContainer>",
        to - from
    )
}

/// `page(start, size, request_line)` returns the body; `None` is a 500.
pub(crate) async fn serve_pages(
    page: impl Fn(usize, usize, &str) -> Option<String> + Send + 'static,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = log.clone();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let line = req.lines().next().unwrap_or("").to_string();
            let param = |name: &str| {
                line.split(&format!("{name}="))
                    .nth(1)
                    .and_then(|v| v.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
            };
            let (start, size) = (
                param("X-Plex-Container-Start").unwrap_or(0),
                param("X-Plex-Container-Size").unwrap_or(0),
            );
            seen.lock().unwrap().push(line.clone());
            let resp = match page(start, size, &line) {
                Some(body) => format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ),
                None => "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            };
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    (base, log)
}

pub(crate) type Seen = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// The base URL, the request lines and the whole requests.
pub(crate) async fn serve_full(
    reply: impl Fn(&str) -> (u16, String) + Send + 'static,
) -> (String, Seen, Seen) {
    serve_with_headers(move |line| {
        let (status, body) = reply(line);
        (status, String::new(), body)
    })
    .await
}

/// `reply` returns the status, extra header lines and the body.
/// Status 0 closes the connection without a reply, 1 in the middle of a 200's body.
pub(crate) async fn serve_with_headers(
    reply: impl Fn(&str) -> (u16, String, String) + Send + 'static,
) -> (String, Seen, Seen) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Seen::default();
    let log = seen.clone();
    let full: Seen = Seen::default();
    let full_log = full.clone();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 16384];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let line = req.lines().next().unwrap_or("").to_string();
            log.lock().unwrap().push(line.clone());
            full_log.lock().unwrap().push(req);
            let (status, headers, body) = reply(&line);
            if status == 0 {
                continue;
            }
            let (status, more) = if status == 1 { (200, 9) } else { (status, 0) };
            let resp = format!(
                "HTTP/1.1 {status} X\r\n{headers}Content-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len() + more
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    (base, seen, full)
}

/// Answers a path outside `/proxied` with a 301 to the same path inside it.
pub(crate) async fn serve_redirecting(
    reply: impl Fn(&str) -> (u16, String) + Send + 'static,
) -> (String, Seen, Seen) {
    serve_with_headers(move |line| {
        let path = line.split(' ').nth(1).unwrap();
        if path.starts_with("/proxied/") {
            let (status, body) = reply(line);
            return (status, String::new(), body);
        }
        (301, format!("Location: /proxied{path}\r\n"), String::new())
    })
    .await
}

pub(crate) fn param(line: &str, name: &str) -> Option<String> {
    let path = line.split(' ').nth(1)?;
    let url = url::Url::parse(&format!("http://x{path}")).ok()?;
    url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
}

pub(crate) fn writes(seen: &Seen) -> Vec<String> {
    seen.lock().unwrap().iter().filter(|l| !l.starts_with("GET ")).cloned().collect()
}
