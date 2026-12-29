use super::adventure::{self, Stop};
use super::discover::{self, DiscoverCmd};
use super::playlist_edit::AddKind;
use super::radio::{self, RadioEnv, RadioSeed};
use super::release_types;
use super::similar::{SimilarKind, SimilarOutcome};
use crate::plex::playlist_edit::PlaylistEdit;
use crate::plex::sonic::Features;
use crate::plex::{PlexClient, Track};
use crate::ui::playlist_load::PlaylistRequest;
use crate::ui::queue_seq::{QueueOutcome, QueueReplyGuard};
use image::DynamicImage;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug)]
pub enum PlexCmd {
    LoadArtists,
    LoadReleaseTypes,
    LoadAlbums(String),
    LoadTracks(String),
    Search(String),
    /// Replies once with `Msg::PlaylistsLoaded`, never `Msg::Error`.
    LoadPlaylists {
        epoch: u64,
    },
    /// Creates a new playlist; never edits or deletes one.
    SavePlaylist {
        name: String,
        keys: Vec<String>,
    },
    /// Replies once with `Msg::PlaylistEdited`.
    EditPlaylist(PlaylistEdit),
    /// Replies once with `Msg::AddTracksResolved`, never `Msg::Error`.
    ResolveAddTracks {
        epoch: u64,
        key: String,
        kind: AddKind,
        /// Overrides the configured section; search spans every library.
        section: Option<String>,
    },
    LoadPlaylistPreview {
        key: String,
        size: usize,
    },
    ResolvePlaylist {
        seq: u64,
        key: String,
        confirm: Confirm,
        action: QueueAction,
        /// An `entry_key`: start from that entry.
        start: Option<String>,
        stream: bool,
        /// The total to show when the server gives none.
        expected: usize,
        cancel: Arc<AtomicBool>,
    },
    ResolveTrack {
        seq: u64,
        key: String,
        confirm: Confirm,
        action: QueueAction,
        rest_of_album: bool,
    },
    ResolveAlbum {
        seq: u64,
        key: String,
        confirm: Confirm,
        action: QueueAction,
    },
    ResolveArtistTracks {
        seq: u64,
        key: String,
        confirm: Confirm,
        action: QueueAction,
    },
    ResolveArtist(String),
    LoadAlbumDetail {
        key: String,
        label: String,
    },
    /// Replies once with `Msg::SimilarLoaded`, never `Msg::Error`.
    LoadSimilar {
        key: String,
        kind: SimilarKind,
        /// Tracks only: the album artist whose own tracks are left out.
        exclude: Option<String>,
        label: String,
    },
    /// Replies once with `Msg::AdventureBuilt`, never `Msg::Error`.
    BuildAdventure {
        key: String,
        stops: Vec<Stop>,
    },
    /// Replies once with `Msg::RadioLoaded`, never `Msg::Error`.
    StartRadio {
        key: String,
        seed: RadioSeed,
        /// Shown when Plex names no station.
        label: String,
    },
    /// Replies once with a `QueueReply`.
    RadioMore {
        seq: u64,
        queue: crate::plex::radio::RadioQueue,
        skip: std::collections::HashSet<String>,
    },
    Discover(DiscoverCmd),
    LoadThumb {
        path: String,
    },
    /// Sample rate and bit depth come only from the full metadata.
    LoadTrackInfo(String),
    /// Replies once with `Msg::ConnectionChecked`.
    CheckConnection {
        epoch: u64,
        delay: std::time::Duration,
    },
    /// Replies once with a `QueueReply`.
    RestoreQueue {
        seq: u64,
        saved: super::saved_queue::SavedQueue,
    },
    /// `None` clears the rating.
    Rate {
        key: String,
        rating: Option<u8>,
        title: String,
    },
}

pub struct PlexHandle {
    pub tx: UnboundedSender<PlexCmd>,
}

