//! One week of the library: what is shown when, what has arrived, and the spaces for what isn't there.
use crate::library::db::Db;
use anyhow::Result;
use jiff::{Timestamp, ToSpan, ZonedDateTime, civil::Date, tz::TimeZone};
use rusqlite::params;
use std::collections::HashMap;

/// Titles that came in on one day beyond this many are only counted.
const MOST: usize = 12;

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /** Not shown yet. */
    Due,
    /** Shown, but there is no file. */
    Late,
    /** Watched and deleted since. */
    Gone,
    Here {
        file: i64,
        watched: bool,
        online: bool,
        added: i64,
    },
}
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub code: String,
    pub title: String,
    pub state: State,
}
/// One title on one day.
#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub entry: i64,
    pub day: usize,
    /** When it's shown, if the hour is known. */
    pub at: Option<i64>,
    /** Here because of when its files came in, not because it's shown that day. */
    pub came: bool,
    pub parts: Vec<Part>,
}
#[derive(Debug, Default)]
pub struct Week {
    pub spaces: Vec<Space>,
    /** How many more titles came in on each day than are listed. */
    pub more: [usize; 7],
}

/// The Monday of the week a day is in.
pub fn monday(d: Date) -> Date {
    d - i64::from(d.weekday().to_monday_zero_offset()).days()
}
pub fn local(t: i64) -> ZonedDateTime {
    Timestamp::from_second(t)
        .unwrap_or_default()
        .to_zoned_datetime(TimeZone::system())
}
fn start(d: Date) -> i64 {
    d.to_zoned_datetime(TimeZone::system())
        .map_or(0, |t| t.timestamp().as_second())
}
/// How many days later the second one is.
fn apart(from: Date, to: Date) -> i64 {
    to.duration_since(from).as_hours() / 24
}

struct Row {
    entry: i64,
    season: i32,
    episode: i32,
    title: String,
    day: Date,
    at: Option<i64>,
}
#[derive(Clone)]
struct File {
    id: i64,
    kind: String,
    season: Option<i32>,
    first: i32,
    last: i32,
    title: String,
    watched: bool,
    online: bool,
    missing: bool,
    added: i64,
}
impl File {
    fn has(&self, s: i32, e: i32) -> bool {
        self.season == Some(s) && (self.first..=self.last).contains(&e)
    }
    fn state(&self) -> State {
        State::Here {
            file: self.id,
            watched: self.watched,
            online: self.online,
            added: self.added,
        }
    }
    fn code(&self) -> String {
        match self.season {
            Some(0) => format!("Special {}", self.first),
            Some(s) if self.last > self.first => {
                format!("S{s} E{}\u{2013}{}", self.first, self.last)
            }
            Some(s) if self.first > 0 => format!("S{s} E{}", self.first),
            _ => if self.kind == "movie" {
                "Movie"
            } else {
                "Video"
            }
            .into(),
        }
    }
}

