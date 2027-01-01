//! Background work: scanning, matching and probing, so the window never waits.
use crate::library::db::Db;
use crate::library::scan;
use crate::online::arr;
use crate::online::lists;
use crate::online::meta;
use crate::online::web;
use crate::player::probe;
use crate::system::job_limits;
use crate::system::update::Paths;
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Job {
    Scan,
    /** Only these folders. */
    Folders(Vec<i64>),
    Rematch,
    /** Titles and runtimes that are still open, without a scan. */
    Look,
    /** Only the episode lists that are due. */
    Lists,
    /** One show's episode list, now. */
    List(i64),
}
pub enum News {
    Status(String),
    Changed,
    Say(String),
    /** A newer version of Vitrine is out. */
    Update(String),
}

#[derive(Clone)]
pub struct Cx {
    pub db: Db,
    pub paths: Arc<Paths>,
    pub jobs: Sender<Job>,
    pub lines: Arc<crate::library::lines::Index>,
}

/// What one worker shows at the bottom of the shelf. The first one that has something to say is heard.
struct Board {
    said: Mutex<[String; 4]>,
    tell: Box<dyn Fn(News) + Send + Sync>,
}
/// One worker's line on the board, in this order.
#[derive(Clone)]
struct Voice(Arc<Board>, usize);
impl Voice {
    fn status(&self, s: String) {
        let shown = {
            let mut v = self.0.said.lock().unwrap();
            let top = |v: &[String; 4]| {
                v.iter()
                    .find(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_default()
            };
            let old = top(&v);
            v[self.1] = s;
            let new = top(&v);
            (new != old).then_some(new)
        };
        if let Some(s) = shown {
            (self.0.tell)(News::Status(s));
        }
    }
    fn changed(&self) {
        (self.0.tell)(News::Changed);
    }
    fn say(&self, s: String) {
        (self.0.tell)(News::Say(s));
    }
}
/// Runs `f` on a thread of its own for everything that comes in. Several requests in a row need only one pass.
fn worker<T: Send + 'static>(v: Voice, f: impl Fn(Vec<T>, &Voice) + Send + 'static) -> Sender<T> {
    let (tx, rx) = crossbeam_channel::unbounded::<T>();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut all = vec![first];
            all.extend(rx.try_iter());
            f(all, &v);
            v.status(String::default());
        }
    });
    tx
}

/// Four workers: one scans, one finds titles, one keeps episode lists fresh, and one reads runtimes and formats. `job_limits` decides how much of it happens at the same time.
pub fn start(cx: Cx, rx: Receiver<Job>, tell: impl Fn(News) + Send + Sync + 'static) {
    let board = Arc::new(Board {
        said: Mutex::default(),
        tell: Box::new(tell),
    });
    let voice = |i| Voice(board.clone(), i);
    let c = cx.clone();
    let lists = worker(voice(2), move |v: Vec<Work>, t| {
        for id in v.iter().filter_map(|w| {
            if let Work::One(id) = w {
                Some(*id)
            } else {
                None
            }
        }) {
            let said = one_list(&c, id);
            t.changed();
            t.say(said);
        }
        let due: Vec<bool> = v
            .iter()
            .filter_map(|w| {
                if let Work::Due(all) = w {
                    Some(*all)
                } else {
                    None
                }
            })
            .collect();
        if !due.is_empty() {
            if let Err(e) = refresh_lists(&c, due.contains(&true), t) {
                crate::note(&format!("episode lists: {e:#}"));
            }
        }
    });
    let (c, l) = (cx.clone(), lists.clone());
    let titles = worker(voice(1), move |v: Vec<bool>, t| {
        let again = v.contains(&true);
        if let Err(e) = find_titles(&c, again, t) {
            crate::note(&format!("titles: {e:#}"));
        }
        t.changed();
        let _ = l.send(Work::Due(again));
    });
    let c = cx.clone();
    let details = worker(voice(3), move |_: Vec<()>, t| {
        if let Err(e) = probe_all(&c, t) {
            crate::note(&format!("runtimes: {e:#}"));
        }
        t.changed();
    });
    let (c, t2, d2) = (cx.clone(), titles.clone(), details.clone());
    let scans = worker(voice(0), move |v: Vec<Where>, t| {
        // One request for everything covers those for single folders.
        let mut only: Vec<i64> = vec![];
        let all = v.iter().fold(false, |all, w| match w {
            Where::All(_) => true,
            Where::Some(f) => {
                only.extend(f);
                all
            }
        });
        if let Err(e) = look_through(&c, (!all).then_some(only.as_slice()), t) {
            crate::note(&format!("scan: {e:#}"));
            t.say(format!("Scanning stopped: {e}"));
        }
        t.changed();
        let _ = t2.send(v.iter().any(|w| matches!(w, Where::All(true))));
        let _ = d2.send(());
    });
    let c = cx.clone();
    std::thread::spawn(move || {
        // Also when nothing is scanned at the start: a title must not stay blocked by a move that was cut short.
        if let Err(e) = crate::library::moving::recover(&c.db) {
            crate::note(&format!("finishing a move: {e:#}"));
        }
        if let Err(e) = crate::player::scenes::tidy(&c.db) {
            crate::note(&format!("an unfinished scene: {e:#}"));
        }
        while let Ok(j) = rx.recv() {
            let _ = match j {
                Job::Scan => scans.send(Where::All(false)).is_ok(),
                Job::Rematch => scans.send(Where::All(true)).is_ok(),
                Job::Folders(v) => scans.send(Where::Some(v)).is_ok(),
                Job::Look => titles.send(false).is_ok() && details.send(()).is_ok(),
                Job::Lists => lists.send(Work::Due(false)).is_ok(),
                Job::List(id) => lists.send(Work::One(id)).is_ok(),
            };
        }
    });
    std::thread::spawn(move || watch(cx, board));
}
/// What to scan: everything (true: and look titles up again), or only some folders.
enum Where {
    All(bool),
    Some(Vec<i64>),
}
/// Episode lists to fetch: those that are due (true: every show that is airing or has open names), or one show's.
enum Work {
    Due(bool),
    One(i64),
}

