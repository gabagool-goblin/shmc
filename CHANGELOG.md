# Changelog

All notable changes to shmc are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[semantic versioning](https://semver.org/).

## Unreleased

### Changed

- With `album_art.backend = "auto"`, a Kitty or Sixel terminal that doesn't report its cell size now shows half-block covers; set `backend` to `kitty` or `sixel` there.
- Discover's shelves and stations load in the background after shmc starts, so the tab opens at once.
- With Kitty graphics, `album_art.max_size_px` keeps the cover at full size: fewer pixels are sent, so it draws faster, and the terminal scales it up. It used to make the cover smaller.
- On macOS, Now Playing in Control Center shows the artist and album from Plex, not from the file's tags.

### Fixed

- When a Recently played or Top rated list refreshes in Discover, the cursor stays on its track, and new plays no longer take up to 5 more minutes to show.
- The message that the queue has stopped following the playing track stays for its 2 seconds while you keep moving the cursor; the second key press used to clear it.
- The Queue keeps following when you move the cursor with nothing playing, or press `J` or `K` while they are disabled. Filtering now says that following has stopped.
- A question, such as the one before the queue is cleared, stays on the screen until it is answered or times out, and comes back after an error. A playlist that arrived could hide it, and `y` then cleared the new queue.
- The latest message that arrives while a question is on the screen shows after the question, unless your answer has a message of its own; it used to be lost.
- The question before a playlist is deleted follows a rename that finishes while it is on the screen.
- The progress of a loading playlist no longer replaces an error or another message on the screen.
- Playing a long playlist announces its full track count; for 201 to 2,700 tracks it used to say 200.
- Messages about the queue say "1 track" for one track, and write long counts as 5,000.
- Selecting with `v` in the Queue no longer takes in another track when the playing track changes.
- Typing in the Queue's `/` filter goes on when a playlist or album arrives; the filter used to close, and the next letters ran as keys, so `d` removed a track.
- Tracks added with `i` that arrive while you are in the Queue leave the cursor and a `v` selection on their own tracks, so `d` no longer removes a track that was just added.
- Typing in a `/` filter in the Browser or Playlists goes on when a reload finds that the open artist, album or playlist is gone.
- `:rename`, `:delete` and `:add` act on what was highlighted when you pressed `:`. A list that reloaded or a track that changed while you typed could make them act on another playlist or track.
- A `v` selection stays when `:add` is cancelled or cannot go ahead, such as while another playlist change is running.
- In a filtered Queue, `o` says that following stays paused; it used to say it was on.
- mpv quits when shmc is killed outright, by `kill -9` or when memory runs out; it used to keep playing with no player to stop it.
- mpv's own log can no longer reach the cache folder with the Plex token in it when shmc cannot read the log pipe.

## 0.5.2 — 2026-12-29

### Fixed

- The library loads through a proxy that needs a login and redirects http to https.
- An artist or album found by Search in another music library opens in the Browser, and the artist can be added to the queue.
- Saving a playlist goes on when Plex's reply is cut short.
- Enter on a track in Search keeps the queue and shows an error when the rest of its album cannot be loaded; it used to play only that track.
- When Plex cannot be reached, `m` shows the error, not "no similar tracks".
- Radio, similar tracks and Sonic Adventure no longer say they need Plex Pass when the server leaves out its list of features.
- Covers up to about 6000 × 6000 pixels are shown.
- One unusual entry no longer makes a whole list, a search or the plex.tv sign-in fail.
- Saving a setting keeps the comment lines above it.
- Setup notices a wrong Plex token, and no longer keeps the music library of another server.
- A new config file holds only the settings that differ from the defaults.
- A config file that is a link stays a link when its target is missing.
- `shmc config --check` reports every misspelled or out-of-range value, a music library the server does not have and an mpv that cannot run.
- `shmc config --check` can be saved to a file or cut short by a pipe.
- A config saved while the player is starting is applied.
- Stopping setup at the token prompt restores the terminal.
- `shmc update` removes the folder an interrupted update left behind.
- Logs are never written to a directory that other users can open.
- The installer installs to a relative directory, follows `--version` inside a checkout, works with a custom Cargo target directory and says when a download failed.
- Closing the terminal window saves the latest queue changes.
- Queue changes made while nothing plays are saved within 30 seconds, not on the next key press.
- Quitting right after playback starts no longer leaves cava running.
- Music stops as soon as shmc quits, even while it waits for Plex to confirm a change.
- shmc can be stopped with a signal while the terminal takes no output.
- The visualizer comes back once a wrong cava setting is corrected.
- Playlist editing no longer turns off after another setting is saved when the config directory is read-only.
- A cover larger than `album_art.cache_mb` no longer empties the cover cache.
- A login in the server address no longer shows up in mpv's log at trace level.
- Private files are refused in a directory that other users can open, also when the filesystem ignores permissions.
- A log that cannot be written no longer prints over the player.
- A config file that cannot be reached is reported, not treated as missing.
- `--config` refuses an empty name or an option, and accepts file names that are not valid text.
- `shmc --help`, `--version` and `cache` can be cut short by a pipe, and the player refuses to start when its output is not a terminal.
- The config screen hides a login in the server address, except while you edit it.
- A config save that fails keeps the last good `config.toml.bak`.
- When a setting also changed in the file, taking the file's value keeps your other unsaved changes.
- Choosing the default audio source on the config screen no longer stops the visualizer.
- A misspelled queue column no longer discards the other changes to the list.
- Changing the Plex server on the config screen clears the music library chosen on the old one.
- Resetting the theme also clears the colours and symbols changed on top of it, and resetting the icons shows at once.
- Ctrl and Alt combinations no longer act as plain letters on the config screen.
- Long results on the Diagnostics tab can be scrolled to the end.
- The visualizer tries the next audio source when cava takes a while to refuse one.
- Making the window taller and then shorter no longer leaves the Queue cursor out of view with another track highlighted.
- `ui.art_pct = 0` hides the cover, as documented, and `ui.art_metadata` also works with `ui.art_square = false`.
- The cover and the track length are cleared when playback stops or the queue ends.
- On narrow terminals the volume, the mode flags beside a sleep timer and the open tab's name are no longer cut off.
- Only the pane with the focus shows the bright cursor.
- Every column of the tracks selected with `v` is readable.
- The Playlists tab says when playlists are loading, could not be loaded or are empty.
- Removing every track shown from a long playlist loads the ones after them.
- Leaving the Playlists tab right after highlighting a playlist no longer leaves its preview empty.
- A theme's `bg` for `progress_fill` and `progress_track` colours a solid progress bar when it sets no `fg`.
- Long radio names use the free space above the queue before they are shortened.
- With one track on repeat, each time it plays through is reported to Plex as a play.
- A Sonic Adventure always ends at the last track picked, even when the path passed through it earlier.
- Moving quickly through the stations in Discover loads only the one you stop on, and Enter on a station that failed to load tries again.
- Discover's Recently played, Top rated and Top lists are read again when they are more than 5 minutes old, and scrolling goes on after a page fails to load.
- Changing the period of a Top list keeps the cursor in the list.
- Going back with `h` while an album opens in Discover keeps the cursor on the left.
- With `ui.preview_tracks = 0`, a playlist opened in Discover shows its tracks, not only the first.
- A station highlighted when `plex.allow_writes` is turned on loads its tracks.
- `:add` used before the playlists have loaded no longer offers to create one that already exists.
- Turning `plex.allow_writes` off closes an open `:add` list or question, so it can no longer change Plex.
- Changing `ui.preview_tracks` also applies to playlists already shown.
- Saving a visualizer setting while paused no longer starts cava.
- The message about a new release stays for at least 2 seconds, also while a key is held.
- `shmc --version` names the right commit after a rebuild from source.
- `shmc config --check` warns when other users can read the config file, which holds the Plex token.
- Changing `plex.server` in the config screen says that the token is kept, as another server needs its own.
- The config screen does not save over a file with a value it cannot read, and names the line.
- Saving in the config screen never mixes the Plex server, token and music library of two servers when the file changed as well. A theme and its overrides stay together in the same way.

## 0.5.1 — 2026-12-28

### Fixed

- On macOS, mpv no longer grows to several hundred MB of memory while playing.
- When a cover fails to load, the previous album's cover no longer stays on screen.
- The visualizer draws at the frame rate set in `cava.framerate`.
- Seeking while paused updates the time shown.
- Going back to the Queue after a while no longer shows old visualizer bars for a moment.
- Removing a track right after start no longer moves the saved position to another track, or loses it.
- Removing a large selection from a long queue no longer freezes shmc for a second or more.
- Filtering a long list is faster, and finds Korean titles stored as separate letters.
- shmc no longer stays open when mpv exits while a queue is loading.
- Saving a playlist works when the server redirects http to https. Before, shmc could say it was saved and add its tracks to a different playlist.
- Large playlists load over a slow connection instead of stopping after 15 seconds, and a reply that breaks off partway is asked for again.
- A saved queue of more than 300 tracks is restored even when some of them are gone from the library.
- A long saved queue is restored about twice as fast.
- When Plex refuses to add tracks to a playlist, the message no longer says it refused to create one.
- `-log-file`, `--include` and `--` in `mpv.extra_args` can no longer make mpv write the Plex token to a log.
- A user name and password in `plex.server` no longer show in `shmc config --check`, error messages or the logs.
- Server and library names can no longer send control codes to the terminal in `shmc setup` and `shmc config --check`, nor track tags in `shmc log`.
- Setting up a server with one music library no longer keeps the library number of the previous server.
- Ctrl-U and other control keys no longer add letters to the token typed in `shmc setup`.
- Saving in `shmc config` no longer says that every change waits for the next start; it names the settings that do.
- shmc no longer crashes when another artist is opened in the Browser while an album's tracks are filtered.
- In the Queue, `g` and a letter no longer removes the rows selected with `v`, and the cursor stays there when the track changes. In Search, it finds artists too.
- A list that loads slowly no longer interrupts typing in a search or filter, and slow search results no longer replace a newer list.
- Clearing a filter keeps the highlighted row, and going back into an open album keeps the place in it.
- In the Browser, `Right` on an artist asks Plex again after its albums failed to load.
- Alt with a letter no longer runs that letter's action.
- Text can be pasted into the `:` command line.
- The Playlists tab says that `Enter` plays a playlist, not that it adds it.
- A change to `ui.album_sort` reorders the open artist's albums at once.
- Holding `D` no longer clears the queue without an answer.
- With consume on, a track picked just as another ends stays in the queue.
- After a skip with consume on, shmc no longer shows the wrong track as playing, and radio no longer runs out of tracks.
- The saved queue keeps its place when mpv exits on its own.
- Starting shmc with a different `plex.server` no longer deletes the queue saved for the other one.
- Playback no longer starts again by itself after the sleep timer has ended.
- Playback resumes after a dropped connection on the second-to-last track too.
- While a track is still loading, `<` goes back to the one before it, and the saved position is its start.
- Changing or turning off loudness leveling takes full effect at the next track, without a pause before it.
- Radio no longer sends Plex one request after another when a station only repeats itself.
- shmc starts when the path of the home folder is long.
- In a playlist, the cursor stays on its track while Plex answers, so a quick `d` no longer removes a different one.
- An undo in a playlist brings back every removed track, and can be tried again if it stops partway.
- The `:add` list stays on the highlighted playlist when another change is saved.
- `:add NAME`, `:rename` and `:delete` check the name on Plex first, so a playlist renamed in another app isn't changed by mistake.
- Tracks that Plex added, removed or saved without answering are no longer reported as failed.
- When a track can't be moved in a playlist, it goes back to where it was.
- Quick changes to a track's rating are sent in order, so the last one stays.
- shmc says so when it quits before Plex has confirmed a playlist change or a rating.
- When Plex is slow to create a playlist, shmc looks for it again, and says when it may still have been created.
- With `theme.borders = "lines"`, the line above the progress bar no longer turns into dashes after a track with a Japanese, Chinese or Korean title.
- The `:add` list keeps its left border when it opens over such text.

## 0.5.0 — 2026-12-13

### Added

- On Linux, shmc shows in the desktop's media controls over MPRIS: the media keys, play, pause, next, previous, stop and seeking work, and the playing track shows with its cover.
- Playlists can be edited: `:add` adds tracks, an album or an artist through a picker or by name, `d` and `u` in the Playlists tab remove tracks and put them back, `J` and `K` move them, and `:rename` and `:delete` rename and delete a playlist (needs `plex.allow_writes`).
- `shmc setup` asks which music library to use when the server has more than one, and whether to turn on `plex.report_playback`, `plex.allow_writes` and `ui.check_for_updates`.
- `ui.check_for_updates`, off by default, asks GitHub for the latest release once per start and says when a newer one is out.
- The Browser groups an artist's albums by release type (Albums, Singles & EPs, Compilations, Live, Soundtracks and others) when the server has them tagged; `ui.release_types` turns it off.

### Changed

- `:save` needs `plex.allow_writes`.
- `:refresh` reloads the tab it is run on: Discover, the library in Browser or the playlists, with the cursor kept where it was; opening the Playlists tab also reloads a playlist list more than 5 minutes old.

### Fixed

- The visualizer's config folder in the cache is private, and two running players no longer share one config file.
- When cava's first input method doesn't work on a system, the visualizer no longer tries it again on every start, which delayed it and logged a warning each time.
- Covers draw faster on tall art panes.
- Covers are no longer slightly squashed or off-centre at some window sizes.
- `:save` refuses a name that differs from an existing playlist's only in case, as `:add` and `:rename` do.

## 0.4.0 — 2026-11-26

### Added

- `shmc update` replaces a prebuilt binary with the latest release after checking it against `SHA256SUMS`; `shmc update --check` only checks.
- The queue is kept across restarts and comes back paused where it was, with its shuffle, repeat, single and consume modes (`ui.restore_queue`).
- When a dropped connection stops playback, shmc plays the failed track again once Plex answers.
- Loudness leveling from Plex's analysis, by track or by album (`mpv.loudness_leveling`, Plex Pass).
- Discover lists Plex's shelves above the stations, and Recently played, Top rated and Never played below them. Albums, artists and playlists open in place, `Esc` goes back, and `:refresh` loads new shelves.
- Discover has top tracks, albums and artists for a week, a month, a year or all time, and a Best of for each year and decade.
- A running player applies a saved config at once; settings it reads only at startup are named and wait for the next start.
- Setup can sign in through plex.tv/link with a code, pick a server and save its address and token.

### Changed

- shmc needs mpv 0.38 or newer.
- Building from source needs Rust 1.90 or newer.
- Large numbers use commas as the thousands separator.

### Fixed

- A redirect to a deeply nested `blob:` URL can no longer crash shmc.
- Radio no longer keeps asking Plex for tracks when a station only repeats itself, and survives a failed station restart.
- A playback report no longer fails when Plex has closed an idle connection.
- A station whose preview failed loads again the next time it is highlighted.

## 0.3.1 — 2026-11-21

### Fixed

- Radio no longer ends after its first tracks when another station was previewed or started; shmc starts the station again.

## 0.3.0 — 2026-11-20

### Added

- A Discover tab lists the library's radio stations and shows the highlighted one's tracks; `Enter` plays them (needs Plex Pass and `plex.allow_writes`).
- `s` starts track or artist radio from Plex (needs Plex Pass and `plex.allow_writes`).
- Radio keeps going as the queue nears its end, and the Queue tab shows the station's name.
- `m` lists tracks, albums or artists that sound like the selected one, from Plex's sonic analysis (needs Plex Pass).
- `w` picks tracks as stops and `W` builds a Sonic Adventure, a path of sonically close tracks through them (needs Plex Pass).
- `Esc` in the Search tab goes back a step at a time, ending at the tab where `m` was pressed.
- `v` selects a range in the Search tab's album view and similar list.
- Track lists show a rated track's rating after its title.
- `R` rates the playing track from any tab.

### Changed

- Discover is tab 2, so Browser, Playlists, Search and Help move to 3–6.
- The sleep timer moves from `S` to `t`.
- `b` now works on a playlist's tracks, and `o` in Discover and Search.
- `plex.allow_writes` replaces `plex.set_ratings`; `shmc config --check` names the old key.
- `r` rates the highlighted track instead of the playing one.
- Building from source needs Rust 1.88 or newer.

### Fixed

- Log lines written at the same moment no longer run together in `shmc.log`.
- On a narrow window, track tables no longer cut Title to a letter while Album stays wide.
- Crafted XML from a server can no longer stall shmc or exhaust its memory, and distrusted certificate authorities are no longer trusted.

## 0.2.1 — 2026-11-16

### Fixed

- The compact layout showed no rating for the playing track. It now shows it after the title on the now-playing line, and under the cover when `ui.art_metadata` is on.

## 0.2.0 — 2026-11-15

### Added

- `-v` prints the version, like `-V` and `--version`.
- On macOS, Now Playing in Control Center shows the album cover.
- Star ratings in the header; `r` rates the playing track when `plex.set_ratings` is on.
- `plex.report_playback` reports plays to Plex: play counts, last played and Now Playing.

### Changed

- Help and the key reference list the `:quit`, `:next`, `:prev` and `:resume` aliases.
- The sleep timer pauses playback instead of stopping it, so playback resumes where it left off.
- On macOS, the media keys act like shmc's own keys: previous restarts the track, next removes the skipped track when consume is on, and stop stops playback instead of quitting mpv.

## 0.1.1 — 2026-11-14

### Fixed

- Now Playing on macOS showed the stream URL, Plex token included, as the title of a track with no title tag. It now shows the track's title from Plex.

## 0.1.0 — 2026-11-14

First public release.
