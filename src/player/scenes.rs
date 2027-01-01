//! Saves a part of a film as a video of its own, beside the film. ffmpeg copies that part as it is, so nothing is lost,
//! but a copy can only begin at certain frames: usually a little before the mark.
use crate::library::db::Db;
use crate::library::disks;
use crate::library::moving;
use crate::player::mpv::{Mpv, NO_WINDOW};
use crate::player::probe;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use regex::Regex;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, Instant};

/// Windows gives everything else the processor first, above all the film that's playing.
const BELOW_NORMAL: u32 = 0x4000;
/// What a scene is called while it's being written.
const PART: &str = ".vitrine-scene";
/// Where the path of the one that is being written is kept, so that it can be cleared away if Vitrine is closed meanwhile.
const UNFINISHED: &str = "scene_unfinished";

/// One kind of track: how many the film has, which one is on, and the file it comes from if that isn't the film.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tracks {
    pub count: usize,
    pub on: Option<usize>,
    pub outside: Option<PathBuf>,
}
pub struct Cut {
    pub exe: PathBuf,
    pub probe: Option<PathBuf>,
    pub db: Db,
    pub entry: i64,
    pub file: PathBuf,
    pub from: f64,
    pub to: f64,
    pub name: String,
    pub audio: Tracks,
    pub subs: Tracks,
    /** The file stays where it is until this is gone. */
    pub _here: moving::Watching,
}
/// `Saved` also says what the person should know about it, if anything.
#[derive(Debug, Clone, PartialEq)]
pub enum Word {
    Part(f64),
    Saved(PathBuf, String),
    Stopped,
    Failed(String),
}

/// The titles whose scenes are in line, or being saved.
static WAITING: Mutex<Vec<i64>> = Mutex::new(vec![]);
static STOP: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Whether a scene is being saved.
pub fn busy() -> bool {
    !WAITING.lock().is_empty()
}
/// Whether one of this title is.
pub fn of(entry: i64) -> bool {
    WAITING.lock().contains(&entry)
}
/// Stops the one that is being saved.
pub fn stop() {
    STOP.store(true, SeqCst);
}
/// The one that was saved last.
pub fn last() -> Option<PathBuf> {
    LAST.lock().clone()
}

/// "Harbour of Glass - S1 E3 - 1.02.03". Only what Windows takes as a name.
pub fn name(title: &str, label: &str, at: f64) -> String {
    let t = at.max(0.0) as i64;
    let clock = if t >= 3600 {
        format!("{}.{:02}.{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{}.{:02}", t / 60, t % 60)
    };
    let clean: String = title
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let short: String = clean
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(90)
        .collect();
    let title = match short.trim_matches(['.', ' ']) {
        "" => "Scene",
        t => t,
    };
    let label = label.replace('\u{2013}', "-");
    if label == "Movie" {
        format!("{title} - {clock}")
    } else {
        format!("{title} - {label} - {clock}")
    }
}
/// A name in the folder that nothing has yet. Sonarr and Radarr leave files with this ending alone, and Jellyfin takes them for extras.
fn unused(dir: &Path, name: &str) -> PathBuf {
    (1..)
        .map(|n| {
            dir.join(if n == 1 {
                format!("{name}-scene.mkv")
            } else {
                format!("{name} ({n})-scene.mkv")
            })
        })
        .find(|p| !p.exists())
        .unwrap_or_default()
}
static OURS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*) - \d+\.\d\d(\.\d\d)?( \(\d+\))?-scene$").unwrap());
/// What a saved scene is of, such as "Harbour of Glass - S1 E3", or None if the file isn't one. `stem`: its name without the extension.
pub fn subject(stem: &str) -> Option<&str> {
    OURS.captures(stem)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
}
/// The scenes beside a video that were taken from it.
pub fn beside(video: &Path, title: &str, label: &str) -> Vec<PathBuf> {
    let whole = name(title, label, 0.0);
    let own = whole.trim_end_matches(" - 0.00").to_lowercase();
    std::fs::read_dir(video.parent().unwrap_or(video))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_stem()
                .and_then(|s| subject(&s.to_string_lossy()).map(|s| s.to_lowercase() == own))
                == Some(true)
        })
        .collect()
}
/// Whether a scan should pass a file by: a saved scene, or one that is still being written.
pub fn skip(file: &str) -> bool {
    file.ends_with(PART)
        || file
            .rsplit_once('.')
            .is_some_and(|(stem, _)| subject(stem).is_some())
}

