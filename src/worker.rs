//! Background work: scanning, matching and probing, so the window never waits.
use crate::{arr, lists, db::Db, meta, probe, scan, update::Paths};
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Job { Scan, Rematch, /** Only the episode lists that are due. */ Lists, /** One show's episode list, now. */ List(i64) }
pub enum News { Status(String), Changed, Say(String) }

#[derive(Clone)]
pub struct Cx { pub db: Db, pub paths: Arc<Paths>, pub jobs: Sender<Job>, pub lines: Arc<crate::lines::Index> }

pub fn start(cx: Cx, rx: Receiver<Job>, tell: impl Fn(News) + Send + Sync + 'static) {
    let tell = Arc::new(tell);
    let (c, t) = (cx.clone(), tell.clone());
    std::thread::spawn(move || {
        // Also when nothing is scanned at the start: a title must not stay blocked by a move that was cut short.
        if let Err(e) = crate::moving::recover(&c.db) { crate::note(&format!("finishing a move: {e:#}")); }
        if let Err(e) = crate::scenes::tidy(&c.db) { crate::note(&format!("an unfinished scene: {e:#}")); }
        while let Ok(j) = rx.recv() {
            if let Job::List(id) = j { let said = one_list(&c, id); t(News::Status(String::default())); t(News::Changed); t(News::Say(said)); continue; }
            if matches!(j, Job::Lists) { if let Err(e) = refresh_lists(&c, false, &*t) { crate::note(&format!("episode lists: {e:#}")); } t(News::Status(String::default())); continue; }
            // Several requests in a row need only one pass.
            let mut rematch = matches!(j, Job::Rematch);
            while let Ok(n) = rx.try_recv() { rematch |= matches!(n, Job::Rematch); if let Job::List(id) = n { t(News::Say(one_list(&c, id))); } }
            if let Err(e) = pass(&c, rematch, &*t) { crate::note(&format!("scan: {e:#}")); t(News::Say(format!("Scanning stopped: {e}"))); }
            t(News::Status(String::default())); t(News::Changed);
        }
    });
    std::thread::spawn(move || watch(cx));
}

fn pass(cx: &Cx, rematch: bool, tell: &(dyn Fn(News) + Send + Sync)) -> Result<()> {
    if let Err(e) = crate::moving::recover(&cx.db) { crate::note(&format!("finishing a move: {e:#}")); }
    let r = scan::scan(&cx.db, None, |s| tell(News::Status(format!("{s}…"))))?;
    if let Err(e) = crate::disks::refresh(&cx.db) { crate::note(&format!("drives: {e:#}")); }
    if r != scan::Report::default() { tell(News::Changed); }
    identify(cx, rematch, tell)?;
    // Once each time Vitrine runs is enough; what is matched later is noted then.
    static NOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if rematch || !NOTED.swap(true, Ordering::Relaxed) { arr::Session::new(&cx.db).note(&cx.db)?; }
    if let Err(e) = refresh_lists(cx, rematch, tell) { crate::note(&format!("episode lists: {e:#}")); }
    if let Err(e) = meta::release_dates(&cx.db, rematch) { crate::note(&format!("release dates: {e:#}")); }
    if let Err(e) = crate::stings::ask(&cx.db) { crate::note(&format!("scenes in the credits: {e:#}")); }
    probe_all(cx, tell)
}

