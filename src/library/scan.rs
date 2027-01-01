//! Finds what changed on disk. A folder that cannot be read never removes anything from the library.
use crate::library::db::{Db, Folder, now};
use crate::library::parse::{Kind, key, sort_key};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub const VIDEO: &[&str] = &[
    "mkv", "mp4", "avi", "m4v", "webm", "ts", "m2ts", "mov", "wmv", "mpg", "mpeg", "flv", "ogm",
    "vob",
];

/// Volume serial number and label. The serial identifies a drive even if its letter changes.
pub fn volume(path: &str) -> Option<(i64, String)> {
    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
    use windows::core::HSTRING;
    if let Some(p) = crate::library::disks::pretend_volume(path) {
        return p.ok();
    }
    let root = format!("{}\\", path.get(..2).filter(|r| r.ends_with(':'))?);
    let (mut serial, mut name) = (0u32, [0u16; 261]);
    unsafe {
        GetVolumeInformationW(
            &HSTRING::from(root),
            Some(&mut name),
            Some(&mut serial),
            None,
            None,
            None,
        )
        .ok()?;
    }
    let n = name.iter().position(|c| *c == 0).unwrap_or(0);
    Some((serial as i64, String::from_utf16_lossy(&name[..n])))
}

/// Updates online state, following the drive to a new letter if needed.
pub fn locate(f: &mut Folder) {
    let here = volume(&f.path);
    let same =
        |v: &Option<(i64, String)>| v.as_ref().is_some_and(|v| f.volume == 0 || v.0 == f.volume);
    if f.path.get(1..2) != Some(":") {
        f.online = Path::new(&f.path).is_dir();
        return;
    }
    if same(&here) && Path::new(&f.path).is_dir() {
        let v = here.unwrap();
        f.volume = v.0;
        f.label = v.1;
        f.online = true;
        return;
    }
    if f.volume != 0 {
        for l in b'C'..=b'Z' {
            let p = format!("{}{}", l as char, &f.path[1..]);
            if volume(&p).is_some_and(|v| v.0 == f.volume) && Path::new(&p).is_dir() {
                f.path = p;
                f.online = true;
                return;
            }
        }
    }
    f.online = false;
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub new: usize,
    pub moved: usize,
    pub gone: usize,
    pub offline: usize,
}

struct Seen {
    rel: String,
    size: i64,
    mtime: i64,
    added: i64,
}

/// None if any part of the tree was unreadable, because then absence proves nothing.
fn walk(root: &str) -> (Vec<Seen>, bool) {
    let (mut out, mut complete) = (vec![], true);
    for e in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            e.depth() == 0
                || !(n.starts_with('.')
                    || n.eq_ignore_ascii_case("$RECYCLE.BIN")
                    || n.eq_ignore_ascii_case("System Volume Information"))
        })
    {
        let Ok(e) = e else {
            complete = false;
            continue;
        };
        if !e.file_type().is_file() || crate::player::scenes::skip(&e.file_name().to_string_lossy())
        {
            continue;
        }
        let ext = e
            .path()
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !VIDEO.contains(&ext.as_str()) {
            continue;
        }
        let Ok(m) = e.metadata() else {
            complete = false;
            continue;
        };
        let secs = |t: std::io::Result<std::time::SystemTime>| {
            t.ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64)
        };
        let Ok(rel) = e.path().strip_prefix(root) else {
            continue;
        };
        out.push(Seen {
            rel: rel.to_string_lossy().into(),
            size: m.len() as i64,
            mtime: secs(m.modified()),
            added: secs(m.created()),
        });
    }
    (out, complete)
}