/// ffmpeg, which comes with ffprobe. The one beside the ffprobe in use comes first.
pub fn ffmpeg(db: &Db) -> Result<PathBuf> {
    probe::ffprobe(db).map(|p| p.with_file_name("ffmpeg.exe")).filter(|p| p.is_file()).or_else(|| probe::find("ffmpeg"))
        .ok_or_else(|| anyhow!("Saving a scene needs ffmpeg.exe, which comes with ffprobe. Put both in the same folder."))
}
/// The sound ("audio") or subtitles ("sub") the player has.
pub fn tracks(mpv: &Mpv, kind: &str) -> Result<Tracks> {
    let all = mpv.get("track-list")?;
    let mine: Vec<_> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["type"] == kind)
        .collect();
    let (outside, inside): (Vec<_>, Vec<_>) = mine
        .into_iter()
        .partition(|t| t["external"].as_bool().unwrap_or(false));
    let on = |t: &&serde_json::Value| {
        t["selected"].as_bool().unwrap_or(false) && t["main-selection"].as_i64().unwrap_or(0) == 0
    };
    let file = outside
        .into_iter()
        .find(on)
        .and_then(|t| t["external-filename"].as_str())
        .map(PathBuf::from);
    Ok(Tracks {
        count: inside.len(),
        on: inside.iter().position(on),
        outside: file,
    })
}
/// Whether the drive has room for the scene, going by its share of the film.
pub fn room(file: &Path, share: f64, drive: Option<disks::Disk>) -> Result<()> {
    let Some(d) = drive else { return Ok(()) };
    let size = std::fs::metadata(file)?.len();
    let need = (size as f64 * share.clamp(0.0, 1.0)) as i64 + moving::spare(&d.letter);
    if d.free < need {
        bail!(
            "The drive doesn't have enough room. It has {} free and this needs {} more.",
            crate::ui::size(d.free.max(1)),
            crate::ui::size(need - d.free)
        );
    }
    Ok(())
}

/// Puts a scene in line and saves them one at a time, also after the player has closed. `tell` hears how it goes.
pub fn enqueue(cut: Cut, tell: impl Fn(Word) + Send + 'static) {
    type Job = (Cut, Box<dyn Fn(Word) + Send>);
    static LINE: OnceLock<crossbeam_channel::Sender<Job>> = OnceLock::new();
    WAITING.lock().push(cut.entry);
    let line = LINE.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        std::thread::spawn(move || {
            while let Ok((cut, tell)) = rx.recv() {
                STOP.store(false, SeqCst);
                let end = match save(&cut, |p| tell(Word::Part(p))) {
                    Ok(Some((p, note))) => {
                        *LAST.lock() = Some(p.clone());
                        Word::Saved(p, note)
                    }
                    Ok(None) => Word::Stopped,
                    Err(e) => {
                        crate::note(&format!("saving a scene: {e:#}"));
                        Word::Failed(e.to_string())
                    }
                };
                {
                    let mut w = WAITING.lock();
                    if let Some(i) = w.iter().position(|e| *e == cut.entry) {
                        w.remove(i);
                    }
                }
                tell(end);
            }
        });
        tx
    });
    let _ = line.send((cut, Box::new(tell)));
}