fn look_through(cx: &Cx, only: Option<&[i64]>, t: &Voice) -> Result<()> {
    if let Err(e) = crate::library::moving::recover(&cx.db) {
        crate::note(&format!("finishing a move: {e:#}"));
    }
    scan::scan(&cx.db, only, |s| t.status(format!("{s}…")))?;
    if let Err(e) = crate::library::disks::refresh(&cx.db) {
        crate::note(&format!("drives: {e:#}"));
    }
    Ok(())
}
fn find_titles(cx: &Cx, rematch: bool, t: &Voice) -> Result<()> {
    identify(cx, rematch, t)?;
    // Once each time Vitrine runs is enough; what is matched later is noted then.
    static NOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if rematch || !NOTED.swap(true, Ordering::Relaxed) {
        arr::Session::new(&cx.db).note(&cx.db)?;
    }
    if let Err(e) = meta::release_dates(&cx.db, rematch) {
        crate::note(&format!("release dates: {e:#}"));
    }
    if let Err(e) = crate::online::credits_scenes::ask(&cx.db) {
        crate::note(&format!("scenes in the credits: {e:#}"));
    }
    Ok(())
}

/// When to look again at what didn't work out.
struct Later {
    scan: Option<Instant>,
    /** What to scan then. */
    folders: Vec<i64>,
    look: Option<Instant>,
}
static LATER: Mutex<Later> = Mutex::new(Later {
    scan: None,
    folders: vec![],
    look: None,
});
/// What is due by now.
fn due() -> Option<Job> {
    let mut l = LATER.lock().unwrap();
    let now = |t: &mut Option<Instant>| t.take_if(|t| *t <= Instant::now()).is_some();
    if now(&mut l.scan) {
        Some(Job::Folders(std::mem::take(&mut l.folders)))
    } else {
        now(&mut l.look).then_some(Job::Look)
    }
}
fn again(t: &mut Option<Instant>, secs: u64) {
    let at = Instant::now() + Duration::from_secs(secs);
    if t.is_none_or(|t| t > at) {
        *t = Some(at);
    }
}