pub fn spawn_plex_worker(
    client: PlexClient,
    section: String,
    tx: UnboundedSender<Msg>,
    art_cache_mb: u64,
    art_max_size_px: [u32; 2],
    client_id: Option<String>,
) -> UnboundedSender<PlexCmd> {
    let (ctx, mut crx) = tokio::sync::mpsc::unbounded_channel::<PlexCmd>();
    let features: Arc<Mutex<Option<Features>>> = Arc::default();
    let radio_env = RadioEnv::new(client_id);
    tokio::spawn(async move {
        while let Some(cmd) = crx.recv().await {
            let client = client.clone();
            let tx = tx.clone();
            let section = section.clone();
            let features = features.clone();
            let radio_env = radio_env.clone();
            tokio::spawn(async move {
                match cmd {
                    PlexCmd::LoadArtists => match client.artists(&section).await {
                        Ok(a) => {
                            let _ = tx.send(Msg::ArtistsLoaded(a));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Error(format!("loading artists: {e:#}")));
                        }
                    },
                    PlexCmd::LoadReleaseTypes => {
                        release_types::load_release_types(&client, &section, &tx).await;
                    }
                    PlexCmd::LoadAlbums(key) => match client.albums(&section, &key).await {
                        Ok(albums) => {
                            let _ = tx.send(Msg::AlbumsLoaded { artist_key: key, albums });
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::LoadFailed {
                                key,
                                error: format!("loading albums: {e:#}"),
                            });
                        }
                    },
                    PlexCmd::LoadTracks(key) => match client.album_tracks(&key).await {
                        Ok(tracks) => {
                            let _ = tx.send(Msg::TracksLoaded { album_key: key, tracks });
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::LoadFailed {
                                key,
                                error: format!("loading tracks: {e:#}"),
                            });
                        }
                    },
                    PlexCmd::Search(q) => match client.search(&q).await {
                        Ok(hits) => {
                            let _ = tx.send(Msg::SearchResults { query: q, hits });
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Error(format!("searching: {e:#}")));
                        }
                    },
                    PlexCmd::LoadPlaylists { epoch } => {
                        let result = client
                            .playlists()
                            .await
                            .map_err(|e| format!("loading playlists: {e:#}"));
                        let _ = tx.send(Msg::PlaylistsLoaded { epoch, result });
                    }
                    PlexCmd::SavePlaylist { name, keys } => {
                        let outcome = client.save_playlist(&name, &keys).await;
                        let _ = tx.send(Msg::PlaylistSaved(outcome));
                    }
                    PlexCmd::EditPlaylist(edit) => {
                        let _ = tx.send(Msg::PlaylistEdited(edit.run(&client).await));
                    }
                    PlexCmd::ResolveAddTracks { epoch, key, kind, section: own } => {
                        let section = own.as_deref().unwrap_or(&section);
                        resolve_add_tracks(&client, section, &tx, epoch, &key, kind).await;
                    }
                    PlexCmd::LoadPlaylistPreview { key, size } => {
                        match client.playlist_items_page(&key, 0, size).await {
                            Ok(tracks) => {
                                let _ =
                                    tx.send(Msg::PlaylistItemsLoaded { rating_key: key, tracks });
                            }
                            Err(e) => {
                                tracing::warn!("playlist preview: {e:#}");
                                let _ = tx.send(Msg::PreviewFailed { key });
                            }
                        }
                    }
                    PlexCmd::ResolvePlaylist {
                        seq,
                        key,
                        confirm,
                        action,
                        start,
                        stream,
                        expected,
                        cancel,
                    } => {
                        crate::ui::playlist_load::run(
                            client,
                            tx,
                            PlaylistRequest {
                                seq,
                                key,
                                confirm,
                                action,
                                start,
                                stream,
                                expected,
                                cancel,
                            },
                        )
                        .await;
                    }
                    PlexCmd::ResolveTrack { seq, key, confirm, action, rest_of_album } => {
                        let reply = QueueReplyGuard::new(tx, seq);
                        match track_and_rest(&client, &key, rest_of_album).await {
                            Ok(tracks) => {
                                reply.send(QueueOutcome::Tracks { tracks, confirm, action });
                            }
                            Err(e) => reply.send(QueueOutcome::Failed(format!("{e:#}"))),
                        }
                    }
                    PlexCmd::ResolveArtistTracks { seq, key, confirm, action } => {
                        let reply = QueueReplyGuard::new(tx, seq);
                        match client.artist_tracks(&section, &key).await {
                            Ok(tracks) => {
                                reply.send(QueueOutcome::Tracks { tracks, confirm, action });
                            }
                            Err(e) => {
                                reply
                                    .send(QueueOutcome::Failed(format!("resolving artist: {e:#}")));
                            }
                        }
                    }
                    PlexCmd::CheckConnection { epoch, delay } => {
                        tokio::time::sleep(delay).await;
                        let ok = client.ping().await;
                        let _ = tx.send(Msg::ConnectionChecked { epoch, ok });
                    }
                    PlexCmd::RestoreQueue { seq, saved } => {
                        let reply = QueueReplyGuard::new(tx, seq);
                        let mut keys = saved.tracks.clone();
                        keys.sort_unstable();
                        keys.dedup();
                        match client.tracks_by_keys(&section, &keys).await {
                            Ok(tracks) => reply.send(QueueOutcome::Restored { tracks, saved }),
                            Err(e) => reply
                                .send(QueueOutcome::Failed(format!("restoring the queue: {e:#}"))),
                        }
                    }
                    PlexCmd::ResolveAlbum { seq, key, confirm, action } => {
                        let reply = QueueReplyGuard::new(tx, seq);
                        match client.album_tracks(&key).await {
                            Ok(tracks) => {
                                reply.send(QueueOutcome::Tracks { tracks, confirm, action });
                            }
                            Err(e) => {
                                reply.send(QueueOutcome::Failed(format!("resolving album: {e:#}")));
                            }
                        }
                    }
                    PlexCmd::ResolveArtist(key) => match client.artist(&key).await {
                        Ok(a) => {
                            let _ = tx.send(Msg::GotoArtist(a));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::LoadFailed {
                                key,
                                error: format!("resolving artist: {e:#}"),
                            });
                        }
                    },
                    PlexCmd::LoadAlbumDetail { key, label } => {
                        match client.album_tracks(&key).await {
                            Ok(tracks) => {
                                let _ = tx.send(Msg::SearchAlbumLoaded { key, label, tracks });
                            }
                            Err(e) => {
                                let _ = tx.send(Msg::Error(format!("loading album: {e:#}")));
                            }
                        }
                    }
                    PlexCmd::LoadSimilar { key, kind, exclude, label } => {
                        let outcome = find_similar(&client, &features, &key, kind, exclude).await;
                        let _ = tx.send(Msg::SimilarLoaded { key, label, outcome });
                    }
                    PlexCmd::BuildAdventure { key, stops } => {
                        adventure::run(&client, &section, &features, &tx, key, stops).await;
                    }
                    PlexCmd::StartRadio { key, seed, label } => {
                        radio::run(&client, &features, &radio_env, &tx, key, seed, label).await;
                    }
                    PlexCmd::RadioMore { seq, queue, skip } => {
                        radio::more(&client, &features, &radio_env, tx, seq, queue, skip).await;
                    }
                    PlexCmd::Discover(cmd) => {
                        discover::run(&client, &section, &features, &radio_env, &tx, cmd).await;
                    }
                    PlexCmd::LoadThumb { path } => {
                        match load_thumb(&client, &path, art_cache_mb, art_max_size_px).await {
                            Ok((img, file)) => {
                                let _ = tx.send(Msg::ArtReady { thumb_path: path, img, file });
                            }
                            Err(e) => {
                                tracing::warn!("album art: {e:#}");
                                let _ = tx.send(Msg::ArtFailed { thumb_path: path });
                            }
                        }
                    }
                    PlexCmd::LoadTrackInfo(key) => match client.track(&key).await {
                        Ok(t) => {
                            let _ = tx.send(Msg::TrackInfo {
                                rating_key: key,
                                audio: t.audio,
                                user_rating: t.user_rating,
                            });
                        }
                        Err(e) => {
                            tracing::warn!("track info: {e:#}");
                            let _ = tx.send(Msg::TrackInfoFailed { rating_key: key });
                        }
                    },
                    PlexCmd::Rate { key, rating, title } => match client.rate(&key, rating).await {
                        Ok(()) => {
                            let _ = tx.send(Msg::Rated { rating_key: key, rating, title });
                        }
                        Err(e) => {
                            let error = format!("{e:#}");
                            let _ = tx.send(Msg::RatingFailed { rating_key: key, error });
                        }
                    },
                }
            });
        }
    });
    ctx
}

