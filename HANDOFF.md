# Handoff: audit of 1.6.1 and version 1.7.0

State on 29 December 2026. Branch `audit-decisions`, pull request 18. Not merged and not released; both wait for the owner's word. This file can be deleted before the release.

## Where things stand

| | |
| --- | --- |
| Done | Findings 1 to 20, the four decisions below, and the player's mouse controls |
| Agreed, not started | 21, 23 and 24 |
| Not wanted if it means signing by hand | 22 |
| Last commit with every check passed on real Windows | `33d264b` |

## The audit

Numbers are those of the audit. "Now" is what 1.7.0 does.

| No. | Finding in 1.6.1 | Now |
| --- | --- | --- |
| 1 | A better copy of an episode loses its watched mark | History belongs to the episode (`src/history.rs`) |
| 2 | Deleting, renaming or moving a film can take another film's subtitles along | Side files go with the video whose name fits best |
| 3 | No internet counts as "not found" for a week | Only real answers count. Requests are paced for each service, and silence is retried after minutes (`src/web.rs`) |
| 4 | Unsaved settings and player files are lost without a word | Fields are saved when left. Player files ask |
| 5 | Saving a player file can overwrite another one | Files are found by name. Unreadable ones open read-only |
| 6 | An update closes Vitrine as soon as it's downloaded | It waits until nothing plays, moves or saves, then asks |
| 7 | A poster chosen by hand can be replaced | Vitrine shows both and asks |
| 8 | Player files can stop updating for good | Every shipped version is recognised (`SHIPPED` in `src/update.rs`). Option to always update, off at first |
| 9 | A file still being copied can be marked unreadable | Growing files wait, unreadable ones are retried |
| 10 to 14 | Esc, Enter, search, Tab and clicks behave differently from page to page | One rule for clicks and keys, a visible ring, menus for episodes |
| 15 | The volume bar stops at 100% | It reaches the loudest volume allowed, with a notch at 100% |
| 16 | "Skip intro" and "next video" fall for similar chapter names | Whole words only, and credits only near the end |
| 17 | The key list is wrong on some keyboards | It shows the characters that are really pressed. `-` and `+` change the speed |
| 18 | Small ones: sort menu, arrows, wording, red delete, number limits | Done, apart from the shelf picture in the readme, which still shows the old look |
| 19 | The window can freeze | Slow work runs in the background, and reading has its own connection |
| 20 | One slow job holds up all others | Up to four at a time (`src/hands.rs`, `src/worker.rs`) |
| 21 | Any change scans every drive again | **To do:** scan only the folder that changed |
| 22 | Updates are only as safe as the GitHub account | Open, see below |
| 23 | The same goes for mpv's builds | **To do:** each Vitrine version names the mpv build it was tested with |
| 24 | API keys can travel unencrypted | **To do:** a warning, and an offer to remove old backups |

## Decisions by the owner

- History per episode, a playing shelf keeps its place, a new shelf asks what it holds before names go online, and an optional weekly update check that is off at first.
- 7: ask, and let the person pick the new or the current poster.
- 8: also an option that updates player files even if they were edited, off at first.
- 20: several workers, four at most.
- 22: no builds that have to be signed by hand.
- Player: the wheel goes back or forward 5 seconds, a left click plays or pauses, and a left click on the speed resets it. Chosen along with that: the wheel changes the volume over the volume bar and speaker, a right click on the speed shows the list, and a right click elsewhere does nothing.

## Notes for what is left

- **21:** `scan::scan` takes a shelf, not a folder. The watcher in `src/worker.rs` throws away which path changed, so it has to pass on the folder. A file moved between two folders must still be recognised: it is matched with one marked missing, so both folders have to be scanned first. Scans at the start, by hand and after a rename can stay complete.
- **23:** the builds come from `zhongfly/mpv-winbuild`, which only keeps those of the last 30 days. A pinned link would therefore stop working, so the build has to be kept somewhere lasting, such as a release of this repository. mpv and FFmpeg are GPL and LGPL, so check what passing them on requires, and update the licence texts and privacy policy.
- **24:** warn for `http://` addresses outside the home network, without blocking them. Backups from before 1.2.12 can hold readable keys. Newer ones are encrypted for the Windows account.
- Changing a file in `assets/mpv` needs a new checksum at the end of its list in `SHIPPED`. A test prints it.
- DeepSource fails the pull request when a function has more than about 25 paths.

## Tests

Passed on real Windows at `33d264b`: all 137 tests, lint, build, and install, open, update and remove with the installer.

Passed elsewhere: the interface with simulated keys and clicks, the program under Wine with the software renderer, and the player's mouse controls in mpv 0.37 on Linux.

Still required before a release:

- [ ] All checks on real Windows for the newest commit
- [ ] Playing a video from Vitrine: clicks, double-click, wheel, speed, volume bar, full screen
- [ ] "Skip intro", the next episode card and saving a scene, with a real file
- [ ] Opening an existing 1.6.1 library: watched marks and places are the same as before, and `vitrine-before-1.7` is in the backups folder
- [ ] Replacing an episode with a better copy keeps it watched
- [ ] An update from 1.6.1 with the installer, with edited and untouched player files
- [ ] The poster question with a real TMDB key
- [ ] Sonarr and Radarr: rename, delete and move
- [ ] The look with the normal renderer, at 100% and 150% scaling
- [ ] 21, 23 and 24, once they are built
