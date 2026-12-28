# Changelog

What's new in each version, newest first. The text of a release is taken from here.

## 1.6.1

**Changed**
- **The shelf lets go of a poster.** When the pointer leaves, the last poster no longer stays lifted and lit, and the line at the bottom clears. With the arrow keys, the first press shows where you are.

## 1.6.0

**New**
- **See the poster large.** Click the poster on the page of a film or show to see all of it, as large as the window allows. Click again or press Esc to close it. To pick another one, point at the poster and click "Change poster" at its lower edge.
- Posters are kept in a higher resolution for this. For titles that are on the shelf already, Vitrine fetches the larger picture the first time you open it.

**Under the hood**
- All libraries are up to date, and those that only Linux needs are no longer listed where that was possible.

## 1.5.1

**Fixed**
- In the player's list of keys, the `<` and `>` keys now show as `<` and `>` (and `Shift <` / `Shift >`) instead of `< ,` and `> .`.

## 1.5.0

**New**
- **Watched titles are frosted.** On the shelf, a cover you've watched stands behind frosted glass that says "Watched". The glass clears when you point at the cover or select it. Spines keep their tick, because the glass would hide their titles.
- **Media info.** Press I in the player to see the resolution, HDR, codecs, bitrates, languages and file size, and whether frames are being dropped. It stays open while the film goes on. Press I again or Esc to close it.
- **All keys at a glance.** Press K in the player for a list. If you changed keys in `input.conf`, it shows yours.
- **The mouse wheel does more.** Over the seek bar it goes back and forward, and over the speed, audio, subtitles and chapters buttons it changes them. Pointing at one of those buttons shows what it's set to. Everywhere else it's still the volume.

**Changed keys**
- Page Up goes to the previous chapter and Page Down to the next one. It was the other way round.
- `,` and `.` (the keys with `<` and `>`) go to the previous and next video. With Shift they go one frame back or forward, which is what they did without it before.
- Tab skips the intro, and the button says so: "Press Tab to skip intro". It was I before.
- If you edited `input.conf` yourself, Vitrine leaves your file alone, so add the new keys there or use "Reset player to defaults".

## 1.4.4

**Better**
- **Match once.** When you match a title by hand, Vitrine learns what its files are called. The next episode is then recognized without asking, also if its number isn't marked, the season is another one, or the title was off the shelf in between. Files like it that already have cards of their own join the title. Matches you made before this version count too. Activity shows what was recognized this way, and Undo there makes Vitrine forget it.
- **Shelves remember where you were.** The play button above a shelf goes on where that shelf was left, also after you sort it another way. If a title was deleted, it's left out and the rest goes on. If a new title is on the shelf, it starts from the beginning. New episodes of a show that's already there don't count as a new title. The first time you play a shelf with this version, it starts from the beginning.
- "Fix match" lists both films and shows, and says which is which.

**Fixed**
- Above 100%, the whole volume bar changed colour at once. It now fills a second time in the accent colour, up to the loudest volume you allow in Settings.

## 1.4.0

**New**
- **Play a shelf.** The round play button above a shelf queues everything on it, in the order you see, with all episodes of every show. It goes on from what you watched last on that shelf. After a search, it plays what was found. Titles on unplugged drives are left out, and each title keeps its own audio and subtitle languages.

## 1.3.0

**New**
- **Changelog.** Read what's new in each version inside Vitrine, in Settings > Updates and backup or Settings > About. The notes come from GitHub when you open the page. Without a connection you see the ones that came with your version.
- **Privacy policy.** What Vitrine keeps on your PC, what it sends and to whom, in Settings > About.

## 1.2.12

**Better**
- The Sonarr, Radarr and TMDB keys are now encrypted in your library and in new backups, so only your Windows account can read them. If you move the library to another PC or go back to an older Vitrine, paste the keys again. Backups made before this version still have them readable.
- Vitrine only talks to Sonarr and Radarr at the address you gave. If one of them points to another machine, the connection test in Settings says so.
- `ffprobe`, `ffmpeg` and mpv are only looked for in fixed folders.
- Dates are worked out by a library that is still maintained.
- Releases are built from scratch every time.
- The previous installer is checked before it's used to test an update.

## 1.2.6

**Fixed**
- Moving a title didn't change its folder in Sonarr or Radarr if they have a URL base (such as `/sonarr`) that's missing from the address in Vitrine. Vitrine now follows them there. Deleting a title from them and asking for a rescan failed for the same reason.

## 1.2.5

**Fixed**
- The "Find a line" button was cut off when Vitrine opened in full screen.
- With spines in a small window, the switch between covers and spines ran off the edge.

## 1.2.4

**New**
- **Find a line.** Search what was said in everything you've watched, and play it from there. The lines are read from the subtitles and stay on your PC. Subtitles that are pictures can't be searched.
- **This week.** Shows which episodes came in, which air on which day, and which ones you don't have yet.
- **Save a scene.** Press C where it starts and again where it ends. It's saved beside the film, in its original quality and with all its sound and subtitles. It can start a few seconds before your mark. This needs `ffmpeg.exe` beside `ffprobe.exe`. Deleting a title deletes its saved scenes too.
- **Scenes in the credits.** Near the end of a film, a small card says if there's a scene during or after the credits. This needs a TMDB key.
- **Match the screen to the film.** In full screen, the refresh rate can follow the film, and HDR can be turned on for HDR films. Both are off until you turn them on in Settings > Video.

**Better**
- When you move several titles, the originals of all of them stay until the last one is copied. Until then you can take any of them back: drag it back, or use "Undo the move" in its menu.
- Two titles can swap drives, even if there isn't room for both at once.
- If an original changes while its copy waits, the copy isn't used.

**Fixed**
- Titles on their way to another drive were drawn twice as big as they are.

## 1.1.0

**New**
- **Watch order.** Films and specials sit among the seasons, where they came out. Drag one to watch it somewhere else, and Play follows.
- **Drives.** Every drive is a cabinet that looks as full as it is. Drag a title to another drive to move it. The copies are checked before the originals go.
- One switch for all motion, in Settings > Look.

**Fixed**
- You can use more than one Sonarr and Radarr. Each title remembers which one manages it.
- Episode lists refresh when an episode has no name yet or the show is still airing.
- Continue says when the next episode is missing or on an unplugged drive, and offers the next one that's there.

## 1.0.5

**New**
- Select several titles and delete or mark them together.
- Right-click a title for a menu.
- Choose which source of details comes first, in Settings > Library.
- `[` and `]` change the speed.
- The licences of everything built into Vitrine are in Settings > About.

**Fixed**
- Checking for updates asks before it installs, and Vitrine opens again afterwards.
- The installer brings Microsoft's C++ runtime, which a fresh Windows may not have.

## 1.0.0

The first version: shelves of films and shows from any number of drives, details from Sonarr, Radarr, TMDB, AniList and TVmaze, playing with mpv in the same window, and deleting and renaming with undo.
