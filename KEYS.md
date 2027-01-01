# Keys in Vitrine's player

Press **K** while something plays to see these in the player. That list shows the keys as they are set on your PC, also if you changed them.

## Play

| Key | What it does |
| --- | --- |
| Space | Play or pause |
| ← / → | Back or forward 5 seconds |
| Shift + ← / → | Back or forward 30 seconds |
| `<` / `>` | One frame back or forward |
| `-` / `+` | Slower or faster, in steps of 0.1. `[` and `]` do the same |
| Backspace | Normal speed |

## Go to

| Key | What it does |
| --- | --- |
| `,` / `.` | Previous or next video |
| P / N | The same |
| Page Up / Page Down | Previous or next chapter |
| Tab | Skip the intro or recap, when the file's chapters mark it. In the credits, go to the next video, or to the scene after them if the file marks one |
| E | Episodes, or the queue |

## Sound and picture

| Key | What it does |
| --- | --- |
| ↑ / ↓ | Louder or quieter |
| M | Mute |
| A | Audio tracks |
| S | Subtitles |
| B | Smooth out colour bands, on or off |
| F or F11 | Full screen |

## More

| Key | What it does |
| --- | --- |
| I | Media info |
| O, or the menu key | Options: aspect ratio and size of the picture, sound output, timing of sound and subtitles, second subtitles, repeat |
| K | The list of keys |
| C | Mark where a scene starts, then where it ends, then save it. Enter works for the last two as well |
| Ctrl + S | Save a picture of the video to the desktop |
| Esc | Close what is open, leave full screen, or close the player |
| Q | Close the player |

## Mouse

| Where | Wheel | Click |
| --- | --- | --- |
| Seek bar | Back or forward 5 seconds | Go there |
| Speed | Slower or faster, in steps of 0.1 | List. A right click sets it back to normal |
| Audio, Subtitles | Previous or next track | List |
| Chapters | Previous or next chapter | List |
| An open list | Scroll | Choose. In the queue, drag a video up or down to change the order until the player closes |
| Options: a timing | 0.1 seconds earlier or later | Right-click for in time |
| Volume bar | Louder or quieter | Set it. The notch is 100% |
| Arrow at the top left | | Back to the shelf. The video waits, paused, in a bar below it, and a click there makes it large again and plays it |
| Cross at the top right | | Close the player |
| Speaker | Louder or quieter | Mute |
| Anywhere else | Back or forward 5 seconds | Play or pause, with either button. Double-click for full screen |

## Changing them

The keys are in `input.conf`, which you can edit in **Settings** or in `%LOCALAPPDATA%\Vitrine\mpv-config`. Once you change that file, updates of Vitrine leave it as it is, so new keys have to be added by hand. **Always update player files** in **Settings > Updates and backup** replaces it anyway and keeps a copy of yours. mpv's own keys work for everything that isn't listed there, such as Shift + I for its technical statistics. They are in the [mpv manual](https://mpv.io/manual/stable/#keyboard-control).
