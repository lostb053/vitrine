//! Saves a part of a film as a small video of its own. A second mpv plays that part into a file, with the sound and subtitles that were on.
use crate::{db::Db, moving, mpv::{Mpv, NO_WINDOW}};
use anyhow::{anyhow, bail, Context, Result};
use parking_lot::Mutex;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Windows gives everything else the processor first, above all the film that's playing.
const BELOW_NORMAL: u32 = 0x4000;
/// The longest scene, in seconds. The player stops marking there.
pub const LONGEST: f64 = 600.0;
const PART: &str = ".vitrine-part";

pub struct Cut { pub exe: PathBuf, pub file: PathBuf, pub from: f64, pub to: f64, pub dir: PathBuf, pub name: String, /** How to pick and show its picture, sound and subtitles. */ pub looks: Vec<String>, /** The file stays where it is until this is gone. */ pub _here: moving::Watching }
#[derive(Debug, Clone, PartialEq)] pub enum Word { Part(f64), Saved(PathBuf), Stopped, Failed(String) }

static WAITING: AtomicUsize = AtomicUsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Whether a scene is being saved.
pub fn busy() -> bool { WAITING.load(SeqCst) > 0 }
/// Stops the one that is being saved.
pub fn stop() { STOP.store(true, SeqCst); }
/// The one that was saved last.
pub fn last() -> Option<PathBuf> { LAST.lock().clone() }

/// The folder scenes go to.
pub fn folder(db: &Db) -> PathBuf {
    let chosen = db.get("scenes_dir"); if !chosen.is_empty() { return chosen.into(); }
    crate::win::videos().unwrap_or_default().join("Vitrine")
}
/// Why scenes can't go to a folder, if so. Scans leave that folder out, so it must not hold any titles.
pub fn unfit(db: &Db, dir: &Path) -> Result<bool> {
    let d = moving::low(dir); let inside = |p: &Path| Path::new(&moving::low(p)).starts_with(&d);
    Ok(db.folders(None)?.iter().any(|f| inside(Path::new(&f.path))) || db.entries(None)?.iter().any(|e| db.files(e.id).is_ok_and(|v| v.iter().any(|f| inside(&f.path())))))
}

/// "Harbour of Glass - S1 E3 - 1.02.03". Only what Windows takes as a name.
pub fn name(title: &str, label: &str, at: f64) -> String {
    let t = at.max(0.0) as i64; let clock = if t >= 3600 { format!("{}.{:02}.{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}.{:02}", t / 60, t % 60) };
    let clean: String = title.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    let short: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(90).collect();
    let title = match short.trim_matches(['.', ' ']) { "" => "Scene", t => t }; let label = label.replace('\u{2013}', "-");
    if label == "Film" { format!("{title} - {clock}") } else { format!("{title} - {label} - {clock}") }
}
/// A name in the folder that nothing has yet.
fn unused(dir: &Path, name: &str) -> PathBuf { (1..).map(|n| dir.join(if n == 1 { format!("{name}.mp4") } else { format!("{name} ({n}).mp4") })).find(|p| !p.exists()).unwrap_or_default() }

