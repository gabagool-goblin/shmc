//! Starts Plex, mpv, cava, MPRIS and the keyboard thread.

use anyhow::{bail, Context, Result};
use shmc::ui::app::{spawn_plex_worker, PlexHandle};
use shmc::ui::{self, Msg};
use shmc::{config, playback, plex, redact};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub struct Started {
    pub cfg: config::Config,
    pub msg_rx: UnboundedReceiver<Msg>,
    pub msg_tx: UnboundedSender<Msg>,
    pub plex: PlexHandle,
    pub mpv: playback::MpvHandle,
    pub cava: Option<playback::cava::CavaControl>,
    pub reporter: Option<plex::report::Reporter>,
    pub mpris: Option<UnboundedSender<playback::mpris::MprisCmd>>,
    pub picker: Option<ratatui_image::picker::Picker>,
    pub art_enabled: bool,
    pub has_client_id: bool,
}

pub async fn start(cfg: config::Config, client_id: Option<String>) -> Result<Started> {
    let has_client_id = client_id.is_some();
    let client = plex::PlexClient::new(&cfg.plex.server, &cfg.plex.token);

    let section = if !cfg.plex.music_section.is_empty() {
        cfg.plex.music_section.clone()
    } else {
        let sections = client
            .music_sections()
            .await
            .context("cannot reach Plex; check plex.server and plex.token in the config, or run 'shmc config --check'")?;
        match sections.first() {
            Some(s) => {
                tracing::info!(
                    section = %redact::escape_field(&s.title),
                    key = %s.key,
                    "using music library"
                );
                s.key.clone()
            }
            None => bail!(
                "no music library on {}; add one in Plex first",
                redact::shown_server(&cfg.plex.server)
            ),
        }
    };

    let mut picker = ui::image_picker();
    let mut art_enabled = cfg.album_art.backend != "none";
    if let Some(p) = picker.as_mut() {
        use ratatui_image::picker::ProtocolType;
        match cfg.album_art.backend.as_str() {
            "kitty" => p.set_protocol_type(ProtocolType::Kitty),
            "iterm2" => p.set_protocol_type(ProtocolType::Iterm2),
            "sixel" => p.set_protocol_type(ProtocolType::Sixel),
            "halfblocks" => p.set_protocol_type(ProtocolType::Halfblocks),
            _ => {}
        }
        tracing::info!(
            protocol = ?p.protocol_type(),
            cell = ?p.font_size(),
            "terminal image protocol"
        );
    } else if art_enabled {
        tracing::warn!("terminal reports no image protocol; album art disabled");
        art_enabled = false;
    }

    let (mpv, mut mpv_events) = playback::mpv::spawn(&cfg.mpv).await.context("starting mpv")?;

    let (msg_tx, msg_rx) = unbounded_channel::<Msg>();

    {
        let fwd_tx = msg_tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = mpv_events.recv().await {
                if fwd_tx.send(Msg::Mpv(ev)).is_err() {
                    break;
                }
            }
        });
    }

    let reporter = client_id.clone().filter(|_| cfg.plex.report_playback).map(|id| {
        let tx = msg_tx.clone();
        plex::report::Reporter::spawn(client.clone(), id, move |note| {
            let _ = tx.send(Msg::Error(note));
        })
    });

    let mpris = {
        let tx = msg_tx.clone();
        playback::mpris::spawn(move |key| {
            let _ = tx.send(Msg::MediaKey(key));
        })
    };

    let plex_tx = spawn_plex_worker(
        client,
        section,
        msg_tx.clone(),
        cfg.album_art.cache_mb,
        cfg.album_art.max_size_px,
        client_id,
    );
    let _ = plex_tx.send(ui::app::PlexCmd::LoadArtists);
    if cfg.ui.release_types {
        let _ = plex_tx.send(ui::app::PlexCmd::LoadReleaseTypes);
    }

    if cfg.ui.check_for_updates {
        let tx = msg_tx.clone();
        tokio::spawn(async move {
            if let Some(msg) = shmc::update::launch_notice().await {
                let _ = tx.send(Msg::UpdateAvailable(msg));
            }
        });
    }

    let cava = if cfg.cava.enabled && cfg.ui.visualizer_pct > 0 {
        let (control, mut events) = playback::cava::controller(cfg.cava.clone());
        // The pane would read "off" until playback starts.
        let _ = msg_tx.send(Msg::CavaReady);
        let fwd_tx = msg_tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                let msg = match ev {
                    playback::cava::CavaEvent::Frame(frame) => Msg::Cava(frame),
                    playback::cava::CavaEvent::Started => Msg::CavaReady,
                    playback::cava::CavaEvent::Stopped(hint) => Msg::CavaDead(hint),
                };
                if fwd_tx.send(msg).is_err() {
                    break;
                }
            }
        });
        Some(control)
    } else {
        None
    };

    spawn_keyboard_thread(msg_tx.clone());

    Ok(Started {
        cfg,
        msg_rx,
        msg_tx,
        plex: PlexHandle { tx: plex_tx },
        mpv,
        cava,
        reporter,
        mpris,
        picker,
        art_enabled,
        has_client_id,
    })
}

fn ui_msg(ev: crossterm::event::Event) -> Option<Msg> {
    use crossterm::event::Event;

    match ev {
        Event::Key(key) => Some(Msg::Key(Event::Key(key))),
        Event::Paste(text) => Some(Msg::Paste(text)),
        Event::Resize(..) => Some(Msg::Resize),
        _ => None,
    }
}

fn spawn_keyboard_thread(tx: UnboundedSender<Msg>) {
    struct EndIfPanicking(UnboundedSender<Msg>);
    impl Drop for EndIfPanicking {
        fn drop(&mut self) {
            if std::thread::panicking() {
                let _ = self.0.send(Msg::KeyboardLost);
            }
        }
    }

    std::thread::Builder::new()
        .name(ui::term::KEYBOARD_THREAD.into())
        .spawn(move || {
            let guard = EndIfPanicking(tx.clone());
            loop {
                let ev = match crossterm::event::read() {
                    Ok(ev) => ev,
                    Err(e) => {
                        tracing::error!("reading the keyboard failed: {e}");
                        let _ = tx.send(Msg::KeyboardLost);
                        break;
                    }
                };
                let Some(msg) = ui_msg(ev) else { continue };
                if tx.send(msg).is_err() {
                    break;
                }
            }
            drop(guard);
        })
        .expect("spawning the keyboard thread");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_resize_events_reach_ui() {
        use crossterm::event::{Event, KeyCode, KeyEvent, MouseEvent, MouseEventKind};

        assert!(matches!(ui_msg(Event::Resize(80, 24)), Some(Msg::Resize)));
        let mouse = MouseEvent {
            kind: MouseEventKind::Moved,
            column: 1,
            row: 1,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        assert!(ui_msg(Event::Mouse(mouse)).is_none());
        assert!(ui_msg(Event::FocusGained).is_none());
        assert!(matches!(
            ui_msg(Event::Key(KeyEvent::from(KeyCode::Char('j')))),
            Some(Msg::Key(_))
        ));
        assert!(matches!(ui_msg(Event::Paste("x".into())), Some(Msg::Paste(_))));
    }
}