/// Episodes around these days. An hour far from the listed day is left over from an older list, so it doesn't count.
fn rows(db: &Db, from: Date, to: Date) -> Result<Vec<Row>> {
    let c = db.lock();
    let mut s = c.prepare_cached("SELECT p.entry_id,p.season,p.episode,p.title,p.aired,a.at FROM episodes p JOIN entries e ON e.id=p.entry_id JOIN tabs t ON t.id=e.tab_id LEFT JOIN airs a ON a.entry_id=p.entry_id AND a.season=p.season AND a.episode=p.episode
        WHERE t.kind!='plain' AND e.kind!='movie' AND p.aired BETWEEN ?1 AND ?2 ORDER BY p.season,p.episode")?;
    let all = s
        .query_map(
            [(from - 2.days()).to_string(), (to + 2.days()).to_string()],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(all
        .into_iter()
        .filter_map(|(entry, season, episode, title, aired, at)| {
            let listed: Date = aired.get(..10)?.parse().ok()?;
            let at = at.filter(|t| apart(listed, local(*t).date()).abs() <= 1);
            let day = at.map_or(listed, |t| local(t).date());
            (day >= from && day <= to).then_some(Row {
                entry,
                season,
                episode,
                title,
                day,
                at,
            })
        })
        .collect())
}
/// Every file of the titles in `rows`, and of any title that got one in these days. Those that are gone are remembered too.
fn files(db: &Db, rows: &[Row], from: i64, to: i64) -> Result<HashMap<i64, Vec<File>>> {
    let c = db.lock();
    let mut out: HashMap<i64, Vec<File>> = HashMap::new();
    let mut s = c.prepare_cached("SELECT DISTINCT entry_id FROM files WHERE missing=0 AND added>=?1 AND added<?2 AND kind!='extra'")?;
    let mut ids: Vec<i64> = s
        .query_map(params![from, to], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    ids.extend(rows.iter().map(|r| r.entry));
    ids.sort_unstable();
    ids.dedup();
    let mut s = c.prepare_cached("SELECT f.id,f.kind,f.season,f.episode,f.episode_end,COALESCE(NULLIF(p.title,''),f.title),f.watched,d.online,f.missing,f.added FROM files f JOIN folders d ON d.id=f.folder_id
        LEFT JOIN episodes p ON p.entry_id=f.entry_id AND p.season=f.season AND p.episode=f.episode WHERE f.entry_id=?1 AND f.kind!='extra' ORDER BY f.missing,d.online DESC,f.season,f.episode,f.id")?;
    for id in ids {
        let v = s
            .query_map([id], |r| {
                let first: i32 = r.get::<_, Option<i32>>(3)?.unwrap_or(0);
                Ok(File {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    season: r.get(2)?,
                    first,
                    last: r.get::<_, Option<i32>>(4)?.unwrap_or(first),
                    title: r.get(5)?,
                    watched: r.get(6)?,
                    online: r.get(7)?,
                    missing: r.get(8)?,
                    added: r.get(9)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        out.insert(id, v);
    }
    Ok(out)
}
/// The latest season there have ever been files of, and whether the files count episodes the way the list does.
fn following(db: &Db, entry: i64, files: &[File]) -> Result<Option<i32>> {
    let Some(last) = files
        .iter()
        .filter_map(|f| f.season)
        .filter(|s| *s > 0)
        .max()
    else {
        return Ok(None);
    };
    let listed: Option<i32> = db.lock().query_row(
        "SELECT MAX(episode) FROM episodes WHERE entry_id=?1 AND season=?2",
        [entry, i64::from(last)],
        |r| r.get(0),
    )?;
    Ok(files
        .iter()
        .filter(|f| f.season == Some(last))
        .all(|f| listed.is_none_or(|n| f.last <= n))
        .then_some(last))
}

/// The seven days from `first` on. A space is kept free only for the season that is being followed and the one after it.
pub fn week(db: &Db, first: Date, now: i64) -> Result<Week> {
    let end = first + 7.days();
    let (from, to) = (start(first), start(end));
    let rows = rows(db, first, end - 1.days())?;
    let files = files(db, &rows, from, to)?;
    let mut out = Week::default();
    let mut used: Vec<i64> = vec![];
    let mut follows: HashMap<i64, Option<i32>> = HashMap::new();
    let today = local(now).date();
    for r in &rows {
        let mine = files.get(&r.entry).map_or(&[][..], Vec::as_slice);
        let file = mine
            .iter()
            .find(|f| f.has(r.season, r.episode) && (!f.missing || f.watched));
        let state = if let Some(f) = file {
            if used.contains(&f.id) {
                continue;
            }
            used.push(f.id);
            if f.missing { State::Gone } else { f.state() }
        } else {
            let last = match follows.get(&r.entry) {
                Some(l) => *l,
                None => {
                    let l = following(db, r.entry, mine)?;
                    follows.insert(r.entry, l);
                    l
                }
            };
            if r.season == 0 || last.is_none_or(|l| r.season < l || r.season > l + 1) {
                continue;
            }
            if r.at.map_or(r.day >= today, |t| t > now) {
                State::Due
            } else {
                State::Late
            }
        };
        let part = Part {
            code: file.map_or_else(|| format!("S{} E{}", r.season, r.episode), File::code),
            title: r.title.clone(),
            state,
        };
        let day = apart(first, r.day) as usize;
        match out
            .spaces
            .iter_mut()
            .find(|s| s.entry == r.entry && s.day == day)
        {
            Some(s) => {
                s.at = s.at.into_iter().chain(r.at).min();
                s.parts.push(part);
            }
            None => out.spaces.push(Space {
                entry: r.entry,
                day,
                at: r.at,
                came: false,
                parts: vec![part],
            }),
        }
    }
    for s in arrivals(&files, first, (from, to), &used) {
        if out
            .spaces
            .iter()
            .filter(|o| o.came && o.day == s.day)
            .count()
            < MOST
        {
            out.spaces.push(s);
        } else {
            out.more[s.day] += 1;
        }
    }
    out.spaces
        .sort_by_key(|s| (s.day, s.came, s.at.unwrap_or(i64::MAX), s.entry));
    Ok(out)
}
/// Everything else that came in, newest first: older episodes, films, and files the list has no place for.
fn arrivals(
    files: &HashMap<i64, Vec<File>>,
    first: Date,
    (from, to): (i64, i64),
    used: &[i64],
) -> Vec<Space> {
    let mut came: Vec<Space> = vec![];
    let mut ids: Vec<&i64> = files.keys().collect();
    ids.sort_unstable();
    for id in ids {
        for f in files[id]
            .iter()
            .filter(|f| !f.missing && f.added >= from && f.added < to && !used.contains(&f.id))
        {
            let day = apart(first, local(f.added).date()).clamp(0, 6) as usize;
            let part = Part {
                code: f.code(),
                title: f.title.clone(),
                state: f.state(),
            };
            match came.iter_mut().find(|s| s.entry == *id && s.day == day) {
                Some(s) => {
                    s.at = s.at.min(Some(f.added));
                    s.parts.push(part);
                }
                None => came.push(Space {
                    entry: *id,
                    day,
                    at: Some(f.added),
                    came: true,
                    parts: vec![part],
                }),
            }
        }
    }
    came.sort_by_key(|s| std::cmp::Reverse(s.at));
    came
}
/// When the page has to be drawn again although nothing changed: at the next hour something is shown, or at midnight.
pub fn next_change(w: &Week, now: i64) -> i64 {
    let midnight = start(local(now).date() + 1.days());
    w.spaces
        .iter()
        .filter(|s| !s.came)
        .filter_map(|s| s.at)
        .filter(|t| *t > now)
        .fold(midnight, i64::min)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(d: Date, h: i8) -> i64 {
        d.at(h, 0, 0, 0)
            .to_zoned_datetime(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_second()
    }
    #[test]
    fn a_week_of_shows() {
        let d = std::env::temp_dir().join(format!("vitrine-week-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (n, files) in [
            (
                "Harbour",
                vec!["Harbour - S02E01", "Harbour - S02E02", "Harbour - S02E03"],
            ),
            ("Old Tide", vec!["Old Tide - S01E01"]),
            ("Lanterns", vec!["Lanterns - 1101"]),
            ("Kites", vec!["Kites - S01E01", "Kites - S01E02"]),
        ] {
            let l = d.join("TV").join(n);
            std::fs::create_dir_all(&l).unwrap();
            for f in files {
                std::fs::write(l.join(format!("{f}.mkv")), f).unwrap();
            }
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        db.add_folder(t, d.join("TV").to_str().unwrap(), 0, "")
            .unwrap();
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        let id = |n: &str| {
            db.lock()
                .query_row("SELECT id FROM entries WHERE title=?1", [n], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        };
        let (harbour, old, lanterns, kites) =
            (id("Harbour"), id("Old Tide"), id("Lanterns"), id("Kites"));
        let mon = monday("2026-12-23".parse().unwrap());
        assert_eq!(mon.to_string(), "2026-12-21");
        let day = |n: i64| mon + n.days();
        let now = at(day(2), 12);
        db.lock().execute("UPDATE files SET added=5", []).unwrap();
        db.lock()
            .execute(
                "UPDATE files SET season=1,episode=1101,kind='episode',added=?1 WHERE entry_id=?2",
                [at(day(1), 9), lanterns],
            )
            .unwrap();
        db.lock()
            .execute(
                "UPDATE files SET added=?1 WHERE entry_id=?2",
                [at(day(0), 20), kites],
            )
            .unwrap();
        db.lock()
            .execute(
                "UPDATE files SET missing=1,watched=1 WHERE entry_id=?1 AND episode=1",
                [harbour],
            )
            .unwrap();
        db.lock()
            .execute(
                "UPDATE files SET added=?1 WHERE entry_id=?2 AND episode=2",
                [at(day(1), 8), harbour],
            )
            .unwrap();
        // Harbour: one watched and deleted, one here, two on one day of which one isn't here, one due by the hour, one that moves to the next day here.
        for (e, s, n, day_, hour) in [
            (harbour, 2, 1, day(0), None),
            (harbour, 2, 2, day(1), None),
            (harbour, 2, 3, day(2), Some(at(day(2), 8))),
            (harbour, 2, 4, day(2), Some(at(day(2), 8))),
            (harbour, 2, 5, day(4), Some(at(day(4), 21))),
            (harbour, 3, 1, day(4), Some(at(day(5), 2))),
            (harbour, 3, 2, day(6), Some(5)),
            (old, 1, 1, day(200), None),
            (old, 5, 1, day(3), None),
            (lanterns, 1, 12, day(3), None),
            (kites, 1, 1, jiff::civil::date(1, 1, 1), None),
            (kites, 1, 3, day(2), None),
            (kites, 0, 1, day(3), None),
            (kites, 1, 4, day(7), None),
        ] {
            db.lock()
                .execute(
                    "INSERT INTO episodes VALUES(?1,?2,?3,'x','',?4)",
                    params![e, s, n, day_.to_string()],
                )
                .unwrap();
            if let Some(h) = hour {
                db.lock()
                    .execute("INSERT INTO airs VALUES(?1,?2,?3,?4)", params![e, s, n, h])
                    .unwrap();
            }
        }
        let w = week(&db, mon, now).unwrap();
        let said: Vec<_> = w
            .spaces
            .iter()
            .map(|s| {
                (
                    s.day,
                    s.entry,
                    s.came,
                    s.parts
                        .iter()
                        .map(|p| {
                            (
                                p.code.as_str(),
                                match p.state {
                                    State::Due => "due",
                                    State::Late => "late",
                                    State::Gone => "gone",
                                    State::Here { .. } => "here",
                                },
                            )
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                (0, harbour, false, vec![("S2 E1", "gone")]),
                (0, kites, true, vec![("S1 E1", "here"), ("S1 E2", "here")]),
                (1, harbour, false, vec![("S2 E2", "here")]),
                (1, lanterns, true, vec![("S1 E1101", "here")]),
                (
                    2,
                    harbour,
                    false,
                    vec![("S2 E3", "here"), ("S2 E4", "late")]
                ),
                (2, kites, false, vec![("S1 E3", "due")]),
                (4, harbour, false, vec![("S2 E5", "due")]),
                (5, harbour, false, vec![("S3 E1", "due")]),
                (6, harbour, false, vec![("S3 E2", "due")])
            ]
        );
        assert_eq!(w.spaces[8].at, None);
        assert_eq!(next_change(&w, now), at(day(3), 0));
        assert_eq!(next_change(&w, at(day(4), 20)), at(day(4), 21));
        // Later the same week, the space for the missing one is filled.
        std::fs::write(
            d.join("TV").join("Harbour").join("Harbour - S02E04.mkv"),
            "new",
        )
        .unwrap();
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        let w = week(&db, mon, now).unwrap();
        assert!(
            w.spaces
                .iter()
                .find(|s| s.day == 2 && s.entry == harbour)
                .unwrap()
                .parts
                .iter()
                .all(|p| matches!(p.state, State::Here { .. }))
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn a_whole_library_that_came_at_once_is_counted() {
        let d = std::env::temp_dir().join(format!("vitrine-week-many-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Films")).unwrap();
        for n in 0..20 {
            std::fs::write(
                d.join("Films")
                    .join(format!("Quiet Film {} (2001).mkv", (b'A' + n) as char)),
                "x",
            )
            .unwrap();
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("Films", "movies").unwrap();
        db.add_folder(t, d.join("Films").to_str().unwrap(), 0, "")
            .unwrap();
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        let now = crate::library::db::now();
        let day = local(now).date();
        let w = week(&db, monday(day), now).unwrap();
        assert_eq!(
            (w.spaces.len(), w.more.iter().sum::<usize>()),
            (MOST, 20 - MOST)
        );
        assert!(
            w.spaces
                .iter()
                .all(|s| s.came && s.parts[0].code == "Movie")
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}
