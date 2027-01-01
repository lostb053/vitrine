//! The order a show is watched in: its episodes, with films and specials in between.
use crate::library::db::{Db, MediaFile, Place};
use anyhow::Result;

fn regular(f: &MediaFile) -> bool {
    f.kind == "episode" && f.season != Some(0)
}
pub fn special(f: &MediaFile) -> bool {
    f.kind == "episode" && f.season == Some(0)
}
/// Films and specials: the ones that can be put somewhere else.
pub fn loose(f: &MediaFile) -> bool {
    f.kind == "movie" || special(f)
}
/// What a film or special is remembered by, besides its file.
pub fn item(f: &MediaFile) -> String {
    if special(f) {
        format!("s0e{}", f.episode.unwrap_or(0))
    } else {
        format!(
            "film {} {}",
            crate::library::parse::key(&f.title),
            f.year.unwrap_or(0)
        )
    }
}
/// True for two copies of the same episode, film or special.
pub fn same(a: &MediaFile, b: &MediaFile) -> bool {
    if a.kind == "episode" {
        b.kind == "episode" && (a.season, a.episode) == (b.season, b.episode)
    } else {
        a.kind == "movie" && b.kind == "movie" && item(a) == item(b)
    }
}
fn number(f: &MediaFile) -> (i32, i32) {
    (f.season.unwrap_or(1), f.episode.unwrap_or(0))
}

/// When it came out, in a form that sorts. A film with only a year sorts after everything dated that year.
fn came_out(f: &MediaFile) -> Option<String> {
    let day = if special(f) { &f.aired } else { &f.released };
    if day.len() >= 10 {
        Some(day.clone())
    } else if special(f) {
        None
    } else {
        f.year.map(|y| format!("{y}-99-99"))
    }
}
/// Sorts what shares a spot. It comes from the date and number alone, so it stays the same whatever happens to the others.
fn own_rank(f: &MediaFile) -> f64 {
    let day: f64 = came_out(f)
        .and_then(|d| d.replace('-', "").parse().ok())
        .unwrap_or(1e8);
    day + if special(f) {
        f64::from(f.episode.unwrap_or(0)) / 1e4
    } else {
        0.0
    }
}
/// How many episodes go before a film or special that nobody placed.
fn natural(f: &MediaFile, eps: &[&MediaFile]) -> usize {
    let Some(day) = came_out(f) else {
        return eps.len();
    };
    if eps.iter().all(|e| e.aired.is_empty()) {
        return eps.len();
    }
    let Some(last) = eps
        .iter()
        .rposition(|e| !e.aired.is_empty() && e.aired <= day)
    else {
        return 0;
    };
    // With only a year to go by, a whole season is let through rather than cut in two.
    if day.ends_with("-99-99") {
        eps.iter()
            .rposition(|e| e.season == eps[last].season)
            .unwrap_or(last)
            + 1
    } else {
        last + 1
    }
}

/// One file in watching order. `rank` sorts films and specials that share a spot.
#[derive(Clone, Copy)]
pub struct Step<'a> {
    pub f: &'a MediaFile,
    pub rank: f64,
}

/// Every file except extras, in watching order.
pub fn line(files: &[MediaFile]) -> Vec<Step<'_>> {
    let mut eps: Vec<&MediaFile> = files.iter().filter(|f| regular(f)).collect();
    eps.sort_by_key(|f| number(f));
    if eps.is_empty() {
        return files
            .iter()
            .filter(|f| f.kind != "extra")
            .map(|f| Step { f, rank: 0.0 })
            .collect();
    }
    let mut spots: Vec<Vec<Step>> = vec![vec![]; eps.len() + 1];
    for f in files.iter().filter(|f| f.kind != "extra" && !regular(f)) {
        let (at, rank) = f.place.map_or_else(
            || (natural(f, &eps), own_rank(f)),
            |p| {
                (
                    eps.iter()
                        .take_while(|e| number(e) <= (p.season, p.episode))
                        .count(),
                    p.rank,
                )
            },
        );
        spots[at].push(Step { f, rank });
    }
    let mut out = vec![];
    for (i, mut s) in spots.into_iter().enumerate() {
        if i > 0 {
            out.push(Step {
                f: eps[i - 1],
                rank: 0.0,
            });
        }
        s.sort_by(|a, b| a.rank.total_cmp(&b.rank));
        out.append(&mut s);
    }
    out
}
/// The line with one copy of everything, preferring one that is there.
pub fn single(files: &[MediaFile]) -> Vec<Step<'_>> {
    let mut out: Vec<Step> = vec![];
    for s in line(files) {
        match out.iter_mut().find(|o| same(o.f, s.f)) {
            Some(o) => {
                if !o.f.online && s.f.online {
                    o.f = s.f;
                }
            }
            None => out.push(s),
        }
    }
    out
}