/// Read once per session; `None` is unknown, not "no Plex Pass": the feature's request decides.
pub(super) async fn cached_features(
    client: &PlexClient,
    features: &Mutex<Option<Features>>,
) -> Option<Features> {
    let known = *features.lock().unwrap_or_else(|e| e.into_inner());
    if known.is_some() {
        return known;
    }
    match client.features().await {
        Ok(f) => {
            *features.lock().unwrap_or_else(|e| e.into_inner()) = f;
            f
        }
        Err(e) => {
            tracing::warn!("server features: {e:#}");
            None
        }
    }
}

/// The track, with the tracks after it on its album when `rest_of_album`.
async fn track_and_rest(
    client: &PlexClient,
    key: &str,
    rest_of_album: bool,
) -> anyhow::Result<Vec<Track>> {
    let track = client.track(key).await.context("resolving track")?;
    if let Some(album) = track.parent_rating_key.as_deref().filter(|_| rest_of_album) {
        let mut album = client.album_tracks(album).await.context("resolving album")?;
        if let Some(pos) = album.iter().position(|t| t.rating_key == track.rating_key) {
            return Ok(album.split_off(pos));
        }
    }
    Ok(vec![track])
}

async fn resolve_add_tracks(
    client: &PlexClient,
    section: &str,
    tx: &UnboundedSender<Msg>,
    epoch: u64,
    key: &str,
    kind: AddKind,
) {
    let (found, what) = match kind {
        AddKind::Album => (client.album_tracks(key).await, "album"),
        AddKind::Artist => (client.artist_tracks(section, key).await, "artist"),
    };
    let result = found
        .map(|tracks| tracks.into_iter().map(|t| t.rating_key).collect())
        .map_err(|e| format!("reading {what}: {e:#}"));
    let _ = tx.send(Msg::AddTracksResolved { epoch, result });
}

