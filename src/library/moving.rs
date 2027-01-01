//! Moves titles to another drive. Everything is copied and read back first, and only then are the originals removed: those of the first title in line stay until the last one is copied, so any of them can still be taken back.
//!
//! A row in `moves` says how far each move is. `copying`: the originals are all there and the copies are ours to throw away.
//! `copied`: the copies are complete, but the library still points at the originals. Versions that don't know this one throw the copies away.
//! `removing`: the copies are complete and in the library, so what is left of the originals can go.
//! `clearing`: given up while a drive was away. The title is free again, and this is only a note of copies to clear when the drive comes back.
use crate::library::db::{Db, Folder, MediaFile};
use crate::library::disks;
use crate::library::ops;
use crate::library::scan;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Room left free on the drive a title goes to. Windows itself needs some to breathe.
pub fn spare(letter: &str) -> i64 {
    let own = std::env::var(SYSTEM_DRIVE).unwrap_or_default();
    if !own.is_empty() && own.eq_ignore_ascii_case(letter) {
        10 << 30
    } else {
        1 << 30
    }
}
const CHUNK: usize = 4 << 20;
/// Windows keeps the letter of its own drive here.
const SYSTEM_DRIVE: &str = "SystemDrive";
/// Debug builds wait this many milliseconds after every piece they copy.
const SLOW: &str = "VITRINE_SLOW";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Item {
    pub from: PathBuf,
    pub to: PathBuf,
    pub size: i64,
    pub mtime: i64,
    /** The library's file, or none for a subtitle, picture or note. */
    pub file: Option<i64>,
    rel: String,
    target: usize,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Target {
    pub path: PathBuf,
    /** The shelf doesn't have this folder yet. */
    pub new: bool,
    /** It is new to the shelf, but holds something already. */
    pub used: bool,
}
/// What a Sonarr or Radarr has to hear once everything is done: the title's folder there, before and after.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tell {
    pub arr: String,
    pub name: String,
    pub item: i64,
    pub from: String,
    pub to: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Plan {
    pub entry: i64,
    pub tab: i64,
    pub title: String,
    pub from: String,
    pub from_name: String,
    pub to: String,
    pub to_name: String,
    pub items: Vec<Item>,
    pub targets: Vec<Target>,
    /** Small files that are at the target already, so they stay where they are. */
    pub left: usize,
    roots: Vec<PathBuf>,
    made: Vec<PathBuf>,
    /** Why some originals are still there. */
    why: String,
    /** Only if the person ticked it. */
    pub tell: Option<Tell>,
}
impl Plan {
    pub fn bytes(&self) -> i64 {
        self.items.iter().map(|i| i.size).sum()
    }
    pub fn videos(&self) -> usize {
        self.items.iter().filter(|i| i.file.is_some()).count()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub entry: i64,
    pub title: String,
    pub to: String,
    pub from_id: String,
    pub to_id: String,
    pub done: i64,
    pub total: i64,
    /** Copies are being read back. */
    pub finishing: bool,
    /** All is copied, but the title is being watched. */
    pub waiting: bool,
    /** All is copied, and the originals go once the whole line is. */
    pub copied: bool,
    /** Still behind others in line. */
    pub behind: bool,
    started: Option<Instant>,
}
impl Progress {
    /// Seconds left, once there is something to go by.
    pub fn left(&self) -> Option<f64> {
        let t = self.started?.elapsed().as_secs_f64();
        (t > 4.0 && self.done * 50 > self.total && self.total > self.done)
            .then(|| t * (self.total - self.done) as f64 / self.done as f64)
    }
}
/// Originals that could not be removed yet, and why.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Left {
    pub count: usize,
    pub why: String,
    /** What came of telling Sonarr or Radarr. */
    pub told: String,
}
#[derive(Debug, PartialEq)]
pub enum End {
    Done(Left),
    /** The copies are there, and the originals stay until the rest of the line is copied, too. */
    Copied,
    Cancelled,
}
/// Where a title was in line when it was taken out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Out {
    Behind,
    Running,
    /** False if a copy couldn't be removed yet. */
    Copied(bool),
}

static QUEUE: Mutex<VecDeque<Plan>> = Mutex::new(VecDeque::new());
/// What is copied and waits for the rest of the line, with its number in the library.
static COPIED: Mutex<Vec<(i64, Plan)>> = Mutex::new(vec![]);
static NOW: Mutex<Option<Progress>> = Mutex::new(None);
static ACTIVE: AtomicI64 = AtomicI64::new(0);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Vitrine is closing. What is copied is finished the next time it opens.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// The titles being played. The player was given the paths of the whole show, so they have to stay good until it closes.
static WATCHED: Mutex<Vec<i64>> = Mutex::new(vec![]);
/// Keeps a title where it is for as long as this lives.
pub struct Watching(i64);
/** Whether anything is playing. */
pub fn watched() -> bool {
    !WATCHED.lock().is_empty()
}
pub fn watching(entry: i64) -> Watching {
    WATCHED.lock().push(entry);
    Watching(entry)
}
impl Drop for Watching {
    fn drop(&mut self) {
        let mut w = WATCHED.lock();
        if let Some(i) = w.iter().position(|e| *e == self.0) {
            w.swap_remove(i);
        }
    }
}

pub fn low(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}
fn part(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".vitrine-part");
    s.into()
}
fn stat(p: &Path) -> Option<(i64, i64)> {
    let m = std::fs::symlink_metadata(p)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    Some((
        m.len() as i64,
        m.modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64),
    ))
}
/// The file is there in full. Some drives keep times to two seconds only.
fn whole(p: &Path, i: &Item) -> bool {
    stat(p).is_some_and(|(size, _)| size == i.size)
}
fn same(p: &Path, i: &Item) -> bool {
    stat(p).is_some_and(|(size, t)| size == i.size && (t - i.mtime).abs() <= 2)
}

// ---- planning

