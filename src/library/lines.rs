//! What was said in what has been watched. Text subtitles go into an index of their own beside the library, on this PC only, so a remembered line can be found and played.
use crate::library::db::{Db, MediaFile, now};
use crate::player::mpv::NO_WINDOW;
use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::time::Duration;

const SCHEMA: &str = "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;
CREATE TABLE IF NOT EXISTS seen(file INTEGER PRIMARY KEY, size INTEGER NOT NULL, mtime INTEGER NOT NULL, state INTEGER NOT NULL, lines INTEGER NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS lines USING fts5(text, next, file UNINDEXED, at UNINDEXED, tokenize='unicode61 remove_diacritics 2');";
/// How a file turned out: its lines are in, it has only pictures, it has nothing, or it couldn't be read.
const READ: i64 = 0;
const PICTURES: i64 = 1;
const NOTHING: i64 = 2;
const FAILED: i64 = 3;
/// How many lines a search shows.
const MOST: usize = 60;

/// The index, on disk if at all possible. It can always be read anew, so a broken one is thrown away.
pub fn open(path: &Path) -> Result<Index> {
    Index::open(path)
        .or_else(|e| {
            crate::note(&format!("the lines: {e:#}, starting over"));
            for x in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{x}", path.display()));
            }
            Index::open(path)
        })
        .or_else(|_| Index::open(Path::new(":memory:")))
}
pub struct Index {
    c: Mutex<Connection>,
    wake: Sender<()>,
    heard: Receiver<()>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub file: i64,
    pub at: f64,
    /** The line in pieces; those that match are true. */
    pub parts: Vec<(String, bool)>,
    pub before: String,
    pub after: String,
}
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Count {
    pub lines: i64,
    pub files: i64,
    pub pictures: i64,
}

