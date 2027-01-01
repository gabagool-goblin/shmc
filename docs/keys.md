# Keys and commands

Press `?` or `6` to open Help. It lists all current key bindings, including changes from `[keys]`. This page covers the defaults.

## Everywhere

| Key | Action |
|---|---|
| `q`, `Ctrl-C` | Quit (`q` in Help returns to the previous tab) |
| `1`–`6`, `Tab`, `Shift-Tab` | Switch tabs: Queue, Discover, Browser, Playlists, Search, Help |
| `?` | Help |
| `Space` | Pause / resume |
| `>`, `<` | Next / previous track (`<` restarts after `ui.prev_restart_secs`) |
| `.`, `,` | Volume up / down by 5 |
| `]`, `[` | Seek forward / back 5 seconds |
| `x` | Toggle repeat |
| `c` | Toggle single-track repeat |
| `z` | Toggle shuffle |
| `Z` | Reshuffle queue |
| `C` | Toggle consume |
| `t` | Sleep timer: 15, 30 or 60 minutes, or off |
| `r` | Rate the highlighted track |
| `R` | Rate the playing track |
| `:` | Open command line |

Shuffle reorders the queue, keeping the playing track first. Turning it off restores the original order. Tracks added while shuffle is on go to the end.

Consume removes a track after it plays. Skipping with `>` also removes the track.

The sleep timer pauses playback when it expires. The header shows the remaining time. Use `:sleep 20` for a custom duration or `:sleep off` to cancel it.

The header shows the playing track's rating: five stars, one star or none, set by `ui.rating_style`. The compact layout shows it after the title on the now-playing line, and under the cover when `ui.art_metadata` is on. Track lists show a rated track's rating after its title, `4★` or, with one star, `★`. With `plex.allow_writes = true`, `r` rates the highlighted track and `R` the playing one: `1` to `5`, or `0` to clear; with one star, they toggle the star. Ratings live in Plex, so other Plex apps see them.

On macOS, the media keys and the Control Center buttons work like shmc's own keys: play/pause like `Space`, next and previous like `>` and `<`, fast-forward and rewind seek 5 seconds, and stop like `:stop`. To leave the media keys alone, add `--input-media-keys=no` to `mpv.extra_args`.

On Linux, shmc shows in the desktop's media controls over MPRIS, and the media keys reach it when the desktop sends them to the playing player. Play, pause, next, previous and stop work like shmc's own keys, and seeking goes to the position asked for. Shuffle, repeat and volume can't be set from there yet.

## Lists

These keys work in all tab lists and Help, except where noted.

| Key | Action |
|---|---|
| `j`, `k`, arrows | Move down / up, wrapping at the ends |
| `PgDn`, `PgUp` | Page down / up |
| `gg`, `G`, `Home`, `End` | Jump to top / bottom |
| `g` + letter | Jump to the first row starting with that letter |
| `h`, `l`, `Left`, `Right` | Switch columns (Discover, Browser, Playlists) |
| `/` | Filter; starts a new search in Search. Not available in Discover or Help |
| `o` | Jump to the playing track |
| `v` | Select a range (Queue, Discover, Browser, Playlists and Search tracks) |

After `g`, the next letter always triggers a jump, even if it's bound to another action. For example, `g a` jumps rather than adding. Other keys keep their normal bindings, so `g 2` still switches tabs.

Filters match visible columns, ignoring case. While filtering, `Up` and `Down` move through the results. Press `Enter` to keep the filter or `Esc` to clear it. `Backspace` also clears an empty filter.

## Queue

| Key | Action |
|---|---|
| `Enter` | Play selected track |
| `d` | Remove track or selected range |
| `u` | Undo removal (up to 20, newest first) |
| `J`, `K` | Move track down / up |
| `D` | Clear queue (confirmation required) |
| `b` | Open track in Browser |

The playing track stays pinned to the top of the Queue. Moving the cursor or filtering temporarily disables this. Press `o` to restore it; while the Queue is filtered, `o` only jumps to the playing track. While you select with `v`, the cursor stays where it is.

Set `ui.auto_follow = false` to disable pinning. In that case, `o` jumps to the playing track once.

`J` and `K` are disabled while shuffle is on or the queue is filtered.

Tracks that fail to play are skipped. After three consecutive failures, playback stops and displays the failed track. Press `>` to continue. shmc also plays the failed track again once Plex answers, so playback picks up after a dropped connection.

## Similar tracks and radio

These work in the Queue, Discover, Browser, Playlists and Search tabs and need Plex Pass; `s` also needs `plex.allow_writes`.

| Key | Action |
|---|---|
| `m` | Similar tracks, albums or artists |
| `s` | Track or artist radio |
| `w` | Add a Sonic Adventure stop (up to 10) |
| `W` | Build a Sonic Adventure: a path of similar tracks through the stops |