/// The picture as any phone or browser can show it: no taller than 1080 lines, and HDR brought down to normal brightness.
fn picture(height: i64, gamma: &str, matrix: &str) -> Result<String> {
    if matrix == "dolbyvision" { bail!("This film is in a kind of Dolby Vision that can't be saved in the right colours."); }
    let size = if height > 1080 { "w=-2:h=1080" } else { "w=trunc(iw/2)*2:h=trunc(ih/2)*2" };
    Ok(if ["pq", "hlg"].contains(&gamma) { format!("lavfi=[zscale={size}:t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p]") } else { format!("lavfi=[scale={size}:flags=lanczos,format=yuv420p]") })
}
/// What the player shows at the moment, as options for a second mpv.
pub fn looks(mpv: &Mpv, sub_pos: &str) -> Result<Vec<String>> {
    let text = |k: &str| mpv.get(k).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let mut v = vec![format!("--vf={}", picture(mpv.get("video-params/h").ok().and_then(|h| h.as_i64()).unwrap_or(0), &text("video-params/gamma"), &text("video-params/colormatrix"))?), format!("--sub-pos={sub_pos}")];
    for (kind, id, file) in [("audio", "aid", "audio-file"), ("sub", "sid", "sub-file")] {
        let outside = text(&format!("current-tracks/{kind}/external-filename"));
        v.push(if !outside.is_empty() { format!("--{file}={outside}") } else { format!("--{id}={}", mpv.get(&format!("current-tracks/{kind}/id")).ok().and_then(|i| i.as_i64()).map_or("no".into(), |i| i.to_string())) });
    }
    for k in ["sub-font", "sub-font-size", "sub-border-style", "sub-color", "sub-back-color", "sub-outline-color", "sub-outline-size", "sub-shadow-offset", "sub-scale", "sub-delay", "audio-delay", "sub-visibility", "sub-ass-override"] {
        if let Ok(x) = mpv.get(k) { v.push(format!("--{k}={}", match &x { serde_json::Value::String(s) => s.clone(), serde_json::Value::Bool(b) => if *b { "yes".into() } else { "no".into() }, x => x.to_string() })); }
    }
    Ok(v)
}

/// Puts a scene in line and saves them one at a time, also after the player has closed. `tell` hears how it goes.
pub fn enqueue(cut: Cut, tell: impl Fn(Word) + Send + 'static) {
    type Job = (Cut, Box<dyn Fn(Word) + Send>);
    static LINE: OnceLock<crossbeam_channel::Sender<Job>> = OnceLock::new();
    WAITING.fetch_add(1, SeqCst);
    let line = LINE.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        std::thread::spawn(move || while let Ok((cut, tell)) = rx.recv() {
            STOP.store(false, SeqCst);
            let end = match save(&cut, |p| tell(Word::Part(p))) { Ok(Some(p)) => { *LAST.lock() = Some(p.clone()); Word::Saved(p) } Ok(None) => Word::Stopped, Err(e) => { crate::note(&format!("saving a scene: {e:#}")); Word::Failed(e.to_string()) } };
            WAITING.fetch_sub(1, SeqCst); tell(end);
        });
        tx
    });
    let _ = line.send((cut, Box::new(tell)));
}

