//! The single library database: tabs, folders, entries, files, activity log and settings.
use crate::system::secret;
use anyhow::Result;
use parking_lot::{Mutex, MutexGuard};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone)]
pub struct Db {
    c: Arc<Mutex<Connection>>,
    /** Only reads, so that the interface never waits for something that writes for long. */
    r: Arc<Mutex<Connection>>,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS tabs(id INTEGER PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, pos INTEGER NOT NULL DEFAULT 0,
  view TEXT NOT NULL DEFAULT 'covers', sort TEXT NOT NULL DEFAULT 'title', desc INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS folders(id INTEGER PRIMARY KEY, tab_id INTEGER NOT NULL REFERENCES tabs(id) ON DELETE CASCADE,
  path TEXT NOT NULL, volume INTEGER NOT NULL DEFAULT 0, label TEXT NOT NULL DEFAULT '', online INTEGER NOT NULL DEFAULT 1, UNIQUE(tab_id, path));
CREATE TABLE IF NOT EXISTS entries(id INTEGER PRIMARY KEY, tab_id INTEGER NOT NULL REFERENCES tabs(id) ON DELETE CASCADE,
  key TEXT NOT NULL, title TEXT NOT NULL, sort_title TEXT NOT NULL, year INTEGER, kind TEXT NOT NULL,
  match TEXT NOT NULL DEFAULT 'none', provider TEXT NOT NULL DEFAULT '', provider_id TEXT NOT NULL DEFAULT '', tvdb INTEGER, tmdb INTEGER, imdb TEXT,
  plot TEXT NOT NULL DEFAULT '', genres TEXT NOT NULL DEFAULT '', people TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT '', rating REAL,
  poster TEXT NOT NULL DEFAULT '', backdrop TEXT NOT NULL DEFAULT '', color INTEGER NOT NULL DEFAULT 0, tried INTEGER NOT NULL DEFAULT 0,
  alang TEXT NOT NULL DEFAULT '', slang TEXT NOT NULL DEFAULT '', UNIQUE(tab_id, key));
CREATE TABLE IF NOT EXISTS files(id INTEGER PRIMARY KEY, entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE, rel TEXT NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL, added INTEGER NOT NULL,
  kind TEXT NOT NULL, season INTEGER, episode INTEGER, episode_end INTEGER, title TEXT NOT NULL DEFAULT '', year INTEGER, source TEXT NOT NULL DEFAULT '',
  duration REAL NOT NULL DEFAULT 0, info TEXT NOT NULL DEFAULT '', probed INTEGER NOT NULL DEFAULT 0, missing INTEGER NOT NULL DEFAULT 0,
  position REAL NOT NULL DEFAULT 0, played REAL NOT NULL DEFAULT 0, watched INTEGER NOT NULL DEFAULT 0, last_watched INTEGER NOT NULL DEFAULT 0,
  UNIQUE(folder_id, rel));
CREATE INDEX IF NOT EXISTS files_entry ON files(entry_id);
CREATE TABLE IF NOT EXISTS episodes(entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE, season INTEGER NOT NULL, episode INTEGER NOT NULL,
  title TEXT NOT NULL DEFAULT '', plot TEXT NOT NULL DEFAULT '', aired TEXT NOT NULL DEFAULT '', PRIMARY KEY(entry_id, season, episode));
CREATE TABLE IF NOT EXISTS log(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, kind TEXT NOT NULL, summary TEXT NOT NULL, detail TEXT NOT NULL DEFAULT '',
  size INTEGER NOT NULL DEFAULT 0, undo TEXT NOT NULL DEFAULT '', undone INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS settings(k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS places(entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE, item TEXT NOT NULL, file INTEGER REFERENCES files(id) ON DELETE SET NULL,
  season INTEGER NOT NULL, episode INTEGER NOT NULL, rank REAL NOT NULL DEFAULT 0, PRIMARY KEY(entry_id, item));
CREATE TABLE IF NOT EXISTS drives(id TEXT PRIMARY KEY, letter TEXT NOT NULL, label TEXT NOT NULL, total INTEGER NOT NULL, free INTEGER NOT NULL, seen INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS stings(entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE, tmdb INTEGER NOT NULL, during INTEGER NOT NULL, after INTEGER NOT NULL, asked INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS moves(id INTEGER PRIMARY KEY, state TEXT NOT NULL, plan TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS airs(entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE, season INTEGER NOT NULL, episode INTEGER NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(entry_id, season, episode));
CREATE TABLE IF NOT EXISTS names(name TEXT PRIMARY KEY, provider TEXT NOT NULL, provider_id TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, year INTEGER, tvdb INTEGER, tmdb INTEGER, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS runs(tab_id INTEGER PRIMARY KEY REFERENCES tabs(id) ON DELETE CASCADE, titles TEXT NOT NULL, queue TEXT NOT NULL, file INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS history(title TEXT NOT NULL, item TEXT NOT NULL, season INTEGER, episode INTEGER, span TEXT NOT NULL, watched INTEGER NOT NULL, position REAL NOT NULL, played REAL NOT NULL, last_watched INTEGER NOT NULL, at INTEGER NOT NULL,
  file INTEGER REFERENCES files(id) ON DELETE SET NULL, PRIMARY KEY(title, item));
CREATE INDEX IF NOT EXISTS history_file ON history(file);
"#;
/// Columns that later versions added, as (table, column, definition). Older libraries and backups get them when they are opened.
const ADDED: &[(&str, &str, &str)] = &[
    ("files", "released", "TEXT NOT NULL DEFAULT ''"),
    ("entries", "arr", "TEXT NOT NULL DEFAULT ''"),
    ("entries", "arr_item", "INTEGER NOT NULL DEFAULT 0"),
    ("entries", "listed", "INTEGER NOT NULL DEFAULT 0"),
    ("files", "again", "INTEGER NOT NULL DEFAULT 0"),
    ("entries", "own_poster", "INTEGER NOT NULL DEFAULT 0"),
    ("entries", "offer", "TEXT NOT NULL DEFAULT ''"),
    ("entries", "declined", "TEXT NOT NULL DEFAULT ''"),
    ("entries", "poster_url", "TEXT NOT NULL DEFAULT ''"),
];
fn migrate(c: &mut Connection) -> Result<()> {
    c.execute_batch(SCHEMA)?;
    for (table, column, def) in ADDED {
        let there: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
            [table, column],
            |r| r.get(0),
        )?;
        if !there {
            c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {def}"))?;
        }
    }
    seal_keys(c)?;
    mark_own_posters(c)?;
    crate::library::history::fill(c)
}
/// Older versions didn't note which posters somebody chose. Those were saved well away from the time the details were.
fn mark_own_posters(c: &Connection) -> Result<()> {
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE k='posters_marked')",
        [],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    let all: Vec<(i64, String, i64)> = c
        .prepare("SELECT id,poster,tried FROM entries WHERE poster!=''")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (id, name, tried) in all {
        if name
            .trim_end_matches(".jpg")
            .rsplit('-')
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .is_some_and(|t| (t - tried).abs() > 600)
        {
            c.execute("UPDATE entries SET own_poster=1 WHERE id=?1", [id])?;
        }
    }
    c.execute("INSERT INTO settings VALUES('posters_marked','1')", [])?;
    Ok(())
}
/// Encrypts the API keys that an older version stored as they are.
fn seal_keys(c: &Connection) -> Result<()> {
    let all: Vec<(String, String)> = c
        .prepare("SELECT k,v FROM settings WHERE v!=''")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut any = false;
    for (k, v) in all
        .iter()
        .filter(|(k, v)| secret::is(k) && !secret::sealed(v))
    {
        match secret::seal(v) {
            Ok(s) => {
                c.execute("UPDATE settings SET v=?2 WHERE k=?1", [k, &s])?;
                any = true;
            }
            Err(e) => crate::note(&format!("{k} stays as it is: {e:#}")),
        }
    }
    // The file would keep the old text in its unused parts otherwise. If this fails, the keys still work.
    if any {
        if let Err(e) = c.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);") {
            crate::note(&format!("tidying the library: {e}"));
        }
    }
    Ok(())
}

pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

#[derive(Debug, Clone, Default)]
pub struct Tab {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub view: String,
    pub sort: String,
    pub desc: bool,
}
#[derive(Debug, Clone, Default)]
pub struct Folder {
    pub id: i64,
    pub tab_id: i64,
    pub path: String,
    pub volume: i64,
    pub label: String,
    pub online: bool,
}

#[allow(dead_code)] // the whole row, used or not
#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub id: i64,
    pub tab_id: i64,
    pub title: String,
    pub sort_title: String,
    pub year: Option<i32>,
    pub kind: String,
    pub matched: String,
    pub provider: String,
    pub provider_id: String,
    pub tvdb: Option<i64>,
    pub tmdb: Option<i64>,
    pub plot: String,
    pub genres: String,
    pub people: String,
    pub status: String,
    pub rating: Option<f64>,
    pub poster: String,
    pub backdrop: String,
    pub color: u32,
    pub alang: String,
    pub slang: String,
    // totals over the entry's present files
    pub size: i64,
    pub duration: f64,
    pub count: i64,
    pub watched: i64,
    pub started: bool,
    pub added: i64,
    pub modified: i64,
    pub last_watched: i64,
    pub online: bool,
    pub drives: String,
    pub shortest_left: f64,
    /** Unfinished files, added up as fractions of one. */
    pub partly: f64,
    pub seasons: i64,
    /** Which Sonarr or Radarr manages it, and its number there. */
    pub arr: String,
    pub arr_item: i64,
    /** When its episode list was last fetched. */
    pub listed: i64,
    /** Another poster for it, to be had there, while the person's own one stays. */
    pub offer: String,
}
#[allow(dead_code)] // the whole row, used or not
#[derive(Debug, Clone, Default)]
pub struct MediaFile {
    pub id: i64,
    pub entry_id: i64,
    pub folder_id: i64,
    pub root: String,
    pub rel: String,
    pub size: i64,
    pub mtime: i64,
    pub added: i64,
    pub kind: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_end: Option<i32>,
    pub title: String,
    pub year: Option<i32>,
    pub source: String,
    pub duration: f64,
    pub info: String,
    pub position: f64,
    pub played: f64,
    pub watched: bool,
    pub last_watched: i64,
    pub online: bool,
    pub plot: String,
    pub aired: String,
    /** The day a film came out, when it's known. */
    pub released: String,
    /** Where the person put it, for a film or special. */
    pub place: Option<Place>,
}
/// A spot in a show: after this episode, then by rank among the films and specials that share it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    pub season: i32,
    pub episode: i32,
    pub rank: f64,
}
impl MediaFile {
    pub fn path(&self) -> PathBuf {
        Path::new(&self.root).join(&self.rel)
    }
}

#[derive(Debug, Clone, Default)]
pub struct LogRow {
    pub id: i64,
    pub ts: i64,
    pub kind: String,
    pub summary: String,
    pub detail: String,
    pub size: i64,
    pub undo: String,
    pub undone: bool,
}

const ENTRY_SQL: &str = "SELECT e.id,e.tab_id,e.title,e.sort_title,e.year,e.kind,e.match,e.provider,e.provider_id,e.tvdb,e.tmdb,e.plot,e.genres,e.people,e.status,e.rating,e.poster,e.backdrop,e.color,e.alang,e.slang,
 SUM(f.size),SUM(f.duration),SUM(f.kind!='extra'),SUM(f.watched AND f.kind!='extra'),MAX(f.position>0 OR f.watched),MAX(f.added),MAX(f.mtime),MAX(f.last_watched),
 MAX(d.online),GROUP_CONCAT(DISTINCT substr(d.path,1,2)||CASE WHEN d.label!='' THEN ' '||d.label ELSE '' END),
 COALESCE(MIN(CASE WHEN f.watched=0 AND f.kind!='extra' AND f.duration>0 THEN f.duration-f.position END),MIN(f.duration)),COUNT(DISTINCT CASE WHEN f.season>0 THEN f.season END),
 COALESCE(SUM(CASE WHEN f.watched=0 AND f.kind!='extra' AND f.duration>0 THEN MIN(1.0,f.position/f.duration) END),0.0),e.arr,e.arr_item,e.listed,e.offer
 FROM entries e JOIN files f ON f.entry_id=e.id AND f.missing=0 JOIN folders d ON d.id=f.folder_id ";

fn entry(r: &Row) -> rusqlite::Result<Entry> {
    let mut e = Entry {
        id: r.get(0)?,
        tab_id: r.get(1)?,
        title: r.get(2)?,
        sort_title: r.get(3)?,
        year: r.get(4)?,
        kind: r.get(5)?,
        matched: r.get(6)?,
        provider: r.get(7)?,
        provider_id: r.get(8)?,
        tvdb: r.get(9)?,
        tmdb: r.get(10)?,
        plot: r.get(11)?,
        genres: r.get(12)?,
        people: r.get(13)?,
        status: r.get(14)?,
        rating: r.get(15)?,
        poster: r.get(16)?,
        backdrop: r.get(17)?,
        color: r.get(18)?,
        alang: r.get(19)?,
        slang: r.get(20)?,
        ..Default::default()
    };
    totals(&mut e, r)?;
    Ok(e)
}
/// The columns added up over an entry's files.
fn totals(e: &mut Entry, r: &Row) -> rusqlite::Result<()> {
    e.size = r.get(21)?;
    e.duration = r.get(22)?;
    e.count = r.get(23)?;
    e.watched = r.get(24)?;
    e.started = r.get(25)?;
    e.added = r.get(26)?;
    e.modified = r.get(27)?;
    e.last_watched = r.get(28)?;
    e.online = r.get(29)?;
    e.drives = r.get(30)?;
    #[cfg(debug_assertions)]
    {
        e.drives = crate::library::disks::relabel(std::mem::take(&mut e.drives));
    }
    e.shortest_left = r.get::<_, Option<f64>>(31)?.unwrap_or(0.0);
    e.seasons = r.get(32)?;
    e.partly = r.get(33)?;
    e.arr = r.get(34)?;
    e.arr_item = r.get(35)?;
    e.listed = r.get(36)?;
    e.offer = r.get(37)?;
    Ok(())
}
const FILE_SQL: &str = "SELECT f.id,f.entry_id,f.folder_id,d.path,f.rel,f.size,f.mtime,f.added,f.kind,f.season,f.episode,f.episode_end,
 COALESCE(NULLIF(p.title,''),f.title),f.year,f.source,f.duration,f.info,f.position,f.played,f.watched,f.last_watched,d.online,COALESCE(p.plot,''),COALESCE(p.aired,''),f.released
 FROM files f JOIN folders d ON d.id=f.folder_id LEFT JOIN episodes p ON p.entry_id=f.entry_id AND p.season=f.season AND p.episode=f.episode ";
fn file(r: &Row) -> rusqlite::Result<MediaFile> {
    let mut f = MediaFile {
        id: r.get(0)?,
        entry_id: r.get(1)?,
        folder_id: r.get(2)?,
        root: r.get(3)?,
        rel: r.get(4)?,
        size: r.get(5)?,
        mtime: r.get(6)?,
        added: r.get(7)?,
        kind: r.get(8)?,
        season: r.get(9)?,
        episode: r.get(10)?,
        episode_end: r.get(11)?,
        title: r.get(12)?,
        year: r.get(13)?,
        source: r.get(14)?,
        ..Default::default()
    };
    history(&mut f, r)?;
    Ok(f)
}
/// What is known about a file beyond its name: its length, how far it was watched, and what the lists say.
fn history(f: &mut MediaFile, r: &Row) -> rusqlite::Result<()> {
    f.duration = r.get(15)?;
    f.info = r.get(16)?;
    f.position = r.get(17)?;
    f.played = r.get(18)?;
    f.watched = r.get(19)?;
    f.last_watched = r.get(20)?;
    f.online = r.get(21)?;
    f.plot = r.get(22)?;
    f.aired = r.get(23)?;
    f.released = r.get(24)?;
    Ok(())
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut c = Connection::open(path)?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")?;
        // History moves from the files to their episodes only once, so the library as it was is kept.
        if crate::library::history::is_old(&c)? {
            seal_keys(&c)?;
            let to = path.with_file_name("backups");
            if let Err(e) = copy(&c, &to, "vitrine-before-1.7") {
                crate::note(&format!("backup before the update: {e:#}"));
            }
        }
        migrate(&mut c)?;
        let r = Connection::open(path)?;
        r.execute_batch("PRAGMA busy_timeout=5000; PRAGMA query_only=ON;")?;
        Ok(Self {
            c: Arc::new(Mutex::new(c)),
            r: Arc::new(Mutex::new(r)),
        })
    }
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.c.lock()
    }
    #[cfg(test)]
    pub fn upgrade(&self) -> Result<()> {
        migrate(&mut self.lock())
    }
    fn look(&self) -> MutexGuard<'_, Connection> {
        self.r.lock()
    }
    /// Replaces everything with another library, perhaps from an older version, and brings it up to date.
    pub fn replace(&self, from: &Connection) -> Result<()> {
        let (mut c, _still) = (self.lock(), self.look());
        rusqlite::backup::Backup::new(from, &mut c)?.run_to_completion(
            500,
            std::time::Duration::ZERO,
            None,
        )?;
        migrate(&mut c)
    }

