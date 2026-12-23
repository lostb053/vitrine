//! Moves a title to another drive. Everything is copied and read back first, and only then are the originals removed.
//!
//! A row in `moves` says how far each move is. `copying`: the originals are all there and the copies are ours to throw away.
//! `removing`: the copies are complete and in the library, so what is left of the originals can go.
use crate::db::{Db, Folder, MediaFile};
use crate::{disks, ops, scan};
use anyhow::{anyhow, bail, Context, Result};
use parking_lot::Mutex;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
use std::time::UNIX_EPOCH;

/// Room left free on the drive a title goes to.
pub const SPARE: i64 = 256 << 20;
const CHUNK: usize = 4 << 20;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Item { pub from: PathBuf, pub to: PathBuf, pub size: i64, pub mtime: i64, /** The library's file, or none for a subtitle, picture or note. */ pub file: Option<i64>, rel: String, target: usize }
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Target { pub path: PathBuf, /** The shelf doesn't have this folder yet. */ pub new: bool, /** It is new to the shelf, but holds something already. */ pub used: bool }
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    pub entry: i64, pub tab: i64, pub title: String, pub from: String, pub from_name: String, pub to: String, pub to_name: String,
    pub items: Vec<Item>, pub targets: Vec<Target>, /** Small files that are at the target already, so they stay where they are. */ pub left: usize, roots: Vec<PathBuf>, made: Vec<PathBuf>,
}
impl Plan {
    pub fn bytes(&self) -> i64 { self.items.iter().map(|i| i.size).sum() }
    pub fn videos(&self) -> usize { self.items.iter().filter(|i| i.file.is_some()).count() }
}

#[derive(Debug, Clone, Default)]
pub struct Progress { pub entry: i64, pub title: String, pub to: String, pub from_id: String, pub to_id: String, pub done: i64, pub total: i64, /** Copies are being read back. */ pub finishing: bool }
#[derive(Debug, PartialEq)]
pub enum End { Done(/** Originals that could not be removed yet. */ usize), Cancelled }

static QUEUE: Mutex<VecDeque<Plan>> = Mutex::new(VecDeque::new());
static NOW: Mutex<Option<Progress>> = Mutex::new(None);
static ACTIVE: AtomicI64 = AtomicI64::new(0);
static CANCEL: AtomicBool = AtomicBool::new(false);

pub fn low(p: &Path) -> String { p.to_string_lossy().to_lowercase() }
fn part(p: &Path) -> PathBuf { let mut s = p.as_os_str().to_owned(); s.push(".vitrine-part"); s.into() }
fn stat(p: &Path) -> Option<(i64, i64)> {
    let m = std::fs::symlink_metadata(p).ok().filter(std::fs::Metadata::is_file)?;
    Some((m.len() as i64, m.modified().ok()?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)))
}
/// The file is there in full. Some drives keep times to two seconds only.
fn whole(p: &Path, i: &Item) -> bool { stat(p).is_some_and(|(size, _)| size == i.size) }
fn same(p: &Path, i: &Item) -> bool { stat(p).is_some_and(|(size, t)| size == i.size && (t - i.mtime).abs() <= 2) }

// ---- planning

/// What moving a title from one drive to another would do. Changes nothing.
pub fn plan(db: &Db, entry: i64, from: &str, to: &str) -> Result<Plan> {
    let e = db.entry(entry)?.ok_or_else(|| anyhow!("That title is gone."))?;
    if busy(db, entry)? { bail!("{} is being moved already.", e.title); }
    let folders = db.folders(None)?; let shown = disks::all(db)?;
    let name = |id: &str| shown.iter().find(|s| s.disk.id == id).map(disks::Shown::name).ok_or_else(|| anyhow!("That drive isn't on a shelf any more."));
    let mut p = Plan { entry, tab: e.tab_id, title: e.title, from: from.into(), from_name: name(from)?, to: to.into(), to_name: name(to)?, ..Default::default() };
    if from == to { bail!("{} is on {} already.", p.title, p.to_name); }
    let here: Vec<&Folder> = folders.iter().filter(|f| f.tab_id == e.tab_id && disks::id(f) == from).collect();
    let files = db.files(entry)?;
    for f in here {
        let mine: Vec<&MediaFile> = files.iter().filter(|x| x.folder_id == f.id).collect();
        if !mine.is_empty() { gather(db, &folders, f, &mine, &mut p)?; }
    }
    if p.items.is_empty() { bail!("{} has nothing on {}.", p.title, p.from_name); }
    p.made = missing_dirs(&p);
    check(&p)?;
    Ok(p)
}

