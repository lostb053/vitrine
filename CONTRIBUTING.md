# Building Vitrine

You need [Rust](https://rustup.rs) and Microsoft's C++ build tools with a Windows SDK.

```powershell
cargo test
cargo build --release
```

## Installer

The installer is made with [Inno Setup](https://jrsoftware.org/isinfo.php). It includes Microsoft's C++ runtime from the build tools:

```powershell
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$crt = & $vswhere -latest -products * -find "VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\msvcp140.dll" | Select-Object -Last 1 | Split-Path
ISCC.exe /DExe="<full path to vitrine.exe>" /DOut="<output folder>" /DCrt="$crt" installer.iss
```

## Releases

GitHub Actions runs the same steps on every pull request. To publish a release, set the version in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, add a section for it to `CHANGELOG.md`, commit, then push a matching tag such as `v1.0.0`.

## Where things are in the code

| Path | Contents |
| --- | --- |
| `src/main.rs` | Start, error log, and the one window at a time |
| `src/library/` | What is on the shelves |
| &nbsp;&nbsp;`db`, `history` | The database, and what was watched, kept by episode |
| &nbsp;&nbsp;`scan`, `parse`, `names` | Finding changes on disk, reading file names, and learning names from matches made by hand |
| &nbsp;&nbsp;`order`, `up_next`, `shelf_position`, `week` | Watching order, what comes next, where a shelf was left, and This week |
| &nbsp;&nbsp;`lines` | Searching subtitles, for Find a line |
| &nbsp;&nbsp;`ops`, `moving`, `disks` | Delete, rename and undo, and moving titles between drives |
| `src/online/` | What is looked up online |
| &nbsp;&nbsp;`web`, `meta`, `arr`, `lists` | Asking the services, details and posters, Sonarr and Radarr, and episode lists |
| &nbsp;&nbsp;`credits_scenes`, `changelog` | Scenes in the credits, what's new in each version, and the privacy policy |
| `src/player.rs`, `src/player/` | Playback, mpv control, watch tracking, saved scenes, ffprobe, refresh rate and HDR |
| `src/system/` | Windows itself |
| &nbsp;&nbsp;`win`, `secret` | The window and the video in it, and encrypting the API keys |
| &nbsp;&nbsp;`worker`, `job_limits` | Background work, and how much of it runs at once |
| &nbsp;&nbsp;`update` | Updates of mpv and Vitrine, and the player files |
| `src/ui.rs`, `src/ui/` | Connects the pages to the rest, with a file for each page or part of one |
| `ui/` | The pages themselves, in Slint. `app.slint` holds them together and `kit.slint` has the buttons and colours |
| `assets/mpv/` | Default player config and overlay |

## Good to know

After changing a file in `assets/mpv`, add its checksum to `SHIPPED` in `src/system/update.rs`, so that later versions recognise it. A test prints the line.

After changing dependencies, bring the third-party licence list up to date. The tests fail if it is behind.

```powershell
$env:UPDATE_LICENCES=1; cargo test --test licences
```