async fn find_similar(
    client: &PlexClient,
    features: &Mutex<Option<Features>>,
    key: &str,
    kind: SimilarKind,
    exclude: Option<String>,
) -> SimilarOutcome {
    let known = cached_features(client, features).await;
    if known.is_some_and(|f| !f.sonic_analysis) {
        return SimilarOutcome::NoSonic;
    }
    if kind != SimilarKind::Tracks {
        return match client.similar_hits(key).await {
            Ok(rows) if !rows.is_empty() => SimilarOutcome::Hits(rows),
            Ok(_) => SimilarOutcome::NoneFound,
            Err(e) => SimilarOutcome::Failed(format!("{e:#}")),
        };
    }
    match client.similar(key, exclude.as_deref()).await {
        Ok(rows) if !rows.is_empty() => SimilarOutcome::Tracks(rows),
        Ok(_) => match client.is_analysed(key).await {
            Ok(false) => SimilarOutcome::NotAnalysed,
            _ => SimilarOutcome::NoneFound,
        },
        Err(e) => SimilarOutcome::Failed(format!("{e:#}")),
    }
}

async fn load_thumb(
    client: &PlexClient,
    path: &str,
    cache_mb: u64,
    max_size_px: [u32; 2],
) -> anyhow::Result<(Arc<DynamicImage>, Option<std::path::PathBuf>)> {
    // no private cache dir means no art cache, never a shared one
    let cache_mb = match crate::cache::try_ensure_cache_dir() {
        Ok(_) => cache_mb,
        Err(e) => {
            tracing::warn!("album art cache disabled, cache dir is not private: {e}");
            0
        }
    };
    // None only without a home directory, when the cache is already off.
    let cache_file = crate::cache::art_path(path).unwrap_or_default();
    let (img, cached) =
        load_cached_art(&cache_file, cache_mb, max_size_px, || client.thumb_bytes(path)).await?;
    Ok((img, cached.then_some(cache_file)))
}

