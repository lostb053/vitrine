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
| `src/parse.rs` | Reads titles, seasons and episodes from file names |
| `src/scan.rs`, `src/worker.rs`, `src/hands.rs` | Indexing, change detection, background work, and how much of it runs at once |
| `src/names.rs` | Learns names from matches made by hand |
| `src/web.rs`, `src/meta.rs`, `src/arr.rs`, `src/lists.rs` | Online lookups, posters and episode lists |
| `src/player.rs`, `src/mpv.rs`, `src/track.rs` | Playback, mpv control, watch tracking |
| `src/scenes.rs`, `src/stings.rs`, `src/screen.rs` | Saved scenes, scenes in the credits, refresh rate and HDR |
| `src/week.rs`, `src/lines.rs` | This week, and searching subtitles |
| `src/history.rs` | What was watched, kept by episode |
| `src/order.rs`, `src/next.rs`, `src/run.rs` | Watching order, what comes next, and where a shelf was left |
| `src/moving.rs`, `src/disks.rs` | Moving titles between drives |
| `src/ops.rs` | Delete, rename and undo |
| `src/update.rs`, `src/changelog.rs` | Updates of mpv and Vitrine, what's new in each version, and the privacy policy |
| `src/secret.rs` | Encrypts the API keys |
| `ui/` | Interface, written in Slint |
| `assets/mpv/` | Default player config and overlay |

## Good to know

After changing a file in `assets/mpv`, add its checksum to `SHIPPED` in `src/update.rs`, so that later versions recognise it. A test prints the line.

After changing dependencies, bring the third-party licence list up to date. The tests fail if it is behind.

```powershell
$env:UPDATE_LICENCES=1; cargo test --test licences
```
