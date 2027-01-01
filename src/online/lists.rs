//! Keeps a show's episode list up to date: names that were still open, new weeks, new seasons. Only the list changes, never the match or the pictures, so it's safe for matches made by hand.
use crate::library::db::{Db, Entry, now};
use crate::online::arr::{Arr, Session};
use crate::online::meta::{self, Ep};
use anyhow::{Context, Result};
use rusqlite::params;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// Whether more episodes are to be expected, in the words of any of the sources.
pub fn airing(status: &str) -> bool {
    [
        "continuing",
        "returning",
        "in production",
        "running",
        "releasing",
        "upcoming",
        "planned",
        "pilot",
        "in development",
        "not yet released",
        "to be determined",
    ]
    .contains(&status.to_lowercase().trim_end_matches(" series"))
}
/// How much a name says: nothing yet, just a number, or a real one.
fn worth(title: &str) -> u8 {
    let t = title.trim().to_lowercase();
    let n = t
        .trim_start_matches("episode")
        .trim_start_matches([' ', '#']);
    if t.is_empty() || matches!(t.as_str(), "tba" | "tbd" | "tbc") {
        0
    } else if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
        1
    } else {
        2
    }
}

/// What a show's list lacks for the files that are there.
#[derive(Default)]
struct Gaps {
    /** Files without a row or a name. */
    any: bool,
    /** One of them came in the last days. */
    fresh: bool,
}
fn gaps(db: &Db, entry: i64, now: i64) -> Result<Gaps> {
    let c = db.lock();
    let mut s = c.prepare("SELECT COALESCE(p.title,''),f.added FROM files f LEFT JOIN episodes p ON p.entry_id=f.entry_id AND p.season=f.season AND p.episode=f.episode WHERE f.entry_id=?1 AND f.missing=0 AND f.season IS NOT NULL AND f.episode IS NOT NULL")?;
    let open: Vec<i64> = s
        .query_map([entry], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(t, _)| worth(t) == 0)
        .map(|x| x.1)
        .collect();
    Ok(Gaps {
        any: !open.is_empty(),
        fresh: open.iter().any(|a| now - a < 3 * DAY),
    })
}
/// Daily for what is still airing, hourly while a new file waits for its name, weekly for old gaps that probably never get one.
fn due(airing: bool, g: &Gaps, listed: i64, now: i64) -> bool {
    let age = now - listed;
    (g.fresh && age >= HOUR) || (airing && age >= 20 * HOUR) || (g.any && age >= 7 * DAY)
}

/// Shows whose list could not be fetched, and when that was tried. A source that is down is left alone for an hour.
static FAILED: parking_lot::Mutex<std::collections::BTreeMap<i64, i64>> =
    parking_lot::Mutex::new(std::collections::BTreeMap::new());
fn resting(entry: i64, now: i64) -> bool {
    FAILED.lock().get(&entry).is_some_and(|t| now - t < HOUR)
}

/// The shows whose list is due now. `all` leaves the waiting times out.
pub fn wanted(db: &Db, all: bool) -> Result<Vec<Entry>> {
    let kinds: std::collections::HashMap<i64, String> =
        db.tabs()?.into_iter().map(|t| (t.id, t.kind)).collect();
    let now = now();
    let mut out = vec![];
    for e in db.entries(None)? {
        if e.kind == "movie"
            || !e.online
            || e.provider_id.is_empty()
            || kinds
                .get(&e.tab_id)
                .is_none_or(|k| k == "plain" || k.is_empty())
        {
            continue;
        }
        let g = gaps(db, e.id, now)?;
        let on = airing(&e.status);
        if if all {
            on || g.any
        } else {
            !resting(e.id, now) && due(on, &g, e.listed, now)
        } {
            out.push(e);
        }
    }
    Ok(out)
}

struct List {
    status: String,
    eps: Vec<Ep>,
    /** Every episode of the seasons in it is there, so what isn't was dropped. */
    whole: bool,
}
fn fetch(db: &Db, ses: &Session, e: &Entry) -> Result<List> {
    Ok(match e.provider.as_str() {
        "Sonarr" => {
            let (a, v): (&Arr, &serde_json::Value) = ses
                .known(db, e)?
                .context("No Sonarr knows this title any more")?;
            List {
                status: meta::s(&v["status"]),
                eps: a.episodes(&v["id"].to_string())?,
                whole: true,
            }
        }
        "TMDB" => {
            let (status, eps) = meta::tmdb_list(db, &e.provider_id, &seasons(db, e.id)?)?;
            List {
                status,
                eps,
                whole: true,
            }
        }
        p => {
            let m = meta::details(db, p, &e.provider_id, &e.kind, &[])?;
            List {
                status: m.status,
                eps: m.episodes,
                whole: p == "TVmaze",
            }
        }
    })
}
pub fn seasons(db: &Db, entry: i64) -> Result<Vec<i32>> {
    let mut v: Vec<i32> = db.files(entry)?.iter().filter_map(|f| f.season).collect();
    v.sort_unstable();
    v.dedup();
    Ok(v)
}