/// Fetches the episode lists that are due. `all`: every show that is airing or has open names.
fn refresh_lists(cx: &Cx, all: bool, tell: &(dyn Fn(News) + Send + Sync)) -> Result<()> {
    let todo = lists::wanted(&cx.db, all)?; if todo.is_empty() { return Ok(()); }
    let ses = if todo.iter().any(|e| e.provider == "Sonarr") { arr::Session::new(&cx.db) } else { arr::Session::default() }; let n = AtomicUsize::new(0);
    std::thread::scope(|s| for _ in 0..4 { s.spawn(|| while let Some(e) = todo.get(n.fetch_add(1, Ordering::Relaxed)) {
        tell(News::Status(format!("Refreshing episodes, {}", e.title)));
        if let Err(x) = lists::refresh(&cx.db, &ses, e) { crate::note(&format!("episodes of {}: {x:#}", e.title)); }
    }); });
    tell(News::Changed); Ok(())
}
fn one_list(cx: &Cx, id: i64) -> String {
    let r = cx.db.entry(id).and_then(|e| { let e = e.ok_or_else(|| anyhow::anyhow!("That title is gone."))?; let ses = if e.provider == "Sonarr" { arr::Session::new(&cx.db) } else { arr::Session::default() }; lists::refresh(&cx.db, &ses, &e) });
    match r { Ok(()) => "Episode list refreshed.".into(), Err(e) => { crate::note(&format!("episode list: {e:#}")); format!("The episode list couldn't be refreshed: {e}") } }
}

/// Fetches old TMDB details again, apart from titles about to be looked up anyway.
fn refresh(cx: &Cx, tried: &HashMap<i64, i64>, todo: &[crate::db::Entry], tell: &(dyn Fn(News) + Send + Sync)) -> Result<()> {
    if cx.db.get("tmdb_key").is_empty() { return Ok(()); }
    let (art, now) = (cx.paths.art(), crate::db::now());
    for e in cx.db.entries(None)? {
        let t = tried.get(&e.id).copied().unwrap_or(now);
        if !meta::stale(&e, t, now) || todo.iter().any(|x| x.id == e.id) { continue; }
        tell(News::Status(format!("Refreshing details, {}", e.title)));
        if let Err(x) = meta::refresh(&cx.db, &art, &e, t) { crate::note(&format!("refreshing {}: {x:#}", e.title)); }
    }
    Ok(())
}

fn identify(cx: &Cx, rematch: bool, tell: &(dyn Fn(News) + Send + Sync)) -> Result<()> {
    let kinds: HashMap<i64, String> = cx.db.tabs()?.into_iter().map(|t| (t.id, t.kind)).collect();
    let tried: HashMap<i64, i64> = { let c = cx.db.lock(); let mut s = c.prepare("SELECT id,tried FROM entries")?; let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?; v };
    // Sonarr and Radarr are exact, so their titles are only redone when something else is preferred.
    let arr_first = meta::order(&cx.db)[0].0 == "arr";
    // Unmatched titles get another chance after a week; new releases often appear online later.
    let week = crate::db::now() - 7 * 86400;
    let todo: Vec<_> = cx.db.entries(None)?.into_iter().filter(|e| kinds.get(&e.tab_id).is_some_and(|k| k != "plain") && e.online && match e.matched.as_str() {
        "manual" => false, "auto" => rematch && !(arr_first && matches!(e.provider.as_str(), "Sonarr" | "Radarr")), _ => rematch || tried.get(&e.id).is_none_or(|t| *t < week) }).collect();
    refresh(cx, &tried, &todo, tell)?; let art = cx.paths.art();
    if todo.is_empty() { return Ok(()); }
    tell(News::Status("Finding titles…".into()));
    let ses = arr::Session::new(&cx.db); let (n, total) = (AtomicUsize::new(0), todo.len()); let last = Mutex::new(Instant::now());
    std::thread::scope(|s| for _ in 0..4 { s.spawn(|| loop {
        let i = n.fetch_add(1, Ordering::Relaxed); let Some(e) = todo.get(i) else { break };
        if let Err(x) = meta::identify(&cx.db, &ses, &art, e, &kinds[&e.tab_id]) { crate::note(&format!("matching {}: {x:#}", e.title)); }
        tell(News::Status(format!("Finding titles, {} of {total}", (i + 1).min(total))));
        let mut l = last.lock().unwrap(); if l.elapsed() > Duration::from_millis(1200) { *l = Instant::now(); tell(News::Changed); }
    }); });
    ses.note(&cx.db)?; tell(News::Changed);
    Ok(())
}

