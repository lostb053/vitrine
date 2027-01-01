# Changelog

What's new in each version, newest first. The text of a release is taken from here.

## 1.8.31

**Changed**
- The season blocks on a show's page fill the whole row.

**Fixed**
- "Pick something to watch" above the shelf is as wide as its contents again. In a wide window 1.8.29 pulled it apart.

## 1.8.29

**Changed**
- When several things need a look, such as matches, posters and a new version, the line below the shelf has one button that lists them. They used to push each other out of the window.
- The season blocks on a show's page stay, and the strip of episodes below them is gone. It repeated the list.
- Hardware decoding has a new choice, "Automatic", which is what it did before.
- The changelog is listed once in Settings, under About.
- One name for each thing. Films are movies everywhere, a drive is connected or not connected, "Show in folder" does the same for titles and files, and "Player files" are no longer also called config.
- Clearer names in Settings: "Glow behind posters", "Keep subtitle lines for Find a line", "Another Sonarr" and "Saved API keys".
- The time you have and "Pick for me" are one group above the shelf.
- "Delete season" is red, like every other delete.

**Fixed**
- Hardware decoding stays off for 4K video if you turned it off, and "Safe copy" counts for it too.
- Tab also reaches "Mark season watched", "Delete season" and the file paths.
- Messages that sent you to parts of Settings that don't exist now give the right name.
- The arrows that move a shelf in Settings stay inside their card when the window is small.
- The empty Activity page no longer leaves out most of what it lists.

Inside, the code is now formatted in the usual way, sorted into folders, and rid of a few unused parts.

## 1.8.0

**New**
- **Look something up without losing your place.** The arrow at the top left of the player brings the shelf back, and the video waits below it, small and paused. Click it and it's large again and plays on. Play something else and that takes its place.
- **Put the queue in another order.** Open Queue or Episodes in the player and drag a video up or down. The new order lasts until the player closes.

**Changed**
- Opening and closing a video feels like one window. The video slides in over the shelf once it has a picture, and slides out again when you close it. With animations off, it's simply there.
- The cross in the player closes the player. It used to close Vitrine.

**Fixed**
- Dragging along the time and volume bars follows the mouse. With a current mpv, the drag ended as soon as the mouse moved.

## 1.7.0

**New**
- **Your watch history belongs to the episode.** It used to belong to the file. Now a better copy, a file you add again later or a second copy on another drive is already marked, and removing a shelf or folder doesn't lose anything. Vitrine keeps a copy of your library as it was before in the backups folder.
- **A playing shelf keeps your place** when you add a title to it. It no longer starts from the beginning.
- **A new shelf asks what it holds** before you add folders. No names are looked up online before you've chosen.
- **Look for updates once a week**, if you turn it on in Settings, Updates and backup. The shelf then says when a new version is out. Nothing is downloaded until you say so.
- **You decide about posters.** If you chose a poster yourself and another one turns up, Vitrine shows both and asks which one you want.
- **Always update player files**, off at first. With it on, Vitrine's newer player files replace the ones you edited, and yours go to the backups folder.
- **An Options button in the player**, with what used to need a key or mpv's own menu: fill the screen, the aspect ratio, colour bands, a picture of the video, sound output, the timing of sound and subtitles, second subtitles, repeat, media info and the keys.
- **A menu for episodes and files.** Right-click one, or press the menu key.

**Changed**
- One click plays an episode. Enter opens or plays what is lit, in Drives as well.
- Everything can be reached with Tab, and a ring shows where you are. Esc always closes what is open. Ctrl+F searches from every page, and Down or Enter goes to the first result.
- Updates to mpv now bring the version that this Vitrine was tested with, checked against a checksum built into Vitrine, instead of whatever came out last. They come from shinchiro's builds, one of those that mpv.io links to. A newer mpv you already have stays.
- Updates download while you go on. Vitrine waits until nothing is playing, moving or being saved before it asks to restart.
- Scanning, looking up titles, episode lists and reading runtimes run side by side, up to four at a time, so a new folder shows up sooner.
- In the player, the mouse wheel goes back or forward 5 seconds. Over the volume bar or the speaker it changes the volume. A right click on the speed sets it back to normal. Anywhere else it plays or pauses, like a left click on the picture.
- The volume bar in the player goes up to the loudest volume you allow, with a notch at 100%.
- `-` and `+` change the speed in the player, because `[` and `]` are hard to reach on many keyboards. The list of keys shows the keys as you press them.
- Shelves are moved with the same arrows as the sources, and the sort menu opens under its button.

**Fixed**
- Renaming, moving or deleting "Dune" no longer takes the subtitles of "Dune Part Two" along.
- When a service doesn't answer or there's no internet, titles are tried again after a few minutes instead of a week. Vitrine also keeps to the pace each service allows.
- Files that are still being copied or downloaded are read once they're complete, and one that couldn't be read gets more chances.
- When something changes in one folder, only that folder is scanned again, so the other drives can sleep.
- What you type in Settings is saved when you go to another page or close Vitrine. Player files ask whether to save.
- A player file that isn't plain text is no longer shown as empty, and saving always goes to the file you opened.
- Player files you never edited are always recognised, so they keep getting updates.
- "Skip intro" and the next episode card no longer fall for chapter names that only contain such a word.
- Settings warn when a Sonarr or Radarr address would send its key over the internet unencrypted, and offer to remove old backups in which your keys can still be read.
- Settings refuse numbers that make no sense, and Vitrine no longer freezes for a moment when it renames, prepares to delete or opens Updates and backup.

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