fn gather(db: &Db, folders: &[Folder], f: &Folder, mine: &[&MediaFile], p: &mut Plan) -> Result<()> {
    let root = PathBuf::from(&f.path);
    if !f.online || !root.is_dir() { bail!("{} isn't plugged in.", p.from_name); }
    let t = target(folders, f, p)?; let into = t.path.clone();
    let n = p.targets.iter().position(|x| x.path == t.path).unwrap_or_else(|| { p.targets.push(t); p.targets.len() - 1 });
    p.roots.push(root.clone());
    let mut seen = HashSet::new();
    let item = |from: PathBuf, file: Option<i64>| -> Result<Item> {
        let (size, mtime) = stat(&from).ok_or_else(|| anyhow!("{} isn't there right now. Rescan and try again.", from.display()))?;
        let rel = from.strip_prefix(&root)?.to_string_lossy().into_owned();
        Ok(Item { to: into.join(&rel), from, size, mtime, file, rel, target: n })
    };
    for x in mine { let i = item(root.join(&x.rel), Some(x.id))?; seen.insert(low(&i.from)); p.items.push(i); }
    for x in extras(db, f, mine)? {
        if !seen.insert(low(&x)) { continue; }
        let i = item(x, None)?;
        if i.to.exists() { p.left += 1; } else { p.items.push(i); }
    }
    Ok(())
}

/// Files that go along: all of a folder that holds nothing but this title, otherwise those named after its videos.
fn extras(db: &Db, f: &Folder, mine: &[&MediaFile]) -> Result<Vec<PathBuf>> {
    let root = Path::new(&f.path); let (mut out, mut tops) = (vec![], BTreeSet::new());
    let others: Vec<String> = { let c = db.lock(); let mut s = c.prepare("SELECT rel FROM files WHERE folder_id=?1 AND missing=0 AND entry_id!=?2")?; let v = s.query_map([f.id, mine[0].entry_id], |r| r.get(0))?.collect::<Result<_, _>>()?; v };
    let own = |top: &str| { let t = format!("{}\\", top.to_lowercase()); !others.iter().any(|o| o.to_lowercase().starts_with(&t)) };
    for x in mine {
        match x.rel.split_once('\\') { Some((top, _)) if own(top) => { tops.insert(top.to_string()); } _ => out.extend(ops::sidecars(&x.path())) }
    }
    for t in tops { out.extend(walkdir::WalkDir::new(root.join(t)).follow_links(false).into_iter().flatten().filter(|e| e.file_type().is_file()).map(walkdir::DirEntry::into_path)); }
    Ok(out)
}

/// The folder a title goes to: the shelf's own on that drive if it has one, otherwise a new one named like the old.
fn target(folders: &[Folder], f: &Folder, p: &Plan) -> Result<Target> {
    let last = |s: &str| Path::new(s).file_name().map(|n| n.to_string_lossy().into_owned());
    let there: Vec<&Folder> = folders.iter().filter(|x| disks::id(x) == p.to).collect();
    let any = there.iter().find(|x| Path::new(&x.path).is_dir()).ok_or_else(|| anyhow!("{} isn't plugged in.", p.to_name))?;
    let own: Vec<&&Folder> = there.iter().filter(|x| x.tab_id == f.tab_id && Path::new(&x.path).is_dir()).collect();
    if let Some(x) = own.iter().find(|x| last(&x.path).map(|n| n.to_lowercase()) == last(&f.path).map(|n| n.to_lowercase())).or(own.first()) { return Ok(Target { path: PathBuf::from(&x.path), ..Default::default() }); }
    let root = disks::of(&any.path).ok_or_else(|| anyhow!("{} isn't plugged in.", p.to_name))?.root;
    let name = last(&f.path).unwrap_or_else(|| "Vitrine".into());
    for n in [name.clone(), format!("{name} (Vitrine)")] {
        let path = PathBuf::from(format!("{root}\\{n}")); let l = low(&path);
        // Never inside another shelf's folder or around one: the title would show up twice.
        if there.iter().any(|x| { let o = x.path.to_lowercase(); l == o || l.starts_with(&format!("{o}\\")) || o.starts_with(&format!("{l}\\")) }) { continue; }
        let used = std::fs::read_dir(&path).is_ok_and(|mut d| d.next().is_some());
        return Ok(Target { path, new: true, used });
    }
    bail!("This shelf has no folder on {}. Add one in Settings, Library first.", p.to_name)
}