/// The spot in front of the step at `at`, for something that isn't in this line itself.
pub fn spot(line: &[Step], at: usize) -> Place {
    let at = at.min(line.len());
    let (season, episode) = line[..at]
        .iter()
        .rev()
        .find(|s| regular(s.f))
        .map_or((0, 0), |s| {
            (
                s.f.season.unwrap_or(1),
                s.f.episode_end.or(s.f.episode).unwrap_or(0),
            )
        });
    let near = |s: Option<&Step>| s.filter(|s| !regular(s.f)).map(|s| s.rank);
    let rank = match (
        at.checked_sub(1).and_then(|i| near(line.get(i))),
        near(line.get(at)),
    ) {
        (Some(a), Some(b)) => (a + b) / 2.0,
        (Some(a), None) => a + 1.0,
        (None, Some(b)) => b - 1.0,
        _ => 0.0,
    };
    Place {
        season,
        episode,
        rank,
    }
}
/// "After Season 2, episode 12"
pub fn describe(p: Place) -> String {
    if p.season == 0 {
        "Before the first episode".into()
    } else {
        format!("After season {}, episode {}", p.season, p.episode)
    }
}

/// Moves a film or special one step earlier (-1) or later (1).
pub fn nudge(db: &Db, files: &[MediaFile], id: i64, by: isize) -> Result<()> {
    let all = single(files);
    let Some(i) = all
        .iter()
        .position(|s| s.f.id == id || files.iter().any(|f| f.id == id && same(f, s.f)))
    else {
        return Ok(());
    };
    let f = all[i].f;
    let others: Vec<Step> = all.iter().filter(|s| s.f.id != f.id).copied().collect();
    match i.checked_add_signed(by).filter(|j| *j <= others.len()) {
        Some(j) => db.place(f, Some(spot(&others, j))),
        None => Ok(()),
    }
}