/// Decoded before it is cached; the flag says whether the image is in `cache_file`.
async fn load_cached_art<F, Fut>(
    cache_file: &std::path::Path,
    cache_mb: u64,
    max_size_px: [u32; 2],
    fetch: F,
) -> anyhow::Result<(Arc<DynamicImage>, bool)>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<Vec<u8>>>,
{
    async fn decode(bytes: Vec<u8>, max_size_px: [u32; 2]) -> anyhow::Result<DynamicImage> {
        tokio::task::spawn_blocking(move || decode_image(&bytes, max_size_px)).await?
    }

    if cache_mb > 0 {
        if let Ok(bytes) = tokio::fs::read(cache_file).await {
            match decode(bytes, max_size_px).await {
                Ok(img) => {
                    crate::cache::touch(cache_file); // LRU: keep recently used art
                    return Ok((Arc::new(img), true));
                }
                Err(e) => {
                    tracing::warn!("cached cover is unusable, fetching it again: {e:#}");
                    let _ = tokio::fs::remove_file(cache_file).await;
                }
            }
        }
    }
    let bytes = fetch().await?;
    // Pruning for a cover over the limit would empty the cache.
    if bytes.len() as u64 > cache_mb.saturating_mul(1024 * 1024) {
        return Ok((Arc::new(decode(bytes, max_size_px).await?), false));
    }
    let to_cache = bytes.clone();
    let img = decode(bytes, max_size_px).await?;
    let mut cached = false;
    if let Some(dir) = cache_file.parent() {
        let dest = cache_file.to_path_buf();
        let dir = dir.to_path_buf();
        cached = tokio::task::spawn_blocking(move || {
            let written = crate::cache::ensure_private_dir(&dir)
                .and_then(|()| crate::cache::write_private_atomic(&dest, &to_cache));
            if let Err(e) = &written {
                tracing::warn!("cannot cache the cover: {e}");
            }
            crate::cache::prune_art_at(&dir, cache_mb);
            written.is_ok()
        })
        .await
        .unwrap_or(false);
    }
    Ok((Arc::new(img), cached))
}

/// Applied before decoding, so a hostile server cannot make shmc reserve gigabytes.
const MAX_IMAGE_ALLOC: u64 = 160 * 1024 * 1024;

/// RGBA at `album_art.max_size_px`, with a floor for the unlimited default.
fn decode_limits(max_size_px: [u32; 2]) -> image::Limits {
    let pixels = u64::from(max_size_px[0]) * u64::from(max_size_px[1]);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(pixels.saturating_mul(4).max(MAX_IMAGE_ALLOC));
    limits
}

fn decode_image(bytes: &[u8], max_size_px: [u32; 2]) -> anyhow::Result<DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("guessing image format")?;
    reader.limits(decode_limits(max_size_px));
    reader.decode().context("decoding image")
}

use super::{Confirm, Msg, QueueAction};
use anyhow::Context;

#[cfg(test)]
mod tests {
    use super::*;