/// Folders a move has to make, so that a cancelled one can take them away again.
fn missing_dirs(p: &Plan) -> Vec<PathBuf> {
    let mut out = BTreeSet::new();
    for i in &p.items { for d in i.to.ancestors().skip(1).take_while(|d| !d.exists()) { out.insert(d.to_path_buf()); } }
    out.into_iter().collect()
}

/// Everything that has to be true before the first byte is copied.
fn check(p: &Plan) -> Result<()> {
    let mut to = HashSet::new();
    for i in &p.items {
        if !same(&i.from, i) { bail!("{} changed or isn't there any more. Rescan and try again.", disks::show(&i.from)); }
        if i.to.exists() || !to.insert(low(&i.to)) { bail!("{} has a file named {} in the same place already.", p.to_name, i.to.file_name().unwrap_or_default().to_string_lossy()); }
    }
    let d = p.targets.first().and_then(|t| disks::of(&t.path.to_string_lossy())).filter(|d| d.id == p.to).ok_or_else(|| anyhow!("{} isn't plugged in.", p.to_name))?;
    let need = p.bytes() + SPARE;
    if d.free < need { bail!("{} doesn't have enough room. It has {} free and this needs {}.", p.to_name, crate::ui::size(d.free), crate::ui::size(need)); }
    Ok(())
}

// ---- moving

/// Whether a title is being moved, waits to be, or has a move that isn't finished.
pub fn busy(db: &Db, entry: i64) -> Result<bool> {
    let waits = QUEUE.lock().iter().any(|p| p.entry == entry); let runs = NOW.lock().as_ref().is_some_and(|n| n.entry == entry);
    Ok(waits || runs || rows(db)?.iter().any(|r| r.2.entry == entry))
}
pub fn now() -> Option<Progress> { NOW.lock().clone() }
fn start_of(p: &Plan) -> Progress { Progress { entry: p.entry, title: p.title.clone(), to: p.to_name.clone(), from_id: p.from.clone(), to_id: p.to.clone(), total: p.bytes(), ..Default::default() } }
/// The move that is running and those behind it.
pub fn line() -> Vec<Progress> { let mut v: Vec<Progress> = NOW.lock().iter().filter(|n| n.entry != 0).cloned().collect(); v.extend(QUEUE.lock().iter().map(start_of)); v }
pub fn waiting() -> usize { QUEUE.lock().len() }
/// Stops the move that is running. Nothing is lost: the originals are still there.
pub fn cancel() { CANCEL.store(true, SeqCst); }
/// Stops everything when the app closes, and gives the copy in progress a moment to be cleared away.
pub fn stop() { for _ in 0..60 { QUEUE.lock().clear(); cancel(); if NOW.lock().is_none() { break; } std::thread::sleep(std::time::Duration::from_millis(50)); } }

/// Adds a move to the line and works through it, one at a time. `tell` hears how each one ended.
pub fn enqueue(db: Db, p: Plan, tell: impl Fn(&Plan, Result<End>) + Send + 'static) {
    let mut now = NOW.lock(); QUEUE.lock().push_back(p);
    if now.is_some() { return; }
    *now = Some(Progress::default()); drop(now);
    std::thread::spawn(move || loop {
        let p = { let mut now = NOW.lock(); let Some(p) = QUEUE.lock().pop_front() else { *now = None; return }; *now = Some(start_of(&p)); CANCEL.store(false, SeqCst); p };
        awake(true); let r = run(&db, &p); awake(false); tell(&p, r);
    });
}
fn awake(on: bool) {
    use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
    unsafe { let _ = SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }); }
}

fn run(db: &Db, p: &Plan) -> Result<End> {
    let mut p = p.clone(); check(&p)?; p.made = missing_dirs(&p);
    let id = begin(db, &p)?;
    let r = copy_all(&p).and_then(|()| { let _one = scan::COMPARING.lock(); if CANCEL.load(SeqCst) { bail!("Cancelled"); } commit(db, id, &p) });
    let end = match r {
        Ok(()) => finish(db, id, &p).map(End::Done),
        // The same way out as after a crash: the copies go, the originals were never touched.
        Err(e) => { let _one = scan::COMPARING.lock(); if let Err(x) = settle(db, id) { crate::note(&format!("clearing up a move: {x:#}")); } if CANCEL.load(SeqCst) { Ok(End::Cancelled) } else { Err(e) } }
    };
    ACTIVE.store(0, SeqCst);
    end
}

