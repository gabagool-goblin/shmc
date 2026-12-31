# Configuration

shmc reads `~/.config/shmc/config.toml`, or `$XDG_CONFIG_HOME/shmc/config.toml` when set. Use `--config FILE` to specify another file.

On first launch, shmc offers two ways to set up. Run `shmc setup` to do it again. Only `plex.server` and `plex.token` are required.

Sign in with plex.tv: shmc shows a code to enter at [plex.tv/link](https://plex.tv/link). Once you approve it, pick a server if your account has more than one; if it does not answer, setup offers the others. shmc tries each address Plex lists for it, local ones first, and saves the first that answers with that server's token. Plain http is tried only on the server's own network, and never when the server requires https. A relay is used only when no direct address answers. Only setup talks to plex.tv, and shmc appears under Authorized Devices in your Plex account, where you can revoke it.

Or enter a server URL and token. To find your Plex token, open a track in Plex Web, select **Get Info**, then **View XML**. The URL ends with `X-Plex-Token=...`.

Once the server answers, setup asks which music library to use if there is more than one, then whether to send plays to Plex (`plex.report_playback`), whether to let shmc write to the server (`plex.allow_writes`) and whether to check for updates at start (`ui.check_for_updates`). All three default to no, and running setup again offers your current answers. A new config file holds only the settings that differ from their defaults. Everything else is in `shmc config`.

The config contains your Plex token. shmc writes it and its `config.toml.bak` backup atomically with permissions set to `600`. With an `http://` server, the token is sent unencrypted. `shmc config --check` warns about this; use HTTPS or a VPN when connecting outside your local network.

## Config editor

Run `shmc config` to check your setup and open the editor. It has three tabs:

- **Config:** All settings, grouped by section. `*` marks values that differ from their defaults.
- **Theme:** Theme, colours, spacing and symbols, with a live preview. See [themes.md](themes.md).
- **Diagnostics:** Output from `shmc config --check`. Press `d` to run the checks again.

| Key | Action |
|---|---|
| `Enter` | Edit a setting |
| `←` / `→` or `h` / `l` | Change a number, toggle a value or cycle a choice |
| `/` | Filter settings |
| `[` / `]` | Switch groups |
| `1` / `2` / `3` / `Tab` | Switch tabs |
| `r` | Reset the selected setting |
| `R` | Reset the current tab |
| `s` | Show unsaved changes; press again to save |
| `q` | Quit, with confirmation if there are unsaved changes |

`plex.server`, `plex.token` and `plex.music_section` cannot be reset. Changing `plex.server` keeps the token, so enter a new one if the address is another server. The token is shown as `(changed)` in the unsaved changes list, and a login in the server address only while you edit it.

Changes are saved in place. Existing comments, key order and unknown settings are preserved.

A running player applies a saved config within two seconds, whether it was saved here or in a text editor. Settings read only at startup wait for the next start: the Plex server, token and library, `plex.report_playback`, the mpv path, arguments and volume, the album art backend, size and cache, `cava.enabled` and `ui.check_for_updates`. The player names them when they change, and the editor notes them in the details pane. Leveling changes apply from the next track. Turning leveling, the visualizer or `plex.allow_writes` on can need a restart if it was off at startup; the player says so. A file that doesn't parse is ignored.

`plex.music_section` opens a list of music libraries on your server. Press `t` to enter a library ID manually.

`mpv.extra_args` has its own editor: `a` adds an argument, `d` deletes one, `J` and `K` reorder them, and `Esc` finishes editing.

Settings that don't apply to the current configuration are dimmed, with an explanation in the details pane.

## Checking and listing

```sh
shmc config --check   # Check config, server, token, libraries, mpv, cava and terminal
shmc config --list    # List settings, values and defaults
```

`--check` exits with `0` if there are no failures, including when warnings are present. It exits with `1` otherwise.

`--list` doesn't require a terminal or write to disk. The token is shown as `(set)` or `(missing)`, so the output is safe to include in a bug report.

## All settings

These are the defaults shown by `shmc config --list`. Only include settings you want to change.

```toml
[plex]
server = "http://192.168.1.100:32400"
token = "your-plex-token"
music_section = ""            # Library ID; empty uses the first music library
allow_writes = false          # Let shmc change the server: ratings, radio and playlists
report_playback = false       # Send plays to Plex: play counts, last played

[mpv]
path = "mpv"                  # Executable path or name on $PATH
volume = 100                  # Startup volume, 0-100
extra_args = []               # e.g. ["--ao=pulse", "--replaygain=album"]
loudness_leveling = "off"     # off, track or album
leveling_preamp = 0           # dB added to the leveling gain, -15 to 15

[album_art]
backend = "auto"              # auto, kitty, iterm2, sixel, halfblocks or none
cache_mb = 200                # Cover cache limit in MB; 0 = no cache
max_size_px = [0, 0]          # Maximum encoded cover size [width, height]; 0 = unlimited

[cava]
enabled = true                # Enable the visualizer; requires cava
path = "cava"
framerate = 60                # Frames per second, 1-120
source = ""                   # Audio source; empty uses the platform default
pause_grace_secs = 30         # Keep audio capture after pause; 0 releases immediately
style = "balanced"            # balanced, smooth, snappy or custom
# Only used with style = "custom":
noise_reduction = 77          # 0-100; higher values are smoother
autosens = true               # Automatically adjust gain
sensitivity = 100             # Gain, 1-300
lower_cutoff_hz = 50          # 10-1000
higher_cutoff_hz = 10000      # 1000-20000; must exceed lower_cutoff_hz

[ui]
header = "full"               # full or compact
volume_display = "both"       # meter, percent or both
rating_style = "five"         # five, one or off
mode_flags = "icons"          # icons or words
icons = "nerd"                # nerd or ascii
art_pct = 40                  # Queue art pane width, %; 0 = hidden
art_square = true             # Keep album art square
art_metadata = false          # Show title, artist and album under the cover
art_pad_px = 1                # Padding around album art, in pixels
visualizer_pct = 50           # Visualizer height, % of queue column; 0 = hidden
visualizer_mode = "adaptive"  # adaptive or spread
visualizer_bars = 20          # Maximum bars in spread mode
visualizer_anchor = "gap"     # bar or gap
visualizer_bar_width = 3      # Minimum bar width, in cells
visualizer_bar_gap = 1        # Minimum gap between bars, in cells
queue_columns = ["title", "artist", "album", "len"]  # Also track, year and codec
column_weights = [30, 24, 46] # Title, Artist and Album widths; 0 = hidden
playlist_numbering = "position"  # position or none
album_sort = "year"           # year, year_desc or title
release_types = true          # Group an artist's albums: Albums, Singles & EPs, Compilations, …
scrolloff = 4                 # Rows kept visible beyond the cursor
auto_follow = true            # Keep the playing track at the top of the Queue
center_cursor = true          # Centre cursor when jumping to the playing track
prev_restart_secs = 3         # `<` restarts a track played longer than this; 0 always goes back
preview_tracks = 500          # Tracks loaded for playlist previews; 0 = disabled
preview_debounce_ms = 150     # Delay before loading a playlist or station preview
confirm_playlist_over = 1000  # Confirm before queueing larger playlists; 0 = disabled
restore_queue = true          # Bring the queue back, paused, on the next start
check_for_updates = false     # Say when a newer release is out, checked once per start

[theme]
name = "default"              # See themes.md for available themes
```

`[keys]` is covered in [keys.md](keys.md), and the remaining `[theme]` settings are in [themes.md](themes.md).

Invalid or out-of-range values are reported by `shmc config --check` and replaced with their defaults.

### Plex

With `report_playback = true`, shmc reports what it plays to Plex, so play counts, last played and smart playlists include it. A track counts once it has played for 30 seconds, or 90% of a shorter track.

With `allow_writes = true`, shmc can rate tracks, save and edit playlists, and start radio, which creates play queues on the server.

### mpv

shmc starts mpv with `--no-config`, so your `mpv.conf` and scripts aren't loaded. Pass options through `mpv.extra_args` instead.

If `mpv.path` is a script, it must leave its open file descriptors to mpv, because shmc talks to mpv through one of them. A shell script that runs `exec mpv "$@"` does.

`--log-file` is ignored in `extra_args` because mpv logs stream URLs containing your Plex token.

`loudness_leveling` evens out loudness with Plex's own analysis, which needs Plex Pass. `track` brings every track to the same level; `album` moves each album as a whole, so its quiet and loud songs keep their difference. The gain never lifts a track's peak past full scale, and tracks Plex hasn't analysed play as they are. It needs mpv 0.38 or newer built with Lua: shmc gives mpv a small script of its own for it, while your mpv scripts stay off. `--replaygain`, which reads tags in the files, still works through `extra_args`.

### Album art and visualizer

With `album_art.backend = "auto"`, shmc tries Kitty, iTerm2, Sixel and half-block graphics, in that order.

A lower `album_art.max_size_px` makes large covers draw faster. With Kitty graphics the terminal scales the cover back up, so it keeps its size but is less sharp; with the other protocols it is drawn smaller.

Set `backend = "none"` or `art_pct = 0` to hide album art and give the Queue more space. Set `cava.enabled = false` or `visualizer_pct = 0` to hide the visualizer.

The desktop's media controls (Now Playing in Control Center on macOS, MPRIS on Linux) show the title, artist, album and cover from Plex. On macOS, `--demuxer` or `--access-references` in `mpv.extra_args` brings back the artist and album from the file's tags. Without them, a `[protocol.http]` or `[protocol.https]` profile in a file you pass with `--include` has no effect on macOS. The cover needs album art to be on and `album_art.cache_mb` above 0.

The visualizer's bar width and gap are minimums. Narrow panes show fewer bars rather than shrinking them.

- **adaptive:** Shows as many bars as fit, up to cava's limit of 96. Bars widen once all fit.
- **spread:** Shows up to `visualizer_bars`, then widens the bars or gaps according to `visualizer_anchor`.

`cava.style` controls bar movement. `smooth` is calmer, `snappy` is faster, and `custom` uses the individual settings below it. Changes take effect the next time cava starts.

### Saved queue

With `restore_queue = true`, shmc saves the queue every 30 seconds while it changes and on quit, with the playing track, its position and the shuffle, repeat, single and consume modes. The next start brings it back paused at the same place. Tracks removed from the library are left out, and a radio comes back as its tracks without adding more.

### Update check

With `check_for_updates = true`, shmc asks GitHub's API (api.github.com) for the latest release once per start, sending only its version in the user agent. When a newer release is out, the status line says so for 10 seconds. It never downloads anything; run `shmc update` for that. Startup doesn't wait for the answer, and nothing is shown when GitHub can't be reached.

### Queue columns

`queue_columns` controls which columns appear in the Queue and their order.

`column_weights` sets the relative widths of Title, Artist and Album in the Queue, Playlists and Search tables. The values don't need to add up to 100, but at least one must be above 0. Other columns use the space they need.

When the terminal is too narrow, columns are removed in this order: `codec`, `year`, then `track`.

The `/` filter still searches title, artist and album, even when those columns are hidden.

## Visualizer audio source

When `cava.source` is empty, cava uses the platform's default audio source:

- **Linux:** PipeWire monitor of the default output, falling back to PulseAudio.
- **macOS:** Core Audio tap. Requires macOS 14.2+ and cava 1.0+.

On macOS, the terminal running shmc needs **System Audio Recording** permission:

1. Open System Settings → Privacy & Security → Screen & System Audio Recording.
2. Enable your terminal, or add it with `+` if it isn't listed.
3. Quit and reopen the terminal.

`shmc config --check` reports when permission is missing.

If the Core Audio tap isn't available, use a loopback device instead:

```sh
brew install --cask blackhole-2ch
```

In Audio MIDI Setup, create a Multi-Output Device with your speakers first and BlackHole 2ch second. Set it as your system output, then configure:

```toml
[cava]
source = "BlackHole 2ch"
```

To see cava's configuration and errors, print its files while the visualizer is on. They are removed when cava stops.

```sh
# macOS
cat ~/Library/Caches/shmc/cava/*

# Linux
cat ~/.cache/shmc/cava/*
```

## Files

| | macOS | Linux |
|---|---|---|
| Config | `~/.config/shmc/` | `~/.config/shmc/` |
| Cache (album art) | `~/Library/Caches/shmc/` | `~/.cache/shmc/` |
| Logs (`shmc.log`, `mpv.log`) | `~/Library/Logs/shmc/` | `~/.local/state/shmc/` |
| Saved queue (`queue.json`) | `~/Library/Application Support/shmc/` | `~/.local/state/shmc/` |

With `report_playback` or `allow_writes` on, `client-id` beside the config file identifies shmc to Plex. Audio is never written to disk. Album art is cached up to `album_art.cache_mb`, with least recently used covers removed first.

`shmc.log` rotates at 2 MB. `mpv.log` is replaced on each start. The Plex token is stripped from both logs before they're written and when displayed by `shmc log`.

The saved queue holds rating keys and modes, never the token.

Cache, log and saved queue directories use permissions `700`, and files use `600`.

## Command line

```sh
shmc                  # Start the player
shmc config           # Check and edit settings
shmc config --check   # Run checks only
shmc config --list    # List settings and defaults
shmc setup            # Run setup again
shmc cache            # Show the cache size and log location
shmc cache clear      # Clear cached album art
shmc log [N]          # Show the last N log lines (60 by default)
shmc --version        # Show version and build commit
shmc --config FILE    # Use another config file
```

Unknown commands and options are rejected before execution, with suggestions for likely typos (e.g. `shmc confg`).

Exit codes:

- `0`: Success.
- `1`: Error, failed `--check`, unexpected mpv exit or unreadable keyboard input.
- `2`: Invalid command or arguments.
- `128 + n`: Process stopped by signal `n`.