impl Index {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let c = Connection::open(path)?;
        c.execute_batch(SCHEMA)?;
        let (wake, heard) = crossbeam_channel::bounded(1);
        Ok(Self {
            c: Mutex::new(c),
            wake,
            heard,
        })
    }
    /// There may be something new to read.
    pub fn wake(&self) {
        let _ = self.wake.try_send(());
    }
    pub fn count(&self) -> Result<Count> {
        let c = self.c.lock();
        let of = |s: i64| {
            c.query_row("SELECT COUNT(*) FROM seen WHERE state=?1", [s], |r| {
                r.get::<_, i64>(0)
            })
        };
        Ok(Count {
            files: of(READ)?,
            pictures: of(PICTURES)?,
            lines: c.query_row("SELECT COALESCE(SUM(lines),0) FROM seen", [], |r| r.get(0))?,
        })
    }
    /// Forgets every line.
    pub fn clear(&self) -> Result<()> {
        self.c.lock().execute_batch(
            "DELETE FROM lines; DELETE FROM seen; VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )?;
        Ok(())
    }
    /// Files that gave nothing get another chance.
    fn retry(&self) -> Result<()> {
        self.c
            .lock()
            .execute("DELETE FROM seen WHERE state!=?1", [READ])?;
        Ok(())
    }
    fn has(&self, f: &MediaFile) -> Result<bool> {
        let had: Option<(i64, i64)> = self
            .c
            .lock()
            .query_row("SELECT size,mtime FROM seen WHERE file=?1", [f.id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        Ok(had.is_some_and(|(s, m)| same((s, m), f)))
    }
    fn store(&self, f: &MediaFile, state: i64, said: &[(f64, String)]) -> Result<()> {
        let mut c = self.c.lock();
        let t = c.transaction()?;
        t.execute("DELETE FROM lines WHERE file=?1", [f.id])?;
        for (i, (at, text)) in said.iter().enumerate() {
            // A sentence often runs on into the next line, so each one also knows what follows it.
            let next = said
                .get(i + 1)
                .filter(|n| n.0 - at < 12.0)
                .map_or("", |n| n.1.as_str());
            t.execute(
                "INSERT INTO lines(text,next,file,at) VALUES(?1,?2,?3,?4)",
                params![text, next, f.id, at],
            )?;
        }
        t.execute(
            "INSERT OR REPLACE INTO seen(file,size,mtime,state,lines) VALUES(?1,?2,?3,?4,?5)",
            params![f.id, f.size, f.mtime, state, said.len() as i64],
        )?;
        t.commit()?;
        Ok(())
    }
    /// Drops the lines of files the library has let go of.
    fn prune(&self, db: &Db) -> Result<()> {
        let had: Vec<i64> = {
            let c = self.c.lock();
            let mut s = c.prepare("SELECT file FROM seen")?;
            let v = s.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
            v
        };
        for id in had {
            if !db.lock().query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE id=?1)",
                [id],
                |r| r.get::<_, bool>(0),
            )? {
                let c = self.c.lock();
                c.execute("DELETE FROM lines WHERE file=?1", [id])?;
                c.execute("DELETE FROM seen WHERE file=?1", [id])?;
            }
        }
        Ok(())
    }

    /// Lines with all these words, wherever they are; if there are none, those with most of them. `file` gives the library's file for a number.
    pub fn search(
        &self,
        asked: &str,
        mut file: impl FnMut(i64) -> Option<MediaFile>,
    ) -> Result<Vec<Hit>> {
        let w = words(asked);
        if w.iter().map(|w| w.chars().count()).sum::<usize>() < 2 {
            return Ok(vec![]);
        }
        let last = w.len() - 1;
        let quoted: Vec<String> = w
            .iter()
            .enumerate()
            .map(|(i, w)| format!("\"{w}\"{}", if i == last { "*" } else { "" }))
            .collect();
        let mut found = self.matching(&quoted.join(" AND "))?;
        let mut need = 1;
        if found.is_empty() && w.len() > 2 {
            found = self.matching(&quoted.join(" OR "))?;
            need = (w.len() * 2).div_ceil(3);
        }
        let c = self.c.lock();
        let seen: std::collections::HashSet<i64> = found
            .iter()
            .filter(|f| f.hits(&w) == w.len())
            .map(|f| f.row)
            .collect();
        let phrase = w.join(" ");
        // The whole quote in one line comes before the same words here and there.
        found.retain(|f| {
            f.marked.contains(ON)
                && f.hits_over(&w) >= need
                && (f.hits(&w) == w.len() || !seen.contains(&(f.row + 1)))
        });
        found.sort_by_key(|f| !words(&plain(&f.marked)).join(" ").contains(&phrase));
        let mut known = std::collections::HashMap::new();
        let mut out = vec![];
        for f in found {
            let there = known.entry(f.file).or_insert_with(|| {
                file(f.file)
                    .filter(|m| {
                        c.query_row("SELECT size,mtime FROM seen WHERE file=?1", [f.file], |r| {
                            Ok((r.get(0)?, r.get(1)?))
                        })
                        .is_ok_and(|s| same(s, m))
                    })
                    .is_some()
            });
            if !*there {
                continue;
            }
            let before: Option<String> = c
                .query_row(
                    "SELECT text FROM lines WHERE rowid=?1 AND file=?2",
                    [f.row - 1, f.file],
                    |r| r.get(0),
                )
                .optional()?;
            out.push(Hit {
                file: f.file,
                at: f.at,
                parts: parts(&f.marked),
                before: before.unwrap_or_default(),
                after: f.next,
            });
            if out.len() == MOST {
                break;
            }
        }
        Ok(out)
    }
    fn matching(&self, q: &str) -> Result<Vec<Found>> {
        let c = self.c.lock();
        let mut s = c.prepare_cached("SELECT rowid,file,at,highlight(lines,0,?2,?3),next FROM lines WHERE lines MATCH ?1 ORDER BY bm25(lines,4.0,1.0) LIMIT 400")?;
        let v = s
            .query_map(params![q, ON.to_string(), OFF.to_string()], |r| {
                Ok(Found {
                    row: r.get(0)?,
                    file: r.get(1)?,
                    at: r.get(2)?,
                    marked: r.get(3)?,
                    next: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(v)
    }
}
/// Around the words that match. Subtitles never hold these.
const ON: char = '\u{1}';
const OFF: char = '\u{2}';
struct Found {
    row: i64,
    file: i64,
    at: f64,
    marked: String,
    next: String,
}
impl Found {
    fn count(&self, asked: &[String], text: &str) -> usize {
        let has = words(text);
        asked
            .iter()
            .enumerate()
            .filter(|(i, a)| {
                has.iter()
                    .any(|h| h == *a || (*i + 1 == asked.len() && h.starts_with(a.as_str())))
            })
            .count()
    }
    /// How many of the words are in the line itself, and in the line or the one after it.
    fn hits(&self, asked: &[String]) -> usize {
        self.count(asked, &plain(&self.marked))
    }
    fn hits_over(&self, asked: &[String]) -> usize {
        self.count(asked, &format!("{} {}", plain(&self.marked), self.next))
    }
}
fn same(had: (i64, i64), f: &MediaFile) -> bool {
    had.0 == f.size && (had.1 - f.mtime).abs() <= 2
}
fn plain(s: &str) -> String {
    s.replace([ON, OFF], "")
}
/// Words the way the index sees them: no case, no accents on Latin letters, no punctuation.
fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.chars().map(bare).collect())
        .collect()
}
fn bare(c: char) -> char {
    match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}
fn parts(marked: &str) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = vec![];
    let mut on = false;
    for s in marked.split_inclusive([ON, OFF]) {
        let t = s.trim_end_matches([ON, OFF]);
        if !t.is_empty() {
            out.push((t.into(), on));
        }
        if s.ends_with(ON) {
            on = true;
        } else if s.ends_with(OFF) {
            on = false;
        }
    }
    out
}

// ---- reading

#[derive(Debug, Clone, PartialEq)]
enum Source {
    /** The nth subtitle track of the video, and its format. */
    Inside(usize, String),
    Beside(PathBuf, String),
    Pictures,
    Nothing,
}
const TEXT: &[&str] = &["subrip", "ass", "ssa", "mov_text", "webvtt", "text"];
/// Both spellings of the languages that are met most.
const TONGUES: &[&[&str]] = &[
    &["eng", "en"],
    &["jpn", "ja"],
    &["hin", "hi"],
    &["spa", "es"],
    &["fre", "fra", "fr"],
    &["ger", "deu", "de"],
    &["por", "pt"],
    &["ita", "it"],
    &["rus", "ru"],
    &["ara", "ar"],
    &["kor", "ko"],
    &["chi", "zho", "zh"],
    &["dut", "nld", "nl"],
    &["swe", "sv"],
    &["pol", "pl"],
    &["tur", "tr"],
];
fn same_tongue(a: &str, b: &str) -> bool {
    a == b || TONGUES.iter().any(|t| t.contains(&a) && t.contains(&b))
}
/// The lower, the better: the languages somebody wants in order, and tracks with only signs or songs last.
fn rank(lang: &str, title: &str, want: &[String]) -> usize {
    let t = title.to_lowercase();
    let some = ["forced", "sign", "song", "commentary"]
        .iter()
        .any(|w| t.contains(w));
    let last = want.len();
    want.iter()
        .position(|w| same_tongue(w, &lang.to_lowercase()))
        .unwrap_or(last)
        + if some { 100 } else { 0 }
}
/// Subtitle files that belong to a video, with their format and whatever stands between the name and the ending.
fn beside(video: &Path) -> Vec<(PathBuf, String, String)> {
    let (Some(dir), Some(stem)) = (
        video.parent(),
        video
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase()),
    ) else {
        return vec![];
    };
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let kind = match p.extension()?.to_string_lossy().to_lowercase().as_str() {
                "srt" => "subrip",
                "ass" | "ssa" => "ass",
                "vtt" => "webvtt",
                _ => return None,
            };
            let name = p.file_stem()?.to_string_lossy().to_lowercase();
            let tag = name
                .strip_prefix(&stem)
                .filter(|t| t.is_empty() || t.starts_with('.'))?
                .trim_start_matches('.')
                .to_string();
            Some((p, kind.into(), tag))
        })
        .collect();
    v.sort();
    v
}
/// Which subtitles to read. A file beside the video wins over an equally good track, because it's read at once.
fn choose(info: &Value, files: Vec<(PathBuf, String, String)>, want: &[String]) -> Source {
    let own: Vec<&Value> = info["subs"].as_array().into_iter().flatten().collect();
    let of = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let mut all: Vec<(usize, usize, Source)> = files
        .into_iter()
        .map(|(p, kind, tag)| {
            let lang = tag.split('.').next().unwrap_or("").to_string();
            (
                if tag.is_empty() {
                    0
                } else {
                    rank(&lang, &tag, want)
                },
                0,
                Source::Beside(p, kind),
            )
        })
        .collect();
    all.extend(
        own.iter()
            .enumerate()
            .filter(|(_, s)| TEXT.contains(&of(s, "codec").as_str()))
            .map(|(i, s)| {
                (
                    rank(&of(s, "lang"), &of(s, "title"), want),
                    1,
                    Source::Inside(i, of(s, "codec")),
                )
            }),
    );
    all.into_iter().min_by_key(|x| (x.0, x.1)).map_or(
        if own.is_empty() {
            Source::Nothing
        } else {
            Source::Pictures
        },
        |x| x.2,
    )
}