/// Notes the move down before anything is written.
fn begin(db: &Db, p: &Plan) -> Result<i64> {
    let _one = scan::COMPARING.lock(); let c = db.lock();
    c.execute("INSERT INTO moves(state,plan) VALUES('copying',?1)", [serde_json::to_string(p)?])?;
    let id = c.last_insert_rowid(); ACTIVE.store(id, SeqCst); flush(&c)?; Ok(id)
}
/// Makes sure what was written to the library is on the disk before files are touched.
fn flush(c: &rusqlite::Connection) -> Result<()> { c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?; Ok(()) }

fn copy_all(p: &Plan) -> Result<()> { for i in &p.items { copy(i).with_context(|| format!("Copying {} stopped", i.from.file_name().unwrap_or_default().to_string_lossy()))?; } Ok(()) }

fn copy(i: &Item) -> Result<()> {
    if let Some(d) = i.to.parent() { std::fs::create_dir_all(d)?; }
    let tmp = part(&i.to); let mut src = File::open(&i.from)?; let meta = src.metadata()?;
    let mut dst = OpenOptions::new().write(true).create_new(true).open(&tmp)?; dst.set_len(i.size as u64)?;
    let (mut buf, mut sum, mut left) = (vec![0u8; CHUNK], Sha256::new(), i.size);
    loop {
        if CANCEL.load(SeqCst) { bail!("Cancelled"); }
        let n = src.read(&mut buf)?; if n == 0 { break; }
        left -= n as i64; if left < 0 { break; }
        dst.write_all(&buf[..n])?; sum.update(&buf[..n]); advance(n as i64, false); slow();
    }
    if left != 0 { bail!("The file changed while it was copied"); }
    let mut t = std::fs::FileTimes::new().set_modified(meta.modified()?); if let Ok(c) = meta.created() { t = t.set_created(c); }
    dst.set_times(t)?; dst.sync_all()?; drop(dst);
    advance(0, true);
    if digest(&tmp, i.size)? != sum.finalize()[..] { bail!("The copy doesn't match the original, so the drive may have a problem"); }
    if !same(&i.from, i) { bail!("The file changed while it was copied"); }
    rename_new(&tmp, &i.to)
}
fn advance(n: i64, finishing: bool) { if let Some(p) = NOW.lock().as_mut() { p.done += n; p.finishing = finishing; } }
/// Debug builds can copy slowly, to see what happens half way.
fn slow() { if cfg!(debug_assertions) { if let Some(ms) = std::env::var("VITRINE_SLOW").ok().and_then(|s| s.parse().ok()) { std::thread::sleep(std::time::Duration::from_millis(ms)); } } }

/// Reads a file back from the drive itself, past Windows' memory of what was just written.
fn digest(p: &Path, size: i64) -> Result<Vec<u8>> {
    const NO_BUFFERING: u32 = 0x2000_0000;
    let direct = OpenOptions::new().read(true).custom_flags(NO_BUFFERING).open(p).map_err(Into::into).and_then(|f| hash(f, size));
    match direct { Err(e) if !CANCEL.load(SeqCst) => { crate::note(&format!("reading {} back the plain way: {e:#}", p.display())); hash(File::open(p)?, size) } r => r }
}
fn hash(mut f: File, size: i64) -> Result<Vec<u8>> {
    const SECTOR: usize = 4096; // such reads have to start and end on a sector, in memory too
    let mut raw = vec![0u8; CHUNK + SECTOR]; let at = raw.as_ptr().align_offset(SECTOR); let buf = &mut raw[at..at + CHUNK];
    let (mut sum, mut got) = (Sha256::new(), 0);
    while got < size {
        if CANCEL.load(SeqCst) { bail!("Cancelled"); }
        let n = f.read(buf)?; if n == 0 { break; }
        sum.update(&buf[..n]); got += n as i64;
    }
    if got != size { bail!("The copy is not complete"); }
    Ok(sum.finalize().to_vec())
}

