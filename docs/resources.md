# What Vitrine needs

Measured on 2 January 2027 with version 1.8.31, during five minutes of watching a 1080p video. About five minutes earlier, the player showed a 1920 x 1080 video with 24 frames a second, decoded by the graphics card.

| Part | Processor, average | Processor, peak | Memory |
|---|---|---|---|
| Vitrine | 1.0% | 15% | 149 MB |
| mpv, which plays the video | 52% | 66% | 239 MB |
| mpv's helper for the small preview pictures | 0.02% | 0.3% | 91 MB |
| **Together** | **53%** | | **about 480 MB** |

- **Processor** is a share of **one thread**. The PC has 12 of them, so 53% is 4.4% of the whole PC.
- **Memory** is what Task Manager calls the working set. Parts that several programs share are counted for each of them, so the real total is a little lower.
- **Nearly all of the work is playing the video**, and mpv does that. Another video, resolution or mpv setting changes its figures.

## The PC

| | |
|---|---|
| Processor | AMD Ryzen 5 4600H, 6 cores with 12 threads, 3.0 GHz base speed |
| Memory | 32 GB |
| Graphics | NVIDIA GeForce GTX 1650, and the AMD Radeon built into the processor |
| System | Windows 11 Pro |

**The processor was probably running slowly.** Windows was set to save power, and after the test the processor ran at about 1.4 GHz. The speed during the test wasn't recorded. The same work takes a larger share of a slow thread, so expect lower percentages at full speed.

## Not measured

- Browsing the shelves without a video, and scanning a large library.
- 4K and HDR videos.
- How much work the graphics card did, and which of the two was used.
- Other video formats. Which one this video had wasn't noted.
