use super::http::{parse_xml, read_capped, redirect_error, NoReply, PlexClient, MAX_XML_BYTES};
use super::models::MediaContainer;
use anyhow::{bail, Context, Result};
use url::Url;

/// Tracks per create/append request; the `uri` has to stay a sane length.
pub(super) const SAVE_CHUNK: usize = 100;

/// How long Plex gets to finish a create whose reply was lost.
const CREATE_RECHECK: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved {
        name: String,
        count: usize,
        repeats_skipped: usize,
    },
    /// The playlist exists but holds only `saved` of `total` tracks.
    Partial {
        name: String,
        saved: usize,
        total: usize,
        reason: String,
    },
    NameTaken {
        name: String,
    },
    /// Nothing was created.
    Failed {
        reason: String,
    },
}

pub(super) fn playlist_reply(c: MediaContainer) -> Result<(String, Option<usize>)> {
    let p = c.playlists.into_iter().next().context("Plex's reply has no playlist")?;
    let id = p.rating_key.context("Plex's playlist has no id")?;
    Ok((id, p.leaf_count.map(|n| n as usize)))
}

pub(super) fn edit_refused(status: reqwest::StatusCode) -> String {
    format!("Plex refused the playlist change (HTTP {status}); this account may not be allowed to edit playlists")
}

fn stopped(
    name: &str,
    id: Option<String>,
    saved: usize,
    total: usize,
    reason: String,
) -> SaveOutcome {
    match id {
        None => SaveOutcome::Failed { reason },
        Some(_) => SaveOutcome::Partial { name: name.to_string(), saved, total, reason },
    }
}