/// Fetches the episode lists that are due. `all`: every show that is airing or has open names.
fn refresh_lists(cx: &Cx, all: bool, t: &Voice) -> Result<()> {
    let todo = lists::wanted(&cx.db, all)?;
    if todo.is_empty() {
        return Ok(());
    }
    let ses = if todo.iter().any(|e| e.provider == "Sonarr") {
        arr::Session::new(&cx.db)
    } else {
        arr::Session::default()
    };
    let n = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                while let Some(e) = todo.get(n.fetch_add(1, Ordering::Relaxed)) {
                    let _title = job_limits::title(e.id);
                    let _hand = job_limits::other("");
                    t.status(format!("Refreshing episodes, {}", e.title));
                    if let Err(x) = lists::refresh(&cx.db, &ses, e) {
                        crate::note(&format!("episodes of {}: {x:#}", e.title));
                    }
                }
            });
        }
    });
    t.changed();
    Ok(())
}
fn one_list(cx: &Cx, id: i64) -> String {
    let _title = job_limits::title(id);
    let _hand = job_limits::other("");
    let r = web::first(|| {
        cx.db.entry(id).and_then(|e| {
            let e = e.ok_or_else(|| anyhow::anyhow!("That title is gone."))?;
            let ses = if e.provider == "Sonarr" {
                arr::Session::new(&cx.db)
            } else {
                arr::Session::default()
            };
            lists::refresh(&cx.db, &ses, &e)
        })
    });
    match r {
        Ok(()) => "Episode list refreshed.".into(),
        Err(e) => {
            crate::note(&format!("episode list: {e:#}"));
            format!("The episode list couldn't be refreshed: {e}")
        }
    }
}

/// Fetches old TMDB details again, apart from titles about to be looked up anyway.
fn refresh(
    cx: &Cx,
    tried: &HashMap<i64, i64>,
    todo: &[crate::library::db::Entry],
    t: &Voice,
) -> Result<()> {
    if cx.db.get("tmdb_key").is_empty() {
        return Ok(());
    }
    let (art, now) = (cx.paths.art(), crate::library::db::now());
    for e in cx.db.entries(None)? {
        let last = tried.get(&e.id).copied().unwrap_or(now);
        if !meta::stale(&e, last, now) || todo.iter().any(|x| x.id == e.id) {
            continue;
        }
        let _title = job_limits::title(e.id);
        let _hand = job_limits::other("");
        t.status(format!("Refreshing details, {}", e.title));
        if let Err(x) = meta::refresh(&cx.db, &art, &e) {
            crate::note(&format!("refreshing {}: {x:#}", e.title));
        }
    }
    Ok(())
}

/// The titles that need looking up, and when each was last tried.
fn unnamed(cx: &Cx, rematch: bool) -> Result<(Vec<crate::library::db::Entry>, HashMap<i64, i64>)> {
    let kinds: HashMap<i64, String> = cx.db.tabs()?.into_iter().map(|t| (t.id, t.kind)).collect();
    let tried: HashMap<i64, i64> = {
        let c = cx.db.lock();
        let mut s = c.prepare("SELECT id,tried FROM entries")?;
        let v = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        v
    };
    // Sonarr and Radarr are exact, so their titles are only redone when something else is preferred.
    let arr_first = meta::order(&cx.db)[0].0 == "arr";
    // Unmatched titles get another chance after a week; new releases often appear online later.
    let week = crate::library::db::now() - 7 * 86400;
    let todo: Vec<_> = cx
        .db
        .entries(None)?
        .into_iter()
        .filter(|e| {
            kinds
                .get(&e.tab_id)
                .is_some_and(|k| k != "plain" && !k.is_empty())
                && e.online
                && match e.matched.as_str() {
                    "manual" => false,
                    "auto" => {
                        rematch
                            && !(arr_first && matches!(e.provider.as_str(), "Sonarr" | "Radarr"))
                    }
                    _ => rematch || tried.get(&e.id).is_none_or(|t| *t < week),
                }
        })
        .collect();
    Ok((todo, tried))
}

