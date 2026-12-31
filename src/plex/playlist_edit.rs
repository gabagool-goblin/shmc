//! Changes to an existing playlist: add, remove, put back, rename and delete.

use super::http::{redirect_error, NoReply, NotFound, PlexClient};
use super::models::Playlist;
use super::playlist_save::{edit_refused, SAVE_CHUNK};
use anyhow::{bail, Result};
use std::collections::HashMap;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum After {
    Top,
    Item(String),
    /// Right after the track put back just before this one in the same call.
    Previous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreItem {
    pub key: String,
    pub after: After,
}

/// `added` is what the playlist grew by; `unique` is what was asked for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AddOutcome {
    pub added: usize,
    pub unique: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoveOutcome {
    pub removed: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RestoreOutcome {
    pub restored: usize,
    /// Restored tracks that stayed at the end: the anchor was gone or Plex stopped answering.
    pub left_at_end: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Done,
    Missing,
    Failed(String),
}

#[derive(Debug)]
pub enum PlaylistEdit {
    Add {
        id: String,
        name: String,
        keys: Vec<String>,
    },
    Remove {
        id: String,
        name: String,
        item_ids: Vec<String>,
    },
    /// `again`: an earlier try may have put some of the tracks back already.
    Restore {
        id: String,
        name: String,
        items: Vec<RestoreItem>,
        again: bool,
    },
    Move {
        id: String,
        name: String,
        item: String,
        after: Option<String>,
    },
    Rename {
        id: String,
        name: String,
        title: String,
    },
    Delete {
        id: String,
        name: String,
    },
}

#[derive(Debug)]
pub enum EditReply {
    Added { id: String, name: String, outcome: AddOutcome },
    Removed { id: String, name: String, outcome: RemoveOutcome },
    Restored { id: String, name: String, outcome: RestoreOutcome },
    Moved { id: String, name: String, outcome: Change },
    Renamed { id: String, name: String, title: String, outcome: Change },
    Deleted { id: String, name: String, outcome: Change },
}

impl PlaylistEdit {
    pub async fn run(self, client: &PlexClient) -> EditReply {
        match self {
            Self::Add { id, name, keys } => {
                let outcome = client.add_to_playlist(&id, &name, &keys).await;
                EditReply::Added { id, name, outcome }
            }
            Self::Remove { id, name, item_ids } => {
                let outcome = client.remove_playlist_items(&id, &item_ids).await;
                EditReply::Removed { id, name, outcome }
            }
            Self::Restore { id, name, items, again } => {
                let outcome = client.restore_playlist_items(&id, &items, again).await;
                EditReply::Restored { id, name, outcome }
            }
            Self::Move { id, name, item, after } => {
                let outcome = change(client.move_playlist_item(&id, &item, after.as_deref()).await);
                EditReply::Moved { id, name, outcome }
            }
            Self::Rename { id, name, title } => {
                let outcome = change(client.rename_playlist(&id, &name, &title).await);
                EditReply::Renamed { id, name, title, outcome }
            }
            Self::Delete { id, name } => {
                let outcome = change(client.delete_playlist(&id, &name).await);
                EditReply::Deleted { id, name, outcome }
            }
        }
    }
}

fn change(result: Result<()>) -> Change {
    match result {
        Ok(()) => Change::Done,
        Err(e) if e.is::<NotFound>() => Change::Missing,
        Err(e) => Change::Failed(format!("{e:#}")),
    }
}

fn plain_ids(ids: &[String]) -> bool {
    ids.iter().all(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
}

fn unique_keys(keys: &[String]) -> Vec<&str> {
    let mut seen = std::collections::HashSet::new();
    keys.iter().map(String::as_str).filter(|k| seen.insert(*k)).collect()
}

struct Appended {
    before: usize,
    outcome: AddOutcome,
}

impl PlexClient {
    /// A 404 is a [`NotFound`].
    async fn write_status(&self, method: reqwest::Method, url: Url) -> Result<()> {
        let resp = self.write_request(method, &url, None).await?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            bail!(edit_refused(status));
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(NotFound(crate::redact::escape_field(url.path()).to_string()).into());
        }
        if !status.is_success() {
            if let Some(msg) = redirect_error(&resp) {
                bail!(msg);
            }
            bail!("Plex returned HTTP {status}");
        }
        Ok(())
    }

    /// Plex drops a track the playlist already has without an error.
    pub async fn add_to_playlist(&self, id: &str, name: &str, keys: &[String]) -> AddOutcome {
        match self.check_name(id, name).await {
            Ok(()) => self.append_unique(id, keys, SAVE_CHUNK).await.outcome,
            Err(e) => AddOutcome { error: Some(format!("{e:#}")), ..AddOutcome::default() },
        }
    }

    /// Fails when another app has renamed the playlist since shmc read the list.
    async fn check_name(&self, id: &str, name: &str) -> Result<()> {
        let c = self.get_xml(&format!("/playlists/{id}")).await?;
        match c.playlists.into_iter().next().and_then(|p| p.into_playlist()) {
            Some(p) if p.title != name => bail!("it is now named \"{}\"", p.title),
            _ => Ok(()),
        }
    }

    async fn append_unique(&self, id: &str, keys: &[String], chunk: usize) -> Appended {
        let stop = |before: usize, outcome: AddOutcome| Appended { before, outcome };
        let fail = |reason: &str| {
            stop(0, AddOutcome { error: Some(reason.to_string()), ..AddOutcome::default() })
        };
        if keys.is_empty() {
            return fail("no tracks to add");
        }
        if !plain_ids(keys) {
            return fail("a track has an unexpected id");
        }
        let unique = unique_keys(keys);
        let machine = match self.machine_id().await {
            Ok(m) => m,
            Err(e) => return fail(&format!("{e:#}")),
        };
        let before = match self.item_total(id).await {
            Ok(Some(n)) => n,
            Ok(None) => return fail("Plex did not say how many tracks the playlist has"),
            Err(e) => return fail(&format!("{e:#}")),
        };
        let mut outcome = AddOutcome { unique: unique.len(), ..AddOutcome::default() };
        for part in unique.chunks(chunk.max(1)) {
            let uri = format!(
                "server://{machine}/com.plexapp.plugins.library/library/metadata/{}",
                part.join(",")
            );
            let error = self.append_playlist(id, &uri).await.err().map(|e| format!("{e:#}"));
            let total = match self.item_total(id).await {
                Ok(Some(n)) => Ok(n),
                Ok(None) => Err("Plex did not say how many tracks it added".to_string()),
                Err(e) => Err(format!("{e:#}")),
            };
            if let Ok(n) = total {
                outcome.added = n.saturating_sub(before);
            }
            outcome.error = error.or(total.err());
            if outcome.error.is_some() {
                break;
            }
        }
        stop(before, outcome)
    }

    /// An item Plex no longer has counts as removed.
    pub async fn remove_playlist_items(&self, id: &str, item_ids: &[String]) -> RemoveOutcome {
        let mut outcome = RemoveOutcome::default();
        if !plain_ids(item_ids) {
            outcome.error = Some("a track has an unexpected item id".into());
            return outcome;
        }
        for item in item_ids {
            let result = match self.url_for(&format!("/playlists/{id}/items/{item}")) {
                Ok(url) => match self.write_status(reqwest::Method::DELETE, url.clone()).await {
                    // Plex may have removed it before the reply was lost; asking again tells
                    Err(e) if e.is::<NoReply>() => {
                        self.write_status(reqwest::Method::DELETE, url).await
                    }
                    done => done,
                },
                Err(e) => Err(e),
            };
            match result {
                Ok(()) => outcome.removed.push(item.clone()),
                Err(e) if e.is::<NotFound>() => outcome.removed.push(item.clone()),
                Err(e) => {
                    outcome.error = Some(format!("{e:#}"));
                    break;
                }
            }
        }
        outcome
    }

    /// The items listing's total; the playlist's own `leafCount` can be stale.
    async fn item_total(&self, id: &str) -> Result<Option<usize>> {
        match self.playlist_page(id, 0, 1).await?.total {
            Some(n) => Ok(Some(n)),
            None => self.leaf_count(id).await,
        }
    }

    pub async fn restore_playlist_items(
        &self,
        id: &str,
        items: &[RestoreItem],
        again: bool,
    ) -> RestoreOutcome {
        let mut seen = std::collections::HashSet::new();
        let items: Vec<&RestoreItem> =
            items.iter().filter(|i| seen.insert(i.key.as_str())).collect();
        let keys: Vec<String> = items.iter().map(|i| i.key.clone()).collect();
        let appended = self.append_unique(id, &keys, SAVE_CHUNK).await;
        let added = appended.outcome.added;
        let mut outcome = RestoreOutcome { restored: added, left_at_end: added, error: None };
        if let Some(reason) = appended.outcome.error {
            outcome.error = Some(reason);
            return outcome;
        }
        if added == 0 && !again {
            return outcome;
        }
        // Another app may have added tracks since the count
        let size = keys.len() + SAVE_CHUNK;
        let rows = if again {
            self.playlist_items(id).await
        } else {
            self.playlist_items_page(id, appended.before, size).await
        };
        let mut ids: HashMap<String, String> = match rows {
            Ok(rows) => {
                rows.into_iter().filter_map(|t| Some((t.rating_key, t.playlist_item_id?))).collect()
            }
            Err(e) => {
                outcome.error = Some(format!("{e:#}"));
                return outcome;
            }
        };
        let back = items.iter().filter(|i| ids.contains_key(&i.key)).count();
        (outcome.restored, outcome.left_at_end) = (back, back);
        let mut placed: Option<String> = None;
        for item in items {
            // Plex skips a track the playlist already has or the library lost
            let Some(new_id) = ids.remove(&item.key) else {
                placed = None;
                continue;
            };
            let anchor = match (&item.after, &placed) {
                (After::Top, _) => None,
                (After::Item(x), _) => Some(x.clone()),
                (After::Previous, Some(p)) => Some(p.clone()),
                (After::Previous, None) => {
                    placed = Some(new_id);
                    continue;
                }
            };
            placed = Some(new_id.clone());
            match self.move_item(id, &new_id, anchor.as_deref()).await {
                Ok(()) => outcome.left_at_end = outcome.left_at_end.saturating_sub(1),
                Err(e) if e.is::<NotFound>() => {}
                Err(e) => {
                    outcome.error = Some(format!("{e:#}"));
                    break;
                }
            }
        }
        outcome
    }

    pub async fn move_playlist_item(
        &self,
        id: &str,
        item: &str,
        after: Option<&str>,
    ) -> Result<()> {
        let ids: Vec<String> = std::iter::once(item).chain(after).map(String::from).collect();
        if !plain_ids(&ids) {
            bail!("a track has an unexpected item id");
        }
        self.move_item(id, item, after).await
    }

    async fn move_item(&self, id: &str, item: &str, after: Option<&str>) -> Result<()> {
        let mut url = self.url_for(&format!("/playlists/{id}/items/{item}/move"))?;
        if let Some(after) = after {
            url.query_pairs_mut().append_pair("after", after);
        }
        self.write_status(reqwest::Method::PUT, url).await
    }

    async fn name_taken(&self, id: &str, name: &str) -> Result<Option<String>> {
        let wanted = name.to_lowercase();
        let list = self.playlists().await?;
        let other = |p: &Playlist| p.rating_key != id && p.title.to_lowercase() == wanted;
        Ok(list.into_iter().find(other).map(|p| p.title))
    }

    pub async fn rename_playlist(&self, id: &str, name: &str, title: &str) -> Result<()> {
        self.check_name(id, name).await?;
        if let Some(taken) = self.name_taken(id, title).await? {
            bail!("a playlist named \"{taken}\" already exists");
        }
        let mut url = self.url_for(&format!("/playlists/{id}"))?;
        url.query_pairs_mut().append_pair("title", title);
        self.write_status(reqwest::Method::PUT, url).await
    }

    pub async fn delete_playlist(&self, id: &str, name: &str) -> Result<()> {
        self.check_name(id, name).await?;
        let url = self.url_for(&format!("/playlists/{id}"))?;
        self.write_status(reqwest::Method::DELETE, url).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{serve_full, Seen};
    use super::*;
    use std::sync::{Arc, Mutex};

    type Rows = Arc<Mutex<Vec<(String, String)>>>;

    fn param(line: &str, name: &str) -> Option<String> {
        let path = line.split(' ').nth(1)?;
        let url = Url::parse(&format!("http://x{path}")).ok()?;
        url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
    }

    fn uri_keys(line: &str) -> Vec<String> {
        let uri = param(line, "uri").unwrap();
        uri.rsplit_once('/').unwrap().1.split(',').map(String::from).collect()
    }

    fn rows(pairs: &[(&str, &str)]) -> Rows {
        Arc::new(Mutex::new(pairs.iter().map(|(k, i)| (k.to_string(), i.to_string())).collect()))
    }

    fn keys(ks: &[&str]) -> Vec<String> {
        ks.iter().map(|k| k.to_string()).collect()
    }

    fn writes(seen: &Seen) -> Vec<String> {
        seen.lock().unwrap().iter().filter(|l| !l.starts_with("GET ")).cloned().collect()
    }

    /// `fail` gets a 500; with a leading `lost `, the change is made and the reply never sent.
    /// `other app` adds track 8 just before an add; `stale` counts two too few in `leafCount`.
    async fn server(state: &Rows, fail: &'static str) -> (String, Seen) {
        let (fail, lost) = fail.strip_prefix("lost ").map_or((fail, ""), |k| ("", k));
        let state = state.clone();
        let next_id = Mutex::new(100usize);
        let lost_once = std::sync::atomic::AtomicBool::new(false);
        let (base, seen, _) = serve_full(move |line| {
            let mut rows = state.lock().unwrap();
            let item = line.split('/').nth(4).unwrap_or("");
            let item = item.split(['?', ' ']).next().unwrap_or("").to_string();
            if line.starts_with("GET /identity") {
                (200, "<MediaContainer machineIdentifier=\"m1\"/>".into())
            } else if line.starts_with("GET /playlists ") {
                (200, "<MediaContainer><Playlist ratingKey=\"5\" key=\"/playlists/5/items\" title=\"Night Drive\"/></MediaContainer>".into())
            } else if line.starts_with("GET /playlists/77 ") {
                let n = rows.len().saturating_sub(if fail == "stale" { 2 } else { 0 });
                (200, format!("<MediaContainer><Playlist ratingKey=\"77\" title=\"Road Trip\" leafCount=\"{n}\"/></MediaContainer>"))
            } else if line.starts_with("GET /playlists/77/items") {
                let start: usize = param(line, "X-Plex-Container-Start").unwrap().parse().unwrap();
                let size: usize = param(line, "X-Plex-Container-Size").unwrap().parse().unwrap();
                let body: String = rows
                    .iter()
                    .skip(start)
                    .take(size)
                    .map(|(k, i)| format!("<Track ratingKey=\"{k}\" key=\"/library/metadata/{k}\" title=\"T{k}\" playlistItemID=\"{i}\"><Media><Part id=\"{k}\" key=\"/library/parts/{k}/f.mp3\"/></Media></Track>"))
                    .collect();
                let total = rows.len();
                (200, format!("<MediaContainer totalSize=\"{total}\">{body}</MediaContainer>"))
            } else if line.starts_with("PUT /playlists/77/items?") {
                if uri_keys(line).iter().any(|k| k == fail) {
                    return (500, String::new());
                }
                if fail == "other app" {
                    rows.push(("8".into(), "50".into()));
                }
                for k in uri_keys(line) {
                    if !rows.iter().any(|(rk, _)| *rk == k) {
                        let mut n = next_id.lock().unwrap();
                        rows.push((k, n.to_string()));
                        *n += 1;
                    }
                }
                if uri_keys(line).iter().any(|k| k == lost)
                    && !lost_once.swap(true, std::sync::atomic::Ordering::Relaxed)
                {
                    return (0, String::new());
                }
                let n = rows.len().saturating_sub(if fail == "stale" { 2 } else { 0 });
                (200, format!("<MediaContainer><Playlist ratingKey=\"77\" leafCount=\"{n}\"/></MediaContainer>"))
            } else if line.starts_with("PUT /playlists/77/items/") && line.contains("/move") {
                let Some(from) = rows.iter().position(|(_, i)| *i == item) else {
                    return (404, String::new());
                };
                let after = param(line, "after");
                let at = match &after {
                    None => 0,
                    Some(a) => match rows.iter().position(|(_, i)| i == a) {
                        Some(p) => p + 1,
                        None => return (404, String::new()),
                    },
                };
                let row = rows.remove(from);
                let at = if at > from { at - 1 } else { at };
                rows.insert(at, row);
                (200, String::new())
            } else if line.starts_with("DELETE /playlists/77/items/") {
                if item == fail {
                    return (500, String::new());
                }
                match rows.iter().position(|(_, i)| *i == item) {
                    Some(p) => {
                        rows.remove(p);
                        (if item == lost { 0 } else { 200 }, String::new())
                    }
                    None => (404, String::new()),
                }
            } else if line.starts_with("PUT /playlists/77?") || line.starts_with("DELETE /playlists/77 ") {
                (200, String::new())
            } else {
                (404, String::new())
            }
        })
        .await;
        (base, seen)
    }

    fn order(state: &Rows) -> Vec<String> {
        state.lock().unwrap().iter().map(|(k, _)| k.clone()).collect()
    }

    #[tokio::test]
    async fn add_sends_each_track_once_in_chunks_and_counts_what_plex_kept() {
        let state = rows(&[("2", "10")]);
        let (base, seen) = server(&state, "").await;
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .append_unique("77", &keys(&["1", "2", "2", "3", "4"]), 2)
            .await
            .outcome;
        assert_eq!(outcome, AddOutcome { added: 3, unique: 4, error: None });
        let w = writes(&seen);
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].starts_with("PUT /playlists/77/items?"));
        assert_eq!(uri_keys(&w[0]), ["1", "2"]);
        assert_eq!(uri_keys(&w[1]), ["3", "4"]);
        assert_eq!(order(&state), ["2", "1", "3", "4"]);
    }

    #[tokio::test]
    async fn remove_sends_one_delete_per_item_and_counts_a_missing_one() {
        let state = rows(&[("1", "10"), ("3", "12")]);
        let (base, seen) = server(&state, "").await;
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .remove_playlist_items("77", &keys(&["10", "11", "12"]))
            .await;
        assert_eq!(outcome.removed, ["10", "11", "12"]);
        assert_eq!(outcome.error, None);
        assert_eq!(
            writes(&seen)
                .iter()
                .map(|l| l.split(' ').take(2).collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>(),
            [
                "DELETE /playlists/77/items/10",
                "DELETE /playlists/77/items/11",
                "DELETE /playlists/77/items/12"
            ]
        );
        assert!(order(&state).is_empty());
    }

    #[tokio::test]
    async fn remove_stops_at_a_failure_and_reports_what_went() {
        let state = rows(&[("1", "10"), ("2", "11"), ("3", "12")]);
        let (base, seen) = server(&state, "11").await;
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .remove_playlist_items("77", &keys(&["10", "11", "12"]))
            .await;
        assert_eq!(outcome.removed, ["10"]);
        assert!(outcome.error.is_some_and(|e| e.contains("500")));
        assert_eq!(writes(&seen).len(), 2, "nothing is sent after the failure");
        assert_eq!(order(&state), ["2", "3"]);
    }

    #[tokio::test]
    async fn restore_moves_each_track_after_its_anchor_and_counts_a_missing_one() {
        let state = rows(&[("1", "10"), ("5", "14")]);
        let (base, seen) = server(&state, "").await;
        let item = |key: &str, after| RestoreItem { key: key.into(), after };
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .restore_playlist_items(
                "77",
                &[
                    item("4", After::Top),
                    item("2", After::Item("10".into())),
                    item("3", After::Previous),
                    item("9", After::Item("999".into())),
                ],
                false,
            )
            .await;
        assert_eq!(outcome, RestoreOutcome { restored: 4, left_at_end: 1, error: None });
        let moves: Vec<String> =
            writes(&seen).into_iter().filter(|l| l.contains("/move")).collect();
        let moves: Vec<(String, Option<String>)> = moves
            .iter()
            .map(|l| (l.split('/').nth(4).unwrap().to_string(), param(l, "after")))
            .collect();
        let expect = |id: &str, after: Option<&str>| (id.to_string(), after.map(String::from));
        assert_eq!(
            moves,
            [
                expect("100", None),
                expect("101", Some("10")),
                expect("102", Some("101")),
                expect("103", Some("999"))
            ]
        );
        assert_eq!(order(&state), ["4", "1", "2", "3", "5", "9"]);
    }

    #[tokio::test]
    async fn restore_counts_what_an_interrupted_append_left_at_the_end() {
        let state = rows(&[("1", "10")]);
        let (base, _) = server(&state, "1120").await;
        let items: Vec<RestoreItem> = (0..150)
            .map(|i| RestoreItem { key: format!("{}", 1000 + i), after: After::Item("10".into()) })
            .collect();
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .restore_playlist_items("77", &items, false)
            .await;
        assert_eq!((outcome.restored, outcome.left_at_end), (100, 100));
        assert!(outcome.error.is_some_and(|e| e.contains("500")));
        assert_eq!(order(&state).len(), 101);
    }

    #[tokio::test]
    async fn restore_after_a_skipped_duplicate_leaves_the_next_track_at_the_end() {
        let state = rows(&[("1", "10"), ("5", "14")]);
        let (base, _) = server(&state, "").await;
        let item = |key: &str, after| RestoreItem { key: key.into(), after };
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .restore_playlist_items(
                "77",
                &[
                    item("2", After::Item("10".into())),
                    item("5", After::Item("13".into())),
                    item("6", After::Previous),
                ],
                false,
            )
            .await;
        assert_eq!(outcome, RestoreOutcome { restored: 2, left_at_end: 1, error: None });
        assert_eq!(order(&state), ["1", "2", "5", "6"]);
    }

    #[tokio::test]
    async fn move_with_an_anchor_sends_one_put_after_it() {
        let state = rows(&[("1", "10"), ("2", "11"), ("3", "12")]);
        let (base, seen) = server(&state, "").await;
        let client = PlexClient::new(&base, "faketoken-edit");
        client.move_playlist_item("77", "10", Some("11")).await.unwrap();
        let w = writes(&seen);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].starts_with("PUT /playlists/77/items/10/move?"), "{w:?}");
        assert_eq!(param(&w[0], "after").as_deref(), Some("11"));
        assert_eq!(order(&state), ["2", "1", "3"]);
    }

    #[tokio::test]
    async fn move_without_an_anchor_goes_to_the_top() {
        let state = rows(&[("1", "10"), ("2", "11"), ("3", "12")]);
        let (base, seen) = server(&state, "").await;
        let client = PlexClient::new(&base, "faketoken-edit");
        client.move_playlist_item("77", "12", None).await.unwrap();
        let w = writes(&seen);
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(param(&w[0], "after"), None);
        assert_eq!(order(&state), ["3", "1", "2"]);
    }

    #[tokio::test]
    async fn move_of_an_item_plex_no_longer_has_is_missing() {
        let state = rows(&[("1", "10")]);
        let (base, _) = server(&state, "").await;
        let edit = PlaylistEdit::Move {
            id: "77".into(),
            name: "Road Trip".into(),
            item: "99".into(),
            after: None,
        };
        let reply = edit.run(&PlexClient::new(&base, "faketoken-edit")).await;
        assert!(matches!(reply, EditReply::Moved { outcome: Change::Missing, .. }), "{reply:?}");
    }

    #[tokio::test]
    async fn rename_and_delete_address_the_playlist() {
        let state = rows(&[]);
        let (base, seen) = server(&state, "").await;
        let client = PlexClient::new(&base, "faketoken-edit");
        client.rename_playlist("77", "Road Trip", "Road & trip").await.unwrap();
        client.delete_playlist("77", "Road Trip").await.unwrap();
        let w = writes(&seen);
        assert!(w[0].starts_with("PUT /playlists/77?"), "{w:?}");
        assert_eq!(param(&w[0], "title").as_deref(), Some("Road & trip"));
        assert!(w[1].starts_with("DELETE /playlists/77 "), "{w:?}");
        let gone = client.rename_playlist("88", "Gone", "x").await.unwrap_err();
        assert!(gone.is::<NotFound>());
    }

    #[tokio::test]
    async fn an_add_whose_reply_is_lost_counts_what_plex_added() {
        let state = rows(&[("1", "10")]);
        let (base, _) = server(&state, "lost 3").await;
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .append_unique("77", &keys(&["2", "3", "4"]), 2)
            .await
            .outcome;
        assert_eq!(outcome, AddOutcome { added: 3, unique: 3, error: None });
        assert_eq!(order(&state), ["1", "2", "3", "4"]);
    }

    #[tokio::test]
    async fn a_removal_whose_reply_is_lost_counts_as_removed() {
        let state = rows(&[("1", "10"), ("2", "11")]);
        let (base, _) = server(&state, "lost 10").await;
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .remove_playlist_items("77", &keys(&["10", "11"]))
            .await;
        assert_eq!((outcome.removed, outcome.error), (keys(&["10", "11"]), None));
    }

    #[tokio::test]
    async fn add_to_a_playlist_renamed_since_sends_nothing() {
        let state = rows(&[]);
        let (base, seen) = server(&state, "").await;
        let client = PlexClient::new(&base, "faketoken-edit");
        let outcome = client.add_to_playlist("77", "Summer", &keys(&["1"])).await;
        assert!(outcome.error.is_some_and(|e| e.contains("Road Trip")));
        assert!(writes(&seen).is_empty());
        assert_eq!(client.add_to_playlist("77", "Road Trip", &keys(&["1"])).await.added, 1);
    }

    #[tokio::test]
    async fn rename_to_a_name_taken_on_the_server_sends_nothing() {
        let state = rows(&[]);
        let (base, seen) = server(&state, "").await;
        let edit = PlaylistEdit::Rename {
            id: "77".into(),
            name: "Road Trip".into(),
            title: "night drive".into(),
        };
        let reply = edit.run(&PlexClient::new(&base, "faketoken-edit")).await;
        assert!(
            matches!(reply, EditReply::Renamed { outcome: Change::Failed(_), .. }),
            "{reply:?}"
        );
        assert!(writes(&seen).is_empty());
    }

    #[tokio::test]
    async fn rename_and_delete_of_a_playlist_renamed_since_send_nothing() {
        let state = rows(&[]);
        let (base, seen) = server(&state, "").await;
        let client = PlexClient::new(&base, "faketoken-edit");
        let (id, name) = (|| "77".to_string(), || "Summer".to_string());
        let rename = PlaylistEdit::Rename { id: id(), name: name(), title: "Autumn".into() };
        for edit in [rename, PlaylistEdit::Delete { id: id(), name: name() }] {
            let reply = edit.run(&client).await;
            let (EditReply::Renamed { outcome, .. } | EditReply::Deleted { outcome, .. }) = &reply
            else {
                panic!("{reply:?}")
            };
            assert!(matches!(outcome, Change::Failed(e) if e.contains("Road Trip")), "{reply:?}");
        }
        assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    }

    #[tokio::test]
    async fn a_second_restore_also_places_what_the_first_left_at_the_end() {
        let state = rows(&[("1", "10"), ("5", "14"), ("2", "20")]);
        let (base, _) = server(&state, "").await;
        let items = [
            RestoreItem { key: "2".into(), after: After::Item("10".into()) },
            RestoreItem { key: "3".into(), after: After::Previous },
        ];
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .restore_playlist_items("77", &items, true)
            .await;
        assert_eq!(outcome, RestoreOutcome { restored: 2, left_at_end: 0, error: None });
        assert_eq!(order(&state), ["1", "2", "3", "5"]);
    }

    #[tokio::test]
    async fn restore_places_its_tracks_when_another_app_adds_one() {
        let state = rows(&[("1", "10"), ("5", "14")]);
        let (base, _) = server(&state, "other app").await;
        let items = [RestoreItem { key: "2".into(), after: After::Item("10".into()) }];
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .restore_playlist_items("77", &items, false)
            .await;
        assert_eq!(outcome, RestoreOutcome { restored: 1, left_at_end: 0, error: None });
        assert_eq!(order(&state), ["1", "2", "5", "8"]);
    }

    #[tokio::test]
    async fn restore_places_its_tracks_when_leaf_count_is_stale() {
        let state = rows(&[("1", "10"), ("5", "14"), ("6", "15")]);
        let (base, _) = server(&state, "stale").await;
        let items = [RestoreItem { key: "2".into(), after: After::Item("10".into()) }];
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .restore_playlist_items("77", &items, false)
            .await;
        assert_eq!(outcome, RestoreOutcome { restored: 1, left_at_end: 0, error: None });
        assert_eq!(order(&state), ["1", "2", "5", "6"]);
    }

    #[tokio::test]
    async fn an_add_whose_reply_is_lost_counts_past_a_duplicate() {
        let state = rows(&[("3", "10")]);
        let (base, _) = server(&state, "lost 2").await;
        let outcome = PlexClient::new(&base, "faketoken-edit")
            .append_unique("77", &keys(&["2", "3", "4"]), 5)
            .await
            .outcome;
        assert_eq!(outcome, AddOutcome { added: 2, unique: 3, error: None });
    }
}
