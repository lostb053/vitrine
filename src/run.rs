//! Where each shelf was left when it was last played as a whole.
use crate::db::{Db, MediaFile};
use crate::order;
use anyhow::Result;
use rusqlite::{params, OptionalExtension};

/// A shelf about to be played, with every title on it, also those on unplugged drives.
pub struct Shelf { pub tab: i64, pub titles: Vec<i64> }
/// How a shelf was when it was last played, and the file it had come to.
#[derive(Debug, Default, PartialEq)]
struct Left { titles: Vec<i64>, queue: Vec<i64>, file: i64 }

/// Where to go on in the queue. None: from the beginning, as the shelf was never played or has a title it didn't have then.
fn resume(left: &Left, titles: &[i64], q: &[MediaFile], old: impl Fn(i64) -> Option<MediaFile>) -> Option<usize> {
    if q.is_empty() || titles.iter().any(|t| !left.titles.contains(t)) { return None; }
    // A better copy may have taken the place of the file.
    let find = |id: i64| q.iter().position(|f| f.id == id).or_else(|| { let o = old(id)?; q.iter().position(|f| f.entry_id == o.entry_id && order::same(f, &o)) });
    if let Some(i) = find(left.file) { return Some(if q[i].watched && q[i].position <= 0.0 { (i + 1) % q.len() } else { i }); }
    // It was deleted: on to what came after it.
    let after = left.queue.iter().position(|f| *f == left.file).map_or(0, |i| i + 1);
    Some(left.queue[after..].iter().find_map(|f| find(*f)).unwrap_or(0))
}

/// Finds where to go on, and notes how the shelf is now.
pub fn begin(db: &Db, s: &Shelf, q: &[MediaFile]) -> Result<Option<usize>> {
    let left = db.lock().query_row("SELECT titles,queue,file FROM runs WHERE tab_id=?1", [s.tab], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?))).optional()?;
    let left = left.map(|(t, l, file)| Left { titles: serde_json::from_str(&t).unwrap_or_default(), queue: serde_json::from_str(&l).unwrap_or_default(), file });
    let at = left.and_then(|l| resume(&l, &s.titles, q, |id| db.file(id).ok().flatten()));
    let ids: Vec<i64> = q.iter().map(|f| f.id).collect(); let file = ids.get(at.unwrap_or(0)).copied().unwrap_or(0);
    db.lock().execute("INSERT OR REPLACE INTO runs(tab_id,titles,queue,file) VALUES(?1,?2,?3,?4)", params![s.tab, serde_json::to_string(&s.titles)?, serde_json::to_string(&ids)?, file])?;
    Ok(at)
}
/// The shelf has come to this file.
pub fn reached(db: &Db, tab: i64, file: i64) -> Result<()> { db.lock().execute("UPDATE runs SET file=?2 WHERE tab_id=?1", [tab, file])?; Ok(()) }

#[cfg(test)]
mod tests {
    use super::*;
    fn f(id: i64) -> MediaFile { MediaFile { id, entry_id: id, kind: "movie".into(), title: format!("Film {id}"), online: true, ..Default::default() } }
    fn q(ids: &[i64]) -> Vec<MediaFile> { ids.iter().map(|i| f(*i)).collect() }
    fn left(ids: &[i64], file: i64) -> Left { Left { titles: ids.to_vec(), queue: ids.to_vec(), file } }
    #[test] fn a_shelf_goes_on_where_it_was_left() {
        let l = left(&[1, 2, 3, 4], 2); let go = |titles: &[i64], q: &[MediaFile]| resume(&l, titles, q, |_| None);
        // Nothing changed, or only the order.
        assert_eq!(go(&[1, 2, 3, 4], &q(&[1, 2, 3, 4])), Some(1)); assert_eq!(go(&[4, 3, 2, 1], &q(&[4, 3, 2, 1])), Some(2));
        // Something new: from the beginning, also if something else was deleted.
        assert_eq!(go(&[1, 2, 3, 4, 5], &q(&[1, 2, 3, 4, 5])), None); assert_eq!(go(&[5, 2, 3], &q(&[5, 2, 3])), None);
        // Something deleted: go on, and with the next one if it was the one that played.
        assert_eq!(go(&[2, 3, 4], &q(&[2, 3, 4])), Some(0)); assert_eq!(go(&[1, 3, 4], &q(&[4, 3, 1])), Some(1)); assert_eq!(resume(&left(&[1, 2], 2), &[1], &q(&[1]), |_| None), Some(0));
        // A title on an unplugged drive is still on the shelf, so it's neither deleted nor new when it's back.
        assert_eq!(go(&[1, 2, 3, 4], &q(&[1, 3])), Some(1));
    }
    #[test] fn what_was_finished_is_not_played_again() {
        let mut v = q(&[1, 2, 3]); v[1].watched = true; let l = left(&[1, 2, 3], 2); assert_eq!(resume(&l, &[1, 2, 3], &v, |_| None), Some(2));
        // Watched before, and half way through again.
        v[1].position = 60.0; assert_eq!(resume(&l, &[1, 2, 3], &v, |_| None), Some(1));
        v[2].watched = true; assert_eq!(resume(&left(&[1, 2, 3], 3), &[1, 2, 3], &v, |_| None), Some(0));
        // A better copy took the place of the file.
        let mut new = q(&[1, 9, 3]); new[1] = MediaFile { id: 9, ..f(2) }; assert_eq!(resume(&l, &[1, 2, 3], &new, |i| Some(f(i))), Some(1));
    }
    #[test] fn the_place_is_kept_in_the_library() {
        let d = std::env::temp_dir().join(format!("vitrine-run-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); let db = Db::open(&d.join("v.db")).unwrap(); let tab = db.add_tab("Films", "movies").unwrap();
        let s = |t: &[i64]| Shelf { tab, titles: t.to_vec() }; let v = q(&[1, 2, 3]);
        assert_eq!(begin(&db, &s(&[1, 2, 3]), &v).unwrap(), None); reached(&db, tab, 3).unwrap(); assert_eq!(begin(&db, &s(&[3, 1, 2]), &q(&[3, 1, 2])).unwrap(), Some(0));
        assert_eq!(begin(&db, &s(&[3, 1, 2, 4]), &q(&[3, 1, 2, 4])).unwrap(), None); assert_eq!(begin(&db, &s(&[3, 1, 2, 4]), &q(&[3, 1, 2, 4])).unwrap(), Some(0));
        db.remove_tab(tab).unwrap(); let n: i64 = db.lock().query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0)).unwrap(); assert_eq!(n, 0); drop(db); let _ = std::fs::remove_dir_all(d);
    }
}
