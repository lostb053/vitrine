<p align="center"><img src="assets/icon.png" width="128" alt="Vitrine icon: a lit glass cabinet with a play button inside"></p>
<h1 align="center">Vitrine</h1>
<p align="center">A lit cabinet for the films and shows on your own drives.</p>
<p align="center">
  <a href="https://github.com/lostb053/vitrine/actions/workflows/build.yml"><img src="https://github.com/lostb053/vitrine/actions/workflows/build.yml/badge.svg" alt="Build"></a>
  <a href="https://github.com/lostb053/vitrine/releases/latest"><img src="https://img.shields.io/github/v/release/lostb053/vitrine" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
</p>

Vitrine is a Windows app that turns folders of video files into browsable shelves and plays them with [mpv](https://mpv.io) inside the same window. It has no server, account or streaming, and no browser engine.

![A shelf of films in lit rows](assets/pictures/shelf.webp)

> **Status:** early. It works, but expect rough edges.

## Download

Run `Vitrine-Setup-<version>.exe` from the [latest release](https://github.com/lostb053/vitrine/releases/latest). It needs no administrator. The program isn't signed, so Windows may warn about it: choose **More info > Run anyway**.

To update, open **Settings > Updates and backup** and choose **Check for updates**. Vitrine only looks when you ask, or once a week if you turn that on there. It downloads a new version only when you say so, and asks again before it restarts. **Changelog**, just below it, shows what's new in each version.

## What it does

**Shelves**
- Each tab pools any number of folders across any number of drives.
- View covers, or spines whose thickness shows runtime or size.
- "I have 45 minutes" dims everything that doesn't fit.
- Watched titles stand behind frosted glass, which clears when you point at one or select it.
- Unplugged drives stay on the shelf behind frosted glass too. Drives are recognised by volume, not letter.
- **This week** shows, day by day, which episodes came in, which are still to come, and which ones you don't have.
- **Find a line** (Ctrl+L) searches what was said in everything you've watched and plays it from there. Lines come from the subtitles and stay on your PC. Subtitles that are pictures can't be searched.
- **Drives** shows every drive as a cabinet: how full it is, what is on it, and when an unplugged one was last seen.

![One week as seven lit columns, with what came in and what is still to come](assets/pictures/week.webp)

**Matching**
- Titles come from Sonarr and Radarr if you use them, then TMDB, AniList and TVmaze. You can change that order in **Settings > Library**.
- Run as many Sonarrs and Radarrs as you like. Each title remembers which one manages it.
- Episode lists of shows that are still airing refresh once a day, also for matches made by hand.
- Uncertain matches are marked for you to check. A match made by hand is never replaced, and Vitrine asks before a new poster takes the place of one you chose.
- Vitrine learns from the matches you make by hand, so the next file with a name like that is recognized. Undo in Activity makes it forget one.

**Playing**
- The play button above a shelf queues everything on it, in the order you see, and goes on where that shelf was left. A title you add takes its place in the row without moving yours.
- Play queues the whole show from where you left off, with films and specials where they came out. Drag one to watch it somewhere else, or use its menu or Ctrl and the arrow keys.
- When the next episode is missing or on an unplugged drive, Vitrine says so and offers the next one that is there.
- Every episode is tracked separately. What you've watched belongs to the episode, not to the file, so a better copy or one you add again later is still marked. Skipping to the end doesn't count as watching.
- Press K in the player for a list of its keys. They are also in [KEYS.md](KEYS.md).
- The mouse wheel changes what it is over: the volume, speed, audio, subtitles or chapter. Anywhere else it goes back or forward 5 seconds.
- Press I for the media info: picture, sound, subtitles, file, and how playback is going.
- Press C where a scene starts and again where it ends, and it's saved as a video of its own, beside the film and in its original quality. It can start a few seconds before your mark, because an exact copy can only begin at certain frames.
- A small card says when a film has a scene during or after the credits. This needs a TMDB key.
- In full screen, the screen's refresh rate can follow the film, and HDR can be turned on for HDR films. Both are in **Settings > Video** and off at first.
- Seek thumbnails, chapters, skip intro (when the file's chapters mark it), and audio and subtitle languages remembered per show.

![A show with its films and specials in watching order](assets/pictures/show.webp)

**Looking after files**
- Drag a title to another drive to move it. Vitrine copies everything, reads the copies back to check them, and only then removes the originals. If you move several, the originals stay until all are copied, so you can still take one back. You can cancel at any time, and an unplugged drive or a crash half way loses nothing.
- Delete and rename from the app, one title or many: Ctrl-click or Shift-click to select, or right-click for a menu. Scenes saved from a title are deleted with it. Deletes go to the Recycle Bin, and you are warned when Windows can't keep a file there.
- An activity log records each change, with undo where possible.

![Four drives as cabinets, with a title being dragged to another](assets/pictures/drives.webp)

The titles and posters in these pictures are made up.

## Requirements

- 64-bit Windows 11 (developed and tested there)
- mpv, copied from your installed one the first time or downloaded from Settings
- `ffprobe`, part of [FFmpeg](https://ffmpeg.org), for runtimes and formats, and `ffmpeg` in the same folder for saving scenes
- Optional: a free [TMDB](https://www.themoviedb.org/settings/api) key, needed for movie posters unless Radarr is connected

## Where things are kept

Everything lives in `%LOCALAPPDATA%\Vitrine`: the library database, posters, backups and `mpv-config`. For a portable copy, put a folder named `data` next to `vitrine.exe`. Keep that copy somewhere only you can write to, because the player runs the scripts in its `mpv-config`.

Vitrine's mpv is separate from your normal one. Edit `mpv.conf`, `input.conf`, `scripts` and `script-opts` as usual, in Settings or on disk. `vitrine.conf` is written by the settings page, so don't edit it by hand. "Reset player to defaults" backs the folder up first.

API keys are encrypted for your Windows account in the local database and its backups. On another PC or account, paste them again. Backups made before version 1.2.12 still hold them unencrypted. Titles are sent to the lookup services listed above, and update checks and the changelog contact GitHub. The [privacy policy](PRIVACY.md) has the details.

## Building

You need [Rust](https://rustup.rs) and Microsoft's C++ build tools with a Windows SDK.

```powershell
cargo test
cargo build --release
```

The installer is made with [Inno Setup](https://jrsoftware.org/isinfo.php). It includes Microsoft's C++ runtime from the build tools:

```powershell
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$crt = & $vswhere -latest -products * -find "VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\msvcp140.dll" | Select-Object -Last 1 | Split-Path
ISCC.exe /DExe="<full path to vitrine.exe>" /DOut="<output folder>" /DCrt="$crt" installer.iss
```

GitHub Actions runs the same steps on every pull request. To publish a release, set the version in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, add a section for it to `CHANGELOG.md`, commit, then push a matching tag such as `v1.0.0`.

| Path | Contents |
| --- | --- |
| `src/parse.rs` | Reads titles, seasons and episodes from file names |
| `src/scan.rs`, `src/worker.rs`, `src/hands.rs` | Indexing, change detection, background work, and how much of it runs at once |
| `src/names.rs` | Learns names from matches made by hand |
| `src/web.rs`, `src/meta.rs`, `src/arr.rs`, `src/lists.rs` | Online lookups, posters and episode lists |
| `src/player.rs`, `src/mpv.rs`, `src/track.rs` | Playback, mpv control, watch tracking |
| `src/scenes.rs`, `src/stings.rs`, `src/screen.rs` | Saved scenes, scenes in the credits, refresh rate and HDR |
| `src/week.rs`, `src/lines.rs` | This week, and searching subtitles |
| `src/history.rs` | What was watched, kept by episode |
| `src/order.rs`, `src/next.rs`, `src/run.rs` | Watching order, what comes next, and where a shelf was left |
| `src/moving.rs`, `src/disks.rs` | Moving titles between drives |
| `src/ops.rs` | Delete, rename and undo |
| `src/update.rs`, `src/changelog.rs` | Updates of mpv and Vitrine, what's new in each version, and the privacy policy |
| `src/secret.rs` | Encrypts the API keys |
| `ui/` | Interface, written in Slint |
| `assets/mpv/` | Default player config and overlay |

After changing a file in `assets/mpv`, add its checksum to `SHIPPED` in `src/update.rs`, so that later versions recognise it. A test prints the line.

After changing dependencies, bring the third-party licence list up to date. The tests fail if it is behind.

```powershell
$env:UPDATE_LICENCES=1; cargo test --test licences
```

## Licence

Vitrine is under the [MIT licence](LICENSE). The libraries built into it keep their own, listed in [assets/third-party.txt](assets/third-party.txt) and in **Settings > About**.

[mpv](https://github.com/mpv-player/mpv) and [FFmpeg](https://ffmpeg.org) are separate programs under the GPL and LGPL. They aren't included: Vitrine copies your own mpv, or downloads the [shinchiro build](https://sourceforge.net/projects/mpv-player-windows/) that this version was tested with, when you ask.

## Credits

This product uses the TMDB API but is not endorsed or certified by TMDB. Show data also comes from [TVmaze](https://www.tvmaze.com) (CC BY-SA) and [AniList](https://anilist.co).

[<img src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" alt="Made with Slint" height="80">](https://slint.dev)
