//! The UI loop: applies messages, paces painting and drives cava.

use crate::start::Started;
use anyhow::{Context, Result};
use shmc::config::watch::Stamp;
use shmc::lifecycle::UiEnd;
use shmc::playback;
use shmc::ui::app::{PlexHandle, Tab};
use shmc::ui::{self, App, Msg};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

const DEFAULT_FRAME_INTERVAL: Duration = Duration::from_millis(33);

fn frame_interval(cava_enabled: bool, visualizer_pct: u16, framerate: u32) -> Duration {
    if !cava_enabled || visualizer_pct == 0 {
        return DEFAULT_FRAME_INTERVAL;
    }
    let fps = u64::from(framerate.max(1));
    Duration::from_micros(1_000_000 / fps)
}

/// Counted from the last deadline, so a late or slow draw does not lower the frame rate.
fn next_draw(due: Instant, started: Instant, budget: Duration) -> Instant {
    (due + budget).max(started + budget / 2)
}

const POS_INTERVAL: Duration = Duration::from_millis(250);

/// While paused only a seek moves the clock, and no later update would repaint it.
fn clock_due(paused: bool, since_draw: Duration) -> bool {
    paused || since_draw >= POS_INTERVAL
}

const SLOW_DRAW: Duration = Duration::from_millis(150);

fn slow_draw(elapsed: Duration, last_logged: Option<Instant>, now: Instant) -> bool {
    elapsed > SLOW_DRAW
        && last_logged.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1))
}

/// Keeps a fast producer from starving painting.
const MAX_COALESCE: usize = 1024;

#[derive(Default)]
struct Redraw {
    /// any message other than a cava frame or a clock update
    state: bool,
    cava: bool,
    pos: bool,
    shutdown: bool,
}

fn note_msg(msg: &Msg, redraw: &mut Redraw) {
    match msg {
        Msg::Cava(_) => redraw.cava = true,
        Msg::Mpv(playback::MpvEvent::Property { name, .. }) if name == "time-pos" => {
            redraw.pos = true;
        }
        _ => redraw.state = true,
    }
}

fn apply_msg(msg: Msg, app: &mut App, redraw: &mut Redraw) {
    note_msg(&msg, redraw);
    redraw.shutdown |= matches!(&msg, Msg::Mpv(playback::MpvEvent::Shutdown));
    app.handle_msg(msg);
    redraw.shutdown |= app.should_quit;
}