Results open in the Search tab, where the usual keys work. `Esc` goes back a step at a time, ending at the tab you started from; with stops picked, it clears them first. Similar albums include the artist's own.

`Enter` on a radio track plays the list from there and keeps going: shmc fetches more as the queue nears its end. While it plays, the Queue tab shows the station name and shuffle is off. Replacing or clearing the queue ends it.

## Discover

The Discover tab has four groups, and the highlighted entry shows on the right. The shelves and the list of stations load in the background after shmc starts; if that was over an hour ago, they load again when you first open the tab.

- Suggested: Plex's shelves for the library, such as Recently Added, More by an artist and Recent Playlists. Plex picks new ones each time; `:refresh` loads them again.
- Stations: the library's radio stations (Plex Pass and `plex.allow_writes`). The first 30 tracks show on the right, and `Enter` plays them as a radio.
- Library: Recently played, Top rated (four stars or more) and 100 random albums you have never played.
- Top: the 100 most played tracks, albums and artists in a week, a month, a year or all time. `p` changes the period, and `{` and `}` step to the one before or after. Plays are counted for the server owner's account. Best of lists this decade's years and every decade, and `Enter` opens their most played albums.

`Enter` on an album opens its tracks, on an artist their albums and on a playlist its first tracks; `Esc` goes back. `Enter` on a track plays it and the rest of the rows loaded so far.

| Key | Action |
|---|---|
| `Enter` | Play the track and the rest, open the album, artist or playlist, or start the station |
| `h`, `l` | Focus the left or right side |
| `a` | Add the track, album, artist or playlist to the queue |
| `i` | Insert the track, album, artist or playlist after the playing track |
| `v` | Select a range of tracks |
| `m` | Similar tracks, albums or artists |
| `s` | Track radio |
| `p` | Top lists: week, month, year or all time |
| `{`, `}` | Top lists: the period before or after |
| `b` | Open the track, album or artist in Browser |
| `Esc` | Go back, or clear the Sonic Adventure stops |

## Browser, Playlists and Search

| Key | Action |
|---|---|
| `Enter` | Replace queue and play |
| `a` | Add artist, album, playlist or track to the queue |
| `i` | Insert after the playing track |
| `b` | Open the playlist track or Search result in Browser |
| `d`, `u` | Playlists tab: remove from the open playlist, or undo the last removal |
| `J`, `K` | Playlists tab: move the highlighted track down or up in the open playlist |
| `Esc`, `Backspace` | Browser: go back one column; from artists, return to Queue |
| `Esc` | Search: go back a step |

`Enter` behaviour depends on the selection:

- **Album or playlist:** Play all tracks.
- **Track:** Play it and the remaining tracks in its album or playlist.
- **Artist:** Open it.
- **Search album:** Open it.

With a range selected using `v`, `a` adds it, `i` inserts it after the playing track, and `Enter` replaces the queue with it.

Playlists larger than `ui.confirm_playlist_over` require confirmation. Large playlists start playing after the first 200 tracks load. While the remaining tracks load, adding, inserting, undoing, shuffling and moving tracks are disabled.

Use `Up` and `Down` in the Search input to recall previous searches.

## Commands

Press `:` to open the command line.

| Command | Action |
|---|---|
| `:q`, `:quit` | Quit |
| `:n`, `:next`, `:p`, `:prev` | Next / previous track |
| `:play`, `:resume`, `:pause`, `:stop` | Play / resume, toggle pause, stop |
| `:seek N` | Seek N seconds; negative values go back |
| `:vol N` | Set volume (0–100); `+N` and `-N` adjust it |
| `:shuffle`, `:repeat`, `:single`, `:consume` | Toggle playback modes |
| `:reshuffle` | Reshuffle queue |
| `:sleep N`, `:sleep off` | Set sleep timer in minutes or cancel |
| `:queue`, `:discover`, `:browser`, `:playlists`, `:search`, `:help` | Switch tabs |
| `:playing` | Jump to playing track |
| `:refresh` | Reload the current tab: Discover's shelves, the library in Browser or the playlists |
| `:clear` | Clear queue |
| `:save NAME` | Save queue as a new Plex playlist |
| `:add` | Pick a playlist to add the highlighted row, or the `v` range, to |
| `:add NAME` | Add to the playlist named NAME |
| `:rename NAME` | Rename the selected playlist (Playlists tab) |
| `:delete` | Delete the selected playlist after `y` (Playlists tab) |

`:save` saves the entire queue in its current order, even when filtered. It only creates playlists; existing playlists are never overwritten or deleted. Duplicate names are rejected. Plex playlists store each track once, so repeated tracks are omitted.

`:add` adds the highlighted track, or the `v` range, to a playlist; on an album or artist row, all its tracks. Without a name it opens a picker: type to filter, `Enter` adds and `Esc` cancels. Its first row creates a new playlist, named by what you typed or by a name it asks for. With a name, `:add` takes an exact match in any case and offers to create the playlist if there is none. Tracks the playlist already has are skipped, and smart playlists can't be added to. Editing a playlist never changes the queue.

