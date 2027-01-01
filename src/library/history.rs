//! What has been watched, kept by title and episode instead of by file. Files come and go: a better copy, a folder that is added again or a shelf that is made anew finds its history here.
use crate::library::db::now;
use crate::library::parse::key;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row, params};

/// The part of a file's row that says what it is and how far it was watched.
struct Copy {
    id: i64,
    entry: i64,
    rel: String,
    kind: String,
    season: Option<i32>,
    episode: Option<i32>,
    end: Option<i32>,
    title: String,
    year: Option<i32>,
    watched: bool,
    position: f64,
    played: f64,
    last: i64,
}
const COPY: &str = "SELECT id,entry_id,rel,kind,season,episode,episode_end,title,year,watched,position,played,last_watched FROM files";
fn copy(r: &Row) -> rusqlite::Result<Copy> {
    Ok(Copy {
        id: r.get(0)?,
        entry: r.get(1)?,
        rel: r.get(2)?,
        kind: r.get(3)?,
        season: r.get(4)?,
        episode: r.get(5)?,
        end: r.get(6)?,
        title: r.get(7)?,
        year: r.get(8)?,
        watched: r.get(9)?,
        position: r.get(10)?,
        played: r.get(11)?,
        last: r.get(12)?,
    })
}
fn load(c: &Connection, id: i64) -> Result<Option<Copy>> {
    Ok(c.prepare_cached(&format!("{COPY} WHERE id=?1"))?
        .query_row([id], copy)
        .optional()?)
}

/// One episode or film: its name, and its season and number if it has them.
type Item = (String, Option<(i32, i32)>);
impl Copy {
    /// What the file holds. A double episode is two.
    fn items(&self) -> Vec<Item> {
        match (self.kind.as_str(), self.season, self.episode) {
            ("episode", s, Some(e)) => {
                let s = s.unwrap_or(1);
                (e..=self.end.unwrap_or(e).clamp(e, e + 50))
                    .map(|e| (format!("s{s}e{e}"), Some((s, e))))
                    .collect()
            }
            ("movie", ..) if !key(&self.title).is_empty() => vec![(
                format!("film {} {}", key(&self.title), self.year.unwrap_or(0)),
                None,
            )],
            _ => vec![(
                format!("file {}", self.rel.replace('/', "\\").to_lowercase()),
                None,
            )],
        }
    }
    /// The place in a file only fits another one that holds the same.
    fn span(&self) -> String {
        let v = self.items();
        match &v[..] {
            [a, .., b] => format!("{} to {}", a.0, b.0),
            _ => v[0].0.clone(),
        }
    }
    fn begun(&self) -> bool {
        self.watched || self.position > 0.0
    }
}