fn identify(cx: &Cx, rematch: bool, t: &Voice) -> Result<()> {
    let (todo, tried) = unnamed(cx, rematch)?;
    refresh(cx, &tried, &todo, t)?;
    let art = cx.paths.art();
    if todo.is_empty() {
        return Ok(());
    }
    t.status("Finding titles…".into());
    let ses = arr::Session::new(&cx.db);
    let (n, total) = (AtomicUsize::new(0), todo.len());
    let last = Mutex::new(Instant::now());
    let open = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                loop {
                    let i = n.fetch_add(1, Ordering::Relaxed);
                    let Some(e) = todo.get(i) else { break };
                    let _title = job_limits::title(e.id);
                    let _hand = job_limits::other("");
                    // It may have gone since, or its shelf may have been set to files only.
                    let (Ok(Some(e)), Ok(kind)) = (cx.db.entry(e.id), cx.db.kind_of(e.id)) else {
                        continue;
                    };
                    if kind == "plain" || kind.is_empty() {
                        continue;
                    }
                    if let Err(x) = meta::identify(&cx.db, &ses, &art, &e, &kind) {
                        if web::is_silence(&x) {
                            open.fetch_add(1, Ordering::Relaxed);
                        }
                        crate::note(&format!("matching {}: {x:#}", e.title));
                    }
                    t.status(format!("Finding titles, {} of {total}", (i + 1).min(total)));
                    let mut l = last.lock().unwrap();
                    if l.elapsed() > Duration::from_millis(1200) {
                        *l = Instant::now();
                        t.changed();
                    }
                }
            });
        }
    });
    ask_later(open.into_inner(), total, rematch, t);
    ses.note(&cx.db)?;
    t.changed();
    Ok(())
}
/// Looks up the titles again that no service answered for: first after a quarter of an hour, then less and less often, in case one is gone for days.
fn ask_later(open: usize, total: usize, rematch: bool, t: &Voice) {
    static SILENT: AtomicU32 = AtomicU32::new(0);
    if open == 0 {
        SILENT.store(0, Ordering::Relaxed);
    } else {
        again(
            &mut LATER.lock().unwrap().look,
            (15 * 60) << SILENT.fetch_add(1, Ordering::Relaxed).min(5),
        );
        if rematch {
            t.say(format!("{open} of {total} titles couldn't be looked up, because a service didn't answer. Vitrine tries again later."));
        }
    }
}

fn probe_all(cx: &Cx, t: &Voice) -> Result<()> {
    let mut drives: HashMap<String, Vec<Unread>> = HashMap::new();
    let mut total = 0;
    {
        let c = cx.db.lock();
        let mut s = c.prepare("SELECT f.id,d.path,f.rel,f.size,f.probed,d.id FROM files f JOIN folders d ON d.id=f.folder_id WHERE (f.probed=0 OR (f.probed>1 AND f.again<=?1)) AND f.missing=0 AND d.online=1 ORDER BY f.added DESC")?;
        let mut q = s.query([crate::library::db::now()])?;
        while let Some(r) = q.next()? {
            let root: String = r.get(1)?;
            let rel: String = r.get(2)?;
            total += 1;
            drives
                .entry(root.get(..2).unwrap_or("").to_uppercase())
                .or_default()
                .push(Unread {
                    id: r.get(0)?,
                    folder: r.get(5)?,
                    path: PathBuf::from(&root).join(rel),
                    size: r.get(3)?,
                    tries: r.get::<_, i64>(4)?.max(1),
                });
        }
    }
    if total == 0 {
        return Ok(());
    }
    let Some(exe) = probe::ffprobe(&cx.db) else {
        t.say(
            "ffprobe wasn't found, so runtimes are missing. Set its location in Settings, Library."
                .into(),
        );
        return Ok(());
    };
    let done = AtomicUsize::new(0);
    let last = Mutex::new(Instant::now());
    // Two at a time per drive keeps hard disks from thrashing.
    std::thread::scope(|s| {
        for list in drives.values() {
            let next = Arc::new(AtomicUsize::new(0));
            for _ in 0..2 {
                let (next, exe, done, last) = (next.clone(), &exe, &done, &last);
                s.spawn(move || {
                    while let Some(Unread {
                        id,
                        folder,
                        path: p,
                        size,
                        tries,
                    }) = list.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let _hand = job_limits::other(&p.to_string_lossy());
                        // Still being copied or downloaded: a scan notes its new size, and then it's read.
                        if growing(p, *size) {
                            let mut l = LATER.lock().unwrap();
                            again(&mut l.scan, 45);
                            if !l.folders.contains(folder) {
                                l.folders.push(*folder);
                            }
                            continue;
                        }
                        match probe::probe(exe, p) {
                            Ok((d, info)) => {
                                let _ = cx.db.lock().execute(
                                    "UPDATE files SET duration=?2,info=?3,probed=1 WHERE id=?1",
                                    rusqlite::params![id, d, info],
                                );
                            }
                            // A vanished drive is retried at the next scan. A file that is there but unreadable may not be complete yet, so it gets more chances, further and further apart.
                            Err(e) => {
                                if p.is_file() {
                                    crate::note(&format!("ffprobe {}: {e:#}", p.display()));
                                    let rest = [300, 3600, 86400, 7 * 86400]
                                        [(tries - 1).clamp(0, 3) as usize];
                                    again(&mut LATER.lock().unwrap().look, rest + 5);
                                    let _ = cx.db.lock().execute(
                                        "UPDATE files SET probed=?2,again=?3 WHERE id=?1",
                                        rusqlite::params![
                                            id,
                                            tries + 1,
                                            crate::library::db::now() + rest as i64
                                        ],
                                    );
                                }
                            }
                        }
                        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                        let mut l = last.lock().unwrap();
                        if l.elapsed() > Duration::from_millis(1500) {
                            *l = Instant::now();
                            t.status(format!("Reading details, {n} of {total}"));
                            if n % 3 == 0 {
                                t.changed();
                            }
                        }
                    }
                });
            }
        }
    });
    Ok(())
}

