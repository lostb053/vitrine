<p align="center"><img src="assets/icon.png" width="128" alt="Vitrine icon: a lit glass cabinet with a play button inside"></p>
<h1 align="center">Vitrine</h1>
<p align="center">A lit cabinet for the films and shows on your own drives.</p>

Vitrine is a Windows app that turns folders of video files into browsable shelves and plays them with [mpv](https://mpv.io) inside the same window. It has no server, account or streaming, and no browser engine.

> **Status:** early. It works, but expect rough edges.

## What it does

**Shelves**
- Each tab pools any number of folders across any number of drives.
- View covers, or spines whose thickness shows runtime or size.
- "I have 45 minutes" dims everything that doesn't fit.
- Unplugged drives stay on the shelf behind frosted glass. Drives are recognised by volume, not letter.

**Matching**
- Titles come from Sonarr and Radarr if you use them, then TMDB, AniList and TVmaze.
- Uncertain matches are marked for you to check. A match made by hand is never replaced.

**Playing**
- Play queues the whole show from where you left off, with films in their place between seasons.
- Every episode is tracked separately. Skipping to the end doesn't count as watching.
- Seek thumbnails, chapters, skip intro (when the file's chapters mark it), and audio and subtitle languages remembered per show.

**Looking after files**
- Delete and rename from the app. Deletes go to the Recycle Bin, and you are warned when Windows can't keep a file there.
- An activity log records each change, with undo where possible.

## Requirements

- 64-bit Windows 11 (developed and tested there)
- mpv, copied from your installed one the first time or downloaded from Settings
- `ffprobe`, part of [FFmpeg](https://ffmpeg.org), for runtimes and formats
- Optional: a free [TMDB](https://www.themoviedb.org/settings/api) key, needed for movie posters unless Radarr is connected

## Where things are kept

Everything lives in `%LOCALAPPDATA%\Vitrine`: the library database, posters, backups and `mpv-config`. For a portable copy, put a folder named `data` next to `vitrine.exe`.

Vitrine's mpv is separate from your normal one. Edit `mpv.conf`, `input.conf`, `scripts` and `script-opts` as usual, in Settings or on disk. `vitrine.conf` is written by the settings page, so don't edit it by hand. "Reset player to defaults" backs the folder up first.

API keys are stored unencrypted in the local database and its backups. Titles are sent to the lookup services listed above, and update checks contact GitHub.

## Building

You need [Rust](https://rustup.rs) and Microsoft's C++ build tools with a Windows SDK.

```powershell
cargo test
cargo build --release
```

The installer is made with [Inno Setup](https://jrsoftware.org/isinfo.php):

```powershell
ISCC.exe /DExe="<full path to vitrine.exe>" /DOut="<output folder>" installer.iss
```

GitHub Actions runs the same steps on every pull request. To publish a release, set the version in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, commit, then push a matching tag such as `v1.0.0`.

| Path | Contents |
| --- | --- |
| `src/parse.rs` | Reads titles, seasons and episodes from file names |
| `src/scan.rs`, `src/worker.rs` | Indexing, change detection, background work |
| `src/meta.rs` | Online lookups and posters |
| `src/player.rs`, `src/mpv.rs`, `src/track.rs` | Playback, mpv control, watch tracking |
| `src/ops.rs` | Delete, rename and undo |
| `ui/` | Interface, written in Slint |
| `assets/mpv/` | Default player config and overlay |

## Credits

This product uses the TMDB API but is not endorsed or certified by TMDB. Show data also comes from [TVmaze](https://www.tvmaze.com) (CC BY-SA) and [AniList](https://anilist.co).

[<img src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" alt="Made with Slint" height="80">](https://slint.dev)