/// Leftovers of a scene that was cut off, such as by a power cut. Only one is ever being written.
fn sweep(dir: &Path) { for f in std::fs::read_dir(dir).into_iter().flatten().flatten() { if f.file_name().to_string_lossy().ends_with(&format!(".mp4{PART}")) { let _ = std::fs::remove_file(f.path()); } } }
fn threads() -> usize { std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 6) }
fn command(c: &Cut, part: &Path) -> Command {
    let mut cmd = Command::new(&c.exe);
    cmd.args(["--no-config", "--load-scripts=no", "--ytdl=no", "--hwdec=no", "--hr-seek=yes", "--sub-auto=no", "--audio-file-auto=no", "--ovc=libx264", "--oac=aac", "--oacopts=b=192k", "--audio-channels=stereo", "--of=mp4", "--ofopts=movflags=+faststart", "--ocopy-metadata=no", "--input-terminal=no", "--msg-level=all=error,statusline=status", "--term-status-msg=at ${=time-pos}\\n"])
        .arg(format!("--ovcopts=preset=veryfast,crf=19,threads={}", threads())).arg(format!("--vd-lavc-threads={}", threads()))
        .arg(format!("--start={:.3}", c.from)).arg(format!("--end={:.3}", c.to)).args(&c.looks).arg(format!("--o={}", part.display())).arg("--").arg(&c.file)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(NO_WINDOW | BELOW_NORMAL);
    cmd
}
/// Writes the scene and gives where it is, or None if it was stopped.
fn save(c: &Cut, tell: impl Fn(f64)) -> Result<Option<PathBuf>> {
    std::fs::create_dir_all(&c.dir).context("Its folder can't be used. Choose one in Settings, Playback.")?; sweep(&c.dir);
    let to = unused(&c.dir, &c.name); let part = PathBuf::from(format!("{}{PART}", to.display()));
    let r = write(c, &part, tell);
    if !matches!(r, Ok(true)) { let _ = std::fs::remove_file(&part); return r.map(|_| None); }
    let to = unused(&c.dir, &c.name); std::fs::rename(&part, &to).context("The scene couldn't be given its name")?; Ok(Some(to))
}
/// False if it was stopped.
fn write(c: &Cut, part: &Path, tell: impl Fn(f64)) -> Result<bool> {
    let mut child = command(c, part).spawn().context("The player couldn't be started")?; crate::win::adopt(&child);
    let (out, err) = (child.stdout.take().ok_or_else(|| anyhow!("no output"))?, child.stderr.take());
    let said = std::thread::spawn(move || { let mut s = vec![]; if let Some(e) = err { let _ = e.take(4000).read_to_end(&mut s); } String::from_utf8_lossy(&s).trim().to_string() });
    let mut told = Instant::now();
    for l in BufReader::new(out).lines().map_while(Result::ok) {
        if STOP.load(SeqCst) { let _ = child.kill(); let _ = child.wait(); return Ok(false); }
        if let Some(t) = l.strip_prefix("at ").and_then(|t| t.parse::<f64>().ok()).filter(|_| told.elapsed() > Duration::from_millis(200)) { told = Instant::now(); tell(((t - c.from) / (c.to - c.from)).clamp(0.0, 1.0)); }
    }
    let end = child.wait()?; let said = said.join().unwrap_or_default(); if STOP.load(SeqCst) { return Ok(false); }
    if !end.success() || !complete(part) { crate::note(&format!("saving a scene: {end}, {said}")); bail!("The scene couldn't be written. The drive may be full."); }
    Ok(true)
}
/// The index is written last and then put right after the file's first few bytes, so a file that has it there is whole.
fn complete(p: &Path) -> bool {
    let mut b = [0u8; 256]; let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut b)).unwrap_or(0); if n < 16 { return false; }
    let first = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize; b.get(first + 4..first + 8) == Some(b"moov")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn names_work_in_windows() {
        assert_eq!(name("Harbour of Glass", "Film", 3723.9), "Harbour of Glass - 1.02.03"); assert_eq!(name("What: \"If\"?  Yes/No", "S1 E3\u{2013}4", 62.0), "What If Yes No - S1 E3-4 - 1.02"); assert_eq!(name("...", "Film", 0.0), "Scene - 0.00");
        assert!(name(&"long ".repeat(80), "S1 E1", 5.0).len() < 120);
    }
    #[test] fn nothing_is_replaced_and_leftovers_go() {
        let d = std::env::temp_dir().join(format!("vitrine-scenes-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap();
        assert_eq!(unused(&d, "a"), d.join("a.mp4")); std::fs::write(d.join("a.mp4"), "x").unwrap(); assert_eq!(unused(&d, "a"), d.join("a (2).mp4"));
        std::fs::write(d.join("a (2).mp4.vitrine-part"), "x").unwrap(); std::fs::write(d.join("mine.vitrine-part"), "x").unwrap(); sweep(&d); assert!(d.join("a.mp4").exists() && d.join("mine.vitrine-part").exists() && !d.join("a (2).mp4.vitrine-part").exists());
        // One that was cut off has its index missing.
        std::fs::write(d.join("cut"), b"\0\0\0\x08ftyp\0\0\0\x08free\0\0\0\x08mdat").unwrap(); std::fs::write(d.join("whole"), b"\0\0\0\x08ftyp\0\0\0\x08moov\0\0\0\x08mdat").unwrap(); assert!(!complete(&d.join("cut")) && complete(&d.join("whole")) && !complete(&d.join("none")));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test] fn picture_fits_everywhere() {
        assert!(picture(2160, "pq", "bt.2020-ncl").unwrap().contains("h=1080:t=linear")); assert!(picture(1080, "bt.1886", "bt.709").unwrap().starts_with("lavfi=[scale=w=trunc")); assert!(picture(2160, "pq", "dolbyvision").is_err());
    }
}