impl PlexClient {
    /// Never retried here: a second POST could create a second playlist.
    async fn write_xml(&self, method: reqwest::Method, url: Url) -> Result<MediaContainer> {
        let resp = self.write_request(method.clone(), &url, None).await?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            if method == reqwest::Method::POST {
                bail!("Plex refused to create the playlist (HTTP {status}); this account may not be allowed to create playlists");
            }
            bail!(edit_refused(status));
        }
        if !status.is_success() {
            if let Some(msg) = redirect_error(&resp) {
                bail!(msg);
            }
            bail!("Plex returned HTTP {status}");
        }
        let bytes =
            read_capped(resp, MAX_XML_BYTES, url.as_str()).await.map_err(|e| match e
                .downcast::<reqwest::Error>()
            {
                Ok(e) => NoReply::new(e).into(),
                Err(e) => e,
            })?;
        parse_xml(&bytes).context("parsing Plex's reply")
    }

    /// Never touches an existing playlist and never deletes, even when a later request fails.
    pub async fn save_playlist(&self, name: &str, keys: &[String]) -> SaveOutcome {
        self.save_playlist_chunked(name, keys, SAVE_CHUNK).await
    }

    async fn save_playlist_chunked(
        &self,
        name: &str,
        keys: &[String],
        chunk: usize,
    ) -> SaveOutcome {
        let failed = |reason: String| SaveOutcome::Failed { reason };
        if keys.is_empty() {
            return failed("the queue is empty".into());
        }
        // Joined into one query value, so only plain ids may pass.
        if keys.iter().any(|k| k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit())) {
            return failed("a track has an unexpected id".into());
        }
        let machine = match self.machine_id().await {
            Ok(m) => m,
            Err(e) => return failed(format!("{e:#}")),
        };
        let wanted = name.to_lowercase();
        match self.playlists().await {
            Ok(list) => {
                if let Some(p) = list.iter().find(|p| p.title.to_lowercase() == wanted) {
                    return SaveOutcome::NameTaken { name: p.title.clone() };
                }
            }
            Err(e) => return failed(format!("{e:#}")),
        }

        let mut seen = std::collections::HashSet::new();
        let unique: Vec<&str> =
            keys.iter().map(String::as_str).filter(|k| seen.insert(*k)).collect();
        let repeats_skipped = keys.len() - unique.len();
        let total = unique.len();

        let mut id: Option<String> = None;
        let mut confirmed = 0;
        let mut recovered = false;
        for part in unique.chunks(chunk.max(1)) {
            let uri = format!(
                "server://{machine}/com.plexapp.plugins.library/library/metadata/{}",
                part.join(",")
            );
            let result = match &id {
                None => self.create_playlist(name, &uri).await,
                Some(id) => self.append_playlist(id, &uri).await,
            };
            let (pid, leaves) = match result {
                Ok(r) => r,
                Err(e) if id.is_some() => {
                    return stopped(name, id, confirmed, total, format!("{e:#}"));
                }
                Err(e) => {
                    let lost = e.is::<NoReply>();
                    let mut found = self.created_anyway(name).await;
                    if lost && matches!(found, Ok(None)) {
                        tokio::time::sleep(CREATE_RECHECK).await;
                        found = self.created_anyway(name).await;
                    }
                    recovered = true;
                    match found {
                        Ok(Some(found)) => found,
                        Ok(None) if !lost => return failed(format!("{e:#}")),
                        _ => {
                            return failed(format!("{e:#}; check Plex, it may have been created"));
                        }
                    }
                }
            };
            let leaves = match leaves {
                Some(n) => Some(n),
                None => self.leaf_count(&pid).await.ok().flatten(),
            };
            id = Some(pid);
            match leaves {
                Some(n) => confirmed = n.min(total),
                None => {
                    let reason = "Plex did not say how many tracks it added".into();
                    return stopped(name, id, confirmed, total, reason);
                }
            }
        }
        if let Some(id) = id.as_ref().filter(|_| recovered && confirmed < total) {
            tokio::time::sleep(CREATE_RECHECK).await;
            if let Ok(Some(n)) = self.leaf_count(id).await {
                confirmed = n.min(total);
            }
        }
        // Plex drops a track removed from the library without an error.
        if confirmed < total {
            let reason = if recovered {
                "Plex may still be adding the rest".to_string()
            } else {
                format!("Plex refused {} (removed from the library?)", total - confirmed)
            };
            return stopped(name, id, confirmed, total, reason);
        }
        SaveOutcome::Saved { name: name.to_string(), count: total, repeats_skipped }
    }

    /// Plex can create a playlist although its reply never arrives.
    async fn created_anyway(&self, name: &str) -> Result<Option<(String, Option<usize>)>> {
        let found = self.playlists().await?.into_iter().find(|p| p.title == name);
        Ok(found.map(|p| (p.rating_key, p.item_count.map(|n| n as usize))))
    }

    async fn create_playlist(&self, name: &str, uri: &str) -> Result<(String, Option<usize>)> {
        let mut url = self.url_for("/playlists")?;
        url.query_pairs_mut()
            .append_pair("type", "audio")
            .append_pair("title", name)
            .append_pair("smart", "0")
            .append_pair("uri", uri);
        playlist_reply(self.write_xml(reqwest::Method::POST, url).await?)
    }

    pub(super) async fn append_playlist(
        &self,
        id: &str,
        uri: &str,
    ) -> Result<(String, Option<usize>)> {
        let mut url = self.url_for(&format!("/playlists/{id}/items"))?;
        url.query_pairs_mut().append_pair("uri", uri);
        let reply = match self.write_xml(reqwest::Method::PUT, url.clone()).await {
            // Plex skips tracks it already has, so asking again is safe
            Err(e) if e.is::<NoReply>() => self.write_xml(reqwest::Method::PUT, url).await?,
            reply => reply?,
        };
        playlist_reply(reply)
    }

    pub(super) async fn leaf_count(&self, id: &str) -> Result<Option<usize>> {
        let c = self.get_xml(&format!("/playlists/{id}")).await?;
        Ok(c.playlists.first().and_then(|p| p.leaf_count).map(|n| n as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{param, serve_full, serve_redirecting, writes, Seen};
    use super::*;
    use std::sync::Mutex;

    async fn serve(reply: impl Fn(&str) -> (u16, String) + Send + 'static) -> (String, Seen) {
        let (base, seen, _) = serve_full(reply).await;
        (base, seen)
    }

    fn uri_keys(line: &str) -> Vec<String> {
        let uri = param(line, "uri").unwrap();
        let (head, keys) = uri.rsplit_once('/').unwrap();
        assert_eq!(head, "server://m1/com.plexapp.plugins.library/library/metadata");
        keys.split(',').map(String::from).collect()
    }

    fn playlist(leaves: usize) -> String {
        format!(
            "<MediaContainer><Playlist ratingKey=\"77\" title=\"t\" playlistType=\"audio\" leafCount=\"{leaves}\"/></MediaContainer>"
        )
    }

    async fn server(existing: &str, fail_append: u16) -> (String, Seen) {
        let existing = existing.to_string();
        let leaves = Mutex::new(0usize);
        serve(move |line| {
            // key 404 is a track removed from the library
            let n = || uri_keys(line).iter().filter(|k| *k != "404").count();
            if line.starts_with("GET /identity") {
                (200, "<MediaContainer machineIdentifier=\"m1\"/>".into())
            } else if line.starts_with("GET /playlists") {
                (200, format!("<MediaContainer>{existing}</MediaContainer>"))
            } else if line.starts_with("POST /playlists") {
                *leaves.lock().unwrap() = n();
                (200, playlist(n()))
            } else if line.starts_with("PUT /playlists/77/items") && fail_append != 200 {
                (fail_append, String::new())
            } else if line.starts_with("PUT /playlists/77/items") {
                let mut l = leaves.lock().unwrap();
                *l += n();
                (200, playlist(*l))
            } else {
                (404, String::new())
            }
        })
        .await
    }

    fn keys(ks: &[&str]) -> Vec<String> {
        ks.iter().map(|k| k.to_string()).collect()
    }

    #[tokio::test]
    async fn long_queue_created_then_appended_in_order() {
        let (base, seen) = server("", 200).await;
        let name = "Road & trip #1 ö";
        let outcome = PlexClient::new(&base, "faketoken-save")
            .save_playlist_chunked(name, &keys(&["1", "2", "2", "3", "4", "1", "5"]), 2)
            .await;
        assert_eq!(outcome, SaveOutcome::Saved { name: name.into(), count: 5, repeats_skipped: 2 });
        let w = writes(&seen);
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w[0].starts_with("POST /playlists?"));
        assert_eq!(param(&w[0], "title").as_deref(), Some(name));
        assert_eq!(param(&w[0], "type").as_deref(), Some("audio"));
        assert_eq!(uri_keys(&w[0]), ["1", "2"]);
        assert!(w[1].starts_with("PUT /playlists/77/items?"));
        assert_eq!(uri_keys(&w[1]), ["3", "4"]);
        assert_eq!(uri_keys(&w[2]), ["5"]);
    }

    #[tokio::test]
    async fn failed_append_leaves_partial_playlist() {
        let (base, seen) = server("", 500).await;
        let outcome = PlexClient::new(&base, "faketoken-save")
            .save_playlist_chunked("Mix", &keys(&["1", "2", "3", "4", "5"]), 2)
            .await;
        let SaveOutcome::Partial { saved, total, .. } = outcome else { panic!("{outcome:?}") };
        assert_eq!((saved, total), (2, 5));
        let w = writes(&seen);
        assert_eq!(w.len(), 2, "one create and one failed append, no retry or delete: {w:?}");
        assert!(w.iter().all(|l| l.starts_with("POST ") || l.starts_with("PUT ")));
    }

    #[tokio::test]
    async fn a_save_goes_on_after_a_create_whose_reply_is_lost() {
        let made = std::sync::atomic::AtomicBool::new(false);
        let (base, seen) = serve(move |line| {
            if line.starts_with("GET /identity") {
                return (200, "<MediaContainer machineIdentifier=\"m1\"/>".into());
            }
            if line.starts_with("POST ") {
                made.store(true, std::sync::atomic::Ordering::Relaxed);
                return (0, String::new());
            }
            if line.starts_with("PUT ") {
                let n = "<Playlist ratingKey=\"77\" leafCount=\"3\"/>";
                return (200, format!("<MediaContainer>{n}</MediaContainer>"));
            }
            let list = "<Playlist ratingKey=\"77\" key=\"/playlists/77/items\" title=\"Mix\" leafCount=\"2\"/>";
            let list = if made.load(std::sync::atomic::Ordering::Relaxed) { list } else { "" };
            (200, format!("<MediaContainer>{list}</MediaContainer>"))
        })
        .await;
        let outcome = PlexClient::new(&base, "faketoken-save")
            .save_playlist_chunked("Mix", &keys(&["1", "2", "3"]), 2)
            .await;
        let saved = SaveOutcome::Saved { name: "Mix".into(), count: 3, repeats_skipped: 0 };
        assert_eq!(outcome, saved);
        assert_eq!(writes(&seen).len(), 2);
    }

    /// Never answers the create; the playlist is listed from the `listed_at`th list on.
    async fn slow_create(listed_at: usize) -> SaveOutcome {
        let lists = std::sync::atomic::AtomicUsize::new(0);
        let (base, _) = serve(move |line| {
            if line.starts_with("GET /identity") {
                return (200, "<MediaContainer machineIdentifier=\"m1\"/>".into());
            }
            if line.starts_with("POST ") {
                return (0, String::new());
            }
            let n = lists.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let list = "<Playlist ratingKey=\"77\" key=\"/playlists/77/items\" title=\"Mix\" leafCount=\"2\"/>";
            let list = if n >= listed_at { list } else { "" };
            (200, format!("<MediaContainer>{list}</MediaContainer>"))
        })
        .await;
        PlexClient::new(&base, "faketoken-save").save_playlist("Mix", &keys(&["1", "2"])).await
    }

    #[tokio::test]
    async fn a_save_finds_a_playlist_created_after_the_reply_was_lost() {
        let (late, never) = tokio::join!(slow_create(3), slow_create(usize::MAX));
        let saved = SaveOutcome::Saved { name: "Mix".into(), count: 2, repeats_skipped: 0 };
        assert_eq!(late, saved);
        let SaveOutcome::Failed { reason } = never else { panic!("{never:?}") };
        assert!(reason.contains("may have been created"), "{reason}");
    }

    /// Lists the playlist with one track of two after a lost reply; asked again, it has `later`.
    async fn slow_tracks(later: usize) -> SaveOutcome {
        let made = std::sync::atomic::AtomicBool::new(false);
        let (base, _) = serve(move |line| {
            let made = |set| made.fetch_or(set, std::sync::atomic::Ordering::Relaxed);
            let n = match line.split(' ').nth(1).unwrap_or("") {
                "/identity" => {
                    return (200, "<MediaContainer machineIdentifier=\"m1\"/>".into());
                }
                "/playlists/77" => later,
                _ if line.starts_with("POST ") => {
                    made(true);
                    return (0, String::new());
                }
                _ if made(false) => 1,
                _ => return (200, "<MediaContainer/>".into()),
            };
            let list = format!("<Playlist ratingKey=\"77\" key=\"/playlists/77/items\" title=\"Mix\" leafCount=\"{n}\"/>");
            (200, format!("<MediaContainer>{list}</MediaContainer>"))
        })
        .await;
        PlexClient::new(&base, "faketoken-save").save_playlist("Mix", &keys(&["1", "2"])).await
    }

    #[tokio::test]
    async fn a_save_waits_for_tracks_plex_is_still_adding() {
        let (done, slow) = tokio::join!(slow_tracks(2), slow_tracks(1));
        let saved = SaveOutcome::Saved { name: "Mix".into(), count: 2, repeats_skipped: 0 };
        assert_eq!(done, saved);
        let SaveOutcome::Partial { saved: 1, reason, .. } = slow else { panic!("{slow:?}") };
        assert!(!reason.contains("refused"), "{reason}");
    }

    #[tokio::test]
    async fn dropped_track_does_not_stop_later_chunks() {
        let (base, seen) = server("", 200).await;
        let outcome = PlexClient::new(&base, "faketoken-save")
            .save_playlist_chunked("Mix", &keys(&["1", "404", "3", "4", "5"]), 2)
            .await;
        let SaveOutcome::Partial { saved, total, .. } = outcome else { panic!("{outcome:?}") };
        assert_eq!((saved, total), (4, 5));
        assert_eq!(writes(&seen).len(), 3, "every chunk is still sent");
    }

    #[tokio::test]
    async fn a_redirected_create_is_sent_again_as_a_create() {
        let leaves = Mutex::new(0);
        let (base, seen, _) = serve_redirecting(move |line| {
            let mut leaves = leaves.lock().unwrap();
            if line.starts_with("GET /proxied/identity") {
                (200, "<MediaContainer machineIdentifier=\"m1\"/>".into())
            } else if line.starts_with("GET /proxied/playlists") {
                let other = "<Playlist ratingKey=\"5\" title=\"Other\" playlistType=\"audio\" leafCount=\"300\"/>";
                (200, format!("<MediaContainer>{other}</MediaContainer>"))
            } else {
                *leaves += uri_keys(line).len();
                (200, playlist(*leaves))
            }
        })
        .await;
        let outcome = PlexClient::new(&base, "faketoken-save")
            .save_playlist_chunked("Mix", &keys(&["1", "2", "3"]), 2)
            .await;
        assert_eq!(
            outcome,
            SaveOutcome::Saved { name: "Mix".into(), count: 3, repeats_skipped: 0 }
        );
        let sent: Vec<String> = writes(&seen)
            .iter()
            .filter(|l| l.contains(" /proxied/"))
            .map(|l| l.split('?').next().unwrap().to_string())
            .collect();
        assert_eq!(sent, ["POST /proxied/playlists", "PUT /proxied/playlists/77/items"]);
    }

    #[tokio::test]
    async fn existing_name_in_any_case_writes_nothing() {
        let existing =
            "<Playlist ratingKey=\"5\" title=\"Mix\" playlistType=\"audio\" leafCount=\"3\"/>";
        let (base, seen) = server(existing, 200).await;
        let outcome =
            PlexClient::new(&base, "faketoken-save").save_playlist("mIX", &keys(&["1"])).await;
        assert_eq!(outcome, SaveOutcome::NameTaken { name: "Mix".into() });
        assert!(writes(&seen).is_empty());
    }

    #[tokio::test]
    async fn refused_create_fails_without_token() {
        let (base, seen) = serve(|line| {
            if line.starts_with("GET /identity") {
                (200, "<MediaContainer machineIdentifier=\"m1\"/>".into())
            } else if line.starts_with("GET ") {
                (200, "<MediaContainer/>".into())
            } else {
                (403, String::new())
            }
        })
        .await;
        let token = "faketoken-save";
        let outcome = PlexClient::new(&base, token).save_playlist("Mix", &keys(&["1"])).await;
        let SaveOutcome::Failed { reason } = outcome else { panic!("{outcome:?}") };
        assert!(reason.contains("403"), "{reason}");
        assert!(!reason.contains("token"), "{reason}");
        assert!(!reason.contains(token));
        assert_eq!(writes(&seen).len(), 1);
    }

    #[tokio::test]
    async fn an_append_whose_reply_is_cut_short_is_sent_again() {
        let puts = std::sync::atomic::AtomicUsize::new(0);
        let (base, seen) = serve(move |line| {
            if line.starts_with("GET /identity") {
                (200, "<MediaContainer machineIdentifier=\"m1\"/>".into())
            } else if line.starts_with("GET ") {
                (200, "<MediaContainer/>".into())
            } else if line.starts_with("POST ") {
                (200, playlist(2))
            } else {
                let first = puts.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
                (if first { 1 } else { 200 }, playlist(3))
            }
        })
        .await;
        let outcome = PlexClient::new(&base, "faketoken-save")
            .save_playlist_chunked("Mix", &keys(&["1", "2", "3"]), 2)
            .await;
        let saved = SaveOutcome::Saved { name: "Mix".into(), count: 3, repeats_skipped: 0 };
        assert_eq!(outcome, saved);
        assert_eq!(writes(&seen).len(), 3);
    }
}