/// Puts a fresh list over the old one. A name that says something is never replaced by one that doesn't.
fn merge(db: &Db, entry: i64, l: &List) -> Result<()> {
    let mut c = db.lock();
    let t = c.transaction()?;
    for x in l.eps.iter().filter(|x| x.episode > 0) {
        let old: String = t
            .query_row(
                "SELECT title FROM episodes WHERE entry_id=?1 AND season=?2 AND episode=?3",
                params![entry, x.season, x.episode],
                |r| r.get(0),
            )
            .unwrap_or_default();
        let title = if worth(&x.title) >= worth(&old) && !x.title.is_empty() {
            &x.title
        } else {
            &old
        };
        t.execute("INSERT INTO episodes(entry_id,season,episode,title,plot,aired) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(entry_id,season,episode) DO UPDATE SET title=excluded.title,plot=COALESCE(NULLIF(excluded.plot,''),plot),aired=COALESCE(NULLIF(excluded.aired,''),aired)",
            params![entry, x.season, x.episode, title, x.plot, x.aired])?;
        meta::hour(&t, entry, x)?;
    }
    if l.whole {
        // Episodes that were announced and then dropped, unless there is a file for them.
        let there: std::collections::HashSet<(i32, i32)> =
            l.eps.iter().map(|x| (x.season, x.episode)).collect();
        let listed: std::collections::HashSet<i32> = there.iter().map(|x| x.0).collect();
        let had: Vec<(i32, i32)> = {
            let mut s = t.prepare("SELECT season,episode FROM episodes p WHERE entry_id=?1 AND NOT EXISTS(SELECT 1 FROM files f WHERE f.entry_id=p.entry_id AND f.season=p.season AND p.episode BETWEEN f.episode AND COALESCE(f.episode_end,f.episode))")?;
            let v = s
                .query_map([entry], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            v
        };
        for (s, e) in had {
            if listed.contains(&s) && !there.contains(&(s, e)) {
                t.execute(
                    "DELETE FROM episodes WHERE entry_id=?1 AND season=?2 AND episode=?3",
                    params![entry, s, e],
                )?;
            }
        }
    }
    if !l.status.is_empty() {
        t.execute(
            "UPDATE entries SET status=?2 WHERE id=?1",
            params![entry, l.status],
        )?;
    }
    t.commit()?;
    Ok(())
}

/// Fetches one show's list.
pub fn refresh(db: &Db, ses: &Session, e: &Entry) -> Result<()> {
    if let Err(x) = fetch(db, ses, e).and_then(|l| merge(db, e.id, &l)) {
        FAILED.lock().insert(e.id, now());
        return Err(x);
    }
    FAILED.lock().remove(&e.id);
    db.lock().execute(
        "UPDATE entries SET listed=?2 WHERE id=?1",
        params![e.id, now()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ep(s: i32, e: i32, t: &str, d: &str) -> Ep {
        Ep {
            season: s,
            episode: e,
            title: t.into(),
            aired: d.into(),
            ..Default::default()
        }
    }
    #[test]
    fn when_a_list_is_due() {
        assert!(
            airing("Returning Series")
                && airing("continuing")
                && airing("Running")
                && airing("releasing")
                && airing("not yet released")
                && airing("In Production")
                && !airing("Ended")
                && !airing("finished")
                && !airing("Canceled")
                && !airing("")
                && !airing("released")
        );
        let (none, old, new) = (
            Gaps::default(),
            Gaps {
                any: true,
                fresh: false,
            },
            Gaps {
                any: true,
                fresh: true,
            },
        );
        let now = 100 * DAY;
        let ago = |h: i64| now - h * HOUR;
        assert!(
            !due(false, &none, 0, now)
                && due(true, &none, ago(21), now)
                && !due(true, &none, ago(3), now)
                && due(false, &new, ago(2), now)
                && !due(false, &new, now, now)
                && !due(false, &old, ago(48), now)
                && due(false, &old, ago(200), now)
        );
        assert_eq!(
            [
                "",
                "TBA",
                " tbd ",
                "Episode 5",
                "7",
                "Episode of Fog",
                "Frost"
            ]
            .map(worth),
            [0, 0, 0, 1, 1, 2, 2]
        );
    }
    #[test]
    fn a_source_that_is_down_rests_for_an_hour() {
        let d = std::env::temp_dir().join(format!("vitrine-down-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for n in ["Airing", "Fresh", "Old"] {
            let l = d.join("TV").join(n);
            std::fs::create_dir_all(&l).unwrap();
            std::fs::write(l.join(format!("{n} - S01E01.mkv")), "x").unwrap();
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        db.add_folder(t, d.join("TV").to_str().unwrap(), 0, "")
            .unwrap();
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        // A provider nobody knows stands for one that doesn't answer.
        db.lock().execute_batch("UPDATE entries SET provider='Nowhere',provider_id='1',status='Ended'; UPDATE entries SET status='Running' WHERE title='Airing'; INSERT INTO episodes(entry_id,season,episode,title) SELECT id,1,1,'Pilot' FROM entries WHERE title='Airing'; UPDATE files SET added=5 WHERE entry_id=(SELECT id FROM entries WHERE title='Old')").unwrap();
        let v = wanted(&db, false).unwrap();
        assert_eq!(v.len(), 3);
        for e in &v {
            assert!(refresh(&db, &Session::default(), e).is_err());
        }
        assert!(wanted(&db, false).unwrap().is_empty());
        assert_eq!(wanted(&db, true).unwrap().len(), 3);
        for e in &v {
            FAILED.lock().insert(e.id, now() - HOUR - 1);
        }
        assert_eq!(wanted(&db, false).unwrap().len(), 3);
        FAILED.lock().clear();
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn only_the_list_changes() {
        let d = std::env::temp_dir().join(format!("vitrine-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let lib = d.join("TV").join("Harbour");
        std::fs::create_dir_all(&lib).unwrap();
        for n in 1..=4 {
            std::fs::write(lib.join(format!("Harbour - S01E0{n}.mkv")), "x").unwrap();
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        db.add_folder(t, d.join("TV").to_str().unwrap(), 0, "")
            .unwrap();
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        db.lock().execute("UPDATE entries SET match='manual',provider='TVmaze',provider_id='9',poster='mine.jpg',title='My Harbour',status='Running',listed=?1", [now()]).unwrap();
        let id = db.entries(None).unwrap()[0].id;
        for (e, t) in [(1, "Tide"), (2, "TBA"), (3, "Buoys"), (9, "Dropped")] {
            db.lock()
                .execute(
                    "INSERT INTO episodes VALUES(?1,1,?2,?3,'old plot','2026-01-01')",
                    params![id, e, t],
                )
                .unwrap();
        }
        assert!(wanted(&db, false).unwrap().is_empty() && wanted(&db, true).unwrap().len() == 1);
        db.lock()
            .execute("UPDATE entries SET listed=?1", [now() - 2 * HOUR])
            .unwrap();
        assert_eq!(wanted(&db, false).unwrap().len(), 1);
        merge(
            &db,
            id,
            &List {
                status: "Ended".into(),
                whole: true,
                eps: vec![
                    ep(1, 1, "Tide, again", "2026-01-02"),
                    ep(1, 2, "Moorings", ""),
                    ep(1, 3, "TBA", ""),
                    ep(1, 4, "Lamp", "2026-01-22"),
                    ep(1, 5, "TBA", "2026-01-29"),
                ],
            },
        )
        .unwrap();
        let rows: Vec<(i32, String, String, String)> = {
            let c = db.lock();
            let mut s = c
                .prepare("SELECT episode,title,plot,aired FROM episodes ORDER BY episode")
                .unwrap();
            let v = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            v
        };
        assert_eq!(
            rows.iter()
                .map(|r| (r.0, r.1.as_str(), r.2.as_str(), r.3.as_str()))
                .collect::<Vec<_>>(),
            [
                (1, "Tide, again", "old plot", "2026-01-02"),
                (2, "Moorings", "old plot", "2026-01-01"),
                (3, "Buoys", "old plot", "2026-01-01"),
                (4, "Lamp", "", "2026-01-22"),
                (5, "TBA", "", "2026-01-29")
            ]
        );
        let e = db.entry(id).unwrap().unwrap();
        assert_eq!(
            (
                e.title.as_str(),
                e.matched.as_str(),
                e.poster.as_str(),
                e.provider_id.as_str(),
                e.status.as_str()
            ),
            ("My Harbour", "manual", "mine.jpg", "9", "Ended")
        );
        assert!(wanted(&db, true).unwrap().is_empty());
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}