/// Runs ffprobe over one track and collects its lines. `stop` ends it early.
fn read(
    exe: &Path,
    file: &Path,
    track: usize,
    kind: &str,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<(f64, String)>> {
    const IDLE: u32 = 0x40; // the lowest priority
    let no = LET_GO.load(SeqCst);
    if stop() {
        bail!("Stopped");
    }
    let mut child = Command::new(exe)
        .args([
            "-v",
            "error",
            "-select_streams",
            &format!("s:{track}"),
            "-show_entries",
            "packet=pts_time,data",
            "-show_data",
            "-of",
            "default=nw=1",
        ])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW | IDLE)
        .spawn()
        .context("ffprobe did not start")?;
    crate::system::win::adopt(&child);
    let mut out = Lines {
        kind,
        ..Lines::default()
    };
    let pipe = child.stdout.take().context("ffprobe gave nothing")?;
    // Whoever asked for the file while this started found nothing to stop.
    {
        let mut r = READER.lock();
        if LET_GO.load(SeqCst) != no {
            let _ = child.kill();
        }
        *r = Some(child);
    }
    for l in BufReader::new(pipe).split(b'\n') {
        let Ok(l) = l else { break };
        out.take(&String::from_utf8_lossy(&l));
    }
    out.end();
    let ended = READER.lock().take().map(|mut c| c.wait());
    if stop() || LET_GO.load(SeqCst) != no {
        bail!("Stopped");
    }
    if !ended.context("ffprobe is gone")??.success() && out.said.is_empty() {
        bail!("ffprobe could not read it");
    }
    Ok(out.said)
}
/// The program reading right now, and how often it was told to stop.
static READER: Mutex<Option<Child>> = Mutex::new(None);
static LET_GO: AtomicU64 = AtomicU64::new(0);
/// Lets go of the file being read, because it's about to be played, moved or deleted.
pub fn let_go() {
    LET_GO.fetch_add(1, SeqCst);
    if let Some(c) = READER.lock().as_mut() {
        let _ = c.kill();
        let _ = c.wait();
    }
}
/// Puts ffprobe's output back together: a time, then the bytes of a line in hexadecimal.
#[derive(Default)]
struct Lines<'a> {
    kind: &'a str,
    at: f64,
    raw: Vec<u8>,
    said: Vec<(f64, String)>,
}
impl Lines<'_> {
    fn take(&mut self, l: &str) {
        let l = l.trim_end();
        if let Some(t) = l.strip_prefix("pts_time=") {
            self.end();
            self.at = t.parse().unwrap_or(-1.0);
        }
        // "00000010: 6174 652c 2061  ate, a": two characters a byte, up to the first double space.
        else if let Some((_, hex)) = l.split_once(": ") {
            let h: Vec<u8> = hex
                .split("  ")
                .next()
                .unwrap_or("")
                .bytes()
                .filter(u8::is_ascii_hexdigit)
                .collect();
            self.raw.extend(
                h.chunks_exact(2)
                    .filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()),
            );
        }
    }
    fn end(&mut self) {
        let raw = std::mem::take(&mut self.raw);
        let Some(t) = said(self.kind, &raw).filter(|_| self.at >= 0.0) else {
            return;
        };
        // Effects repeat a line many times over.
        if !self
            .said
            .iter()
            .rev()
            .take(4)
            .any(|o| o.1 == t && self.at - o.0 < 2.0)
        {
            self.said.push((self.at, t));
        }
    }
}
/// The words of one subtitle, without its looks.
fn said(kind: &str, raw: &[u8]) -> Option<String> {
    let raw = if kind == "mov_text" {
        let n = usize::from(u16::from_be_bytes([*raw.first()?, *raw.get(1)?]));
        raw.get(2..2 + n)?
    } else {
        raw
    };
    let mut s = std::str::from_utf8(raw)
        .map_or_else(|_| raw.iter().map(|b| *b as char).collect(), str::to_string);
    if matches!(kind, "ass" | "ssa") {
        s = s.splitn(9, ',').nth(8)?.to_string();
        if s.contains("\\p1") || s.contains("\\p2") || s.contains("\\p4") {
            return None;
        }
    }
    s = s
        .replace("\\N", " ")
        .replace("\\n", " ")
        .replace("\\h", " ");
    let (mut out, mut tag) = (String::default(), None);
    for c in s.chars() {
        match tag {
            Some(e) => {
                if c == e {
                    tag = None;
                }
            }
            None => match c {
                '{' => tag = Some('}'),
                '<' => tag = Some('>'),
                c if c.is_control() => out.push(' '),
                c => out.push(c),
            },
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (out.matches(char::is_alphanumeric).count() > 1).then_some(out)
}

/// What has been watched since the lines are kept, newest first, that hasn't been read yet.
fn todo(db: &Db, ix: &Index) -> Result<Vec<MediaFile>> {
    let from = since(db);
    let ids: Vec<i64> = {
        let c = db.lock();
        let mut s = c.prepare("SELECT f.id FROM files f JOIN folders d ON d.id=f.folder_id WHERE f.missing=0 AND d.online=1 AND f.kind!='extra' AND f.probed=1 AND f.last_watched>=?1 AND (f.watched=1 OR (f.duration>0 AND f.played>=f.duration*0.4)) ORDER BY f.last_watched DESC")?;
        let v = s
            .query_map([from], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        v
    };
    let mut out = vec![];
    for i in ids {
        if let Some(f) = db.file(i)? {
            if !ix.has(&f)? {
                out.push(f);
            }
        }
    }
    Ok(out)
}
const SINCE: &str = "lines_since";
fn since(db: &Db) -> i64 {
    db.get(SINCE).parse().unwrap_or(i64::MAX)
}
/// Only what is watched from now on is read by itself.
fn begin(db: &Db) -> Result<()> {
    if db.get(SINCE).is_empty() {
        db.put(SINCE, &now().to_string())?;
    }
    Ok(())
}
/// Reads what was watched before, too.
pub fn read_everything(db: &Db, ix: &Index) -> Result<()> {
    ix.retry()?;
    db.put(SINCE, "1")?;
    ix.wake();
    Ok(())
}
/// Whether everything watched so far is meant to be in the index.
pub fn everything(db: &Db) -> bool {
    since(db) <= 1
}
/// Forgets the lines, and leaves what was watched until now alone from here on.
pub fn forget(db: &Db, ix: &Index) -> Result<()> {
    db.put(SINCE, &now().to_string())?;
    ix.clear()
}

fn read_one(db: &Db, ix: &Index, exe: &Path, f: &MediaFile, stop: &dyn Fn() -> bool) -> Result<()> {
    let slang = db.entry(f.entry_id)?.map(|e| e.slang).unwrap_or_default();
    let usual = crate::system::update::mpv_get(db, "mpv.slang");
    let want: Vec<String> = std::iter::once(slang.as_str())
        .chain(usual.split(','))
        .chain(std::iter::once("eng"))
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty() && s != "no")
        .collect();
    let r = match choose(
        &serde_json::from_str(&f.info).unwrap_or_default(),
        beside(&f.path()),
        &want,
    ) {
        Source::Pictures => return ix.store(f, PICTURES, &[]),
        Source::Nothing => return ix.store(f, NOTHING, &[]),
        Source::Inside(n, k) => read(exe, &f.path(), n, &k, stop),
        Source::Beside(p, k) => read(exe, &p, 0, &k, stop),
    };
    match r {
        Ok(v) => ix.store(f, if v.is_empty() { NOTHING } else { READ }, &v),
        Err(e) if stop() || e.to_string() == "Stopped" || !f.path().is_file() => Err(e),
        Err(e) => {
            crate::note(&format!("lines of {}: {e:#}", f.path().display()));
            ix.store(f, FAILED, &[])
        }
    }
}
/// Reads on a thread of its own, one file at a time, and never while something is playing. `tell` hears how many are left.
pub fn start(db: Db, ix: std::sync::Arc<Index>, tell: impl Fn(usize) + Send + 'static) {
    std::thread::spawn(move || {
        if let Err(e) = begin(&db) {
            crate::note(&format!("lines: {e:#}"));
        }
        while ix.heard.recv().is_ok() {
            let no = LET_GO.load(SeqCst);
            if let Err(e) = pass(&db, &ix, &tell) {
                if LET_GO.load(SeqCst) == no {
                    crate::note(&format!("lines: {e:#}"));
                }
            }
            tell(0);
            if LET_GO.load(SeqCst) != no {
                std::thread::sleep(Duration::from_secs(5));
                ix.wake();
            }
        }
    });
}
fn pass(db: &Db, ix: &Index, tell: &dyn Fn(usize)) -> Result<()> {
    let busy = || crate::library::moving::watched() || !db.on("lines");
    if busy() {
        return Ok(());
    }
    ix.prune(db)?;
    loop {
        // Closing the player asks again.
        if busy() {
            return Ok(());
        }
        let v = todo(db, ix)?;
        tell(v.len());
        let Some(f) = v.iter().find(|f| {
            !crate::library::moving::line()
                .iter()
                .any(|m| m.entry == f.entry_id)
        }) else {
            return Ok(());
        };
        let Some(exe) = crate::player::probe::ffprobe(db) else {
            return Ok(());
        };
        if let Err(e) = read_one(db, ix, &exe, f, &busy) {
            if busy() {
                return Ok(());
            }
            return Err(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn file(id: i64) -> MediaFile {
        MediaFile {
            id,
            size: 10 + id,
            mtime: 5,
            ..Default::default()
        }
    }
    fn text(h: &Hit) -> String {
        h.parts
            .iter()
            .map(|p| {
                if p.1 {
                    format!("[{}]", p.0)
                } else {
                    p.0.clone()
                }
            })
            .collect()
    }
    #[test]
    fn a_quote_is_found() {
        let d = std::env::temp_dir().join(format!("vitrine-lines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let ix = Index::open(&d.join("lines.db")).unwrap();
        let l = |v: &[(f64, &str)]| v.iter().map(|x| (x.0, x.1.to_string())).collect::<Vec<_>>();
        ix.store(
            &file(1),
            READ,
            &l(&[
                (1.0, "The train is late."),
                (4.0, "I have never seen"),
                (6.0, "snow like this, Zoë."),
                (90.0, "Late again? The train, I mean."),
            ]),
        )
        .unwrap();
        ix.store(&file(2), READ, &l(&[(3.0, "Snow. Always snow.")]))
            .unwrap();
        ix.store(&file(3), PICTURES, &[]).unwrap();
        let find = |q: &str| ix.search(q, |i| Some(file(i))).unwrap();
        let said = |q: &str| find(q).iter().map(text).collect::<Vec<_>>();
        assert_eq!(said("train is LATE"), ["The [train] [is] [late]."]);
        let sorted = |q: &str| {
            let mut v = said(q);
            v.sort_by_key(String::len);
            v
        };
        assert_eq!(
            sorted("the train late"),
            [
                "[The] [train] is [late].",
                "[Late] again? [The] [train], I mean."
            ]
        );
        assert_eq!(
            sorted("tra"),
            ["The [train] is late.", "Late again? The [train], I mean."]
        );
        // Over two lines it's found once, where it begins; accents and a wrong word don't matter.
        assert_eq!(said("never seen snow"), ["I have [never] [seen]"]);
        assert_eq!(said("zoe"), ["snow like this, [Zoë]."]);
        assert_eq!(said("always wet snow"), ["[Snow]. [Always] [snow]."]);
        assert!(
            said("quite another thing").is_empty()
                && said("x").is_empty()
                && said("\" OR *").is_empty()
                && said("").is_empty()
        );
        let h = &find("never seen snow")[0];
        assert_eq!(
            (h.file, h.at, h.before.as_str(), h.after.as_str()),
            (1, 4.0, "The train is late.", "snow like this, Zoë.")
        );
        // A file that was replaced or is gone from the library isn't offered.
        assert!(
            ix.search("always", |i| Some(MediaFile { size: 1, ..file(i) }))
                .unwrap()
                .is_empty()
                && ix.search("always", |_| None).unwrap().is_empty()
        );
        assert!(
            ix.has(&file(2)).unwrap()
                && !ix
                    .has(&MediaFile {
                        mtime: 99,
                        ..file(2)
                    })
                    .unwrap()
        );
        assert_eq!(
            ix.count().unwrap(),
            Count {
                lines: 5,
                files: 2,
                pictures: 1
            }
        );
        ix.store(&file(2), READ, &l(&[(3.0, "Rain.")])).unwrap();
        assert!(said("always").is_empty());
        ix.clear().unwrap();
        assert_eq!(ix.count().unwrap(), Count::default());
        drop(ix);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn only_the_words_are_kept() {
        assert_eq!(
            said("subrip", b"<i>I have never seen</i>\r\nsnow like this.").unwrap(),
            "I have never seen snow like this."
        );
        assert_eq!(
            said("ass", b"3,0,Default,,0,0,0,,{\\i1}Well, yes{\\i0},\\Nno.").unwrap(),
            "Well, yes, no."
        );
        assert_eq!(said("ass", b"3,0,D,,0,0,0,,{\\p1}m 0 0 l 9 9{\\p0}"), None);
        assert_eq!(said("mov_text", b"\0\x03yes\0\0\0\x16styl").unwrap(), "yes");
        assert_eq!(said("mov_text", b"\0\0"), None);
        assert_eq!(said("mov_text", b"\0"), None);
        assert_eq!(said("subrip", b"Caf\xe9 au lait").unwrap(), "Café au lait");
        assert_eq!(said("subrip", "♪ ♪".as_bytes()), None);
        let mut l = Lines {
            kind: "subrip",
            ..Lines::default()
        };
        for x in [
            "pts_time=2.500000",
            "data=",
            "00000000: 5468 6520 7472 6169 6e20 6973 206c 6174  The train is lat",
            "00000010: 652e                                     e.",
            "",
            "pts_time=N/A",
            "data=",
            "00000000: 6e6f                                     no",
        ] {
            l.take(x);
        }
        l.end();
        assert_eq!(l.said, [(2.5, "The train is late.".to_string())]);
    }
    #[test]
    fn the_right_subtitles_are_chosen() {
        let want: Vec<String> = ["en", "jpn"].map(String::from).to_vec();
        let t = |c: &str, l: &str, n: &str| json!({"codec": c, "lang": l, "title": n});
        let of = |v: Vec<Value>| choose(&json!({"subs": v}), vec![], &want);
        assert_eq!(
            of(vec![
                t("hdmv_pgs_subtitle", "eng", ""),
                t("ass", "eng", "Signs & Songs"),
                t("ass", "eng", "Full"),
                t("subrip", "ger", "")
            ]),
            Source::Inside(2, "ass".into())
        );
        assert_eq!(
            of(vec![t("subrip", "ger", ""), t("subrip", "ja", "")]),
            Source::Inside(1, "subrip".into())
        );
        assert_eq!(of(vec![t("dvd_subtitle", "eng", "")]), Source::Pictures);
        assert_eq!(of(vec![]), Source::Nothing);
        let d = std::env::temp_dir().join(format!("vitrine-beside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for n in [
            "Frost.mkv",
            "Frost.de.srt",
            "Frost.en.srt",
            "Frost 2.srt",
            "Frost.en.forced.srt",
            "Frost.sub",
        ] {
            std::fs::write(d.join(n), "x").unwrap();
        }
        let b = beside(&d.join("Frost.mkv"));
        assert_eq!(b.len(), 3);
        assert_eq!(
            choose(&json!({"subs": [t("ass", "eng", "")]}), b, &want),
            Source::Beside(d.join("Frost.en.srt"), "subrip".into())
        );
        let _ = std::fs::remove_dir_all(d);
    }
}
