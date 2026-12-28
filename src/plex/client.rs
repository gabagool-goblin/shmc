use super::http::{
    parse_xml, redirect_error, send_following, NotFound, PlexClient, MAX_IMAGE_BYTES, MAX_XML_BYTES,
};
use super::models::*;
use super::report::Report;
use anyhow::{bail, Context, Result};
use std::collections::HashSet;

#[derive(Debug)]
pub struct PlaylistPage {
    pub tracks: Vec<Track>,
    pub total: Option<usize>,
}

pub(crate) const LIST_PAGE_SIZE: usize = 500;

/// Keys per `/library/metadata/<k1>,<k2>,…` request; the path has to stay a sane length.
const MULTI_KEY_BATCH: usize = 300;

const PING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Servers differ, so a listing ends at a short page, an overlong one, `totalSize` or a repeat.
#[derive(Debug, Default)]
pub(crate) struct PageWalk {
    /// Items accepted so far, i.e. the next `Container-Start`.
    pub offset: usize,
    pub total: Option<usize>,
    pub done: bool,
    pub whole: bool,
    last_ends: Option<(String, String)>,
}

impl PageWalk {
    pub fn accept<T>(
        &mut self,
        page: Vec<T>,
        total: Option<usize>,
        size: usize,
        key: impl Fn(&T) -> String,
    ) -> Vec<T> {
        self.total = total.or(self.total);
        let n = page.len();
        if n == 0 {
            self.done = true;
            return page;
        }
        if n > size {
            self.done = true;
            self.whole = true;
            return page;
        }
        let ends = (key(&page[0]), key(&page[n - 1]));
        if n == size && self.last_ends.as_ref() == Some(&ends) {
            tracing::warn!(offset = self.offset, "plex ignores X-Plex-Container-Start; stopping");
            self.done = true;
            return Vec::new();
        }
        self.offset += n;
        if n < size || self.total.is_some_and(|t| self.offset >= t) {
            self.done = true;
        }
        self.last_ends = Some(ends);
        page
    }
}

/// A playlist entry's own id: the same track can be in a playlist twice.
pub(crate) fn entry_key(t: &Track) -> String {
    t.playlist_item_id.clone().unwrap_or_else(|| t.rating_key.clone())
}

/// A playlist load starts playing after this many tracks.
pub const PLAYLIST_FIRST_PAGE: usize = 200;

/// Later playlist pages, ~4 MB of XML each.
pub const PLAYLIST_PAGE_SIZE: usize = 2500;

/// Backstop for `get_all_paged` against a server that never runs out of items.
pub(crate) const MAX_PAGES: usize = 2000;

/// The attributes sit on MediaContainer, which the wire model skips.
#[derive(serde::Deserialize)]
struct Id {
    #[serde(rename = "@machineIdentifier", default)]
    machine: Option<String>,
    #[serde(rename = "@version", default)]
    version: Option<String>,
}