/// Every name a title is remembered by: the one its files give it, and its number at the service that knows it.
fn titles(c: &Connection, entry: i64) -> Result<Vec<String>> {
    let (key, kind, matched, by, id, shelf): (String, String, String, String, String, String) = c.prepare_cached("SELECT e.key,e.kind,e.match,e.provider,e.provider_id,t.kind FROM entries e JOIN tabs t ON t.id=e.tab_id WHERE e.id=?1")?
        .query_row([entry], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
    // Home videos have no title of their own, so they never share one with a film.
    if shelf == "plain" {
        return Ok(vec![format!("files {key}")]);
    }
    let mut v = vec![format!("title {key}")];
    if matched != "review" && !id.is_empty() {
        v.push(format!("{by} {kind} {id}"));
    }
    Ok(v)
}

fn write(c: &Connection, f: &Copy, at: i64) -> Result<()> {
    let span = f.span();
    for t in titles(c, f.entry)? {
        for (item, n) in f.items() {
            c.prepare_cached("INSERT INTO history(title,item,season,episode,span,watched,position,played,last_watched,at,file) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
            ON CONFLICT(title,item) DO UPDATE SET span=?5,watched=?6,position=?7,played=?8,last_watched=?9,at=?10,file=?11")?
            .execute(params![t, item, n.map(|n| n.0), n.map(|n| n.1), span, f.watched, f.position, f.played, f.last, at, f.id])?;
        }
    }
    Ok(())
}
/// Notes how far this file was watched, and tells the other copies of the same episode or film.
pub fn keep(c: &Connection, id: i64) -> Result<()> {
    let Some(f) = load(c, id)? else { return Ok(()) };
    write(c, &f, now())?;
    let span = f.span();
    if span.starts_with("file ") {
        return Ok(());
    }
    let twins: Vec<Copy> = {
        let mut s = c.prepare_cached(&format!(
            "{COPY} WHERE entry_id=?1 AND id!=?2 AND kind=?3 AND season IS ?4 AND episode IS ?5"
        ))?;
        let v = s
            .query_map(params![f.entry, id, f.kind, f.season, f.episode], copy)?
            .collect::<Result<_, _>>()?;
        v
    };
    for t in twins.iter().filter(|t| t.span() == span) {
        c.prepare_cached(
            "UPDATE files SET watched=?2,position=?3,played=?4,last_watched=?5 WHERE id=?1",
        )?
        .execute(params![t.id, f.watched, f.position, f.played, f.last])?;
    }
    Ok(())
}
/// Gives a file what is remembered about its episode or film, if there is anything.
pub fn take(c: &Connection, id: i64) -> Result<()> {
    let Some(f) = load(c, id)? else { return Ok(()) };
    let (names, span) = (titles(c, f.entry)?, f.span());
    // A double episode counts as watched when both halves were.
    let (mut watched, mut place, mut last, mut any) = (true, (0.0, 0.0), 0, false);
    for (item, _) in f.items() {
        let mut found: Option<(i64, bool, String, f64, f64, i64)> = None;
        for t in &names {
            let r = c.prepare_cached("SELECT at,watched,span,position,played,last_watched FROM history WHERE title=?1 AND item=?2")?.query_row([t, &item], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).optional()?;
            if let Some(r) = r {
                if found.as_ref().is_none_or(|f| r.0 > f.0) {
                    found = Some(r);
                }
            }
        }
        match found {
            None => watched = false,
            Some(r) => {
                any = true;
                watched &= r.1;
                last = last.max(r.5);
                if r.2 == span {
                    place = (r.3, r.4);
                }
            }
        }
    }
    if any {
        c.prepare_cached(
            "UPDATE files SET watched=?2,position=?3,played=?4,last_watched=?5 WHERE id=?1",
        )?
        .execute(params![id, watched, place.0, place.1, last])?;
    }
    Ok(())
}
/// The file turned out to be another episode or title. What was watched goes with it, and a file nobody has started takes what is known.
pub fn moved(c: &Connection, id: i64) -> Result<()> {
    c.prepare_cached("DELETE FROM history WHERE file=?1")?
        .execute([id])?;
    if load(c, id)?.is_some_and(|f| f.begun()) {
        keep(c, id)
    } else {
        take(c, id)
    }
}

/// Every episode of a title that has been watched, whether or not there is a file for it now.
pub fn watched(c: &Connection, entry: i64) -> Result<Vec<(i32, i32)>> {
    let mut out = vec![];
    if c.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM entries WHERE id=?1)",
        [entry],
        |r| r.get(0),
    )? {
        return Ok(out);
    }
    for t in titles(c, entry)? {
        let mut s = c.prepare_cached("SELECT season,episode FROM history WHERE title=?1 AND watched=1 AND season IS NOT NULL")?;
        out.extend(
            s.query_map([t], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?,
        );
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

const FILLED: &str = "history_kept";
/// True for a library from before history was kept this way.
pub fn is_old(c: &Connection) -> Result<bool> {
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='files')",
        [],
        |r| r.get(0),
    )? {
        return Ok(false);
    }
    Ok(c.query_row(&format!("SELECT EXISTS(SELECT 1 FROM files) AND NOT EXISTS(SELECT 1 FROM settings WHERE k='{FILLED}')"), [], |r| r.get(0))?)
}
/// Once: collects the history of an older library from its files, also from those that are gone.
pub fn fill(c: &mut Connection) -> Result<()> {
    if c.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM settings WHERE k='{FILLED}')"),
        [],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    let t = c.transaction()?;
    let all: Vec<Copy> = {
        let mut s = t.prepare(&format!(
            "{COPY} WHERE watched=1 OR position>0 OR last_watched>0 ORDER BY last_watched,id"
        ))?;
        let v = s.query_map([], copy)?.collect::<Result<_, _>>()?;
        v
    };
    for mut f in all {
        // A better copy that was only started doesn't take back that the episode was watched. One that was unmarked does.
        if !f.watched && f.position > 0.0 {
            let mut old = true;
            for (item, _) in f.items() {
                let mut one = false;
                for n in titles(&t, f.entry)? {
                    one |= t
                        .query_row(
                            "SELECT watched FROM history WHERE title=?1 AND item=?2",
                            [&n, &item],
                            |r| r.get(0),
                        )
                        .optional()?
                        .unwrap_or(false);
                }
                old &= one;
            }
            f.watched = old;
        }
        write(&t, &f, f.last)?;
    }
    // Copies that lost their marks when they replaced another file get them back.
    let bare: Vec<i64> = {
        let mut s = t.prepare(
            "SELECT id FROM files WHERE missing=0 AND watched=0 AND (position>0 OR last_watched=0)",
        )?;
        let v = s.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        v
    };
    for id in bare {
        take(&t, id)?;
    }
    t.execute(
        &format!("INSERT OR REPLACE INTO settings VALUES('{FILLED}','1')"),
        [],
    )?;
    t.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::library::db::Db;
    use crate::library::scan::scan;
    use std::path::{Path, PathBuf};
    fn setup(n: &str) -> (Db, PathBuf, i64) {
        let d = std::env::temp_dir().join(format!("vitrine-history-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "mixed").unwrap();
        db.add_folder(t, d.join("lib").to_str().unwrap(), 0, "")
            .unwrap();
        (db, d, t)
    }
    fn put(d: &Path, rel: &str, body: &str) {
        let p = d.join("lib").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    fn marks(db: &Db) -> Vec<(String, bool, f64)> {
        let mut v: Vec<_> = db
            .entries(None)
            .unwrap()
            .iter()
            .flat_map(|e| db.files(e.id).unwrap())
            .map(|f| {
                (
                    f.rel.rsplit('\\').next().unwrap().to_string(),
                    f.watched,
                    f.position,
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }
    fn id(db: &Db, name: &str) -> i64 {
        db.lock()
            .query_row(
                "SELECT id FROM files WHERE rel LIKE '%' || ?1 AND missing=0",
                [name],
                |r| r.get(0),
            )
            .unwrap()
    }
    fn at(db: &Db, name: &str, position: f64) {
        db.progress(&crate::player::track::Progress {
            file: id(db, name),
            position,
            played: position,
            watched: false,
        })
        .unwrap();
    }

    #[test]
    fn a_better_copy_takes_over() {
        let (db, d, _) = setup("copy");
        for (n, b) in [
            ("Show S01E01 720p.mkv", "a"),
            ("Show S01E02 720p.mkv", "bb"),
            ("Kitefall (2020) 720p.mkv", "ccc"),
        ] {
            put(&d, n, b);
        }
        scan(&db, None, |_| {}).unwrap();
        db.mark(
            &[
                id(&db, "S01E01 720p.mkv"),
                id(&db, "Kitefall (2020) 720p.mkv"),
            ],
            true,
        )
        .unwrap();
        at(&db, "S01E02 720p.mkv", 300.0);
        for n in ["Show S01E01", "Show S01E02", "Kitefall (2020)"] {
            std::fs::remove_file(d.join("lib").join(format!("{n} 720p.mkv"))).unwrap();
            put(&d, &format!("{n} 1080p.mkv"), "a much better copy");
        }
        scan(&db, None, |_| {}).unwrap();
        assert_eq!(
            marks(&db),
            [
                ("Kitefall (2020) 1080p.mkv".into(), true, 0.0),
                ("Show S01E01 1080p.mkv".into(), true, 0.0),
                ("Show S01E02 1080p.mkv".into(), false, 300.0)
            ]
        );
        // Taken back by hand, it stays that way for the next copy too.
        db.mark(&[id(&db, "S01E01 1080p.mkv")], false).unwrap();
        std::fs::remove_file(d.join(r"lib\Show S01E01 1080p.mkv")).unwrap();
        put(&d, "Show S01E01 2160p.mkv", "the best");
        scan(&db, None, |_| {}).unwrap();
        assert!(
            !db.file(id(&db, "S01E01 2160p.mkv"))
                .unwrap()
                .unwrap()
                .watched
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn a_shelf_made_again_knows_what_was_watched() {
        let (db, d, t) = setup("again");
        let lib = d.join("lib");
        put(&d, "Show S01E01.mkv", "a");
        put(&d, "Show S01E03.mkv", "ccc");
        scan(&db, None, |_| {}).unwrap();
        db.mark(&[id(&db, "S01E01.mkv")], true).unwrap();
        db.remove_folder(db.folders(None).unwrap()[0].id).unwrap();
        assert!(db.entries(None).unwrap().is_empty());
        db.add_folder(t, lib.to_str().unwrap(), 0, "").unwrap();
        scan(&db, None, |_| {}).unwrap();
        assert!(marks(&db)[0].1 && !marks(&db)[1].1);
        db.remove_tab(t).unwrap();
        db.prune().unwrap();
        let t = db.add_tab("Shows", "shows").unwrap();
        db.add_folder(t, lib.to_str().unwrap(), 0, "").unwrap();
        scan(&db, None, |_| {}).unwrap();
        assert!(marks(&db)[0].1);
        // An episode that was watched and deleted isn't missed, also on the new shelf.
        std::fs::remove_file(lib.join("Show S01E01.mkv")).unwrap();
        scan(&db, None, |_| {}).unwrap();
        assert_eq!(
            db.listing(db.entries(None).unwrap()[0].id).unwrap().over,
            [(1, 1, 1)]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn copies_share_it_but_home_videos_do_not() {
        let (db, d, _) = setup("twins");
        put(&d, "Show S01E01 720p.mkv", "a");
        put(&d, "Show S01E01 1080p.mkv", "bb");
        put(&d, "Show S01E02.mkv", "ccc");
        put(&d, "Show S01E03-E04.mkv", "dddd");
        scan(&db, None, |_| {}).unwrap();
        at(&db, "S01E01 720p.mkv", 60.0);
        assert_eq!(
            marks(&db).iter().map(|m| m.2).collect::<Vec<_>>(),
            [60.0, 60.0, 0.0, 0.0]
        );
        db.mark(
            &[id(&db, "S01E01 1080p.mkv"), id(&db, "S01E03-E04.mkv")],
            true,
        )
        .unwrap();
        assert_eq!(
            marks(&db).iter().map(|m| m.1).collect::<Vec<_>>(),
            [true, true, false, true]
        );
        // Both halves of a double episode were watched, so each one was.
        std::fs::remove_file(d.join(r"lib\Show S01E03-E04.mkv")).unwrap();
        put(&d, "Show S01E04.mkv", "eeeee");
        scan(&db, None, |_| {}).unwrap();
        assert!(db.file(id(&db, "S01E04.mkv")).unwrap().unwrap().watched);
        let p = db.add_tab("Home", "plain").unwrap();
        let (a, b) = (d.join("one"), d.join("two"));
        for (x, s) in [(&a, "1"), (&b, "22")] {
            std::fs::create_dir_all(x.join("Holiday")).unwrap();
            std::fs::write(x.join("Holiday").join(format!("Clip {s}.mp4")), s).unwrap();
            db.add_folder(p, x.to_str().unwrap(), 0, "").unwrap();
        }
        scan(&db, None, |_| {}).unwrap();
        db.mark(&[id(&db, "Clip 1.mp4")], true).unwrap();
        assert!(!db.file(id(&db, "Clip 22.mp4")).unwrap().unwrap().watched);
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    /// A file that is given another number takes its mark along, and leaves none behind.
    #[test]
    fn a_new_name_moves_it() {
        let (db, d, _) = setup("name");
        put(&d, "Show S01E01.mkv", "a");
        scan(&db, None, |_| {}).unwrap();
        db.mark(&[id(&db, "S01E01.mkv")], true).unwrap();
        std::fs::rename(
            d.join(r"lib\Show S01E01.mkv"),
            d.join(r"lib\Show S01E02.mkv"),
        )
        .unwrap();
        scan(&db, None, |_| {}).unwrap();
        put(&d, "Show S01E01.mkv", "the real one");
        scan(&db, None, |_| {}).unwrap();
        assert_eq!(
            marks(&db),
            [
                ("Show S01E01.mkv".into(), false, 0.0),
                ("Show S01E02.mkv".into(), true, 0.0)
            ]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    /// A library from before: marks that were lost to a better copy come back, and nothing else changes.
    #[test]
    fn an_older_library_is_brought_along() {
        let (db, d, _) = setup("older");
        for (n, b) in [
            ("Show S01E01 720p.mkv", "a"),
            ("Show S01E02.mkv", "bb"),
            ("Show S01E03.mkv", "ccc"),
            ("Show S01E04.mkv", "dddd"),
        ] {
            put(&d, n, b);
        }
        scan(&db, None, |_| {}).unwrap();
        db.mark(&[id(&db, "S01E01 720p.mkv"), id(&db, "S01E02.mkv")], true)
            .unwrap();
        at(&db, "S01E03.mkv", 90.0);
        std::fs::remove_file(d.join(r"lib\Show S01E01 720p.mkv")).unwrap();
        put(&d, "Show S01E01 1080p.mkv", "better");
        scan(&db, None, |_| {}).unwrap();
        db.lock().execute_batch("UPDATE files SET watched=0,position=0,played=0,last_watched=0 WHERE rel LIKE '%1080p%'; DROP TABLE history; DELETE FROM settings WHERE k='history_kept'").unwrap();
        db.upgrade().unwrap();
        let was = marks(&db);
        assert_eq!(
            was,
            [
                ("Show S01E01 1080p.mkv".into(), true, 0.0),
                ("Show S01E02.mkv".into(), true, 0.0),
                ("Show S01E03.mkv".into(), false, 90.0),
                ("Show S01E04.mkv".into(), false, 0.0)
            ]
        );
        db.upgrade().unwrap();
        assert_eq!(marks(&db), was);
        drop(db);
        // Opening a library like that makes a backup of it first.
        let c = rusqlite::Connection::open(d.join("v.db")).unwrap();
        c.execute_batch("DROP TABLE history; DELETE FROM settings WHERE k='history_kept'")
            .unwrap();
        drop(c);
        for _ in 0..2 {
            let db = Db::open(&d.join("v.db")).unwrap();
            assert_eq!(marks(&db), was);
        }
        assert_eq!(std::fs::read_dir(d.join("backups")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }
}