    // ---- settings
    pub fn get(&self, k: &str) -> String {
        let v = self
            .look()
            .query_row("SELECT v FROM settings WHERE k=?1", [k], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .unwrap_or_else(|| default(k).to_string());
        if secret::is(k) {
            secret::open(&v).unwrap_or_default()
        } else {
            v
        }
    }
    pub fn on(&self, k: &str) -> bool {
        self.get(k) == "1"
    }
    pub fn num(&self, k: &str) -> f64 {
        self.get(k)
            .parse()
            .or_else(|_| default(k).parse())
            .unwrap_or(0.0)
    }
    pub fn put(&self, k: &str, v: &str) -> Result<()> {
        let sealed = if secret::is(k) {
            Some(secret::seal(v)?)
        } else {
            None
        };
        self.lock().execute(
            "INSERT INTO settings VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=?2",
            [k, sealed.as_deref().unwrap_or(v)],
        )?;
        Ok(())
    }

    // ---- tabs and folders
    pub fn tabs(&self) -> Result<Vec<Tab>> {
        let c = self.look();
        let mut s = c.prepare("SELECT id,name,kind,view,sort,desc FROM tabs ORDER BY pos,id")?;
        let v = s
            .query_map([], |r| {
                Ok(Tab {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    view: r.get(3)?,
                    sort: r.get(4)?,
                    desc: r.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(v)
    }
    /// What the shelf of a title holds.
    pub fn kind_of(&self, entry: i64) -> Result<String> {
        Ok(self
            .look()
            .query_row(
                "SELECT t.kind FROM entries e JOIN tabs t ON t.id=e.tab_id WHERE e.id=?1",
                [entry],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }
    pub fn add_tab(&self, name: &str, kind: &str) -> Result<i64> {
        let c = self.lock();
        let (sort, desc) = if kind == "mixed" {
            ("added", 1)
        } else {
            ("title", 0)
        };
        c.execute("INSERT INTO tabs(name,kind,pos,sort,desc) VALUES(?1,?2,(SELECT COALESCE(MAX(pos),0)+1 FROM tabs),?3,?4)", params![name, kind, sort, desc])?;
        Ok(c.last_insert_rowid())
    }
    pub fn save_tab(&self, t: &Tab) -> Result<()> {
        self.lock().execute(
            "UPDATE tabs SET name=?2,kind=?3,view=?4,sort=?5,desc=?6 WHERE id=?1",
            params![t.id, t.name, t.kind, t.view, t.sort, t.desc],
        )?;
        Ok(())
    }
    pub fn move_tab(&self, id: i64, by: i32) -> Result<()> {
        let mut ids: Vec<i64> = self.tabs()?.iter().map(|t| t.id).collect();
        if let Some(i) = ids.iter().position(|x| *x == id) {
            let j = i as i32 + by;
            if j >= 0 && (j as usize) < ids.len() {
                ids.swap(i, j as usize);
            }
        }
        let c = self.lock();
        for (n, i) in ids.iter().enumerate() {
            c.execute("UPDATE tabs SET pos=?2 WHERE id=?1", params![i, n as i64])?;
        }
        Ok(())
    }
    pub fn remove_tab(&self, id: i64) -> Result<()> {
        self.lock().execute("DELETE FROM tabs WHERE id=?1", [id])?;
        Ok(())
    }
    pub fn folders(&self, tab: Option<i64>) -> Result<Vec<Folder>> {
        let c = self.look();
        let mut s = c.prepare("SELECT id,tab_id,path,volume,label,online FROM folders WHERE ?1 IS NULL OR tab_id=?1 ORDER BY id")?;
        let v = s
            .query_map([tab], |r| {
                Ok(Folder {
                    id: r.get(0)?,
                    tab_id: r.get(1)?,
                    path: r.get(2)?,
                    volume: r.get(3)?,
                    label: r.get(4)?,
                    online: r.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(v)
    }
    pub fn add_folder(&self, tab: i64, path: &str, volume: i64, label: &str) -> Result<()> {
        self.lock().execute(
            "INSERT OR IGNORE INTO folders(tab_id,path,volume,label) VALUES(?1,?2,?3,?4)",
            params![tab, path.trim_end_matches('\\'), volume, label],
        )?;
        Ok(())
    }
    pub fn remove_folder(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("DELETE FROM folders WHERE id=?1", [id])?;
        self.prune()
    }
    pub fn set_folder(&self, f: &Folder) -> Result<()> {
        self.lock().execute(
            "UPDATE OR IGNORE folders SET path=?2,volume=?3,label=?4,online=?5 WHERE id=?1",
            params![f.id, f.path, f.volume, f.label, f.online],
        )?;
        Ok(())
    }

    // ---- entries and files
    pub fn entries(&self, tab: Option<i64>) -> Result<Vec<Entry>> {
        let c = self.look();
        let mut s = c.prepare_cached(&format!(
            "{ENTRY_SQL} WHERE ?1 IS NULL OR e.tab_id=?1 GROUP BY e.id"
        ))?;
        let v = s.query_map([tab], entry)?.collect::<Result<_, _>>()?;
        Ok(v)
    }
    pub fn entry(&self, id: i64) -> Result<Option<Entry>> {
        Ok(self
            .look()
            .query_row(
                &format!("{ENTRY_SQL} WHERE e.id=?1 GROUP BY e.id"),
                [id],
                entry,
            )
            .optional()?)
    }
    /// Files in viewing order: seasons, then films by year, specials, extras.
    pub fn files(&self, entry: i64) -> Result<Vec<MediaFile>> {
        let c = self.look();
        let mut s = c.prepare_cached(&format!("{FILE_SQL} WHERE f.entry_id=?1 AND f.missing=0
          ORDER BY CASE WHEN f.kind='extra' THEN 3 WHEN f.season=0 THEN 2 WHEN f.kind='movie' THEN 1 ELSE 0 END, f.season, f.episode, f.year, f.rel, f.size DESC"))?;
        let mut v: Vec<MediaFile> = s.query_map([entry], file)?.collect::<Result<_, _>>()?;
        // By file first, so a rename changes nothing; then by name, so a better copy takes the old one's place.
        let mut s =
            c.prepare_cached("SELECT item,file,season,episode,rank FROM places WHERE entry_id=?1")?;
        let places: Vec<(String, Option<i64>, Place)> = s
            .query_map([entry], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    Place {
                        season: r.get(2)?,
                        episode: r.get(3)?,
                        rank: r.get(4)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        for f in v
            .iter_mut()
            .filter(|f| !places.is_empty() && crate::library::order::loose(f))
        {
            let item = crate::library::order::item(f);
            f.place = places
                .iter()
                .find(|p| p.1 == Some(f.id))
                .or_else(|| places.iter().find(|p| p.0 == item))
                .map(|p| p.2);
        }
        Ok(v)
    }
    /// Puts a film or special somewhere in its show, or lets it find its own place again.
    pub fn place(&self, f: &MediaFile, to: Option<Place>) -> Result<()> {
        let mut c = self.lock();
        let t = c.transaction()?;
        let item = crate::library::order::item(f);
        t.execute(
            "DELETE FROM places WHERE entry_id=?1 AND (item=?2 OR file=?3)",
            params![f.entry_id, item, f.id],
        )?;
        if let Some(p) = to {
            t.execute("INSERT INTO places(entry_id,item,file,season,episode,rank) VALUES(?1,?2,?3,?4,?5,?6)", params![f.entry_id, item, f.id, p.season, p.episode, p.rank])?;
        }
        t.commit()?;
        Ok(())
    }
    pub fn file(&self, id: i64) -> Result<Option<MediaFile>> {
        Ok(self
            .look()
            .query_row(&format!("{FILE_SQL} WHERE f.id=?1"), [id], file)
            .optional()?)
    }
    /// Every episode the lists know of, and those that were watched and then deleted.
    pub fn listing(&self, entry: i64) -> Result<crate::library::up_next::Known> {
        let c = self.look();
        let mut s = c.prepare_cached(
            "SELECT season,episode,aired FROM episodes WHERE entry_id=?1 ORDER BY season,episode",
        )?;
        let v = s
            .query_map([entry], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let over = crate::library::history::watched(&c, entry)?
            .into_iter()
            .map(|(s, e)| (s, e, e))
            .collect();
        Ok(crate::library::up_next::Known { rows: v, over })
    }
    pub fn progress(&self, p: &crate::player::track::Progress) -> Result<()> {
        // `watched` is only ever added here; un-marking is an explicit user action.
        let mut c = self.lock();
        let t = c.transaction()?;
        t.execute("UPDATE files SET position=?2,played=?3,watched=MAX(watched,?4),last_watched=?5 WHERE id=?1", params![p.file, p.position, p.played, p.watched, now()])?;
        crate::library::history::keep(&t, p.file)?;
        t.commit()?;
        Ok(())
    }
    pub fn mark(&self, ids: &[i64], watched: bool) -> Result<()> {
        let mut c = self.lock();
        let t = c.transaction()?;
        for i in ids {
            t.execute("UPDATE files SET watched=?2,position=0,played=0,last_watched=CASE WHEN ?2 THEN ?3 ELSE last_watched END WHERE id=?1", params![i, watched, now()])?;
            crate::library::history::keep(&t, *i)?;
        }
        t.commit()?;
        Ok(())
    }
    /// Entries with no files left at all, not even remembered missing ones.
    pub fn prune(&self) -> Result<()> {
        self.lock().execute(
            "DELETE FROM entries WHERE id NOT IN (SELECT entry_id FROM files)",
            [],
        )?;
        Ok(())
    }

    // ---- activity log
    pub fn log(
        &self,
        kind: &str,
        summary: &str,
        detail: &str,
        size: i64,
        undo: &str,
    ) -> Result<i64> {
        let c = self.lock();
        c.execute(
            "INSERT INTO log(ts,kind,summary,detail,size,undo) VALUES(?1,?2,?3,?4,?5,?6)",
            params![now(), kind, summary, detail, size, undo],
        )?;
        Ok(c.last_insert_rowid())
    }
    pub fn logs(&self, limit: i64) -> Result<Vec<LogRow>> {
        let c = self.lock();
        let mut s = c.prepare(
            "SELECT id,ts,kind,summary,detail,size,undo,undone FROM log ORDER BY id DESC LIMIT ?1",
        )?;
        let v = s
            .query_map([limit], |r| {
                Ok(LogRow {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    kind: r.get(2)?,
                    summary: r.get(3)?,
                    detail: r.get(4)?,
                    size: r.get(5)?,
                    undo: r.get(6)?,
                    undone: r.get(7)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(v)
    }
    pub fn set_undone(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("UPDATE log SET undone=1 WHERE id=?1", [id])?;
        Ok(())
    }

    /// Consistent copy even while the app is writing. Keeps the newest `keep`.
    pub fn backup(&self, dir: &Path, keep: usize) -> Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let to = copy(
            &self.lock(),
            dir,
            &format!(
                "vitrine-{}",
                jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S")
            ),
        )?;
        let mut all: Vec<_> = std::fs::read_dir(dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name().is_some_and(|n| {
                    n.to_string_lossy().starts_with("vitrine-2")
                        && n.to_string_lossy().ends_with(".db")
                })
            })
            .collect();
        all.sort();
        for p in all.iter().take(all.len().saturating_sub(keep)) {
            let _ = std::fs::remove_file(p);
        }
        Ok(to)
    }
}

fn copy(c: &Connection, dir: &Path, name: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let to = dir.join(format!("{name}.db"));
    let mut dst = Connection::open(&to)?;
    rusqlite::backup::Backup::new(c, &mut dst)?.run_to_completion(
        200,
        std::time::Duration::ZERO,
        None,
    )?;
    Ok(to)
}

/// The backups in which a key can still be read. They come from versions that didn't encrypt them.
pub fn open_backups(dir: &Path) -> Vec<PathBuf> {
    let holds = |p: &Path| -> Result<bool> {
        // Read as it lies there: nothing is written beside it.
        let name = p
            .to_string_lossy()
            .replace('\\', "/")
            .replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23");
        let c = Connection::open_with_flags(
            format!("file:///{}?immutable=1", name.trim_start_matches('/')),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )?;
        let all: Vec<(String, String)> = c
            .prepare("SELECT k,v FROM settings WHERE v!=''")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(all.iter().any(|(k, v)| secret::is(k) && !secret::sealed(v)))
    };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "db") && holds(p).unwrap_or(false))
        .collect();
    v.sort();
    v
}

/// Every setting's default lives here.
pub fn default(k: &str) -> &'static str {
    match k {
        "threshold" => "90",
        "autoplay" => "1",
        "skip_specials" => "1",
        "hide_spoilers" => "1",
        "scan_on_start" => "1",
        "sources" => "arr,tmdb,anilist,tvmaze",
        "glow" | "motion" | "lines" | "stings" => "1",
        "fullscreen" => "1",
        "upnext" => "10",
        "arr_delete" => "0",
        "sonarr_url" => "http://localhost:8989",
        "radarr_url" => "http://localhost:7878",
        "covers" => "176",
        "volume" => "100",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The tables as version 1.0.5 made them, with a little invented history.
    const OLD: &str = include_str!("../../tests/library-1.0.5.sql");
    #[test]
    fn finds_backups_with_readable_keys() {
        let d = std::env::temp_dir().join(format!("vitrine-open 1%23-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let b = d.join("backups");
        let db = Db::open(&d.join("v.db")).unwrap();
        assert!(open_backups(&b).is_empty());
        db.put("tmdb_key", "a key").unwrap();
        db.backup(&b, 10).unwrap();
        assert!(open_backups(&b).is_empty());
        db.lock()
            .execute("UPDATE settings SET v='a key' WHERE k='tmdb_key'", [])
            .unwrap();
        copy(&db.lock(), &b, "from before").unwrap();
        std::fs::write(b.join("broken.db"), "no library").unwrap();
        assert_eq!(open_backups(&b), [b.join("from before.db")]);
        std::fs::remove_file(b.join("from before.db")).unwrap();
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn a_restored_backup_is_seen_at_once() {
        let d = std::env::temp_dir().join(format!("vitrine-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = Db::open(&d.join("v.db")).unwrap();
        db.add_tab("Before", "movies").unwrap();
        let copy = db.backup(&d.join("b"), 10).unwrap();
        db.add_tab("After", "shows").unwrap();
        assert_eq!(db.tabs().unwrap().len(), 2);
        db.replace(&Connection::open(&copy).unwrap()).unwrap();
        assert_eq!(
            db.tabs()
                .unwrap()
                .iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>(),
            ["Before"]
        );
        // Reading goes on while something is being written.
        {
            let c = db.lock();
            c.execute_batch("BEGIN IMMEDIATE; UPDATE tabs SET name='Halfway'")
                .unwrap();
            assert_eq!(db.tabs().unwrap()[0].name, "Before");
            c.execute_batch("COMMIT").unwrap();
        }
        assert_eq!(db.tabs().unwrap()[0].name, "Halfway");
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn opens_a_1_0_5_library() {
        let d = std::env::temp_dir().join(format!("vitrine-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Connection::open(d.join("v.db"))
            .unwrap()
            .execute_batch(OLD)
            .unwrap();
        for _ in 0..2 {
            let db = Db::open(&d.join("v.db")).unwrap();
            let e = db.entries(None).unwrap();
            assert_eq!(
                (e.len(), e[0].title.as_str(), e[0].watched, e[0].count),
                (1, "The Winter Line", 2, 5)
            );
            let f = db.files(e[0].id).unwrap();
            assert_eq!(
                (f[0].title.as_str(), f[0].aired.as_str(), f[2].position),
                ("Frost", "2019-01-04", 321.5)
            );
            assert_eq!(
                (
                    db.get("sonarr_key"),
                    db.logs(9).unwrap().len(),
                    db.tabs().unwrap().len(),
                    db.folders(None).unwrap().len()
                ),
                ("old-key".into(), 1, 1, 1)
            );
            let kept: String = db
                .lock()
                .query_row("SELECT v FROM settings WHERE k='sonarr_key'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert!(secret::sealed(&kept), "{kept}");
        }
        let files: Vec<_> = [d.clone(), d.join("backups")]
            .iter()
            .flat_map(|d| std::fs::read_dir(d).unwrap().flatten())
            .filter(|f| f.path().is_file())
            .collect();
        assert!(files.len() > 1);
        for f in files {
            assert!(
                !std::fs::read(f.path())
                    .unwrap()
                    .windows(7)
                    .any(|w| w == b"old-key"),
                "{:?} still has the key",
                f.path()
            );
        }
        let _ = std::fs::remove_dir_all(d);
    }
}