fn wide(p: &Path) -> windows::core::HSTRING {
    let s = p.to_string_lossy();
    if s.len() < 240 || s.starts_with(r"\\?\") { return (&*s).into(); }
    s.strip_prefix(r"\\").map_or_else(|| format!(r"\\?\{s}"), |r| format!(r"\\?\UNC\{r}")).into()
}
/// Gives a finished copy its name. Unlike `std::fs::rename` this never replaces a file.
fn rename_new(from: &Path, to: &Path) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    unsafe { MoveFileExW(&wide(from), &wide(to), MOVEFILE_WRITE_THROUGH)?; } Ok(())
}

/// Points the library at the copies, in one step. The files keep their ids, so history and places stay. The caller holds `COMPARING`.
fn commit(db: &Db, id: i64, p: &Plan) -> Result<()> {
    if let Some(i) = p.items.iter().find(|i| !whole(&i.to, i)) { bail!("{} isn't there any more", disks::show(&i.to)); }
    let mut c = db.lock(); let t = c.transaction()?; let mut ids = vec![];
    for f in &p.targets {
        let path = f.path.to_string_lossy(); let (volume, label) = scan::volume(&path).unwrap_or_default();
        t.execute("INSERT OR IGNORE INTO folders(tab_id,path,volume,label) VALUES(?1,?2,?3,?4)", params![p.tab, path, volume, label])?;
        ids.push(t.query_row("SELECT id FROM folders WHERE tab_id=?1 AND path=?2", params![p.tab, path], |r| r.get::<_, i64>(0))?);
    }
    for i in &p.items {
        let (Some(file), Some((_, mtime))) = (i.file, stat(&i.to)) else { continue };
        t.execute("DELETE FROM files WHERE folder_id=?1 AND rel=?2 AND id!=?3", params![ids[i.target], i.rel, file])?;
        t.execute("UPDATE files SET folder_id=?2,rel=?3,mtime=?4,missing=0 WHERE id=?1", params![file, ids[i.target], i.rel, mtime])?;
    }
    t.execute("UPDATE moves SET state='removing' WHERE id=?1", [id])?;
    t.commit()?; flush(&c)
}

/// Removes the originals whose copies are in place, and returns how many are left for later.
fn finish(db: &Db, id: i64, p: &Plan) -> Result<usize> {
    let mut left = vec![]; let there = |x: &Path, id: &str| disks::of(&x.to_string_lossy()).is_some_and(|d| d.id == id);
    for i in &p.items {
        if !same(&i.from, i) || !whole(&i.to, i) {
            // A drive that went away is waited for. Otherwise the original is gone, is a different file by now, or is all there is, so it stays.
            if !there(&i.from, &p.from) || !there(&i.to, &p.to) { left.push(i.clone()); }
            continue;
        }
        if let Err(e) = remove(&i.from) { crate::note(&format!("removing {}: {e:#}", i.from.display())); left.push(i.clone()); }
    }
    let dirs: BTreeSet<PathBuf> = p.items.iter().filter_map(|i| i.from.parent().map(Path::to_path_buf)).collect();
    for d in dirs.into_iter().rev() { if let Some(r) = p.roots.iter().find(|r| d.starts_with(r)) { empty(&d, r); } }
    let c = db.lock(); let n = left.len();
    if n == 0 { c.execute("DELETE FROM moves WHERE id=?1", [id])?; } else { c.execute("UPDATE moves SET plan=?2 WHERE id=?1", params![id, serde_json::to_string(&Plan { items: left, ..p.clone() })?])?; }
    drop(c);
    log(db, p)?; Ok(n)
}
fn empty(d: &Path, root: &Path) { ops::clear_empty(d.to_path_buf(), root); }
#[allow(clippy::permissions_set_readonly_false)] // Windows only, where this is one flag on one file
fn remove(p: &Path) -> std::io::Result<()> {
    let mut m = std::fs::metadata(p)?.permissions();
    if m.readonly() { m.set_readonly(false); std::fs::set_permissions(p, m)?; }
    std::fs::remove_file(p)
}
fn log(db: &Db, p: &Plan) -> Result<()> {
    // Finishing an old move doesn't write it down again.
    let first = format!("{} from {} to {}", p.title, p.from_name, p.to_name); let list: Vec<String> = p.items.iter().map(|i| disks::show(&i.to)).collect();
    let known: bool = db.lock().query_row("SELECT EXISTS(SELECT 1 FROM log WHERE kind='Moved' AND summary=?1 AND instr(detail,?2)>0 AND ts>?3)", params![first, list[0], crate::db::now() - 30 * 86400], |r| r.get(0))?;
    if !known { db.log("Moved", &first, &list.join("\n"), p.bytes(), "")?; }
    Ok(())
}