/// Held while the library is compared with the disk, and while a moved title changes from one to the other.
pub static COMPARING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// `only`: the folders to look through, or all of them.
pub fn scan(db: &Db, only: Option<&[i64]>, mut progress: impl FnMut(&str)) -> Result<Report> {
    let _one = COMPARING.lock();
    let mut rep = Report::default();
    let kinds: HashMap<i64, Kind> = db
        .tabs()?
        .into_iter()
        .map(|t| (t.id, Kind::from_str(&t.kind)))
        .collect();
    let mut folders = db.folders(None)?;
    if let Some(v) = only {
        folders.retain(|f| v.contains(&f.id));
    }
    for f in &mut folders {
        locate(f);
        db.set_folder(f)?;
        if !f.online {
            rep.offline += 1;
        }
    }
    let online: Vec<_> = folders.into_iter().filter(|f| f.online).collect();
    progress("Looking through folders");
    // Files in the middle of being moved are left alone until that is over.
    let moving = crate::library::moving::in_between(db)?;
    let settled = |f: &Folder, v: Vec<Seen>| -> Vec<Seen> {
        if moving.is_empty() {
            v
        } else {
            v.into_iter()
                .filter(|x| {
                    !moving.contains(&crate::library::moving::low(
                        &Path::new(&f.path).join(&x.rel),
                    ))
                })
                .collect()
        }
    };
    // One thread per folder; they are usually on different drives.
    let walked: Vec<(Folder, Vec<Seen>, bool)> = std::thread::scope(|s| {
        let hs: Vec<_> = online
            .into_iter()
            .map(|f| {
                s.spawn(move || {
                    let (v, ok) = {
                        let _h = crate::system::job_limits::scan(&f.path);
                        walk(&f.path)
                    };
                    (f, v, ok)
                })
            })
            .collect();
        hs.into_iter()
            .filter_map(|h| h.join().ok())
            .map(|(f, v, ok)| {
                let v = settled(&f, v);
                (f, v, ok)
            })
            .collect()
    });

    let mut c = db.lock();
    let tx = c.transaction()?;
    let mut fresh: Vec<(&Folder, &Seen)> = vec![];
    for (f, seen, complete) in &walked {
        fresh.extend(
            compare(&tx, f, seen, *complete, &mut rep)?
                .into_iter()
                .map(|x| (f, x)),
        );
    }
    if !fresh.is_empty() {
        crate::library::names::catch_up(&tx)?;
    }
    let mut known = Recognised::default();
    for (f, x) in fresh {
        store(
            &tx,
            f,
            x,
            kinds.get(&f.tab_id).copied().unwrap_or(Kind::Mixed),
            &mut rep,
            &mut known,
        )?;
    }
    crate::library::order::settle(&tx)?;
    tx.commit()?;
    drop(c);
    db.prune()?;
    for (title, (names, files)) in known {
        let (ids, rels): (Vec<i64>, Vec<String>) = files.into_iter().unzip();
        let n = ids.len();
        db.log(
            "Recognised",
            &format!("{n} new file{} as {title}", if n == 1 { "" } else { "s" }),
            &rels.join("\n"),
            0,
            &crate::library::names::undo_of(&names.into_iter().collect::<Vec<_>>(), &ids),
        )?;
    }
    Ok(rep)
}

/// Updates the files already known in this folder and returns the ones that are new to it.
fn compare<'a>(
    c: &rusqlite::Connection,
    f: &Folder,
    seen: &'a [Seen],
    complete: bool,
    rep: &mut Report,
) -> Result<Vec<&'a Seen>> {
    let mut fresh = vec![];
    let mut known: HashMap<String, (i64, i64, i64, bool)> = HashMap::new();
    {
        let mut s = c.prepare("SELECT id,rel,size,mtime,missing FROM files WHERE folder_id=?1")?;
        let mut q = s.query([f.id])?;
        while let Some(r) = q.next()? {
            known.insert(r.get(1)?, (r.get(0)?, r.get(2)?, r.get(3)?, r.get(4)?));
        }
    }
    for x in seen {
        match known.remove(&x.rel) {
            Some((id, size, mtime, missing)) => {
                if size != x.size || mtime != x.mtime {
                    c.execute(
                        "UPDATE files SET size=?2,mtime=?3,probed=0,missing=0 WHERE id=?1",
                        params![id, x.size, x.mtime],
                    )?;
                } else if missing {
                    c.execute("UPDATE files SET missing=0 WHERE id=?1", [id])?;
                }
                // Another copy may have been watched while this one was gone.
                if missing {
                    crate::library::history::take(c, id)?;
                }
            }
            None => fresh.push(x),
        }
    }
    if complete {
        for (id, _, _, missing) in known.into_values() {
            if !missing {
                c.execute("UPDATE files SET missing=1 WHERE id=?1", [id])?;
                rep.gone += 1;
            }
        }
    }
    Ok(fresh)
}
/// New files that a match made by hand helped to recognise, by title: the names it was remembered by, and the files.
type Recognised =
    std::collections::BTreeMap<String, (std::collections::BTreeSet<String>, Vec<(i64, String)>)>;
