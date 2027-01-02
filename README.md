<p align="center"><img src="assets/icon.png" width="128" alt="Vitrine icon: a lit glass cabinet with a play button inside"></p>
<h1 align="center">Vitrine</h1>
<p align="center">A lit cabinet for the movies and shows on your own drives.</p>
<p align="center">
  <a href="https://github.com/lostb053/vitrine/actions/workflows/build.yml"><img src="https://github.com/lostb053/vitrine/actions/workflows/build.yml/badge.svg" alt="Build"></a>
  <a href="https://github.com/lostb053/vitrine/releases/latest"><img src="https://img.shields.io/github/v/release/lostb053/vitrine" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-blue" alt="Licence: MIT"></a>
</p>

Vitrine is a Windows app for watching the movies and shows you already have as files. Point it at your folders, and it turns them into shelves of posters, remembers what you've watched, and plays everything in the same window with [mpv](https://mpv.io).

There is no server to run and no account to make. It doesn't stream or download movies.

![A shelf of movies in lit rows](assets/pictures/shelf.webp)

> **Status:** early. It works, but expect rough edges.

## What it does

- **Browse your collection as shelves.** Pool folders from any number of drives into tabs such as Movies, TV and Anime. Vitrine reads the file names and finds the titles, posters and episode lists for you.
- **Pick up where you left off.** Every episode is tracked, and Play carries on with the next one, with movies and specials in watching order.
- **Find something that fits.** Say how much time you have, and everything longer dims.
- **See what's new.** *This week* shows which episodes came in, which are still to come and which you're missing.
- **Search what was said.** *Find a line* (Ctrl+L) looks through the subtitles of what you've watched and plays that moment.
- **Keep your drives tidy.** Move, rename or delete titles inside the app. A move checks every copy before it removes the original, and deletes go to the Recycle Bin, with a warning when Windows can't keep a file there.
- **See what's on a drive that isn't connected.** Its titles stay on the shelf behind frosted glass.

Vitrine also works with [Sonarr](https://sonarr.tv) and [Radarr](https://radarr.video), if you use them.

| A show in watching order | Your drives |
| --- | --- |
| ![A show with its movies and specials in watching order](assets/pictures/show.webp) | ![Four drives as cabinets, with a title being dragged to another](assets/pictures/drives.webp) |

The titles and posters in these pictures are made up.

## Get started

Vitrine is made for 64-bit Windows 11. It also installs on Windows 10, but it isn't tested there.

1. **Install Vitrine.** Run `Vitrine-Setup-<version>.exe` from the [latest release](https://github.com/lostb053/vitrine/releases/latest). It isn't signed, so Windows may warn you: choose **More info > Run anyway**.
2. **Add your folders.** Vitrine offers to set up shelves if it finds media folders. Otherwise, choose **Add a shelf**, say what it holds, and pick its folders.
3. **Get the player.** If mpv is already installed, Vitrine makes its own copy. If not, choose **Settings > Updates and backup > Update mpv**.
4. **Add the extras you want.**
   - A free [TMDB key](https://www.themoviedb.org/settings/api), in **Settings > Library**, brings in movie posters. You don't need it if you use Radarr.
   - [FFmpeg](https://ffmpeg.org) shows runtimes and video formats, makes subtitles searchable, and saves scenes. If Vitrine doesn't find it, set the location of `ffprobe` in **Settings > Library**.

Then click a title and press play. In the player, press **K** to see all its keys, or read [KEYS.md](KEYS.md).

## Your data

Your library, watch history and settings stay on your PC, in `%LOCALAPPDATA%\Vitrine`. To find posters and episode lists, Vitrine sends titles to TVmaze and AniList, and to TMDB if you added a key. Set a shelf to **Files only** to send nothing for it. The [privacy policy](PRIVACY.md) has the details.

The player has its own mpv settings, separate from any mpv you already use. Change them in **Settings > Player files**.

For a portable copy, put a folder named `data` next to `vitrine.exe`, somewhere only you can write to.

## More

- [What's new in each version](CHANGELOG.md)
- [How much processor and memory it needs](docs/resources.md)
- [Report a problem or ask a question](https://github.com/lostb053/vitrine/issues)
- [Build it yourself](CONTRIBUTING.md)

## Licence

Vitrine is under the [MIT licence](LICENSE). The libraries built into it keep their own, listed in [assets/third-party.txt](assets/third-party.txt) and in **Settings > About**.

[mpv](https://github.com/mpv-player/mpv) and [FFmpeg](https://ffmpeg.org) are separate programs under the GPL and LGPL. They aren't included: Vitrine copies your own mpv, or downloads the [shinchiro build](https://sourceforge.net/projects/mpv-player-windows/) that this version was tested with, when you ask.

## Credits

This product uses the TMDB API but is not endorsed or certified by TMDB. Show data also comes from [TVmaze](https://www.tvmaze.com) (CC BY-SA) and [AniList](https://anilist.co).

[<img src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" alt="Made with Slint" height="80">](https://slint.dev)