/// Keeps placements with their files after a scan: names may have changed, or a file moved to another title.
pub fn settle(c: &rusqlite::Connection) -> Result<()> {
    let mut s = c.prepare("SELECT p.rowid,p.entry_id,p.item,f.entry_id,f.kind,f.season,f.episode,f.title,f.year FROM places p JOIN files f ON f.id=p.file WHERE f.missing=0")?;
    let v: Vec<(i64, i64, String, MediaFile)> = s
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                MediaFile {
                    entry_id: r.get(3)?,
                    kind: r.get(4)?,
                    season: r.get(5)?,
                    episode: r.get(6)?,
                    title: r.get(7)?,
                    year: r.get(8)?,
                    ..Default::default()
                },
            ))
        })?
        .collect::<Result<_, _>>()?;
    for (row, entry, name, f) in v {
        if !loose(&f) {
            c.execute("DELETE FROM places WHERE rowid=?1", [row])?;
            continue;
        }
        if (entry, &name) != (f.entry_id, &item(&f)) {
            c.execute(
                "UPDATE OR REPLACE places SET entry_id=?2,item=?3 WHERE rowid=?1",
                rusqlite::params![row, f.entry_id, item(&f)],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn ep(id: i64, s: i32, e: i32, aired: &str) -> MediaFile {
        MediaFile {
            id,
            kind: "episode".into(),
            season: Some(s),
            episode: Some(e),
            online: true,
            aired: aired.into(),
            ..Default::default()
        }
    }
    pub fn film(id: i64, title: &str, year: i32, released: &str) -> MediaFile {
        MediaFile {
            id,
            kind: "movie".into(),
            title: title.into(),
            year: Some(year),
            online: true,
            released: released.into(),
            ..Default::default()
        }
    }
    fn ids(v: &[MediaFile]) -> Vec<i64> {
        line(v).iter().map(|s| s.f.id).collect()
    }
    fn show() -> Vec<MediaFile> {
        vec![
            ep(1, 1, 1, "2018-01-01"),
            ep(2, 1, 2, "2018-01-08"),
            ep(3, 2, 1, "2020-03-01"),
            ep(4, 2, 2, "2020-03-08"),
        ]
    }

    #[test]
    fn by_date() {
        let mut v = show();
        v.push(film(10, "Thaw", 2020, ""));
        assert_eq!(ids(&v), [1, 2, 3, 4, 10]);
        v[4].released = "2020-03-02".into();
        assert_eq!(ids(&v), [1, 2, 3, 10, 4]);
        v.push(ep(11, 0, 1, "2018-06-01"));
        v.push(ep(12, 0, 2, ""));
        v.push(ep(13, 0, 3, "2017-01-01"));
        assert_eq!(ids(&v), [13, 1, 2, 11, 3, 10, 4, 12]);
    }
    #[test]
    fn placed_stays_put_as_episodes_arrive() {
        let mut v = show();
        v.push(film(10, "Thaw", 2020, "2020-04-01"));
        v[4].place = Some(Place {
            season: 1,
            episode: 2,
            rank: 0.0,
        });
        assert_eq!(ids(&v), [1, 2, 10, 3, 4]);
        v.push(ep(5, 1, 3, ""));
        assert_eq!(ids(&v), [1, 2, 10, 5, 3, 4]);
        v.retain(|f| f.id != 2);
        assert_eq!(ids(&v), [1, 10, 5, 3, 4]);
        v[3].place = Some(Place::default());
        assert_eq!(ids(&v)[0], 10);
    }
    /// Every drop lands exactly where it was let go, also between others in the same gap.
    #[test]
    fn drops_land_where_they_are_dropped() {
        let mut v = show();
        v.extend([
            film(10, "A", 2018, "2018-05-01"),
            film(11, "B", 2018, "2018-06-01"),
            ep(12, 0, 1, "2018-07-01"),
        ]);
        for id in [10, 11, 12] {
            for at in 0..=6 {
                let mut w = v.clone();
                let p = {
                    let all = line(&w);
                    let others: Vec<Step> = all.into_iter().filter(|s| s.f.id != id).collect();
                    spot(&others, at)
                };
                w.iter_mut().find(|f| f.id == id).unwrap().place = Some(p);
                assert_eq!(
                    ids(&w).iter().position(|x| *x == id),
                    Some(at),
                    "{id} at {at}"
                );
            }
        }
        // Three moves in a row, each between others in the same gap, disturb none of the earlier ones.
        let mut put = |id: i64, at: usize| {
            let p = {
                let all = line(&v);
                let others: Vec<Step> = all.into_iter().filter(|s| s.f.id != id).collect();
                spot(&others, at)
            };
            v.iter_mut().find(|f| f.id == id).unwrap().place = Some(p);
            ids(&v)
        };
        assert_eq!(put(12, 3), [1, 2, 10, 12, 11, 3, 4]);
        assert_eq!(put(10, 6), [1, 2, 12, 11, 3, 4, 10]);
        assert_eq!(put(10, 3), [1, 2, 12, 10, 11, 3, 4]);
    }
    #[test]
    fn copies_count_once() {
        let mut v = show();
        v[0].online = false;
        let mut b = ep(9, 1, 1, "2018-01-01");
        b.online = true;
        v.push(b);
        assert_eq!(
            single(&v).iter().map(|s| s.f.id).collect::<Vec<_>>(),
            [9, 2, 3, 4]
        );
    }
    #[test]
    fn survives_renames_rescans_and_better_copies() {
        let d = std::env::temp_dir().join(format!("vitrine-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = d.join(r"lib\The Winter Line (2019)");
        std::fs::create_dir_all(&s).unwrap();
        for n in [
            "The Winter Line - S01E01.mkv",
            "The Winter Line - S01E02.mkv",
            "The Winter Line - S00E01.mkv",
            "The Long Thaw (2020).mkv",
        ] {
            std::fs::write(s.join(n), format!("{n}{n}")).unwrap();
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        db.add_folder(t, d.join("lib").to_str().unwrap(), 0, "")
            .unwrap();
        let scan = || {
            crate::library::scan::scan(&db, None, |_| {}).unwrap();
        };
        scan();
        let e = db.entries(None).unwrap()[0].id;
        let names = || {
            line(&db.files(e).unwrap())
                .iter()
                .map(|s| s.f.rel.rsplit('\\').next().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let get = |k: &str| {
            db.files(e)
                .unwrap()
                .into_iter()
                .find(|f| f.rel.contains(k))
                .unwrap()
        };
        nudge(&db, &db.files(e).unwrap(), get("Thaw").id, -1).unwrap();
        db.place(&get("S00E01"), Some(Place::default())).unwrap();
        let want = |film: &str| {
            vec![
                "The Winter Line - S00E01.mkv".to_string(),
                "The Winter Line - S01E01.mkv".into(),
                film.into(),
                "The Winter Line - S01E02.mkv".into(),
            ]
        };
        assert_eq!(names(), want("The Long Thaw (2020).mkv"));
        scan();
        assert_eq!(names(), want("The Long Thaw (2020).mkv"));
        // renamed outside the app, then replaced by a different file with the new name
        std::fs::rename(
            s.join("The Long Thaw (2020).mkv"),
            s.join("Thaw (2020).mkv"),
        )
        .unwrap();
        scan();
        assert_eq!(names(), want("Thaw (2020).mkv"));
        std::fs::remove_file(s.join("Thaw (2020).mkv")).unwrap();
        scan();
        std::fs::write(s.join("Thaw (2020) [Remux-1080p].mkv"), "better").unwrap();
        scan();
        assert_eq!(names(), want("Thaw (2020) [Remux-1080p].mkv"));
        db.place(&get("Thaw"), None).unwrap();
        assert_eq!(names().last().unwrap(), "Thaw (2020) [Remux-1080p].mkv");
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}