fn store(
    c: &rusqlite::Connection,
    f: &Folder,
    x: &Seen,
    kind: Kind,
    rep: &mut Report,
    known: &mut Recognised,
) -> Result<()> {
    let spot = crate::library::names::place(c, f.tab_id, &x.rel, kind)?;
    let (p, entry) = (&spot.p, spot.entry);
    // Same size and modified time as a file that just vanished: it was moved or renamed, so keep its history.
    let old: Option<i64> = c.query_row("SELECT id FROM files WHERE missing=1 AND size=?1 AND ABS(mtime-?2)<=2 ORDER BY id DESC LIMIT 1", params![x.size, x.mtime], |r| r.get(0)).optional()?;
    if let Some(id) = old {
        c.execute("UPDATE files SET entry_id=?2,folder_id=?3,rel=?4,kind=?5,season=?6,episode=?7,episode_end=?8,title=?9,year=?10,source=?11,missing=0 WHERE id=?1",
            params![id, entry, f.id, x.rel, p.file_kind, p.season, p.episode, p.episode_end, p.title, p.file_year, p.source])?;
        crate::library::history::moved(c, id)?;
        rep.moved += 1;
        rep.gone = rep.gone.saturating_sub(1);
    } else {
        let added = if x.added > 0 {
            x.added.min(now())
        } else {
            now()
        };
        c.execute("INSERT INTO files(entry_id,folder_id,rel,size,mtime,added,kind,season,episode,episode_end,title,year,source) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![entry, f.id, x.rel, x.size, x.mtime, added, p.file_kind, p.season, p.episode, p.episode_end, p.title, p.file_year, p.source])?;
        let id = c.last_insert_rowid();
        crate::library::history::take(c, id)?;
        rep.new += 1;
        if let Some((name, title)) = spot.by {
            let k = known.entry(title).or_default();
            k.0.insert(name);
            k.1.push((id, x.rel.clone()));
        }
    }
    Ok(())
}

pub fn upsert_entry(
    c: &rusqlite::Connection,
    tab: i64,
    p: &crate::library::parse::Parsed,
) -> Result<i64> {
    let base = key(&p.entry);
    let k = match p.year {
        Some(y) => format!("{base} {y}"),
        None => base.clone(),
    };
    let find = |k: &str| {
        c.query_row(
            "SELECT id FROM entries WHERE tab_id=?1 AND key=?2",
            params![tab, k],
            |r| r.get::<_, i64>(0),
        )
        .optional()
    };
    if let Some(id) = find(&k)? {
        return Ok(id);
    }
    // "Show S01E02" next to "Show (2024)": join when exactly one dated entry has the same title.
    if p.year.is_none() {
        let mut s = c.prepare("SELECT id FROM entries WHERE tab_id=?1 AND key LIKE ?2 || ' ____' AND year IS NOT NULL")?;
        let ids: Vec<i64> = s
            .query_map(params![tab, base], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if let [id] = ids[..] {
            return Ok(id);
        }
    }
    c.execute(
        "INSERT INTO entries(tab_id,key,title,sort_title,year,kind) VALUES(?1,?2,?3,?4,?5,?6)",
        params![tab, k, p.entry, sort_key(&p.entry), p.year, p.entry_kind],
    )?;
    Ok(c.last_insert_rowid())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup(n: &str) -> (Db, std::path::PathBuf, i64) {
        let d = std::env::temp_dir().join(format!("vitrine-test-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        db.add_folder(t, d.join("lib").to_str().unwrap(), 0, "")
            .unwrap();
        (db, d, t)
    }
    fn put(d: &Path, rel: &str, body: &str) {
        let p = d.join("lib").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn move_keeps_history_and_offline_keeps_entries() {
        let (db, d, _) = setup("move");
        put(&d, r"Show (2020)\Season 01\Show - S01E01 - One.mkv", "aaaa");
        put(
            &d,
            r"Show (2020)\Season 01\Show - S01E02 - Two.mkv",
            "bbbbbb",
        );
        assert_eq!(scan(&db, None, |_| {}).unwrap().new, 2);
        let e = db.entries(None).unwrap();
        assert_eq!((e.len(), e[0].count), (1, 2));
        let f = db.files(e[0].id).unwrap();
        db.mark(&[f[0].id], true).unwrap();
        std::fs::rename(
            d.join(r"lib\Show (2020)\Season 01\Show - S01E01 - One.mkv"),
            d.join(r"lib\Show (2020)\Show - S01E01 - Uno.mkv"),
        )
        .unwrap();
        let r = scan(&db, None, |_| {}).unwrap();
        assert_eq!((r.new, r.moved, r.gone), (0, 1, 0));
        let f = db.files(e[0].id).unwrap();
        assert!(f[0].watched && f[0].title == "Uno");
        // the whole folder disappears, as with an unplugged drive
        std::fs::rename(d.join("lib"), d.join("away")).unwrap();
        let r = scan(&db, None, |_| {}).unwrap();
        assert_eq!((r.offline, r.gone), (1, 0));
        let e = db.entries(None).unwrap();
        assert_eq!((e.len(), e[0].count, e[0].online), (1, 2, false));
        std::fs::rename(d.join("away"), d.join("lib")).unwrap();
        scan(&db, None, |_| {}).unwrap();
        assert!(db.entries(None).unwrap()[0].online);
        std::fs::remove_file(d.join(r"lib\Show (2020)\Show - S01E01 - Uno.mkv")).unwrap();
        assert_eq!(scan(&db, None, |_| {}).unwrap().gone, 1);
        assert_eq!(db.entries(None).unwrap()[0].count, 1);
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn one_folder_leaves_the_others_alone() {
        let (db, d, t) = setup("one");
        let two = d.join("more");
        std::fs::create_dir_all(&two).unwrap();
        db.add_folder(t, two.to_str().unwrap(), 0, "").unwrap();
        let id: Vec<i64> = db.folders(None).unwrap().iter().map(|f| f.id).collect();
        put(&d, "Show - S01E01.mkv", "a");
        std::fs::write(two.join("Show - S01E02.mkv"), "bb").unwrap();
        assert_eq!(scan(&db, Some(&id[1..]), |_| {}).unwrap().new, 1);
        assert_eq!(scan(&db, Some(&id[..1]), |_| {}).unwrap().new, 1);
        let e = db.entries(None).unwrap()[0].id;
        // What went from the folder that isn't looked at isn't noticed, and what moved between two that are is still the same file.
        std::fs::rename(
            d.join(r"lib\Show - S01E01.mkv"),
            two.join("Show - S01E01.mkv"),
        )
        .unwrap();
        assert_eq!(
            scan(&db, Some(&id), |_| {}).unwrap(),
            Report {
                moved: 1,
                ..Report::default()
            }
        );
        std::fs::remove_file(two.join("Show - S01E02.mkv")).unwrap();
        assert_eq!(
            scan(&db, Some(&id[..1]), |_| {}).unwrap(),
            Report::default()
        );
        assert_eq!(db.files(e).unwrap().len(), 2);
        assert_eq!(scan(&db, Some(&id[1..]), |_| {}).unwrap().gone, 1);
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn pool_merges_folders_and_films() {
        let (db, d, t) = setup("pool");
        put(&d, r"Show (2020)\Season 01\Show - S01E01.mkv", "a");
        put(&d, r"Show (2020)\Show The Film (2023) - [x].mkv", "abc");
        let two = d.join("lib2");
        std::fs::create_dir_all(two.join(r"Show (2020)\Season 02")).unwrap();
        std::fs::write(
            two.join(r"Show (2020)\Season 02\Show - S02E01.mkv"),
            "abcdef",
        )
        .unwrap();
        db.add_folder(t, two.to_str().unwrap(), 0, "").unwrap();
        scan(&db, None, |_| {}).unwrap();
        let e = db.entries(None).unwrap();
        assert_eq!((e.len(), e[0].count), (1, 3));
        let k: Vec<_> = db
            .files(e[0].id)
            .unwrap()
            .into_iter()
            .map(|f| (f.kind, f.season))
            .collect();
        assert_eq!(
            k,
            [
                ("episode".into(), Some(1)),
                ("episode".into(), Some(2)),
                ("movie".to_string(), None)
            ]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}

/// Reads every name in a shelf again after its type changed. Watch history goes along.
pub fn reparse(db: &Db, tab: i64) -> Result<()> {
    let kind = db
        .tabs()?
        .into_iter()
        .find(|t| t.id == tab)
        .map(|t| Kind::from_str(&t.kind))
        .unwrap_or(Kind::Mixed);
    let mut c = db.lock();
    let tx = c.transaction()?;
    let files: Vec<(i64, String)> = {
        let mut s = tx.prepare(
            "SELECT f.id,f.rel FROM files f JOIN folders d ON d.id=f.folder_id WHERE d.tab_id=?1",
        )?;
        let v = s
            .query_map([tab], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        v
    };
    for (id, rel) in files {
        let s = crate::library::names::place(&tx, tab, &rel, kind)?;
        tx.execute(
            "UPDATE entries SET kind=?2,tried=0 WHERE id=?1 AND match!='manual'",
            params![s.entry, s.p.entry_kind],
        )?;
        crate::library::names::assign(&tx, id, &s)?;
    }
    crate::library::order::settle(&tx)?;
    tx.commit()?;
    drop(c);
    db.prune()
}