// ---- after a crash or an unplugged drive

type Row = (i64, bool, Plan);
fn rows(db: &Db) -> Result<Vec<Row>> {
    let c = db.lock(); let mut s = c.prepare("SELECT id,state='removing',plan FROM moves")?;
    let v: Vec<(i64, bool, String)> = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    Ok(v.into_iter().filter_map(|(i, r, p)| Some((i, r, serde_json::from_str(&p).ok()?))).collect())
}
/// The same move with its paths as they are now, in case a drive came back under another letter. Tells which of the two drives are there.
fn located(mut p: Plan) -> (Plan, bool, bool) {
    fn swap(p: &mut PathBuf, l: &str) { let s = p.to_string_lossy(); if s.get(1..2) == Some(":") { *p = PathBuf::from(format!("{l}{}", &s[2..])); } }
    let head = |p: PathBuf| p.to_string_lossy().get(..2).unwrap_or("").to_string();
    let (a, b) = (p.roots.first().and_then(|r| disks::find(r, &p.from)).map(head), p.targets.first().and_then(|t| disks::find(&t.path, &p.to)).map(head));
    if let Some(l) = &a { p.roots.iter_mut().for_each(|r| swap(r, l)); p.items.iter_mut().for_each(|i| swap(&mut i.from, l)); }
    if let Some(l) = &b { p.targets.iter_mut().for_each(|t| swap(&mut t.path, l)); p.made.iter_mut().for_each(|d| swap(d, l)); p.items.iter_mut().for_each(|i| swap(&mut i.to, l)); }
    (p, a.is_some(), b.is_some())
}

/// Files a scan has to leave alone: copies that aren't complete yet, and originals that are about to go.
pub fn in_between(db: &Db) -> Result<HashSet<String>> {
    Ok(rows(db)?.into_iter().flat_map(|(_, removing, p)| { let p = located(p).0; p.items.into_iter().map(move |i| low(if removing { &i.from } else { &i.to })) }).collect())
}

/// Ends the moves that were cut short, as far as the drives that are there allow. Does nothing to the one that is running.
pub fn recover(db: &Db) -> Result<()> {
    let _one = scan::COMPARING.lock();
    for (id, ..) in rows(db)? { if id != ACTIVE.load(SeqCst) { settle(db, id)?; } }
    Ok(())
}
fn drop_row(db: &Db, id: i64) -> Result<()> { db.lock().execute("DELETE FROM moves WHERE id=?1", [id])?; Ok(()) }

fn settle(db: &Db, id: i64) -> Result<()> {
    let Some((_, removing, p)) = rows(db)?.into_iter().find(|r| r.0 == id) else { return Ok(()) };
    let (p, from, to) = located(p);
    if removing {
        if from && to { finish(db, id, &p)?; }
        // The shelf gave that folder up, so the originals are what's left of the title.
        else if !to && !known(db, &p)? { drop_row(db, id)?; }
        return Ok(());
    }
    if to { for i in &p.items { let _ = std::fs::remove_file(part(&i.to)); } }
    if !(from && to) { return Ok(()); }
    if p.items.iter().any(|i| !whole(&i.from, i)) && p.items.iter().all(|i| whole(&i.to, i)) { commit(db, id, &p)?; finish(db, id, &p)?; return Ok(()); }
    for i in &p.items { if whole(&i.from, i) && same(&i.to, i) { let _ = std::fs::remove_file(&i.to); } }
    for d in p.made.iter().rev() { let _ = std::fs::remove_dir(d); }
    drop_row(db, id)
}
fn known(db: &Db, p: &Plan) -> Result<bool> {
    let c = db.lock();
    for t in &p.targets { if c.query_row("SELECT 1 FROM folders WHERE tab_id=?1 AND path=?2", params![p.tab, t.path.to_string_lossy()], |_| Ok(())).optional()?.is_some() { return Ok(true); } }
    Ok(false)
}

#[cfg(test)]
mod tests;
