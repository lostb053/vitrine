//! Films with a scene during or after the credits. TMDB has a keyword for each; it's asked once per film and the answer is kept.
use crate::library::db::{Db, now};
use anyhow::Result;
use rusqlite::params;
use serde_json::Value;

const DURING: i64 = 179_431;
const AFTER: i64 = 179_430;
/// A new film often gets its keywords weeks later, so a "no" is asked about again after this long.
const AGAIN: i64 = 60 * 86400;

/// (during, after) in TMDB's list of keywords.
fn read(v: &Value) -> (bool, bool) {
    let has = |id| {
        v["keywords"]
            .as_array()
            .is_some_and(|a| a.iter().any(|k| k["id"].as_i64() == Some(id)))
    };
    (has(DURING), has(AFTER))
}

/// Films nobody has asked about yet, as (title's number, TMDB's number).
fn wanted(db: &Db, now: i64) -> Result<Vec<(i64, i64)>> {
    let c = db.lock();
    let mut s = c.prepare("SELECT e.id,e.tmdb FROM entries e LEFT JOIN stings s ON s.entry_id=e.id WHERE e.kind='movie' AND e.tmdb>0 AND (s.entry_id IS NULL OR s.tmdb!=e.tmdb OR (s.during+s.after=0 AND s.asked<?1))")?;
    let v = s
        .query_map([now - AGAIN], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(v)
}
fn keep(db: &Db, entry: i64, tmdb: i64, (during, after): (bool, bool), now: i64) -> Result<()> {
    db.lock().execute("INSERT OR REPLACE INTO stings(entry_id,tmdb,during,after,asked) SELECT id,?2,?3,?4,?5 FROM entries WHERE id=?1", params![entry, tmdb, during, after, now])?;
    Ok(())
}
pub fn ask(db: &Db) -> Result<()> {
    if !db.on("stings") || db.get("tmdb_key").is_empty() {
        return Ok(());
    }
    for (entry, tmdb) in wanted(db, now())? {
        // A film TMDB has since dropped counts as a "no". Anything else stops here and is tried at the next scan.
        let found = match crate::online::meta::tmdb(db, &format!("/movie/{tmdb}/keywords"), &[]) {
            Ok(v) => read(&v),
            Err(e) if matches!(e.downcast_ref(), Some(ureq::Error::StatusCode(404))) => {
                (false, false)
            }
            Err(e) => return Err(e),
        };
        keep(db, entry, tmdb, found, now())?;
    }
    Ok(())
}
/// What the player says about a film: "during", "after", "both", or nothing.
pub fn of(db: &Db, entry: i64) -> &'static str {
    if !db.on("stings") {
        return "";
    }
    let found = db.lock().query_row("SELECT s.during,s.after FROM stings s JOIN entries e ON e.id=s.entry_id AND e.tmdb=s.tmdb WHERE e.id=?1", [entry], |r| Ok((r.get(0)?, r.get(1)?)));
    match found {
        Ok((true, true)) => "both",
        Ok((true, false)) => "during",
        Ok((false, true)) => "after",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_film_is_asked_about_once() {
        let d = std::env::temp_dir().join(format!("vitrine-stings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = Db::open(&d.join("v.db")).unwrap();
        db.lock().execute_batch("INSERT INTO tabs(id,name,kind) VALUES(1,'Films','movies'); INSERT INTO entries(id,tab_id,key,title,sort_title,kind,tmdb) VALUES(1,1,'a','Kitefall','kitefall','movie',70),(2,1,'b','Inkwell','inkwell','movie',71),(3,1,'c','Tidewater','tidewater','movie',NULL),(4,1,'d','Fox at the Window','fox','show',72);").unwrap();
        assert_eq!(wanted(&db, 1000).unwrap(), [(1, 70), (2, 71)]);
        assert_eq!(of(&db, 1), "");
        let both =
            read(&json!({"keywords": [{"id": 9, "name": "kite"}, {"id": DURING}, {"id": AFTER}]}));
        assert_eq!(
            (both, read(&json!({"keywords": []}))),
            ((true, true), (false, false))
        );
        keep(&db, 1, 70, both, 1000).unwrap();
        keep(&db, 2, 71, (false, false), 1000).unwrap();
        assert!(wanted(&db, 1000).unwrap().is_empty());
        assert_eq!((of(&db, 1), of(&db, 2)), ("both", ""));
        // A "no" is asked again later, a "yes" isn't. Another match means another film.
        assert_eq!(wanted(&db, 1001 + AGAIN).unwrap(), [(2, 71)]);
        db.lock()
            .execute("UPDATE entries SET tmdb=73 WHERE id=1", [])
            .unwrap();
        assert_eq!(
            (wanted(&db, 1000).unwrap(), of(&db, 1)),
            (vec![(1, 73)], "")
        );
        db.put("stings", "0").unwrap();
        keep(&db, 2, 71, (false, true), 1).unwrap();
        assert_eq!(of(&db, 2), "");
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}
