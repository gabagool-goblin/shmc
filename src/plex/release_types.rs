//! The release type of each album in a library section.

use super::client::LIST_PAGE_SIZE;
use super::http::PlexClient;
use anyhow::Result;
use std::collections::HashMap;

/// In the order the Browser lists the groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReleaseType {
    Album,
    SingleOrEp,
    Compilation,
    Live,
    Soundtrack,
    Remix,
    DjMix,
    Demo,
    Mixtape,
}

fn subformat_type(tag: &str) -> Option<ReleaseType> {
    let tag = tag.trim().to_lowercase();
    Some(match tag.as_str() {
        "compilation" => ReleaseType::Compilation,
        "live" => ReleaseType::Live,
        "soundtrack" => ReleaseType::Soundtrack,
        "remix" => ReleaseType::Remix,
        "dj mix" => ReleaseType::DjMix,
        "demo" => ReleaseType::Demo,
        t if t.starts_with("mixtape") => ReleaseType::Mixtape,
        _ => return None,
    })
}

fn is_single_or_ep(format: &str) -> bool {
    let format = format.trim();
    format.eq_ignore_ascii_case("ep") || format.eq_ignore_ascii_case("single")
}

fn classify(single_or_ep: bool, subformats: &[ReleaseType]) -> ReleaseType {
    if single_or_ep {
        return ReleaseType::SingleOrEp;
    }
    let other = subformats.iter().copied().filter(|t| *t != ReleaseType::Compilation).min();
    other.or(subformats.first().copied()).unwrap_or(ReleaseType::Album)
}

#[derive(Default)]
struct Tags {
    single_or_ep: bool,
    subformats: Vec<ReleaseType>,
}

impl PlexClient {
    /// Bulk album lists carry no Format or Subformat; only the filters do.
    /// Albums tagged only Album, or not at all, are left out of the map.
    pub async fn release_types(&self, section: &str) -> Result<HashMap<String, ReleaseType>> {
        let base = format!("/library/sections/{section}");
        let formats = self.tag_list(&format!("{base}/format?type=9")).await?;
        let subformats = self.tag_list(&format!("{base}/subformat?type=9")).await?;
        let mut tags: HashMap<String, Tags> = HashMap::new();

        let single_or_ep: Vec<&str> =
            formats.iter().filter(|(_, t)| is_single_or_ep(t)).map(|(id, _)| id.as_str()).collect();
        if !single_or_ep.is_empty() {
            let path = format!("{base}/all?type=9&format={}", single_or_ep.join(","));
            for key in self.album_keys(&path).await? {
                tags.entry(key).or_default().single_or_ep = true;
            }
        }
        for (id, kind) in subformats.iter().filter_map(|(id, t)| Some((id, subformat_type(t)?))) {
            for key in self.album_keys(&format!("{base}/all?type=9&subformat={id}")).await? {
                tags.entry(key).or_default().subformats.push(kind);
            }
        }

        Ok(tags
            .into_iter()
            .map(|(key, t)| (key, classify(t.single_or_ep, &t.subformats)))
            .collect())
    }

    /// `(filter id, tag)` for each value the server lists.
    async fn tag_list(&self, path: &str) -> Result<Vec<(String, String)>> {
        let c = self.get_xml(path).await?;
        Ok(c.directories.into_iter().filter_map(|d| Some((d.key, d.title?))).collect())
    }

    async fn album_keys(&self, path: &str) -> Result<Vec<String>> {
        self.get_all_paged(
            path,
            LIST_PAGE_SIZE,
            |c| c.directories.into_iter().map(|d| d.rating_key.unwrap_or(d.key)).collect(),
            |k: &String| k.clone(),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::serve_pages;
    use super::*;

    #[test]
    fn tags_decide_the_group() {
        let cases: [(&[&str], &[&str], ReleaseType); 7] = [
            (&["EP"], &["Live"], ReleaseType::SingleOrEp),
            (&["Album"], &["Compilation", "Remix"], ReleaseType::Remix),
            (&["Album"], &["Live", "Soundtrack"], ReleaseType::Live),
            (&["Album"], &["Compilation"], ReleaseType::Compilation),
            (&["Album"], &["Mixtape/Street"], ReleaseType::Mixtape),
            (&["Album"], &["Spoken Word"], ReleaseType::Album),
            (&["single"], &[], ReleaseType::SingleOrEp),
        ];
        for (formats, subformats, want) in cases {
            let single_or_ep = formats.iter().any(|f| is_single_or_ep(f));
            let kinds: Vec<_> = subformats.iter().filter_map(|s| subformat_type(s)).collect();
            assert_eq!(classify(single_or_ep, &kinds), want, "{formats:?} {subformats:?}");
        }
    }

    fn list(entries: &[(&str, &str)]) -> String {
        let dirs: String = entries
            .iter()
            .map(|(id, title)| format!("<Directory key=\"{id}\" title=\"{title}\"/>"))
            .collect();
        format!("<MediaContainer>{dirs}</MediaContainer>")
    }

    fn albums(keys: &[&str]) -> String {
        let dirs: String = keys
            .iter()
            .map(|k| format!("<Directory ratingKey=\"{k}\" key=\"/library/metadata/{k}/children\" type=\"album\"/>"))
            .collect();
        format!("<MediaContainer>{dirs}</MediaContainer>")
    }

    #[tokio::test]
    async fn the_map_comes_from_the_filtered_reads() {
        let (base, log) = serve_pages(|_, _, line| {
            let path = line.split(' ').nth(1).unwrap();
            let body = if path.starts_with("/library/sections/5/format?") {
                list(&[("1", "Album"), ("2", "EP"), ("3", "Single")])
            } else if path.starts_with("/library/sections/5/subformat?") {
                list(&[("10", "Live"), ("11", "Compilation"), ("12", "Interview")])
            } else if path.contains("&format=2,3&") {
                albums(&["100", "101"])
            } else if path.contains("&subformat=10&") {
                albums(&["101", "102"])
            } else if path.contains("&subformat=11&") {
                albums(&["103"])
            } else {
                return None;
            };
            Some(body)
        })
        .await;
        let client = PlexClient::new(&base, "faketoken-bbbb");

        let map = client.release_types("5").await.unwrap();

        let want = HashMap::from([
            ("100".to_string(), ReleaseType::SingleOrEp),
            ("101".to_string(), ReleaseType::SingleOrEp),
            ("102".to_string(), ReleaseType::Live),
            ("103".to_string(), ReleaseType::Compilation),
        ]);
        assert_eq!(map, want);
        let log = log.lock().unwrap();
        assert_eq!(log.iter().filter(|l| l.contains("&format=2,3&")).count(), 1);
        assert!(!log.iter().any(|l| l.contains("subformat=12")));
    }

    #[tokio::test]
    async fn a_server_without_values_is_asked_for_nothing_more() {
        let (base, log) = serve_pages(|_, _, _| Some(list(&[]))).await;
        let client = PlexClient::new(&base, "faketoken-bbbb");

        assert!(client.release_types("5").await.unwrap().is_empty());
        assert_eq!(log.lock().unwrap().len(), 2);
    }
}