/// Removes a scene that was cut off, such as by closing Vitrine. If its drive is away, that waits.
pub fn tidy(db: &Db) -> Result<()> {
    let p = PathBuf::from(db.get(UNFINISHED));
    if !p.to_string_lossy().ends_with(PART) || !p.parent().is_some_and(Path::is_dir) {
        return Ok(());
    }
    if p.is_file() {
        std::fs::remove_file(&p)?;
    }
    db.put(UNFINISHED, "")
}
/// What ffmpeg is told. `all`: with subtitles and fonts, which it can't always take over.
fn arguments(c: &Cut, all: bool, part: &Path) -> Vec<std::ffi::OsString> {
    let mut v: Vec<std::ffi::OsString> = [
        "-v",
        "error",
        "-nostdin",
        "-y",
        "-stats_period",
        "0.2",
        "-progress",
        "pipe:1",
    ]
    .iter()
    .map(Into::into)
    .collect();
    let mut say = |s: &[&str]| v.extend(s.iter().map(Into::into));
    let (from, to) = (format!("{:.3}", c.from), format!("{:.3}", c.to));
    let outside = [
        c.audio.outside.as_ref(),
        c.subs.outside.as_ref().filter(|_| all),
    ];
    for f in std::iter::once(&c.file).chain(outside.into_iter().flatten()) {
        say(&[
            "-fflags",
            "+genpts",
            "-ss",
            &from,
            "-to",
            &to,
            "-i",
            &f.to_string_lossy(),
        ]);
    }
    say(&["-map", "0:V", "-map", "0:a?"]);
    if outside[0].is_some() {
        say(&["-map", "1:a"]);
    }
    if all {
        say(&["-map", "0:s?"]);
        if outside[1].is_some() {
            say(&["-map", if outside[0].is_some() { "2:s" } else { "1:s" }]);
        }
        say(&["-map", "0:t?"]);
    }
    say(&[
        "-c",
        "copy",
        "-map_chapters",
        "-1",
        "-default_mode",
        "passthrough",
    ]);
    // A line that is on at either mark is shortened to the scene. Otherwise it would make the scene longer, with nothing to see.
    let end = format!("{:.3}/TB", c.to - c.from);
    if all {
        say(&[
            "-bsf:s",
            &format!(
                r"setts=pts=max(PTS\,0):dts=max(DTS\,0):duration=if(gt(DURATION\,0)\,max(min(PTS+DURATION\,{end})-max(PTS\,0)\,0.001/TB)\,DURATION)"
            ),
        ]);
    }
    // Matroska doesn't take the subtitles of an MP4 as they are.
    let mp4 = c.file.extension().is_some_and(|e| {
        ["mp4", "m4v", "mov"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    });
    if all && mp4 {
        for i in 0..c.subs.count {
            say(&[&format!("-c:s:{i}"), "srt"]);
        }
    }
    for (kind, t) in [("a", &c.audio), ("s", &c.subs)] {
        if kind == "s" && !all {
            continue;
        }
        say(&[&format!("-disposition:{kind}"), "-default"]);
        if let Some(i) = if t.outside.is_some() {
            Some(t.count)
        } else {
            t.on
        } {
            say(&[&format!("-disposition:{kind}:{i}"), "+default"]);
        }
    }
    say(&["-f", "matroska"]);
    v.push(part.into());
    v
}
/// Writes the scene and gives where it is and what to say about it, or None if it was stopped.
fn save(c: &Cut, tell: impl Fn(f64)) -> Result<Option<(PathBuf, String)>> {
    if let Err(e) = tidy(&c.db) {
        crate::note(&format!("an unfinished scene: {e:#}"));
    }
    let dir = c
        .file
        .parent()
        .ok_or_else(|| anyhow!("The movie has no folder"))?;
    let part = PathBuf::from(format!("{}{PART}", unused(dir, &c.name).display()));
    c.db.put(UNFINISHED, &part.to_string_lossy())?;
    let r = write(c, true, &part, &tell).and_then(|r| match r {
        Err(why) => {
            crate::note(&format!("saving a scene, trying without subtitles: {why}"));
            write(c, false, &part, &tell).map(|r| (r, true))
        }
        r => Ok((r, false)),
    });
    let r = finish(c, dir, &part, r);
    if let Err(e) = tidy(&c.db) {
        crate::note(&format!("an unfinished scene: {e:#}"));
    }
    r
}
fn finish(
    c: &Cut,
    dir: &Path,
    part: &Path,
    r: Result<(std::result::Result<bool, String>, bool)>,
) -> Result<Option<(PathBuf, String)>> {
    let (r, bare) = r?;
    match r {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(why) => {
            crate::note(&format!("saving a scene: {why}"));
            bail!("The scene couldn't be written beside the movie.");
        }
    }
    let length = c
        .probe
        .as_ref()
        .and_then(|p| probe::probe(p, part).ok())
        .map_or(0.0, |x| x.0);
    let to = unused(dir, &c.name);
    std::fs::rename(part, &to).context("The scene couldn't be given its name")?;
    Ok(Some((
        to,
        remark(
            length - (c.to - c.from),
            bare && (c.subs.count > 0 || c.subs.outside.is_some()),
        ),
    )))
}
/// What to know about a finished scene. `early`: by how many seconds it's longer than what was marked.
fn remark(early: f64, bare: bool) -> String {
    let mut v = vec![];
    if early > 0.5 {
        v.push(format!(
            "starts {} s before your mark",
            early.round().max(1.0)
        ));
    }
    if bare {
        v.push("without subtitles".to_string());
    }
    v.join(", ")
}
/// Whether it's there or was stopped, or what ffmpeg had against it.
fn write(
    c: &Cut,
    all: bool,
    part: &Path,
    tell: &impl Fn(f64),
) -> Result<std::result::Result<bool, String>> {
    let mut child = Command::new(&c.exe)
        .args(arguments(c, all, part))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(NO_WINDOW | BELOW_NORMAL)
        .spawn()
        .context("ffmpeg couldn't be started")?;
    crate::system::win::adopt(&child);
    let (out, err) = (
        child.stdout.take().ok_or_else(|| anyhow!("no output"))?,
        child.stderr.take(),
    );
    // Read to the end, or ffmpeg would wait for somebody to listen.
    let said = std::thread::spawn(move || {
        let mut s = vec![];
        if let Some(mut e) = err {
            let _ = e.read_to_end(&mut s);
        }
        String::from_utf8_lossy(&s)
            .trim()
            .chars()
            .take(600)
            .collect::<String>()
    });
    let mut told = Instant::now();
    for l in BufReader::new(out).lines().map_while(Result::ok) {
        if STOP.load(SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Ok(false));
        }
        if let Some(t) = l
            .strip_prefix("out_time_us=")
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|_| told.elapsed() > Duration::from_millis(150))
        {
            told = Instant::now();
            tell((t / 1e6 / (c.to - c.from)).clamp(0.0, 1.0));
        }
    }
    let end = child.wait()?;
    let said = said.join().unwrap_or_default();
    if STOP.load(SeqCst) {
        return Ok(Ok(false));
    }
    Ok(
        if end.success() && std::fs::metadata(part).is_ok_and(|m| m.len() > 0) {
            Ok(true)
        } else {
            Err(format!("{end}, {said}"))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_work_in_windows() {
        assert_eq!(
            name("Harbour of Glass", "Movie", 3723.9),
            "Harbour of Glass - 1.02.03"
        );
        assert_eq!(
            name("What: \"If\"?  Yes/No", "S1 E3\u{2013}4", 62.0),
            "What If Yes No - S1 E3-4 - 1.02"
        );
        assert_eq!(name("...", "Movie", 0.0), "Scene - 0.00");
        assert!(name(&"long ".repeat(80), "S1 E1", 5.0).len() < 120);
    }
    #[test]
    fn only_our_own_names_are_passed_by() {
        assert_eq!(
            subject("Harbour - S1 E3 - 1.02.03-scene"),
            Some("Harbour - S1 E3")
        );
        assert_eq!(subject("Harbour - 1.02 (2)-scene"), Some("Harbour"));
        for n in [
            "Harbour - S01E03",
            "Harbour-scene",
            "Harbour - 1.02",
            "Harbour - Mist-scene",
            "Harbour - 1.02-scene 2",
        ] {
            assert_eq!(subject(n), None, "{n}");
        }
        assert!(
            skip("Harbour - 1.02-scene.mkv")
                && skip("Harbour - 1.02-scene.mkv.vitrine-scene")
                && !skip("Harbour.mkv")
                && !skip("Harbour - 1.02-scene")
        );
    }
    fn cut(file: PathBuf, db: Db) -> Cut {
        Cut {
            exe: "ffmpeg.exe".into(),
            probe: None,
            db,
            entry: -7,
            file,
            from: 10.0,
            to: 16.5,
            name: "Harbour - 0.10".into(),
            audio: Tracks::default(),
            subs: Tracks::default(),
            _here: moving::watching(-7),
        }
    }
    fn place(n: &str) -> (PathBuf, Db) {
        let d = std::env::temp_dir().join(format!("vitrine-scenes-{n}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("v.db")).unwrap();
        (d, db)
    }
    #[test]
    fn ffmpeg_is_told_what_was_on() {
        let (d, db) = place("args");
        let words = |c: &Cut, all| {
            arguments(c, all, Path::new("p"))
                .iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
                + " "
        };
        let mut c = cut("a.mkv".into(), db);
        c.audio = Tracks {
            count: 2,
            on: Some(1),
            outside: None,
        };
        c.subs.count = 2;
        let w = words(&c, true);
        assert!(w.contains(
            "-ss 10.000 -to 16.500 -i a.mkv -map 0:V -map 0:a? -map 0:s? -map 0:t? -c copy"
        ));
        assert!(w.contains("-disposition:a -default -disposition:a:1 +default -disposition:s -default -f matroska p ") && !w.contains("srt"));
        c.subs.on = Some(0);
        assert!(words(&c, true).contains("-disposition:s:0 +default"));
        assert!(w.contains(r"min(PTS+DURATION\,6.500/TB)"));
        // Without subtitles and fonts, if ffmpeg can't take them over.
        let w = words(&c, false);
        assert!(
            !w.contains("-bsf")
                && !w.contains("0:s")
                && !w.contains("0:t")
                && !w.contains("disposition:s")
        );
        c.file = "a.MP4".into();
        assert!(words(&c, true).contains("-c:s:0 srt -c:s:1 srt"));
        c.audio.outside = Some("b.mka".into());
        c.subs.outside = Some("c.srt".into());
        let w = words(&c, true);
        assert!(
            w.contains("-i b.mka")
                && w.contains("-to 16.500 -i c.srt")
                && w.contains("-map 1:a")
                && w.contains("-map 2:s")
                && w.contains("-disposition:a:2 +default")
                && w.contains("-disposition:s:2 +default")
        );
        c.audio.outside = None;
        assert!(words(&c, true).contains("-map 1:s"));
        std::mem::drop(c);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn nothing_is_replaced_and_only_the_unfinished_one_goes() {
        let (d, db) = place("tidy");
        assert_eq!(unused(&d, "a"), d.join("a-scene.mkv"));
        std::fs::write(d.join("a-scene.mkv"), "x").unwrap();
        assert_eq!(unused(&d, "a"), d.join("a (2)-scene.mkv"));
        let (mine, other) = (
            d.join("a (2)-scene.mkv.vitrine-scene"),
            d.join("b-scene.mkv.vitrine-scene"),
        );
        for p in [&mine, &other] {
            std::fs::write(p, "x").unwrap();
        }
        db.put(UNFINISHED, &mine.to_string_lossy()).unwrap();
        tidy(&db).unwrap();
        assert!(!mine.exists() && other.exists() && db.get(UNFINISHED).is_empty());
        // Never anything that doesn't have the ending, and an unplugged drive is asked again later.
        db.put(UNFINISHED, &d.join("a-scene.mkv").to_string_lossy())
            .unwrap();
        tidy(&db).unwrap();
        assert!(d.join("a-scene.mkv").exists());
        let away = d.join("away").join("c.vitrine-scene");
        db.put(UNFINISHED, &away.to_string_lossy()).unwrap();
        tidy(&db).unwrap();
        assert!(!db.get(UNFINISHED).is_empty());
        std::mem::drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn a_full_drive_is_noticed_first() {
        let (d, db) = place("room");
        let f = d.join("film");
        std::fs::write(&f, vec![0u8; 1000]).unwrap();
        let disk = |free| {
            Some(disks::Disk {
                letter: "Q:".into(),
                free,
                ..Default::default()
            })
        };
        assert!(room(&f, 0.5, disk(moving::spare("Q:") + 500)).is_ok());
        let e = room(&f, 0.5, disk(moving::spare("Q:") + 499))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("enough room") && e.contains("1.0 GB free") && e.contains("1 MB more"),
            "{e}"
        );
        assert!(room(&f, 1.0, None).is_ok());
        std::mem::drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn an_early_start_is_mentioned() {
        assert_eq!(remark(0.4, false), "");
        assert_eq!(remark(0.6, false), "starts 1 s before your mark");
        assert_eq!(
            remark(2.9, true),
            "starts 3 s before your mark, without subtitles"
        );
        assert_eq!(remark(-10.0, false), "");
    }
}
