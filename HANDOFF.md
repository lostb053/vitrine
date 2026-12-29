# Handoff: audit of 1.6.1 and version 1.7.0

State on 29 December 2026. Branch `audit-decisions`, pull request 18. Not merged and not released; both wait for the owner's word. This file can be deleted before the release.

## Where things stand

| | |
| --- | --- |
| Done | Findings 1 to 21, 23 and 24, the four decisions below, and the player's mouse controls |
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
| 21 | Any change scans every drive again | Only the folder that changed is scanned, also for files still being copied (`Changed` in `src/worker.rs`) |
| 22 | Updates are only as safe as the GitHub account | Open, see below |
| 23 | The same goes for mpv's builds | Each Vitrine version names one build and its checksum (`MPV` in `src/update.rs`) |
| 24 | API keys can travel unencrypted | A note under such an address (`arr::exposed`), and a button to remove old backups with readable keys |

## Decisions by the owner

- History per episode, a playing shelf keeps its place, a new shelf asks what it holds before names go online, and an optional weekly update check that is off at first.
- 7: ask, and let the person pick the new or the current poster.
- 8: also an option that updates player files even if they were edited, off at first.
- 20: several workers, four at most.
- 22: no builds that have to be signed by hand.
- Player: the wheel goes back or forward 5 seconds, a right click plays or pauses, and a right click on the speed resets it. Chosen along with that: the wheel changes the volume over the volume bar and speaker, and a left click still plays or pauses too. mpv's own right-click menu is replaced by an Options button.

## Notes

- **mpv:** zhongfly's builds are deleted after 30 days, so a fixed one can't be named there. The builds of shinchiro, one of those mpv.io links to, go back years on SourceForge. For a newer mpv, test that build and change name and checksum in `MPV`.
- **Mouse in the player:** the commit "The mouse in the player" also holds most of finding 21.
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
- [ ] Updating mpv from Settings, and going back to the previous one
- [ ] A change in one folder leaves sleeping drives asleep