struct Unread {
    id: i64,
    folder: i64,
    path: PathBuf,
    size: i64,
    tries: i64,
}
/// Whether something is still being written to this file.
fn growing(p: &std::path::Path, size: i64) -> bool {
    std::fs::metadata(p).is_ok_and(|m| {
        m.len() as i64 != size
            || m.modified()
                .is_ok_and(|t| t.elapsed().is_ok_and(|e| e < Duration::from_secs(20)))
    })
}

const WEEK: i64 = 7 * 86400;
/// Asks GitHub for a newer Vitrine, if that's turned on and a week has passed. Only says so; installing it is up to the person.
fn look_for_update(
    db: &Db,
    now: i64,
    check: impl FnOnce() -> Result<Option<String>>,
) -> Option<String> {
    let last: i64 = db.get("update_asked").parse().unwrap_or(0);
    if !db.on("update_check") || (now - last).abs() < WEEK {
        return None;
    }
    // Without an answer it's asked again the next day.
    let r = check();
    let _ = db.put(
        "update_asked",
        &(if r.is_ok() { now } else { now - WEEK + 86400 }).to_string(),
    );
    match r {
        Ok(v) => {
            let _ = db.put("update_found", v.as_deref().unwrap_or(""));
            v
        }
        Err(e) => {
            crate::note(&format!("looking for a new version: {e:#}"));
            None
        }
    }
}