    fn png_claiming(w: u32, h: u32) -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            !crc
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend(data);
            out.extend(&body);
            out.extend(crc32(&body).to_be_bytes());
        }
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend(w.to_be_bytes());
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([8, 6, 0, 0, 0]); // 8 bit, RGBA, deflate, no filter, no interlace
        chunk(&mut png, b"IHDR", &ihdr);
        chunk(&mut png, b"IDAT", &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
        chunk(&mut png, b"IEND", &[]);
        png
    }

    #[test]
    fn art_decoding_bounded_and_works() {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let decoded = decode_image(&png, [0, 0]).expect("a real cover decodes");
        assert_eq!(decoded.width(), 1);

        let large = decode_image(&png_claiming(6000, 6000), [0, 0]).unwrap_err();
        assert!(!matches!(
            large.downcast_ref::<image::ImageError>(),
            Some(image::ImageError::Limits(_))
        ));

        let bomb = png_claiming(10_000, 10_000);
        let err = decode_image(&bomb, [0, 0]).expect_err("a decompression bomb is refused");
        assert!(
            matches!(err.downcast_ref::<image::ImageError>(), Some(image::ImageError::Limits(_))),
            "refused by the limits check, not by a malformed file: {err:#}"
        );

        assert_eq!(decode_limits([0, 0]).max_alloc, Some(MAX_IMAGE_ALLOC));
        assert_eq!(decode_limits([8000, 8000]).max_alloc, Some(8000u64 * 8000 * 4));
    }

    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::new_rgb8(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[tokio::test]
    async fn corrupt_cached_cover_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let cache_file = dir.path().join("art").join("c.img");
        std::fs::create_dir_all(cache_file.parent().unwrap()).unwrap();
        std::fs::write(&cache_file, b"<html>proxy page</html>").unwrap();

        let good = tiny_png();
        let (img, cached) = load_cached_art(&cache_file, 10, [0, 0], || {
            let good = good.clone();
            async move { Ok(good) }
        })
        .await
        .expect("fetched again after the cached copy failed to decode");
        assert_eq!(img.width(), 4);
        assert!(cached);
        assert_eq!(std::fs::read(&cache_file).unwrap(), good);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&cache_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let other = dir.path().join("art").join("d.img");
        let res =
            load_cached_art(&other, 10, [0, 0], || async { Ok(b"not an image".to_vec()) }).await;
        assert!(res.is_err());
        assert!(!other.exists());

        let (_, cached) = load_cached_art(&other, 0, [0, 0], || {
            let good = good.clone();
            async move { Ok(good) }
        })
        .await
        .unwrap();
        assert!(!cached);
        assert!(!other.exists());
    }

    #[tokio::test]
    async fn a_cover_over_the_cache_limit_leaves_the_others_cached() {
        let dir = tempfile::tempdir().unwrap();
        let art = dir.path().join("art");
        std::fs::create_dir_all(&art).unwrap();
        std::fs::write(art.join("other.img"), b"other").unwrap();
        // Bytes after the end of a PNG are ignored.
        let mut big = tiny_png();
        big.resize(1024 * 1024 + 1, 0);
        let cache_file = art.join("big.img");
        let (img, cached) = load_cached_art(&cache_file, 1, [0, 0], || {
            let big = big.clone();
            async move { Ok(big) }
        })
        .await
        .unwrap();
        assert_eq!(img.width(), 4);
        assert!(!cached && !cache_file.exists());
        assert!(art.join("other.img").exists());
    }

    async fn worker(
        reply: impl Fn(&str) -> (u16, String) + Send + 'static,
    ) -> (UnboundedSender<PlexCmd>, tokio::sync::mpsc::UnboundedReceiver<Msg>) {
        let (base, _, _) = crate::plex::testing::serve_full(reply).await;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let client = PlexClient::new(&base, "faketoken-worker");
        (spawn_plex_worker(client, "1".into(), tx, 0, [0, 0], None), rx)
    }

    #[tokio::test]
    async fn a_track_whose_album_cannot_be_read_keeps_the_queue() {
        let (cmds, mut msgs) = worker(|line| {
            if line.contains("/children") {
                return (500, String::new());
            }
            let track = "<Track ratingKey=\"7\" key=\"k\" parentRatingKey=\"70\"/>";
            (200, format!("<MediaContainer>{track}</MediaContainer>"))
        })
        .await;
        let _ = cmds.send(PlexCmd::ResolveTrack {
            seq: 1,
            key: "7".into(),
            confirm: Confirm::Tracks,
            action: QueueAction::Replace,
            rest_of_album: true,
        });
        let Some(Msg::QueueReply { outcome, .. }) = msgs.recv().await else { panic!("no reply") };
        let QueueOutcome::Failed(e) = outcome else { panic!("the queue would be replaced") };
        assert!(e.contains("500"), "{e}");
    }

    #[tokio::test]
    async fn a_server_that_lists_no_features_is_asked_again() {
        let asked = std::sync::atomic::AtomicBool::new(false);
        let (base, _, _) = crate::plex::testing::serve_full(move |_| {
            let again = asked.swap(true, std::sync::atomic::Ordering::Relaxed);
            let listed = if again { " ownerFeatures=\"radio\"" } else { "" };
            (200, format!("<MediaContainer{listed}/>"))
        })
        .await;
        let client = PlexClient::new(&base, "faketoken-features");
        let known = Mutex::new(None);
        assert!(cached_features(&client, &known).await.is_none());
        assert!(cached_features(&client, &known).await.is_some_and(|f| f.radio));
    }

    #[tokio::test]
    async fn a_failed_similar_request_is_not_an_empty_answer() {
        for kind in [SimilarKind::Tracks, SimilarKind::Albums] {
            let (cmds, mut msgs) = worker(|_| (500, String::new())).await;
            let (key, label) = ("7".into(), "T".into());
            let _ = cmds.send(PlexCmd::LoadSimilar { key, kind, exclude: None, label });
            let Some(Msg::SimilarLoaded { outcome, .. }) = msgs.recv().await else {
                panic!("no reply")
            };
            assert!(matches!(outcome, SimilarOutcome::Failed(_)), "{outcome:?}");
        }
    }
}