/// What moving a title from one drive to another would do. Changes nothing.
pub fn plan(db: &Db, entry: i64, from: &str, to: &str) -> Result<Plan> {
    let e = db
        .entry(entry)?
        .ok_or_else(|| anyhow!("That title is gone."))?;
    if rows(db)?.iter().any(|r| r.1 == State::Clearing) {
        recover(db)?;
    }
    if busy(db, entry)? {
        bail!("{} is being moved already.", e.title);
    }
    if crate::player::scenes::of(entry) {
        bail!(
            "A scene of {} is being saved. Move it when that's done.",
            e.title
        );
    }
    let mut folders = db.folders(None)?;
    folders.iter_mut().for_each(scan::locate);
    let shown = disks::all(db)?;
    let name = |id: &str| {
        shown
            .iter()
            .find(|s| s.disk.id == id)
            .map(disks::Shown::name)
            .ok_or_else(|| anyhow!("That drive isn't on a shelf any more."))
    };
    let mut p = Plan {
        entry,
        tab: e.tab_id,
        title: e.title,
        from: from.into(),
        from_name: name(from)?,
        to: to.into(),
        to_name: name(to)?,
        ..Default::default()
    };
    if from == to {
        bail!("{} is on {} already.", p.title, p.to_name);
    }
    let here: Vec<&Folder> = folders
        .iter()
        .filter(|f| f.tab_id == e.tab_id && disks::id(f) == from)
        .collect();
    let files = db.files(entry)?;
    for f in here {
        let mine: Vec<&MediaFile> = files.iter().filter(|x| x.folder_id == f.id).collect();
        if !mine.is_empty() {
            gather(db, &folders, f, &mine, &mut p)?;
        }
    }
    if p.items.is_empty() {
        bail!("{} has nothing on {}.", p.title, p.from_name);
    }
    p.made = missing_dirs(&p);
    check(&p, room)?;
    Ok(p)
}

fn gather(
    db: &Db,
    folders: &[Folder],
    f: &Folder,
    mine: &[&MediaFile],
    p: &mut Plan,
) -> Result<()> {
    let root = PathBuf::from(&f.path);
    if !f.online || !root.is_dir() {
        bail!("{} isn't plugged in.", p.from_name);
    }
    let t = target(folders, f, p)?;
    let into = t.path.clone();
    let n = p
        .targets
        .iter()
        .position(|x| x.path == t.path)
        .unwrap_or_else(|| {
            p.targets.push(t);
            p.targets.len() - 1
        });
    p.roots.push(root.clone());
    let mut seen = HashSet::new();
    let item = |from: PathBuf, file: Option<i64>| -> Result<Item> {
        let (size, mtime) = stat(&from).ok_or_else(|| {
            anyhow!(
                "{} isn't there right now. Rescan and try again.",
                from.display()
            )
        })?;
        let rel = from.strip_prefix(&root)?.to_string_lossy().into_owned();
        Ok(Item {
            to: into.join(&rel),
            from,
            size,
            mtime,
            file,
            rel,
            target: n,
        })
    };
    for x in mine {
        let i = item(root.join(&x.rel), Some(x.id))?;
        seen.insert(low(&i.from));
        p.items.push(i);
    }
    for x in extras(db, f, mine, &p.title)? {
        if !seen.insert(low(&x)) {
            continue;
        }
        let i = item(x, None)?;
        if i.to.exists() {
            p.left += 1;
        } else {
            p.items.push(i);
        }
    }
    Ok(())
}