fn probe_all(cx: &Cx, tell: &(dyn Fn(News) + Send + Sync)) -> Result<()> {
    let mut drives: HashMap<String, Vec<(i64, PathBuf)>> = HashMap::new(); let mut total = 0;
    {
        let c = cx.db.lock();
        let mut s = c.prepare("SELECT f.id,d.path,f.rel FROM files f JOIN folders d ON d.id=f.folder_id WHERE f.probed=0 AND f.missing=0 AND d.online=1 ORDER BY f.added DESC")?;
        let mut q = s.query([])?;
        while let Some(r) = q.next()? { let root: String = r.get(1)?; let rel: String = r.get(2)?; total += 1; drives.entry(root.get(..2).unwrap_or("").to_uppercase()).or_default().push((r.get(0)?, PathBuf::from(&root).join(rel))); }
    }
    if total == 0 { return Ok(()); }
    let Some(exe) = probe::ffprobe(&cx.db) else { tell(News::Say("ffprobe wasn't found, so runtimes are missing. Set its location in Settings, Library.".into())); return Ok(()); };
    let done = AtomicUsize::new(0); let last = Mutex::new(Instant::now());
    // Two at a time per drive keeps hard disks from thrashing.
    std::thread::scope(|s| for list in drives.values() { let next = Arc::new(AtomicUsize::new(0)); for _ in 0..2 {
        let (next, exe, done, last) = (next.clone(), &exe, &done, &last);
        s.spawn(move || while let Some((id, p)) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
            match probe::probe(exe, p) {
                Ok((d, info)) => { let _ = cx.db.lock().execute("UPDATE files SET duration=?2,info=?3,probed=1 WHERE id=?1", rusqlite::params![id, d, info]); }
                // A vanished drive is retried later; a file that is there but unreadable is not.
                Err(e) => if p.is_file() { crate::note(&format!("ffprobe {}: {e:#}", p.display())); let _ = cx.db.lock().execute("UPDATE files SET probed=2 WHERE id=?1", [id]); },
            }
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            let mut l = last.lock().unwrap();
            if l.elapsed() > Duration::from_millis(1500) { *l = Instant::now(); tell(News::Status(format!("Reading details, {n} of {total}"))); if n % 3 == 0 { tell(News::Changed); } }
        });
    } });
    Ok(())
}

/// Rescans shortly after files change or a drive comes or goes.
fn watch(cx: Cx) {
    use notify::{RecursiveMode, Watcher};
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut w: Option<notify::RecommendedWatcher>; let mut state: Vec<(i64, String, bool)> = vec![];
    let mut dirty: Option<Instant> = None; let mut asked = Instant::now();
    loop {
        // For windows that stay open for days.
        if asked.elapsed() > Duration::from_secs(6 * 3600) { asked = Instant::now(); let _ = cx.jobs.send(Job::Lists); }
        let mut now = vec![];
        for mut f in cx.db.folders(None).unwrap_or_default() { scan::locate(&mut f); now.push((f.id, f.path, f.online)); }
        if now != state {
            let first = state.is_empty(); state = now;
            let t = tx.clone();
            w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| if let Ok(e) = e { if e.kind.is_create() || e.kind.is_remove() || matches!(e.kind, notify::EventKind::Modify(notify::event::ModifyKind::Name(_))) { let _ = t.send(()); } }).ok();
            if let Some(w) = &mut w { for (_, p, on) in &state { if *on { if let Err(e) = w.watch(p.as_ref(), RecursiveMode::Recursive) { crate::note(&format!("watching {p}: {e}")); } } } }
            if !first { let _ = cx.jobs.send(Job::Scan); }
        }
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until {
            if rx.recv_timeout(Duration::from_secs(1)).is_ok() { while rx.try_recv().is_ok() {} dirty = Some(Instant::now()); }
            if dirty.is_some_and(|d| d.elapsed() > Duration::from_secs(4)) { dirty = None; let _ = cx.jobs.send(Job::Scan); }
        }
    }
}