/// The files that came, went or got another name. None at all when Windows lost count, because then anything may have changed.
fn touched(e: notify::Result<notify::Event>) -> Option<Vec<PathBuf>> {
    let Ok(e) = e else { return Some(vec![]) };
    if e.need_rescan() {
        return Some(vec![]);
    }
    (e.kind.is_create()
        || e.kind.is_remove()
        || matches!(
            e.kind,
            notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
        ))
    .then_some(e.paths)
}
/// The folders that something changed in since the last scan.
#[derive(Default)]
struct Changed {
    all: bool,
    folders: Vec<i64>,
}
impl Changed {
    /// `state`: every folder, as (number, path, whether its drive is there).
    fn add(&mut self, paths: &[PathBuf], state: &[(i64, String, bool)]) {
        let low = |p: &str| p.to_lowercase().replace('/', "\\");
        if paths.is_empty() {
            self.all = true;
        }
        for p in paths {
            let p = low(&p.to_string_lossy());
            let mut known = false;
            for (id, f, _) in state {
                if p.strip_prefix(low(f).trim_end_matches('\\'))
                    .is_some_and(|r| r.is_empty() || r.starts_with('\\'))
                {
                    known = true;
                    if !self.folders.contains(id) {
                        self.folders.push(*id);
                    }
                }
            }
            if !known {
                self.all = true;
            }
        }
    }
    fn job(self) -> Job {
        if self.all {
            Job::Scan
        } else {
            Job::Folders(self.folders)
        }
    }
}
/// Rescans shortly after files change or a drive comes or goes, and only where that happened.
fn watch(cx: Cx, board: Arc<Board>) {
    use notify::{RecursiveMode, Watcher};
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut w: Option<notify::RecommendedWatcher>;
    let mut state: Vec<(i64, String, bool)> = vec![];
    let mut dirty: Option<Instant> = None;
    let mut changed = Changed::default();
    let mut asked = Instant::now();
    loop {
        // For windows that stay open for days.
        if asked.elapsed() > Duration::from_secs(6 * 3600) {
            asked = Instant::now();
            let _ = cx.jobs.send(Job::Lists);
        }
        if let Some(j) = due() {
            let _ = cx.jobs.send(j);
        }
        if let Some(v) = look_for_update(&cx.db, crate::library::db::now(), || {
            Ok(crate::system::update::app_check()?.map(|u| u.version))
        }) {
            (board.tell)(News::Update(v));
        }
        let mut now = vec![];
        for mut f in cx.db.folders(None).unwrap_or_default() {
            scan::locate(&mut f);
            now.push((f.id, f.path, f.online));
        }
        if now != state {
            // A drive that came or went, or a new folder. The others stay as they are.
            let first = state.is_empty();
            let new: Vec<i64> = now
                .iter()
                .filter(|f| !state.contains(f))
                .map(|f| f.0)
                .collect();
            state = now;
            let t = tx.clone();
            w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
                if let Some(v) = touched(e) {
                    let _ = t.send(v);
                }
            })
            .ok();
            if let Some(w) = &mut w {
                for (_, p, on) in &state {
                    if *on {
                        if let Err(e) = w.watch(p.as_ref(), RecursiveMode::Recursive) {
                            crate::note(&format!("watching {p}: {e}"));
                        }
                    }
                }
            }
            if !first && !new.is_empty() {
                let _ = cx.jobs.send(Job::Folders(new));
            }
        }
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until {
            if let Ok(p) = rx.recv_timeout(Duration::from_secs(1)) {
                for p in std::iter::once(p).chain(rx.try_iter()) {
                    changed.add(&p, &state);
                }
                dirty = Some(Instant::now());
            }
            if dirty.is_some_and(|d| d.elapsed() > Duration::from_secs(4)) {
                dirty = None;
                let _ = cx.jobs.send(std::mem::take(&mut changed).job());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn asks_for_updates_only_when_told_to_and_once_a_week() {
        let d = std::env::temp_dir().join(format!("vitrine-weekly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = 1_800_000_000;
        assert_eq!(look_for_update(&db, t, || panic!("off at first")), None);
        db.put("update_check", "1").unwrap();
        assert_eq!(
            look_for_update(&db, t, || Ok(Some("9.0.0".into()))),
            Some("9.0.0".into())
        );
        assert_eq!(
            (
                look_for_update(&db, t + WEEK - 1, || panic!("too soon")),
                db.get("update_found")
            ),
            (None, "9.0.0".into())
        );
        assert_eq!(
            look_for_update(&db, t + WEEK, || anyhow::bail!("no internet")),
            None
        );
        assert_eq!(look_for_update(&db, t + WEEK + 86400, || Ok(None)), None);
        assert_eq!(db.get("update_found"), "");
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn only_the_folder_that_changed_is_scanned() {
        let state = [
            (1, r"F:\TV".to_string(), true),
            (2, r"F:\TV Anime\".into(), true),
            (3, r"G:\".into(), true),
            (4, r"F:\TV\Kids".into(), true),
        ];
        let of = |v: &[&str]| {
            let mut c = Changed::default();
            for p in v {
                c.add(&[p.into()], &state);
            }
            match c.job() {
                Job::Folders(v) => v,
                _ => vec![],
            }
        };
        assert_eq!(of(&[r"f:\tv\Show\a.mkv", r"F:\TV\Show\b.mkv"]), [1]);
        assert_eq!(of(&[r"F:\TV Anime\a.mkv", r"G:\b.mkv"]), [2, 3]);
        assert_eq!(of(&[r"F:\TV\Kids\a.mkv"]), [1, 4]);
        assert_eq!(of(&[r"F:\TVs\a.mkv"]), Vec::<i64>::new());
        assert_eq!(
            touched(Err(notify::Error::generic("lost count"))),
            Some(vec![])
        );
        let mut c = Changed::default();
        c.add(&[], &state);
        assert!(matches!(c.job(), Job::Scan));
    }
    #[test]
    fn a_file_that_grows_is_left_alone() {
        let p = std::env::temp_dir().join(format!("vitrine-grows-{}.mkv", std::process::id()));
        std::fs::write(&p, "abc").unwrap();
        assert!(growing(&p, 3));
        let f = std::fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        drop(f);
        assert!(!growing(&p, 3) && growing(&p, 2));
        std::fs::remove_file(&p).unwrap();
        assert!(!growing(&p, 3));
    }
}