/// Files that go along: all of a folder that holds nothing but this title, otherwise those named after its videos and the scenes saved from them.
fn extras(db: &Db, f: &Folder, mine: &[&MediaFile], title: &str) -> Result<Vec<PathBuf>> {
    let root = Path::new(&f.path);
    let (mut out, mut tops) = (vec![], BTreeSet::new());
    let others: Vec<String> = {
        let c = db.lock();
        let mut s =
            c.prepare("SELECT rel FROM files WHERE folder_id=?1 AND missing=0 AND entry_id!=?2")?;
        let v = s
            .query_map([f.id, mine[0].entry_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        v
    };
    let own = |top: &str| {
        let t = format!("{}\\", top.to_lowercase());
        !others.iter().any(|o| o.to_lowercase().starts_with(&t))
    };
    for x in mine {
        match x.rel.split_once('\\') {
            Some((top, _)) if own(top) => {
                tops.insert(top.to_string());
            }
            _ => {
                out.extend(ops::sidecars(&x.path()));
                out.extend(crate::player::scenes::beside(
                    &x.path(),
                    title,
                    &crate::player::label(x),
                ));
            }
        }
    }
    for t in tops {
        out.extend(
            walkdir::WalkDir::new(root.join(t))
                .follow_links(false)
                .into_iter()
                .flatten()
                .filter(|e| e.file_type().is_file())
                .map(walkdir::DirEntry::into_path),
        );
    }
    Ok(out)
}

/// The folder a title goes to: the shelf's own on that drive if it has one, otherwise a new one named like the old.
fn target(folders: &[Folder], f: &Folder, p: &Plan) -> Result<Target> {
    let last = |s: &str| {
        Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    };
    let there: Vec<&Folder> = folders.iter().filter(|x| disks::id(x) == p.to).collect();
    let any = there
        .iter()
        .find(|x| Path::new(&x.path).is_dir())
        .ok_or_else(|| anyhow!("{} isn't plugged in.", p.to_name))?;
    let own: Vec<&&Folder> = there
        .iter()
        .filter(|x| x.tab_id == f.tab_id && Path::new(&x.path).is_dir())
        .collect();
    if let Some(x) = own
        .iter()
        .find(|x| {
            last(&x.path).map(|n| n.to_lowercase()) == last(&f.path).map(|n| n.to_lowercase())
        })
        .or(own.first())
    {
        return Ok(Target {
            path: PathBuf::from(&x.path),
            ..Default::default()
        });
    }
    let root = disks::of(&any.path)
        .ok_or_else(|| anyhow!("{} isn't plugged in.", p.to_name))?
        .root;
    let name = last(&f.path).unwrap_or_else(|| "Vitrine".into());
    for n in [name.clone(), format!("{name} (Vitrine)")] {
        let path = PathBuf::from(format!("{root}\\{n}"));
        let l = low(&path);
        // Never inside another shelf's folder or around one: the title would show up twice.
        if there.iter().any(|x| {
            let o = x.path.to_lowercase();
            l == o || l.starts_with(&format!("{o}\\")) || o.starts_with(&format!("{l}\\"))
        }) {
            continue;
        }
        let used = std::fs::read_dir(&path).is_ok_and(|mut d| d.next().is_some());
        return Ok(Target {
            path,
            new: true,
            used,
        });
    }
    bail!(
        "This shelf has no folder on {}. Add one in Settings, Library first.",
        p.to_name
    )
}

/// Folders a move has to make, so that a cancelled one can take them away again.
fn missing_dirs(p: &Plan) -> Vec<PathBuf> {
    let mut out = BTreeSet::new();
    for i in &p.items {
        for d in i.to.ancestors().skip(1).take_while(|d| !d.exists()) {
            out.insert(d.to_path_buf());
        }
    }
    out.into_iter().collect()
}

/// What will be free on a drive once everything that is in line now is done.
pub fn room(d: &disks::Disk) -> i64 {
    line().iter().fold(d.free, |free, m| {
        let (size, here) = (m.total / 2, if m.copied { m.total / 2 } else { m.done / 2 });
        free + if m.from_id == d.id { size } else { 0 }
            - if m.to_id == d.id { size - here } else { 0 }
    })
}
fn target_drive(p: &Plan) -> Option<disks::Disk> {
    p.targets
        .first()
        .and_then(|t| disks::of(&t.path.to_string_lossy()))
        .filter(|d| d.id == p.to)
}
/// The drive it goes to is there, but has no room at the moment.
fn tight(p: &Plan) -> bool {
    target_drive(p).is_some_and(|d| d.free < p.bytes() + spare(&d.letter))
}
/// Everything that has to be true before the first byte is copied. `free` says how much room a drive has.
fn check(p: &Plan, free: impl Fn(&disks::Disk) -> i64) -> Result<()> {
    let mut to = HashSet::new();
    for i in &p.items {
        if !same(&i.from, i) {
            bail!(
                "{} changed or isn't there any more. Rescan and try again.",
                disks::show(&i.from)
            );
        }
        if i.to.exists() || !to.insert(low(&i.to)) {
            bail!(
                "{} has a file named {} in the same place already.",
                p.to_name,
                i.to.file_name().unwrap_or_default().to_string_lossy()
            );
        }
    }
    let d = target_drive(p).ok_or_else(|| anyhow!("{} isn't plugged in.", p.to_name))?;
    let need = p.bytes() + spare(&d.letter);
    let free = free(&d);
    if free < need {
        bail!(
            "{} doesn't have enough room. It has {} free and this needs {}.",
            p.to_name,
            crate::ui::size(free.max(1)),
            crate::ui::size(need)
        );
    }
    Ok(())
}

// ---- moving

/// Whether a title is being moved or waits to be. Once the copies are in the library it is free again, even if an original is still there.
pub fn busy(db: &Db, entry: i64) -> Result<bool> {
    let waits = QUEUE.lock().iter().any(|p| p.entry == entry);
    let runs = NOW.lock().as_ref().is_some_and(|n| n.entry == entry);
    Ok(waits
        || runs
        || rows(db)?
            .iter()
            .any(|r| matches!(r.1, State::Copying | State::Copied) && r.2.entry == entry))
}
/// What a finished move could not remove yet.
pub fn left(db: &Db, entry: i64) -> Option<String> {
    let (_, _, p) = rows(db)
        .ok()?
        .into_iter()
        .find(|r| r.1 == State::Removing && r.2.entry == entry && r.0 != ACTIVE.load(SeqCst))?;
    let n = p.items.len();
    Some(format!(
        "{} still on {}{}. Vitrine tries again at every scan, or you can delete {} yourself.",
        if n == 1 {
            "1 original is".into()
        } else {
            format!("{n} originals are")
        },
        p.from_name,
        if p.why.is_empty() {
            String::default()
        } else {
            format!(", because {}", p.why)
        },
        if n == 1 { "it" } else { "them" }
    ))
}
pub fn now() -> Option<Progress> {
    NOW.lock().clone()
}
fn start_of(p: &Plan) -> Progress {
    Progress {
        entry: p.entry,
        title: p.title.clone(),
        to: p.to_name.clone(),
        from_id: p.from.clone(),
        to_id: p.to.clone(),
        total: p.bytes() * 2,
        ..Default::default()
    }
}
fn all_copied(p: &Plan) -> Progress {
    Progress {
        done: p.bytes() * 2,
        copied: true,
        ..start_of(p)
    }
}
/// The move that is running, those that are copied, and those behind it.
pub fn line() -> Vec<Progress> {
    let mut v: Vec<Progress> = NOW
        .lock()
        .iter()
        .filter(|n| n.entry != 0)
        .cloned()
        .collect();
    v.extend(COPIED.lock().iter().map(|c| all_copied(&c.1)));
    v.extend(QUEUE.lock().iter().map(|p| Progress {
        behind: true,
        ..start_of(p)
    }));
    v
}
/// How many are copied and wait for the rest.
pub fn copied() -> usize {
    COPIED.lock().len()
}
pub fn waiting() -> usize {
    QUEUE.lock().len()
}
/// Stops the move that is running. Nothing is lost: the originals are still there.
pub fn cancel() {
    CANCEL.store(true, SeqCst);
}
/// Stops everything when the app closes, and gives the copy in progress a moment to be cleared away.
pub fn stop() {
    CLOSING.store(true, SeqCst);
    for _ in 0..60 {
        QUEUE.lock().clear();
        cancel();
        if NOW.lock().is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Takes a title out of the line, wherever it stands, and throws its copies away. None if it's too late or was never in it. The others go on.
pub fn take_out(db: &Db, entry: i64) -> Result<Option<Out>> {
    {
        let mut q = QUEUE.lock();
        if let Some(i) = q.iter().position(|p| p.entry == entry) {
            q.remove(i);
            return Ok(Some(Out::Behind));
        }
    }
    if stop_now(entry) {
        return Ok(Some(Out::Running));
    }
    let _one = scan::COMPARING.lock();
    let taken = {
        let mut c = COPIED.lock();
        c.iter()
            .position(|c| c.1.entry == entry)
            .map(|i| c.remove(i))
    };
    let Some((id, _)) = taken else {
        return Ok(stop_now(entry).then_some(Out::Running));
    };
    give_up(db, id)?;
    Ok(Some(Out::Copied(!rows(db)?.iter().any(|r| r.0 == id))))
}
/// Stops the move that is running if it's this title's.
fn stop_now(entry: i64) -> bool {
    let now = NOW.lock();
    let it = now.as_ref().is_some_and(|n| n.entry == entry);
    if it {
        cancel();
    }
    it
}

/// Adds a move to the line and works through it, one at a time. `tell` hears how each one ended.
pub fn enqueue(db: Db, p: Plan, tell: impl Fn(&Plan, Result<End>) + Send + 'static) {
    {
        let mut now = NOW.lock();
        QUEUE.lock().push_back(p);
        if now.is_some() {
            return;
        }
        *now = Some(Progress::default());
    }
    std::thread::spawn(move || {
        while let Some(s) = next() {
            awake(true);
            match s {
                Step::Copy(p) => match copy_in(&db, &p) {
                    // The last in line is finished at once, so there's nothing to say yet.
                    Ok((id, full)) => {
                        if !keep(id, full) {
                            clear_up(&db, id);
                            tell(&p, Ok(End::Cancelled));
                        } else if waiting() > 0 {
                            tell(&p, Ok(End::Copied));
                        }
                    }
                    Err(e) => tell(&p, ended(e)),
                },
                Step::Finish(id, p) => {
                    let r = conclude(&db, id, &p);
                    tell(&p, r);
                }
            }
            awake(false);
        }
    });
}
enum Step {
    Copy(Plan),
    Finish(i64, Plan),
}
/// What to do now: copy the next one in line. Once all are copied, or if a drive has no room before that, the originals of one that is copied go.
fn next() -> Option<Step> {
    // A sleeping drive takes its time to say how much room it has, so nobody has to wait for the line meanwhile.
    let front = QUEUE.lock().front().cloned();
    let front = front.filter(tight);
    let mut now = NOW.lock();
    CANCEL.store(false, SeqCst);
    if CLOSING.load(SeqCst) {
        *now = None;
        return None;
    }
    let first = front
        .and_then(|p| ready(|q| q.from == p.to))
        .map(|(id, p)| Step::Finish(id, p));
    let s = first
        .or_else(|| QUEUE.lock().pop_front().map(Step::Copy))
        .or_else(|| ready(|_| true).map(|(id, p)| Step::Finish(id, p)));
    *now = match &s {
        Some(Step::Copy(p)) => Some(start_of(p)),
        Some(Step::Finish(_, p)) => Some(all_copied(p)),
        None => None,
    };
    s
}
/// Puts a copied one aside until the rest of the line is copied. False if it was stopped at the last moment.
fn keep(id: i64, p: Plan) -> bool {
    let mut now = NOW.lock();
    if CANCEL.load(SeqCst) {
        return false;
    }
    COPIED.lock().push((id, p));
    ACTIVE.store(0, SeqCst);
    *now = Some(Progress::default());
    true
}
/// Takes the next copied one of a kind, if possible one that nobody is watching.
fn ready(kind: impl Fn(&Plan) -> bool) -> Option<(i64, Plan)> {
    let mut c = COPIED.lock();
    let w = WATCHED.lock();
    let i = c
        .iter()
        .position(|c| kind(&c.1) && !w.contains(&c.1.entry))
        .or_else(|| c.iter().position(|c| kind(&c.1)))?;
    ACTIVE.store(c[i].0, SeqCst);
    Some(c.remove(i))
}
fn awake(on: bool) {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };
    unsafe {
        let _ = SetThreadExecutionState(if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        });
    }
}

/// Copies a title and leaves it at that. Gives its number in the library, and the plan as it was carried out.
fn copy_in(db: &Db, p: &Plan) -> Result<(i64, Plan)> {
    let mut p = p.clone();
    check(&p, |d| d.free)?;
    crate::library::lines::let_go();
    p.made = missing_dirs(&p);
    let id = begin(db, &p)?;
    let r = copy_all(&p).and_then(|()| {
        let c = db.lock();
        c.execute("UPDATE moves SET state='copied' WHERE id=?1", [id])?;
        flush(&c)
    });
    if let Err(e) = r {
        clear_up(db, id);
        return Err(e);
    }
    Ok((id, p))
}
/// Points the library at the copies and removes the originals.
fn conclude(db: &Db, id: i64, p: &Plan) -> Result<End> {
    let (p, from, _) = located(p.clone());
    let end = match hand_over(db, id, &p, from) {
        Ok(()) => finish(db, id, &p)
            .and_then(|l| {
                if l.count == 0 && p.tell.is_some() {
                    Ok(Left {
                        told: tell(db, id, &p)?,
                        ..l
                    })
                } else {
                    Ok(l)
                }
            })
            .map(End::Done),
        Err(_) if CLOSING.load(SeqCst) => Ok(End::Copied),
        Err(e) => {
            clear_up(db, id);
            ended(e)
        }
    };
    ACTIVE.store(0, SeqCst);
    end
}
/// The same way out as after a crash: the copies go, the originals were never touched.
fn clear_up(db: &Db, id: i64) {
    let _one = scan::COMPARING.lock();
    if let Err(x) = give_up(db, id) {
        crate::note(&format!("clearing up a move: {x:#}"));
    }
    ACTIVE.store(0, SeqCst);
}
fn ended(e: anyhow::Error) -> Result<End> {
    if CANCEL.load(SeqCst) {
        Ok(End::Cancelled)
    } else {
        Err(e)
    }
}

/// The copies are only good for as long as the originals are what was copied.
fn current(p: &Plan) -> Result<()> {
    if let Some(i) = p.items.iter().find(|i| !same(&i.from, i)) {
        bail!(
            "{} changed after it was copied, so the copies weren't used",
            disks::show(&i.from)
        );
    }
    Ok(())
}
/// Switches the library over, but not under somebody who is watching the title. `from`: the drive with the originals is there.
fn hand_over(db: &Db, id: i64, p: &Plan, from: bool) -> Result<()> {
    loop {
        {
            let _one = scan::COMPARING.lock();
            let w = WATCHED.lock();
            if CANCEL.load(SeqCst) {
                bail!("Cancelled");
            }
            if !w.contains(&p.entry) {
                if from {
                    current(p)?;
                }
                return commit(db, id, p);
            }
        }
        if let Some(n) = NOW.lock().as_mut() {
            n.waiting = true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
/// Lets a playing video have the disk most of the time.
fn give_way(busy: Instant) {
    if !WATCHED.lock().is_empty() {
        std::thread::sleep(
            (busy.elapsed() * 3).clamp(Duration::from_millis(20), Duration::from_millis(500)),
        );
    }
}

/// Notes the move down before anything is written.
fn begin(db: &Db, p: &Plan) -> Result<i64> {
    let _one = scan::COMPARING.lock();
    let c = db.lock();
    c.execute(
        "INSERT INTO moves(state,plan) VALUES('copying',?1)",
        [serde_json::to_string(p)?],
    )?;
    let id = c.last_insert_rowid();
    ACTIVE.store(id, SeqCst);
    if let Err(e) = flush(&c) {
        return Err(forget(&c, id, e));
    }
    Ok(id)
}
/// Takes back a move that never began, so that its title isn't held up.
fn forget(c: &rusqlite::Connection, id: i64, e: anyhow::Error) -> anyhow::Error {
    ACTIVE.store(0, SeqCst);
    if let Err(x) = c.execute("DELETE FROM moves WHERE id=?1", [id]) {
        crate::note(&format!("taking back a move: {x}"));
    }
    e
}
/// Makes sure what was written to the library is on the disk before files are touched.
fn flush(c: &rusqlite::Connection) -> Result<()> {
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

fn copy_all(p: &Plan) -> Result<()> {
    for i in &p.items {
        copy(i).with_context(|| {
            format!(
                "Copying {} stopped",
                i.from.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
    }
    Ok(())
}

fn copy(i: &Item) -> Result<()> {
    if let Some(d) = i.to.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = part(&i.to);
    let sum = write(i, &tmp)?;
    advance(0, true);
    if digest(&tmp, i.size)? != sum {
        bail!("The copy doesn't match the original, so the drive may have a problem");
    }
    if !same(&i.from, i) {
        bail!("The file changed while it was copied");
    }
    rename_new(&tmp, &i.to)
}
/// Writes the copy under its temporary name, and gives the checksum of what was read.
fn write(i: &Item, tmp: &Path) -> Result<Vec<u8>> {
    let mut src = File::open(&i.from)?;
    let meta = src.metadata()?;
    let mut dst = OpenOptions::new().write(true).create_new(true).open(tmp)?;
    dst.set_len(i.size as u64)?;
    let (mut buf, mut sum, mut left) = (vec![0u8; CHUNK], Sha256::default(), i.size);
    loop {
        if CANCEL.load(SeqCst) {
            bail!("Cancelled");
        }
        let t = Instant::now();
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        left -= n as i64;
        if left < 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
        sum.update(&buf[..n]);
        advance(n as i64, false);
        give_way(t);
        slow();
    }
    if left != 0 {
        bail!("The file changed while it was copied");
    }
    let mut t = std::fs::FileTimes::default().set_modified(meta.modified()?);
    if let Ok(c) = meta.created() {
        t = t.set_created(c);
    }
    dst.set_times(t)?;
    dst.sync_all()?;
    Ok(sum.finalize().to_vec())
}
fn advance(n: i64, finishing: bool) {
    if let Some(p) = NOW.lock().as_mut() {
        p.started.get_or_insert_with(Instant::now);
        p.done += n;
        p.finishing = finishing;
    }
}
/// Debug builds can copy slowly, to see what happens half way.
fn slow() {
    if cfg!(debug_assertions) {
        if let Some(ms) = std::env::var(SLOW).ok().and_then(|s| s.parse().ok()) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
}

/// Reads a file back from the drive itself, past Windows' memory of what was just written.
fn digest(p: &Path, size: i64) -> Result<Vec<u8>> {
    const NO_BUFFERING: u32 = 0x2000_0000;
    let done = NOW.lock().as_ref().map_or(0, |n| n.done);
    let direct = OpenOptions::new()
        .read(true)
        .custom_flags(NO_BUFFERING)
        .open(p)
        .map_err(Into::into)
        .and_then(|f| hash(f, size));
    match direct {
        Err(e) if !CANCEL.load(SeqCst) => {
            crate::note(&format!(
                "reading {} back the plain way: {e:#}",
                p.display()
            ));
            if let Some(n) = NOW.lock().as_mut() {
                n.done = done;
            }
            hash(File::open(p)?, size)
        }
        r => r,
    }
}
fn hash(mut f: File, size: i64) -> Result<Vec<u8>> {
    const SECTOR: usize = 4096; // such reads have to start and end on a sector, in memory too
    let mut raw = vec![0u8; CHUNK + SECTOR];
    let at = raw.as_ptr().align_offset(SECTOR);
    let buf = &mut raw[at..at + CHUNK];
    let (mut sum, mut got) = (Sha256::default(), 0);
    while got < size {
        if CANCEL.load(SeqCst) {
            bail!("Cancelled");
        }
        let t = Instant::now();
        let n = f.read(buf)?;
        if n == 0 {
            break;
        }
        sum.update(&buf[..n]);
        got += n as i64;
        advance(n as i64, true);
        give_way(t);
        slow();
    }
    if got != size {
        bail!("The copy is not complete");
    }
    Ok(sum.finalize().to_vec())
}

fn wide(p: &Path) -> windows::core::HSTRING {
    let s = p.to_string_lossy();
    if s.len() < 240 || s.starts_with(r"\\?\") {
        return (&*s).into();
    }
    s.strip_prefix(r"\\")
        .map_or_else(|| format!(r"\\?\{s}"), |r| format!(r"\\?\UNC\{r}"))
        .into()
}
/// Gives a finished copy its name. Unlike `std::fs::rename` this never replaces a file.
fn rename_new(from: &Path, to: &Path) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    unsafe {
        MoveFileExW(&wide(from), &wide(to), MOVEFILE_WRITE_THROUGH)?;
    }
    Ok(())
}

/// Points the library at the copies, in one step. The files keep their ids, so history and places stay. The caller holds `COMPARING`.
fn commit(db: &Db, id: i64, p: &Plan) -> Result<()> {
    if let Some(i) = p.items.iter().find(|i| !whole(&i.to, i)) {
        bail!("{} isn't there any more", disks::show(&i.to));
    }
    let mut c = db.lock();
    let t = c.transaction()?;
    let mut ids = vec![];
    for f in &p.targets {
        let path = f.path.to_string_lossy();
        let (volume, label) = scan::volume(&path).unwrap_or_default();
        // The shelf may know this folder under the letter its drive had before.
        let had: Vec<Folder> = {
            let mut s = t.prepare("SELECT id,path,volume FROM folders WHERE tab_id=?1")?;
            let v = s
                .query_map([p.tab], |r| {
                    Ok(Folder {
                        id: r.get(0)?,
                        path: r.get(1)?,
                        volume: r.get(2)?,
                        ..Default::default()
                    })
                })?
                .collect::<Result<_, _>>()?;
            v
        };
        let alike = |a: &str| {
            a.eq_ignore_ascii_case(&path)
                || (volume != 0
                    && a.get(1..2) == Some(":")
                    && a.get(1..).map(str::to_lowercase) == path.get(1..).map(str::to_lowercase))
        };
        ids.push(
            if let Some(x) = had.iter().find(|x| {
                alike(&x.path) && (x.path.eq_ignore_ascii_case(&path) || x.volume == volume)
            }) {
                t.execute(
                    "UPDATE folders SET path=?2,online=1 WHERE id=?1",
                    params![x.id, path],
                )?;
                x.id
            } else {
                t.execute(
                    "INSERT INTO folders(tab_id,path,volume,label) VALUES(?1,?2,?3,?4)",
                    params![p.tab, path, volume, label],
                )?;
                t.last_insert_rowid()
            },
        );
    }
    for i in &p.items {
        let (Some(file), Some((_, mtime))) = (i.file, stat(&i.to)) else {
            continue;
        };
        t.execute(
            "DELETE FROM files WHERE folder_id=?1 AND rel=?2 AND id!=?3",
            params![ids[i.target], i.rel, file],
        )?;
        t.execute(
            "UPDATE files SET folder_id=?2,rel=?3,mtime=?4,missing=0 WHERE id=?1",
            params![file, ids[i.target], i.rel, mtime],
        )?;
    }
    t.execute("UPDATE moves SET state='removing' WHERE id=?1", [id])?;
    t.commit()?;
    flush(&c)
}

/// Where the library has this file now: it may have been renamed or moved on since.
fn placed(db: &Db, i: &Item, or: &Path) -> PathBuf {
    i.file
        .and_then(|f| db.file(f).ok().flatten())
        .map_or_else(|| or.into(), |f| f.path())
}
fn reason(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(32 | 33) => "another program has it open".into(),
        Some(5) => "Windows doesn't allow it".into(),
        _ => e.to_string().to_lowercase(),
    }
}

/// Removes the originals whose copies are in place, and tells what is left for later.
fn finish(db: &Db, id: i64, p: &Plan) -> Result<Left> {
    let mut left = vec![];
    let mut why = String::default();
    let there = |x: &Path, id: &str| disks::of(&x.to_string_lossy()).is_some_and(|d| d.id == id);
    for i in &p.items {
        let copy = placed(db, i, &i.to);
        let moved_on = low(&copy) != low(&i.to);
        if low(&copy) == low(&i.from) {
            continue;
        }
        if !same(&i.from, i) || !whole(&copy, i) {
            // A drive that went away is waited for. Otherwise the original is gone, is a different file by now, or is all there is, so it stays.
            let away = !there(&i.from, &p.from)
                || if moved_on {
                    disks::of(&copy.to_string_lossy()).is_none()
                } else {
                    !there(&i.to, &p.to)
                };
            if away {
                left.push(i.clone());
                why = "a drive isn't plugged in".into();
            }
            continue;
        }
        if let Err(e) = remove(&i.from) {
            crate::note(&format!("removing {}: {e:#}", i.from.display()));
            left.push(i.clone());
            why = reason(&e);
        }
    }
    let dirs: BTreeSet<PathBuf> = p
        .items
        .iter()
        .filter_map(|i| i.from.parent().map(Path::to_path_buf))
        .collect();
    for d in dirs.into_iter().rev() {
        if let Some(r) = p.roots.iter().find(|r| d.starts_with(r)) {
            empty(&d, r);
        }
    }
    let n = left.len();
    struck(db, id, p, &why, left)?;
    log(db, p)?;
    Ok(Left {
        count: n,
        why,
        ..Default::default()
    })
}
/// Notes what is still to be done for a move whose originals were removed, as far as they could be.
fn struck(db: &Db, id: i64, p: &Plan, why: &str, left: Vec<Item>) -> Result<()> {
    let c = db.lock();
    let n = left.len();
    if n == 0 && p.tell.is_some() {
        c.execute("UPDATE moves SET state='telling' WHERE id=?1", [id])?;
    } else if n == 0 {
        c.execute("DELETE FROM moves WHERE id=?1", [id])?;
    } else {
        c.execute(
            "UPDATE moves SET plan=?2 WHERE id=?1",
            params![
                id,
                serde_json::to_string(&Plan {
                    items: left,
                    why: why.into(),
                    ..p.clone()
                })?
            ],
        )?;
    }
    Ok(())
}
fn empty(d: &Path, root: &Path) {
    ops::clear_empty(d.to_path_buf(), root);
}
/// Removes a file, also one marked read-only.
fn remove(p: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_READONLY, FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW,
    };
    let has = std::fs::metadata(p)?.file_attributes();
    if has & FILE_ATTRIBUTE_READONLY.0 != 0 {
        unsafe {
            SetFileAttributesW(
                &wide(p),
                FILE_FLAGS_AND_ATTRIBUTES(has & !FILE_ATTRIBUTE_READONLY.0),
            )
        }?;
    }
    std::fs::remove_file(p)
}
fn log(db: &Db, p: &Plan) -> Result<()> {
    // Finishing an old move doesn't write it down again.
    let first = format!("{} from {} to {}", p.title, p.from_name, p.to_name);
    let list: Vec<String> = p.items.iter().map(|i| disks::show(&i.to)).collect();
    let known: bool = db.lock().query_row("SELECT EXISTS(SELECT 1 FROM log WHERE kind='Moved' AND summary=?1 AND instr(detail,?2)>0 AND ts>?3)", params![first, list[0], crate::library::db::now() - 30 * 86400], |r| r.get(0))?;
    if !known {
        db.log("Moved", &first, &list.join("\n"), p.bytes(), "")?;
    }
    Ok(())
}

// ---- after a crash or an unplugged drive

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Copying,
    Copied,
    Removing,
    Clearing,
    /** All done here, but Sonarr or Radarr has to hear of it. */
    Telling,
}
type Row = (i64, State, Plan);
fn rows(db: &Db) -> Result<Vec<Row>> {
    let c = db.lock();
    let mut s = c.prepare("SELECT id,state,plan FROM moves")?;
    let v: Vec<(i64, String, String)> = s
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    Ok(v.into_iter()
        .filter_map(|(i, r, p)| {
            Some((
                i,
                match r.as_str() {
                    "copying" => State::Copying,
                    "copied" => State::Copied,
                    "removing" => State::Removing,
                    "telling" => State::Telling,
                    _ => State::Clearing,
                },
                serde_json::from_str(&p).ok()?,
            ))
        })
        .collect())
}
/// The same move with its paths as they are now, in case a drive came back under another letter. Tells which of the two drives are there.
fn located(mut p: Plan) -> (Plan, bool, bool) {
    fn swap(p: &mut PathBuf, l: &str) {
        let s = p.to_string_lossy();
        if s.get(1..2) == Some(":") {
            *p = PathBuf::from(format!("{l}{}", &s[2..]));
        }
    }
    let head = |p: PathBuf| p.to_string_lossy().get(..2).unwrap_or("").to_string();
    let (a, b) = (
        p.roots
            .first()
            .and_then(|r| disks::find(r, &p.from))
            .map(head),
        p.targets
            .first()
            .and_then(|t| disks::find(&t.path, &p.to))
            .map(head),
    );
    if let Some(l) = &a {
        p.roots.iter_mut().for_each(|r| swap(r, l));
        p.items.iter_mut().for_each(|i| swap(&mut i.from, l));
    }
    if let Some(l) = &b {
        p.targets.iter_mut().for_each(|t| swap(&mut t.path, l));
        p.made.iter_mut().for_each(|d| swap(d, l));
        p.items.iter_mut().for_each(|i| swap(&mut i.to, l));
    }
    (p, a.is_some(), b.is_some())
}

/// Files a scan has to leave alone: copies that aren't complete yet, originals that are about to go, and copies of a move that was given up.
pub fn in_between(db: &Db) -> Result<HashSet<String>> {
    let mut v = HashSet::new();
    for (_, state, p) in rows(db)? {
        // The title may have moved to the very same place since then.
        let theirs =
            |i: &Item| state != State::Clearing || low(&placed(db, i, &i.from)) != low(&i.to);
        if state != State::Telling {
            v.extend(located(p).0.items.iter().filter(|i| theirs(i)).map(|i| {
                low(if state == State::Removing {
                    &i.from
                } else {
                    &i.to
                })
            }));
        }
    }
    Ok(v)
}

/// In line or running. A title passes from one to the other under this lock, so it's never seen in neither.
fn ours(id: i64) -> bool {
    let c = COPIED.lock();
    id == ACTIVE.load(SeqCst) || c.iter().any(|c| c.0 == id)
}
/// Ends the moves that were cut short, as far as the drives that are there allow. Does nothing to those in line.
pub fn recover(db: &Db) -> Result<()> {
    {
        let _one = scan::COMPARING.lock();
        for (id, ..) in rows(db)? {
            if !ours(id) {
                settle(db, id)?;
            }
        }
    }
    for (id, state, p) in rows(db)? {
        if state == State::Telling && id != ACTIVE.load(SeqCst) {
            tell(db, id, &p)?;
        }
    }
    Ok(())
}
/// Whether Sonarr or Radarr can be told: exactly one manages the title, the whole title goes from one folder to one other, and that folder is the one it has there.
pub fn tellable(db: &Db, p: &Plan, homes: &[crate::online::arr::Home]) -> Option<Tell> {
    let ([h], [root], [t]) = (homes, &p.roots[..], &p.targets[..]) else {
        return None;
    };
    if db.files(p.entry).ok()?.len() != p.videos() {
        return None;
    }
    let (from, root) = (
        h.path.replace('/', "\\").trim_end_matches('\\').to_string(),
        root.to_string_lossy().trim_end_matches('\\').to_string(),
    );
    if !from
        .to_lowercase()
        .starts_with(&format!("{}\\", root.to_lowercase()))
    {
        return None;
    }
    let own = format!("{}\\", from.to_lowercase());
    if !p
        .items
        .iter()
        .filter(|i| i.file.is_some())
        .all(|i| low(&i.from).starts_with(&own))
    {
        return None;
    }
    Some(Tell {
        arr: h.arr.clone(),
        name: h.name.clone(),
        item: h.item,
        to: format!(
            "{}{}",
            t.path.to_string_lossy().trim_end_matches('\\'),
            from.get(root.len()..)?
        ),
        from,
    })
}
/// Changes the folder in Sonarr or Radarr. Tried once; if it fails the person hears what to do.
fn tell(db: &Db, id: i64, p: &Plan) -> Result<String> {
    let Some(t) = &p.tell else {
        drop_row(db, id)?;
        return Ok(String::default());
    };
    let r = crate::online::arr::Arr::new(db, &t.arr)
        .ok_or_else(|| anyhow!("It isn't set up any more"))
        .and_then(|a| a.repath(t.item, &t.from, &t.to));
    drop_row(db, id)?;
    Ok(match r {
        Ok(()) => {
            db.log(
                "Changed",
                &format!("Folder of {} in {}", p.title, t.name),
                &format!("{}\n{}", t.from, t.to),
                0,
                "",
            )?;
            format!("{} knows its new folder.", t.name)
        }
        Err(e) => {
            crate::note(&format!("telling {}: {e:#}", t.name));
            db.log(
                "Not changed",
                &format!("Folder of {} in {}", p.title, t.name),
                &format!("{e:#}. Change it there by hand to {}", t.to),
                0,
                "",
            )?;
            format!(
                "{} couldn't be told ({e}). Change the folder there by hand to {}.",
                t.name, t.to
            )
        }
    })
}
fn drop_row(db: &Db, id: i64) -> Result<()> {
    db.lock().execute("DELETE FROM moves WHERE id=?1", [id])?;
    Ok(())
}

fn settle(db: &Db, id: i64) -> Result<()> {
    let Some((_, State::Copied, p)) = rows(db)?.into_iter().find(|r| r.0 == id) else {
        return give_up(db, id);
    };
    let (p, from, to) = located(p);
    if !to {
        return give_up(db, id);
    }
    if WATCHED.lock().contains(&p.entry) {
        return Ok(());
    }
    let r = if from { current(&p) } else { Ok(()) };
    if let Err(e) = r.and_then(|()| commit(db, id, &p)) {
        crate::note(&format!("moving {}: {e:#}", p.title));
        db.log(
            "Not moved",
            &format!("{} from {} to {}", p.title, p.from_name, p.to_name),
            &format!("{e:#}."),
            0,
            "",
        )?;
        return give_up(db, id);
    }
    if from {
        finish(db, id, &p)?;
    }
    Ok(())
}
/// Ends a move: forward if the library points at the copies already, otherwise back.
fn give_up(db: &Db, id: i64) -> Result<()> {
    let Some((_, state, p)) = rows(db)?.into_iter().find(|r| r.0 == id) else {
        return Ok(());
    };
    let (p, from, to) = located(p);
    match state {
        State::Telling => Ok(()),
        State::Removing => go_on(db, id, &p, from, to),
        _ => undo(db, id, state, &p, from, to),
    }
}
/// The library already points at the copies: the originals still have to go.
fn go_on(db: &Db, id: i64, p: &Plan, from: bool, to: bool) -> Result<()> {
    if from && to {
        finish(db, id, p)?;
    }
    // The shelf gave that folder up, so the originals are what's left of the title.
    else if !to && !known(db, p)? {
        drop_row(db, id)?;
    }
    Ok(())
}
/// The library still points at the originals: the copies go, unless they are all there is.
fn undo(db: &Db, id: i64, state: State, p: &Plan, from: bool, to: bool) -> Result<()> {
    if to {
        for i in &p.items {
            let _ = std::fs::remove_file(part(&i.to));
        }
    }
    if !(from && to) {
        // With the originals away the finished copies may be all there is, so they are left for the shelf to find. With the target away there is only something to tidy up some day.
        if to && state == State::Clearing {
            return drop_row(db, id);
        }
        db.lock()
            .execute("UPDATE moves SET state='clearing' WHERE id=?1", [id])?;
        return Ok(());
    }
    if state == State::Copying
        && p.items.iter().any(|i| !whole(&i.from, i))
        && p.items.iter().all(|i| whole(&i.to, i))
    {
        commit(db, id, p)?;
        finish(db, id, p)?;
        return Ok(());
    }
    if clear_copies(db, p, state == State::Copied) {
        return drop_row(db, id);
    }
    db.lock()
        .execute("UPDATE moves SET state='clearing' WHERE id=?1", [id])?;
    Ok(())
}
/// Removes the copies, but never the only one there is. `newer`: an original that has changed since is as good as one that hasn't. False if another program holds on to one.
fn clear_copies(db: &Db, p: &Plan, newer: bool) -> bool {
    let mut all = true;
    for i in &p.items {
        let own = placed(db, i, &i.from); // never the copy itself, should the library have found it there
        let there = if newer {
            stat(&own).is_some()
        } else {
            whole(&own, i)
        };
        if low(&own) != low(&i.to)
            && there
            && same(&i.to, i)
            && std::fs::remove_file(&i.to).is_err()
            && i.to.exists()
        {
            all = false;
        }
    }
    for d in p.made.iter().rev() {
        let _ = std::fs::remove_dir(d);
    }
    all
}
fn known(db: &Db, p: &Plan) -> Result<bool> {
    let c = db.lock();
    for t in &p.targets {
        if c.query_row(
            "SELECT 1 FROM folders WHERE tab_id=?1 AND path=?2",
            params![p.tab, t.path.to_string_lossy()],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
pub(crate) mod tests;