Opening the Playlists tab reloads a playlist list more than 5 minutes old. In the Playlists tab, `d` removes the highlighted track, or the `v` range, from the open playlist, and `u` undoes the last removal, putting the tracks back where they were. `J` and `K` move the highlighted track down and up; shmc saves the new order once you stop pressing. None of them work on a smart playlist or while a playlist is loading into the queue. `:rename` and `:delete` act on the highlighted playlist, or on the open one while its tracks have focus; smart playlists can be renamed and deleted. All of these, and `:save`, need `plex.allow_writes`.

## Changing keys

Use `[keys]` in `config.toml` to rebind actions. Each entry is `action = ["key", ...]`. An empty array unbinds an action; omitted actions keep their defaults.

```toml
[keys.global]
next_track = [">", "n"]
toggle_repeat = []

[keys.queue]
remove = ["d", "Delete"]

[keys.lists]
move_down = ["j", "Down", "C-n"]
```

Available sections: `global`, `lists`, `queue`, `discover`, `browser`, `playlists`, `search` and `help`.

`lists` accepts movement actions only:

`move_up`, `move_down`, `page_up`, `page_down`, `top`, `bottom`, `column_left`, `column_right`.

These apply to every section that supports them. A section-specific binding takes precedence.

Key names match those shown in Help:

- Printable characters: `q`, `J`, `>`
- Control keys: `C-<char>`
- Special keys: `Space`, `Enter`, `Esc`, `Tab`, `S-Tab`, `BSpace`, `Up`, `Down`, `Left`, `Right`, `PgUp`, `PgDn`, `Home`, `End`, `Delete`
- Function keys: `F1`–`F12`
- Sequence: `gg` (the only supported sequence)

If `[keys]` contains an invalid section, action, key name or duplicate binding within a section, shmc falls back to the default keys. `shmc config --check` reports each problem.

`C-c` cannot be bound. `Ctrl-C` always quits, and command-line commands cannot be rebound. A running player applies changes when the file is saved.

## Default bindings

| Action | Default | Sections |
|---|---|---|
| `quit` | `q`, `C-c` | global |
| `next_tab`, `prev_tab` | `Tab`, `S-Tab` | global |
| `tab_queue`, `tab_discover`, `tab_browser`, `tab_playlists`, `tab_search` | `1`, `2`, `3`, `4`, `5` | global |
| `tab_help` | `6`, `?` | global |
| `command_line` | `:` | global |
| `toggle_pause` | `Space` | global |
| `next_track`, `prev_track` | `>`, `<` | global |
| `volume_up`, `volume_down` | `.`, `,` | global |
| `seek_forward`, `seek_back` | `]`, `[` | global |
| `toggle_shuffle` | `z` | global |
| `reshuffle` | `Z` | global |
| `toggle_repeat` | `x` | global |
| `toggle_single` | `c` | global |
| `toggle_consume` | `C` | global |
| `sleep_timer` | `t` | global |
| `rate` | `r` | global |
| `rate_playing` | `R` | global |
| `move_up`, `move_down` | `k`, `Up`; `j`, `Down` | queue, discover, browser, playlists, search, help |
| `page_up`, `page_down` | `PgUp`; `PgDn` | queue, discover, browser, playlists, search, help |
| `top`, `bottom` | `gg`, `Home`; `G`, `End` | queue, discover, browser, playlists, search, help |
| `column_left`, `column_right` | `h`, `Left`; `l`, `Right` | discover, browser, playlists |
| `activate` | `Enter` | discover, browser, playlists, search |
| `add` | `a` | discover, browser, playlists, search |
| `play_next` | `i` | discover, browser, playlists, search |
| `visual` | `v` | queue, discover, browser, playlists, search |
| `jump_to_playing` | `o` | queue, discover, browser, playlists, search |
| `filter` | `/` | queue, browser, playlists |
| `play` | `Enter` | queue |
| `remove` | `d` | queue, playlists |
| `undo` | `u` | queue, playlists |
| `clear` | `D` | queue |
| `move_track_down`, `move_track_up` | `J`, `K` | queue, playlists |
| `show_in_browser` | `b` | queue, discover, playlists, search |
| `search` | `/` | search |
| `back` | `Esc`, `BSpace` (browser); `Esc` (queue, discover, playlists, search); `Esc`, `q` (help) | queue, discover, browser, playlists, search, help |
| `similar` | `m` | queue, discover, browser, playlists, search |
| `period`, `period_back`, `period_forward` | `p`; `{`; `}` | discover |
| `radio` | `s` | queue, discover, browser, playlists, search |
| `adventure_add`, `adventure_build` | `w`, `W` | queue, discover, browser, playlists, search |