impl PlexClient {
    /// Plex's 0 to 10, or `None` to clear.
    pub async fn rate(&self, rating_key: &str, rating: Option<u8>) -> Result<()> {
        let mut url = self.url_for("/:/rate")?;
        url.query_pairs_mut()
            .append_pair("key", rating_key)
            .append_pair("identifier", "com.plexapp.plugins.library")
            .append_pair("rating", &rating.map_or(-1, i32::from).to_string());
        let resp = self.write_request(reqwest::Method::PUT, &url, None).await?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            bail!("Plex refused the rating (HTTP {status})");
        }
        if !status.is_success() {
            if let Some(msg) = redirect_error(&resp) {
                bail!(msg);
            }
            bail!("Plex returned HTTP {status}");
        }
        Ok(())
    }

    pub async fn timeline(&self, client_id: &str, r: &Report) -> Result<()> {
        let mut url = self.url_for("/:/timeline")?;
        url.query_pairs_mut()
            .append_pair("ratingKey", &r.rating_key)
            .append_pair("key", &format!("/library/metadata/{}", r.rating_key))
            .append_pair("state", r.state.as_str())
            .append_pair("time", &r.time_ms.to_string())
            .append_pair("duration", &r.duration_ms.to_string())
            .append_pair("identifier", "com.plexapp.plugins.library");
        let platform = match std::env::consts::OS {
            "macos" => "macOS",
            "linux" => "Linux",
            other => other,
        };
        let send = || {
            send_following(
                self.request(reqwest::Method::GET, url.as_str(), "application/xml")
                    .header("X-Plex-Client-Identifier", client_id)
                    .header("X-Plex-Device-Name", "shmc")
                    .header("X-Plex-Platform", platform)
                    .timeout(std::time::Duration::from_secs(5)),
            )
        };
        // A send on a kept-alive connection Plex has closed fails at once.
        let resp = match send().await {
            Err(e) if !e.is_timeout() => send().await,
            sent => sent,
        }
        .map_err(|e| anyhow::anyhow!("request failed: {}", e.without_url()))?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            bail!("Plex refused the playback report (HTTP {status})");
        }
        if !status.is_success() {
            if let Some(msg) = redirect_error(&resp) {
                bail!(msg);
            }
            bail!("Plex returned HTTP {status}");
        }
        Ok(())
    }

    pub async fn music_sections(&self) -> Result<Vec<Section>> {
        let container = self.get_xml("/library/sections").await?;
        Ok(container
            .directories
            .into_iter()
            .filter(|d| d.type_.as_deref() == Some("artist"))
            .filter_map(|d| {
                Some(Section {
                    key: d.id()?,
                    title: crate::redact::escape_field(&d.title.unwrap_or_default()),
                })
            })
            .collect())
    }

    /// `key` spots a repeated page.
    pub(crate) async fn get_all_paged<T>(
        &self,
        path: &str,
        size: usize,
        items: impl Fn(MediaContainer) -> Vec<T>,
        key: impl Fn(&T) -> String,
    ) -> Result<Vec<T>> {
        let sep = if path.contains('?') { '&' } else { '?' };
        let mut all: Vec<T> = Vec::new();
        let mut walk = PageWalk::default();
        for _ in 0..MAX_PAGES {
            let start = walk.offset;
            let c = self
                .get_xml(&format!(
                    "{path}{sep}X-Plex-Container-Start={start}&X-Plex-Container-Size={size}"
                ))
                .await
                .with_context(|| format!("loading the page at offset {start}"))?;
            let total = c.total_size;
            let kept = walk.accept(items(c), total, size, &key);
            if walk.whole {
                return Ok(kept);
            }
            all.extend(kept);
            if walk.done {
                return Ok(all);
            }
        }
        bail!("more than {MAX_PAGES} pages of {path}; giving up")
    }

    pub async fn artists(&self, section: &str) -> Result<Vec<Artist>> {
        let dirs = self
            .get_all_paged(
                &format!("/library/sections/{section}/all?type=8"),
                LIST_PAGE_SIZE,
                |c| c.directories,
                |d| d.id().unwrap_or_default(),
            )
            .await?;
        let mut artists: Vec<Artist> = dirs.into_iter().filter_map(|d| d.into_artist()).collect();
        artists.sort_by_key(|a| a.title.to_lowercase());
        Ok(artists)
    }

    /// From the artist's own library when `section` has nothing by them.
    pub async fn albums(&self, section: &str, artist_key: &str) -> Result<Vec<Album>> {
        let albums = self.section_albums(section, artist_key).await?;
        if albums.is_empty() {
            if let Some(own) = self.other_section(section, artist_key).await? {
                return self.section_albums(&own, artist_key).await;
            }
        }
        Ok(albums)
    }

    async fn section_albums(&self, section: &str, artist_key: &str) -> Result<Vec<Album>> {
        let dirs = self
            .get_all_paged(
                &format!("/library/sections/{section}/all?type=9&parent={artist_key}"),
                LIST_PAGE_SIZE,
                |c| c.directories,
                |d| d.id().unwrap_or_default(),
            )
            .await?;
        // Server order: the app sorts by `ui.album_sort` when they arrive.
        Ok(dirs.into_iter().filter_map(|d| d.into_album()).collect())
    }

    pub async fn album_tracks(&self, album_key: &str) -> Result<Vec<Track>> {
        let mut c =
            self.get_xml(&format!("/library/metadata/{album_key}/children?type=10")).await?;
        // Disc first: track numbers restart on every disc.
        c.tracks.sort_by_key(|t| (t.parent_index.unwrap_or(0), t.index.unwrap_or(u32::MAX)));
        Ok(c.into_tracks())
    }

    /// From the artist's own library when `section` has nothing by them.
    pub async fn artist_tracks(&self, section: &str, artist_key: &str) -> Result<Vec<Track>> {
        let tracks = self.section_tracks(section, artist_key).await?;
        if tracks.is_empty() {
            if let Some(own) = self.other_section(section, artist_key).await? {
                return self.section_tracks(&own, artist_key).await;
            }
        }
        Ok(tracks)
    }

    /// Paged: a compilation "artist" can have tens of thousands of tracks.
    async fn section_tracks(&self, section: &str, artist_key: &str) -> Result<Vec<Track>> {
        self.get_all_paged(
            &format!("/library/sections/{section}/all?type=10&artist.id={artist_key}"),
            PLAYLIST_PAGE_SIZE,
            |c| c.into_tracks(),
            |t: &Track| t.rating_key.clone(),
        )
        .await
    }

    /// The artist's library, when it is not `section`.
    async fn other_section(&self, section: &str, artist_key: &str) -> Result<Option<String>> {
        let c = match self.get_xml(&format!("/library/metadata/{artist_key}")).await {
            Ok(c) => c,
            Err(e) if e.is::<NotFound>() => return Ok(None),
            Err(e) => return Err(e),
        };
        let own = c.directories.into_iter().next().and_then(|d| d.library_section_id);
        Ok(own.or(c.library_section_id).filter(|own| own != section))
    }

    pub async fn track(&self, rating_key: &str) -> Result<Track> {
        let c = self.get_xml(&format!("/library/metadata/{rating_key}")).await?;
        c.tracks.into_iter().next().map(|t| t.into_track()).context("no track found")
    }

    /// In any order. Missing keys are skipped; an error when Plex has none of them.
    pub async fn tracks_by_keys(&self, section: &str, keys: &[String]) -> Result<Vec<Track>> {
        let mut tracks = Vec::with_capacity(keys.len());
        let mut left: HashSet<&str> = keys.iter().map(String::as_str).collect();
        for batch in keys.chunks(LIST_PAGE_SIZE) {
            match self.listed_tracks(section, batch).await {
                Ok(listed) => {
                    tracks
                        .extend(listed.into_iter().filter(|t| left.remove(t.rating_key.as_str())));
                }
                Err(e) if e.is::<reqwest::Error>() => return Err(e),
                Err(e) => {
                    tracing::debug!("cannot list tracks by id: {e:#}");
                    break;
                }
            }
        }

        // The listing can leave tracks out, such as those of another library.
        let left: Vec<&str> =
            keys.iter().map(String::as_str).filter(|k| left.contains(k)).collect();
        let mut missing = None;
        for batch in left.chunks(MULTI_KEY_BATCH) {
            match self.get_xml(&format!("/library/metadata/{}", batch.join(","))).await {
                Ok(c) => tracks.extend(c.into_tracks()),
                Err(e) if e.is::<NotFound>() => missing = Some(e),
                Err(e) => return Err(e),
            }
        }
        match missing {
            Some(e) if tracks.is_empty() => Err(e),
            _ => Ok(tracks),
        }
    }

    /// Much faster than `/library/metadata/<keys>`.
    async fn listed_tracks(&self, section: &str, keys: &[String]) -> Result<Vec<Track>> {
        let c = self
            .get_xml(&format!(
                "/library/sections/{section}/all?type=10&id={}\
                 &X-Plex-Container-Start=0&X-Plex-Container-Size={}",
                keys.join(","),
                keys.len()
            ))
            .await?;
        Ok(c.into_tracks())
    }

    pub async fn artist(&self, rating_key: &str) -> Result<Artist> {
        let c = self.get_xml(&format!("/library/metadata/{rating_key}")).await?;
        c.directories.into_iter().next().and_then(|d| d.into_artist()).context("no artist found")
    }

    /// Audio playlists, sorted by title. `?type=playlist` can return HTTP 500,
    /// so it is filtered here.
    pub async fn playlists(&self) -> Result<Vec<Playlist>> {
        let c = self.get_xml("/playlists").await?;
        let mut list: Vec<Playlist> = c
            .playlists
            .into_iter()
            .filter(|p| matches!(p.playlist_type.as_deref(), None | Some("audio")))
            .filter_map(|p| p.into_playlist())
            .collect();
        list.sort_by_key(|a| a.title.to_lowercase());
        Ok(list)
    }

    pub async fn playlist_items(&self, rating_key: &str) -> Result<Vec<Track>> {
        self.get_all_paged(
            &format!("/playlists/{rating_key}/items"),
            PLAYLIST_PAGE_SIZE,
            |c| c.into_tracks(),
            entry_key,
        )
        .await
    }

    pub async fn playlist_items_page(
        &self,
        rating_key: &str,
        start: usize,
        size: usize,
    ) -> Result<Vec<Track>> {
        Ok(self.playlist_page(rating_key, start, size).await?.tracks)
    }

    /// A page and the `totalSize` (`leafCount` can be stale); Plex ignores `limit` here.
    pub async fn playlist_page(
        &self,
        rating_key: &str,
        start: usize,
        size: usize,
    ) -> Result<PlaylistPage> {
        let c = self
            .get_xml(&format!(
                "/playlists/{rating_key}/items?X-Plex-Container-Start={start}&X-Plex-Container-Size={size}"
            ))
            .await?;
        Ok(PlaylistPage { total: c.total_size, tracks: c.into_tracks() })
    }

    /// Full-text search. `GET /search` can return only `<Provider>`
    /// stubs, so this uses `/hubs/search`.
    pub async fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        let mut url = self.url_for("/hubs/search")?;
        url.query_pairs_mut().append_pair("query", query).append_pair("limit", "50");
        let bytes = self.send(url.as_str(), "application/xml", MAX_XML_BYTES).await?;
        let c: MediaContainer = parse_xml(&bytes).context("parsing search XML")?;
        Ok(c.into_search_hits())
    }

    pub async fn thumb_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let url = self.url_for(path)?;
        self.send(url.as_str(), "image/*", MAX_IMAGE_BYTES).await
    }

    async fn identity_raw(&self) -> Result<Id> {
        let url = self.url_for("/identity")?;
        let bytes = self.send(url.as_str(), "application/xml", MAX_XML_BYTES).await?;
        parse_xml(&bytes)
    }

    /// Unlike `identity`, a missing id is an error.
    pub(crate) async fn machine_id(&self) -> Result<String> {
        self.identity_raw()
            .await?
            .machine
            .filter(|m| !m.is_empty())
            .context("Plex did not report its machine identifier")
    }

    /// On a dead kept-alive connection a request hangs until it times out.
    pub async fn ping(&self) -> bool {
        let Ok(url) = self.url_for("/identity") else { return false };
        let request = self.request(reqwest::Method::GET, url.as_str(), "application/xml");
        send_following(request.timeout(PING_TIMEOUT))
            .await
            .is_ok_and(|resp| resp.status().is_success())
    }

    /// Machine id and version.
    pub async fn identity(&self) -> Result<(String, String)> {
        let id = self.identity_raw().await?;
        let shown =
            |s: Option<String>| crate::redact::escape_field(s.as_deref().unwrap_or("unknown"));
        Ok((shown(id.machine), shown(id.version)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{param, playlist_xml, serve_full, serve_pages, writes, Seen};
    use super::*;

    #[tokio::test]
    async fn ping_gives_up_on_a_server_that_never_answers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (_held, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let client = PlexClient::new(&base, "faketoken-ping");

        let started = std::time::Instant::now();
        assert!(!client.ping().await);
        assert!(started.elapsed() < PING_TIMEOUT * 2, "{:?}", started.elapsed());

        let (base, _, _) = serve_full(|_| (200, "<MediaContainer/>".into())).await;
        assert!(PlexClient::new(&base, "faketoken-ping").ping().await);
    }

    #[tokio::test]
    async fn server_text_carries_no_terminal_codes() {
        let (base, _, _) = serve_full(|line| {
            let body = if line.starts_with("GET /identity") {
                "<MediaContainer machineIdentifier=\"m&#27;1\" version=\"1&#27;[31m\"/>"
            } else {
                "<MediaContainer><Directory key=\"7\" type=\"artist\" title=\"Mu&#27;sic\"/></MediaContainer>"
            };
            (200, body.into())
        })
        .await;
        let client = PlexClient::new(&base, "faketoken-codes");
        let (machine, version) = client.identity().await.unwrap();
        let title = client.music_sections().await.unwrap().remove(0).title;
        assert_eq!((machine.as_str(), version.as_str()), ("m\\u{1b}1", "1\\u{1b}[31m"));
        assert_eq!(title, "Mu\\u{1b}sic");

        let (base, _, _) = serve_full(|_| (200, "<a></b\u{1b}[2J>".into())).await;
        let error = PlexClient::new(&base, "faketoken-codes").music_sections().await.unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("[2J") && !error.contains('\u{1b}'), "{error:?}");
    }

    async fn keyed_server(can_list: bool) -> (PlexClient, Seen) {
        let (base, seen, _) = serve_full(move |line| {
            let path = line.split(' ').nth(1).unwrap();
            let listing = path.strip_prefix("/library/sections/1/all?type=10&id=");
            let keys = match listing {
                Some(_) if !can_list => return (400, String::new()),
                Some(query) => query.split('&').next().unwrap(),
                None => path.trim_start_matches("/library/metadata/"),
            };
            let tracks: String = keys
                .split(',')
                .filter(|k| {
                    !k.starts_with("gone") && !(listing.is_some() && k.starts_with("other"))
                })
                .map(|k| format!("<Track ratingKey=\"{k}\" key=\"{k}\" title=\"T{k}\"/>"))
                .collect();
            if tracks.is_empty() && listing.is_none() {
                return (404, String::new());
            }
            (200, format!("<MediaContainer>{tracks}</MediaContainer>"))
        })
        .await;
        (PlexClient::new(&base, "faketoken-keys"), seen)
    }

    async fn found(client: &PlexClient, keys: &[String]) -> Vec<String> {
        let tracks = client.tracks_by_keys("1", keys).await.unwrap();
        tracks.into_iter().map(|t| t.rating_key).collect()
    }

    #[tokio::test]
    async fn tracks_by_keys_lists_them_and_asks_only_for_the_rest() {
        let (client, seen) = keyed_server(true).await;
        let mut keys: Vec<String> = (0..=LIST_PAGE_SIZE).map(|k| k.to_string()).collect();
        assert_eq!(found(&client, &keys).await, keys);
        assert!(!seen.lock().unwrap().iter().any(|l| l.contains("/library/metadata/")));

        keys.push("other1".into());
        assert_eq!(found(&client, &keys).await, keys);
        let last = seen.lock().unwrap().last().unwrap().clone();
        assert!(last.starts_with("GET /library/metadata/other1 "), "{last}");
    }

    #[tokio::test]
    async fn tracks_by_keys_works_without_the_listing() {
        let (client, _) = keyed_server(false).await;
        let keys: Vec<String> = (0..=MULTI_KEY_BATCH).map(|k| k.to_string()).collect();
        assert_eq!(found(&client, &keys).await, keys);
    }

    #[tokio::test]
    async fn tracks_by_keys_asks_a_dead_server_once() {
        let client = PlexClient::new("http://127.0.0.1:1", "faketoken-keys");
        let error = client.tracks_by_keys("1", &["5".into()]).await.unwrap_err().to_string();
        assert!(error.contains("/library/sections/1/all"), "{error}");
    }

    #[tokio::test]
    async fn tracks_by_keys_skips_missing_tracks() {
        let (client, _) = keyed_server(true).await;
        let gone: Vec<String> = (0..MULTI_KEY_BATCH).map(|k| format!("gone{k}")).collect();
        assert!(client.tracks_by_keys("1", &gone).await.is_err());
        let some_gone = [gone, vec!["5".into(), "other1".into()]].concat();
        assert_eq!(found(&client, &some_gone).await, ["5", "other1"]);
    }

    fn dirs_xml(from: usize, to: usize, total: Option<usize>) -> String {
        let total = total.map(|t| format!(" totalSize=\"{t}\"")).unwrap_or_default();
        let items: String = (from..to)
            .map(|i| {
                format!("<Directory ratingKey=\"{i}\" key=\"/library/metadata/{i}/children\" type=\"artist\" title=\"A{i:05}\"/>")
            })
            .collect();
        format!(
            "<?xml version=\"1.0\"?><MediaContainer size=\"{}\"{total}>{items}</MediaContainer>",
            to - from
        )
    }

    fn paged(n: usize) -> impl Fn(usize, usize, &str) -> Option<String> + Send + 'static {
        move |start, size, _| {
            let s = start.min(n);
            Some(dirs_xml(s, (s + size).min(n), None))
        }
    }

    fn playlist_server(n: usize) -> impl Fn(usize, usize, &str) -> Option<String> + Send + 'static {
        move |start, size, _| {
            let s = start.min(n);
            Some(playlist_xml(s, (s + size).min(n), Some(n), |i| format!("k{i}")))
        }
    }

    #[tokio::test]
    async fn only_audio_playlists_are_listed() {
        let body = "<MediaContainer>\
            <Playlist ratingKey=\"1\" title=\"songs\" playlistType=\"audio\"/>\
            <Playlist ratingKey=\"2\" title=\"films\" playlistType=\"video\"/>\
            <Playlist ratingKey=\"3\" title=\"pics\" playlistType=\"photo\"/>\
            </MediaContainer>";
        let (base, _) = serve_pages(move |_, _, _| Some(body.to_string())).await;
        let lists = PlexClient::new(&base, "faketoken-bbbb").playlists().await.unwrap();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].title, "songs");
    }

    #[tokio::test]
    async fn multi_disc_album_ordered_by_disc() {
        let track = |k: u32, disc: u32, no: u32| {
            format!("<Track ratingKey=\"{k}\" key=\"/library/metadata/{k}\" index=\"{no}\" parentIndex=\"{disc}\"/>")
        };
        let body = format!(
            "<MediaContainer>{}{}{}{}</MediaContainer>",
            track(1, 1, 1),
            track(2, 1, 2),
            track(3, 2, 1),
            track(4, 2, 2)
        );
        let (base, _) = serve_pages(move |_, _, _| Some(body.clone())).await;
        let tracks = PlexClient::new(&base, "faketoken-bbbb").album_tracks("7").await.unwrap();
        let keys: Vec<_> = tracks.iter().map(|t| t.rating_key.as_str()).collect();
        assert_eq!(keys, ["1", "2", "3", "4"]);
    }

    #[tokio::test]
    async fn playlist_fetched_in_pages() {
        let (base, log) = serve_pages(playlist_server(5237)).await;
        let client = PlexClient::new(&base, "faketoken-bbbb");
        let tracks = client.playlist_items("9").await.unwrap();
        assert_eq!(tracks.len(), 5237);
        assert_eq!(tracks[5236].rating_key, "k5236");
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 3, "{log:?}");
        assert!(log[1]
            .contains("/playlists/9/items?X-Plex-Container-Start=2500&X-Plex-Container-Size=2500"));
    }

    #[tokio::test]
    async fn artist_tracks_paged_under_query() {
        let (base, log) = serve_pages(playlist_server(3200)).await;
        let tracks =
            PlexClient::new(&base, "faketoken-bbbb").artist_tracks("5", "77").await.unwrap();
        assert_eq!(tracks.len(), 3200);
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[1].contains("type=10&artist.id=77&X-Plex-Container-Start=2500"));
    }

    /// Only a repeated *entry* means the server ignored the offset.
    #[tokio::test]
    async fn repeated_track_playlist_not_cut_short() {
        let (base, _) = serve_pages(|start, size, _| {
            let s = start.min(5100);
            Some(playlist_xml(s, (s + size).min(5100), None, |_| "same".into()))
        })
        .await;
        let tracks = PlexClient::new(&base, "faketoken-bbbb").playlist_items("9").await.unwrap();
        assert_eq!(tracks.len(), 5100);
    }

    async fn artist_titles(base: &str) -> Result<Vec<String>> {
        let client = PlexClient::new(base, "faketoken-bbbb");
        Ok(client.artists("5").await?.into_iter().map(|a| a.title).collect())
    }

    fn expected(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("A{i:05}")).collect()
    }

    #[tokio::test]
    async fn artists_are_paged_until_a_short_page() {
        let (base, log) = serve_pages(paged(1120)).await;
        assert_eq!(artist_titles(&base).await.unwrap(), expected(1120));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 3);
        assert!(log[1].contains("type=8&X-Plex-Container-Start=500&X-Plex-Container-Size=500"));
        assert!(!log[1].contains("limit="));
    }

    #[tokio::test]
    async fn albums_keep_their_query_when_paged() {
        let (base, log) = serve_pages(paged(3)).await;
        let client = PlexClient::new(&base, "faketoken-bbbb");
        assert_eq!(client.albums("5", "77").await.unwrap().len(), 3);
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert!(
            log[0].contains("type=9&parent=77&X-Plex-Container-Start=0&X-Plex-Container-Size=500")
        );
    }

    #[tokio::test]
    async fn exact_multiple_ends_on_empty_page() {
        let (base, log) = serve_pages(paged(1000)).await;
        assert_eq!(artist_titles(&base).await.unwrap().len(), 1000);
        assert_eq!(log.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn paging_ignoring_server_asked_once() {
        let (base, log) = serve_pages(|_, _, _| Some(dirs_xml(0, 1200, None))).await;
        assert_eq!(artist_titles(&base).await.unwrap(), expected(1200));
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn repeating_server_does_not_loop() {
        let (base, log) = serve_pages(|_, _, _| Some(dirs_xml(0, 500, None))).await;
        assert_eq!(artist_titles(&base).await.unwrap(), expected(500));
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn total_size_ends_the_loop() {
        let (base, log) =
            serve_pages(|start, size, _| Some(dirs_xml(start, start + size, Some(700)))).await;
        assert_eq!(artist_titles(&base).await.unwrap().len(), 1000);
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn failing_page_fails_call_without_token() {
        let (base, _) =
            serve_pages(|start, size, _| (start == 0).then(|| dirs_xml(0, size, None))).await;
        let err = format!("{:#}", artist_titles(&base).await.unwrap_err());
        assert!(err.contains("offset 500"), "{err}");
        assert!(!err.contains("faketoken-bbbb"), "{err}");
    }

    #[tokio::test]
    async fn rate_sends_the_rating_or_minus_one_without_the_token_in_the_url() {
        let (base, seen, _) = serve_full(|_| (200, String::new())).await;
        let client = PlexClient::new(&base, "faketoken-rate");
        client.rate("42", Some(8)).await.unwrap();
        client.rate("42", None).await.unwrap();
        let w = writes(&seen);
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].starts_with("PUT /:/rate?"), "{}", w[0]);
        assert_eq!(param(&w[0], "key").as_deref(), Some("42"));
        assert_eq!(param(&w[0], "identifier").as_deref(), Some("com.plexapp.plugins.library"));
        assert_eq!(param(&w[0], "rating").as_deref(), Some("8"));
        assert_eq!(param(&w[1], "rating").as_deref(), Some("-1"));
        assert!(w.iter().all(|l| !l.contains("X-Plex-Token")), "{w:?}");
    }

    #[tokio::test]
    async fn timeline_sends_the_state_and_identity_without_the_token_in_the_url() {
        use crate::plex::report::{PlayState, Report};
        let (base, seen, full) = serve_full(|_| (200, String::new())).await;
        let client = PlexClient::new(&base, "faketoken-timeline");
        let report = Report {
            rating_key: "42".into(),
            state: PlayState::Paused,
            time_ms: 31_000,
            duration_ms: 257_000,
        };
        client.timeline("abc123", &report).await.unwrap();
        let line = seen.lock().unwrap()[0].clone();
        assert!(line.starts_with("GET /:/timeline?"), "{line}");
        assert_eq!(param(&line, "ratingKey").as_deref(), Some("42"));
        assert_eq!(param(&line, "key").as_deref(), Some("/library/metadata/42"));
        assert_eq!(param(&line, "state").as_deref(), Some("paused"));
        assert_eq!(param(&line, "time").as_deref(), Some("31000"));
        assert_eq!(param(&line, "duration").as_deref(), Some("257000"));
        assert_eq!(param(&line, "identifier").as_deref(), Some("com.plexapp.plugins.library"));
        assert!(!line.contains("X-Plex-Token"), "{line}");
        let head = full.lock().unwrap()[0].to_lowercase();
        assert!(head.contains("x-plex-client-identifier: abc123"), "{head}");
        assert!(head.contains("x-plex-device-name: shmc"), "{head}");
        assert!(head.contains("x-plex-platform: "), "{head}");
        assert!(head.contains("x-plex-token: faketoken-timeline"), "{head}");
    }

    #[tokio::test]
    async fn an_artist_of_another_library_is_listed_from_it() {
        let (base, seen, _) = serve_full(|line| {
            let path = line.split(' ').nth(1).unwrap();
            let body = match path.split(['?', '&']).collect::<Vec<_>>()[..] {
                ["/library/metadata/77"] => "<Directory key=\"a\" librarySectionID=\"4\"/>",
                ["/library/metadata/78"] => {
                    return (200, "<MediaContainer librarySectionID=\"4\"><Directory key=\"a\"/></MediaContainer>".into());
                }
                ["/library/sections/4/all", "type=9", ..] => "<Directory ratingKey=\"5\" key=\"k\"/>",
                ["/library/sections/4/all", "type=10", ..] => "<Track ratingKey=\"6\" key=\"k\"/>",
                _ => "",
            };
            (200, format!("<MediaContainer>{body}</MediaContainer>"))
        })
        .await;
        let client = PlexClient::new(&base, "faketoken-lib");
        for artist in ["77", "78"] {
            assert_eq!(client.albums("1", artist).await.unwrap().len(), 1, "{artist}");
            assert_eq!(client.artist_tracks("1", artist).await.unwrap().len(), 1, "{artist}");
        }
        seen.lock().unwrap().clear();
        assert!(client.albums("9", "79").await.unwrap().is_empty());
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn rows_without_an_id_are_left_out_of_a_whole_list() {
        let (base, _) = serve_pages(|start, size, line| {
            let rows: String = if line.contains("/library/sections ") {
                "<Directory type=\"artist\" title=\"X\"/>".into()
            } else {
                (start..(start + size).min(700))
                    .map(|i| match i {
                        3 => "<Directory type=\"artist\" title=\"X\"/>".into(),
                        _ => format!("<Directory ratingKey=\"{i}\" title=\"A{i:05}\"/>"),
                    })
                    .collect()
            };
            Some(format!("<MediaContainer>{rows}</MediaContainer>"))
        })
        .await;
        let client = PlexClient::new(&base, "faketoken-ids");
        assert!(client.music_sections().await.unwrap().is_empty());
        assert_eq!(client.artists("5").await.unwrap().len(), 699);
        assert_eq!(client.albums("5", "77").await.unwrap().len(), 699);
    }
}
