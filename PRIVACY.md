# Privacy policy

Vitrine is a free, open-source Windows app by lostb053. It keeps your library on your PC. It has no account, no server of its own, no ads and no usage tracking, and it never sends anything about you or your library to its developer.

This applies to Vitrine 1.7.0 and later. Last changed on 29 December 2026.

## What is kept on your PC

Everything is in `%LOCALAPPDATA%\Vitrine`, or in the `data` folder of a portable copy:

- **Your library.** The folders you added, the names, sizes and dates of the video files in them, and the names and sizes of your drives.
- **What you watched.** How far you got, what is finished and when you last watched it, the audio and subtitle languages you picked, and where each shelf was left. This stays when a file, folder or shelf is gone, so that it's still marked if you add it again.
- **Names you matched by hand**, and the title each stands for, so files like them are recognised. They stay when the files are gone. "Undo" in Activity removes the ones it lists.
- **Details of your titles.** Descriptions, cast, ratings, episode lists, posters and backgrounds.
- **Lines from subtitles** of what you watch, so you can search them. You can turn this off or clear them in Settings > Subtitles.
- **Your settings.** Keys for TMDB, Sonarr and Radarr are encrypted for your Windows account. Backups made before version 1.2.12 still hold them unencrypted.
- **An activity log** of deletes, moves, renames and other changes, and **an error log**. Both can name your files.
- **Backups** of the library, once a day. The newest 10 are kept.

Scenes you save are put beside the movie, and screenshots on your desktop. Vitrine doesn't upload any of this.

## What is sent, and to whom

Vitrine connects to these services straight from your PC. Like any website, each of them sees your IP address, and that the request comes from Vitrine. What they do with that is up to their own privacy policies.

- **TMDB**, only if you entered a key: the key, the title and year of a movie or show, and TMDB's numbers for titles you have.
- **TVmaze**: the titles of TV shows, and its numbers for the ones it found.
- **AniList**: titles on anime and mixed shelves, any title you search for with "Fix match", and its numbers for the ones it found.
- **Picture servers** of these services, or the ones Sonarr and Radarr name: which poster or background to download.
- **Your own Sonarr and Radarr**, only if you set them up: their key, and requests about your titles. When you move or delete a title in Vitrine, it can tell them.
- **SourceForge**, only when you update mpv: a request for the file. It counts downloads, and passes the request on to one of its mirrors.
- **GitHub**, only when you check for updates, update Vitrine, or open the changelog, and once a week if you turn on "Look for updates once a week" (it's off at first): a request for the release information or the file. GitHub counts downloads, and anyone can see that number.

Titles come from the names of your files and folders. If Vitrine can't tell which part is the title, it may look up the whole name, also for a home video. The videos themselves, your watch history and the lines from subtitles are never sent to anyone.

Titles are looked up when Vitrine scans your folders, which it also does when it opens unless you turn that off. Later it asks again for some of them: titles it didn't find, shows that are still airing or have an episode without a name, movies without a known scene in the credits, and details from TMDB that are five months old. A shelf that was always set to "Files only" isn't looked up, unless you use "Fix match".

Links in Settings open in your browser, where the website's own policy applies.

## Your choices

- To send no titles at all, set a shelf to "Files only". Vitrine asks what a new shelf holds before you can add folders to it, so nothing is looked up before you've chosen.
- Remove the TMDB key, or the Sonarr and Radarr addresses, in Settings, and Vitrine stops contacting them.
- Uninstalling leaves your library where it is, in case you come back. To erase everything, delete the folder named above. Settings > Updates and backup opens it.

## Changes and questions

If this policy changes, the new text comes with the new version, and earlier ones stay visible in the history of the project on GitHub. Ask questions at [github.com/lostb053/vitrine/issues](https://github.com/lostb053/vitrine/issues). What you write there is public.