fn wants_redraw(redraw: &Redraw, viz_on: bool, pos_due: bool) -> bool {
    redraw.state || (redraw.cava && viz_on) || (redraw.pos && pos_due)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CavaWanted {
    Play,
    Pause,
    Stop,
}

fn cava_wanted(app: &App) -> CavaWanted {
    if app.stopped {
        CavaWanted::Stop
    } else if app.paused || app.tab != Tab::Queue || app.ui.visualizer_pct == 0 {
        CavaWanted::Pause
    } else {
        CavaWanted::Play
    }
}

/// Runs outside the runtime, so it may block; `rt` is for a wait with a limit.
pub fn run(
    terminal: &mut ui::term::Term,
    started: &mut Started,
    rt: &Handle,
    config_path: &Path,
    config_stamp: Option<Stamp>,
) -> Result<UiEnd> {
    let cfg = &started.cfg;
    let mut app = App::new(
        cfg.plex.server.trim_end_matches('/').to_string(),
        cfg.plex.token.clone(),
        PlexHandle { tx: started.plex.tx.clone() },
        started.mpv.clone(),
        cfg.mpv.volume,
        started.picker.take(),
        started.art_enabled,
        cfg.album_art.max_size_px,
        started.msg_tx.clone(),
        ui::app::ui_settings::player_ui(cfg),
        &cfg.keys,
    );
    app.allow_writes = cfg.plex.allow_writes;
    app.request_playlists();
    app.set_leveling(cfg.mpv.leveling(), cfg.mpv.preamp_db());
    app.reporter = started.reporter.as_ref().map(|r| r.sender());
    app.mpris.tx = started.mpris.clone();
    let mut queue_file = app.restore_saved_queue(cfg.ui.restore_queue);
    app.preload_discover();
    let startup = ui::app::reload::Startup {
        cava: started.cava.is_some(),
        writes: cfg.plex.allow_writes || started.has_client_id,
    };
    ui::app::reload::watch(
        config_path.to_path_buf(),
        config_stamp,
        cfg.clone(),
        startup,
        started.msg_tx.clone(),
    );

    let cava = started.cava.clone();
    let mut cava_state = cava_wanted(&app);
    let mut frame_budget =
        frame_interval(cfg.cava.enabled, cfg.ui.visualizer_pct, cfg.cava.framerate());
    let mut last_draw = Instant::now();
    let mut draw_due = last_draw;
    let mut last_slow_log: Option<Instant> = None;
    let mut draw_error = None;

    loop {
        let unsaved = queue_file.as_deref().zip(app.autosave_wait(Instant::now()));
        let msg = if let Some((path, limit)) = unsaved {
            let recv = async { tokio::time::timeout(limit, started.msg_rx.recv()).await };
            let Ok(msg) = rt.block_on(recv) else {
                app.autosave_queue(path, Instant::now());
                continue;
            };
            msg
        } else {
            started.msg_rx.blocking_recv()
        };
        let Some(msg) = msg else { break };
        let mut redraw = Redraw::default();
        apply_msg(msg, &mut app, &mut redraw);
        for _ in 0..MAX_COALESCE {
            match started.msg_rx.try_recv() {
                Ok(msg) => apply_msg(msg, &mut app, &mut redraw),
                Err(_) => break,
            }
        }
        if redraw.shutdown {
            break;
        }
        if let Some(path) = &queue_file {
            app.autosave_queue(path, Instant::now());
        }
        if let Some(new) = app.reloaded.take() {
            queue_file = app.queue_file_after(new.ui.restore_queue, queue_file);
            frame_budget =
                frame_interval(new.cava.enabled, app.ui.visualizer_pct, new.cava.framerate());
            if let Some(c) = &cava {
                c.configure(new.cava);
            }
        }

        let want = cava_wanted(&app);
        if want != cava_state {
            cava_state = want;
            if let Some(c) = &cava {
                match want {
                    CavaWanted::Play => c.play(),
                    CavaWanted::Pause => c.pause(),
                    CavaWanted::Stop => c.stop(),
                }
            }
        }
        app.sync_now_playing();

        let viz_on = app.tab == Tab::Queue && app.ui.visualizer_pct > 0;
        let pos_due = clock_due(app.paused, last_draw.elapsed());
        if !wants_redraw(&redraw, viz_on, pos_due) {
            continue;
        }

        let wait = draw_due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
            for _ in 0..MAX_COALESCE {
                match started.msg_rx.try_recv() {
                    Ok(msg) => apply_msg(msg, &mut app, &mut redraw),
                    Err(_) => break,
                }
            }
            if redraw.shutdown {
                break;
            }
            app.sync_now_playing();
        }

        app.art.emitted = false;
        let drawn = Instant::now();
        draw_due = next_draw(draw_due, drawn, frame_budget);
        if let Err(e) = terminal.draw(|f| ui::views::draw(f, &mut app)) {
            draw_error = Some(e);
            break;
        }
        last_draw = Instant::now();
        let took = last_draw.duration_since(drawn);
        if slow_draw(took, last_slow_log, last_draw) {
            last_slow_log = Some(last_draw);
            let px = match (app.art.prepared_rect, app.picker.as_ref()) {
                (Some(r), Some(p)) => {
                    let (cw, ch) = ui::picker_cell(p);
                    format!(
                        "{}x{}",
                        u32::from(r.width) * u32::from(cw),
                        u32::from(r.height) * u32::from(ch)
                    )
                }
                _ => "none".to_string(),
            };
            tracing::info!(
                "slow draw: {} ms, tab {:?}, cover sent {}, cover area {} px",
                took.as_millis(),
                app.tab,
                app.art.emitted,
                px
            );
        }
    }
    app.finish_reporting();
    if let Some(path) = &queue_file {
        app.save_queue(path);
    }
    let all_sent = app.finish_playlist_edits(&mut started.msg_rx, Duration::from_secs(2));
    if let Some(e) = draw_error {
        return Err(e).context("drawing to the terminal");
    }
    Ok(match UiEnd::from_state(app.should_quit, app.mpv_exited, app.keyboard_lost) {
        UiEnd::Quit if !all_sent => UiEnd::ChangesLeft,
        end => end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_draws_are_logged_once_a_second() {
        let t0 = Instant::now();
        let slow = Duration::from_millis(151);
        assert!(!slow_draw(Duration::from_millis(150), None, t0));
        assert!(slow_draw(slow, None, t0));
        assert!(!slow_draw(slow, Some(t0), t0 + Duration::from_millis(900)));
        assert!(slow_draw(slow, Some(t0), t0 + Duration::from_secs(1)));
    }

    #[test]
    fn resize_wants_redraw() {
        let mut redraw = Redraw::default();
        note_msg(&Msg::Resize, &mut redraw);
        assert!(wants_redraw(&redraw, false, false));
    }

    #[test]
    fn cava_frames_repaint_only_when_visualizer_visible() {
        let cava = Redraw { cava: true, ..Redraw::default() };
        assert!(wants_redraw(&cava, true, false));
        assert!(!wants_redraw(&cava, false, false));
    }

    #[test]
    fn clock_updates_are_throttled() {
        let pos = Redraw { pos: true, ..Redraw::default() };
        assert!(wants_redraw(&pos, false, true));
        assert!(!wants_redraw(&pos, false, false));
    }

    #[test]
    fn seek_while_paused_repaints_the_clock() {
        let just_drawn = Duration::from_millis(5);
        assert!(clock_due(true, just_drawn));
        assert!(!clock_due(false, just_drawn));
        assert!(clock_due(false, POS_INTERVAL));
    }

    #[test]
    fn late_draws_keep_the_frame_rate() {
        let budget = Duration::from_millis(16);
        let t0 = Instant::now();
        let mut due = t0;
        for _ in 0..600 {
            due = next_draw(due, due + Duration::from_millis(3), budget);
        }
        assert_eq!(due - t0, budget * 600);

        let idle = t0 + Duration::from_secs(60);
        assert_eq!(next_draw(t0, idle, budget), idle + budget / 2, "no burst after a pause");
    }

    #[test]
    fn state_changes_always_repaint() {
        let state = Redraw { state: true, ..Redraw::default() };
        assert!(wants_redraw(&state, false, false));
        assert!(wants_redraw(&state, true, true));
    }

    #[test]
    fn frame_budget_follows_the_visualizer_framerate() {
        assert_eq!(frame_interval(true, 50, 60), Duration::from_micros(16_666));
        assert_eq!(frame_interval(true, 50, 30), Duration::from_micros(33_333));
        assert_eq!(frame_interval(false, 50, 60), DEFAULT_FRAME_INTERVAL);
        assert_eq!(frame_interval(true, 0, 60), DEFAULT_FRAME_INTERVAL);
    }
}
