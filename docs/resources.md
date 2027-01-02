# What Vitrine needs

Measured on 2 January 2027 with version 1.8.31, during five minutes of watching a 1080p video **at about 2 to 2.5 times normal speed**. About five minutes earlier, the player showed a 1920 x 1080 video with 24 frames a second, decoded by the graphics card.

| Part | Processor, average | Processor, peak | Memory |
|---|---|---|---|
| Vitrine | 1.0% | 15% | 149 MB |
| mpv, which plays the video | 52% | 66% | 239 MB |
| mpv's helper for the small preview pictures | 0.02% | 0.3% | 91 MB |
| **Together** | **53%** | | **about 480 MB** |

- **Processor** is a share of **one thread**. The PC has 12 of them, so 53% is 4.4% of the whole PC.
- **The faster the video plays, the more work it is.** At 2x, mpv has twice as many pictures to decode. At normal speed it needs clearly less, as the next table shows.
- **Memory** is what Task Manager calls the working set. Parts that several programs share are counted for each of them, so the real total is a little lower.
- **Nearly all of the work is playing the video**, and mpv does that. Another video, resolution or mpv setting changes its figures.

## Playback speed and settings

Measured later the same day with a generated 1080p clip (HEVC 10-bit, 24 frames a second), played by mpv alone with Vitrine's settings: quality High, hardware decoding Automatic, and colour banding smoothed out. Each figure comes from one or two runs of 12 seconds, and repeated runs differed by up to 5 points. The processor ran at 1.4 GHz. mpv's share of one thread:

| Setting changed | 1x | 2x | 2.5x |
|---|---|---|---|
| Smooth motion off | 31% | 48% | 61% |
| Smooth motion on | 36 to 39% | 58 to 62% | 66 to 69% |
| Smooth motion on, hardware decoding Direct | 21% | 22 to 24% | 30 to 35% |

**Automatic** copies each picture from the graphics card to normal memory and back, except in 4K. **Direct** leaves it on the card, which saves more the faster the video plays. To use it, choose it in the video settings under Hardware decoding. No frames were dropped in any of these runs.

## The PC

| | |
|---|---|
| Processor | AMD Ryzen 5 4600H, 6 cores with 12 threads, 3.0 GHz base speed |
| Memory | 32 GB |
| Graphics | NVIDIA GeForce GTX 1650, and the AMD Radeon built into the processor |
| System | Windows 11 Pro |

**The processor was probably running slowly.** Windows was set to save power, and after the five minutes of watching the processor ran at about 1.4 GHz. Its clock speed while watching wasn't recorded. The same work takes a larger share of a slow thread, so expect lower percentages at full speed.

## Not measured

- Browsing the shelves without a video, and scanning a large library.
- 4K and HDR videos.
- How much work the graphics card did during the five minutes of watching, and which of the two was used.
- The exact playback speed and the video's format during the five minutes of watching.
