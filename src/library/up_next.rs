//! What comes next in a show, also when the file for it is missing or on a drive that isn't plugged in.
use crate::library::db::MediaFile;
use crate::library::order;
use crate::player::{latest, resume_point};

/// An episode the lists know of: season, number, day it was first shown.
pub type Row = (i32, i32, String);
/// What is known about a show besides its files.
#[derive(Debug, Clone, Default)]
pub struct Known {
    pub rows: Vec<Row>,
    /** Watched and deleted since, as season, first and last number. Nobody misses those. */
    pub over: Vec<(i32, i32, i32)>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Gap {
    /** No file for these, first to last. */
    Missing(String, bool),
    /** The file is in this folder, whose drive is away. */
    Away(String, i64),
}
#[derive(Debug, Default)]
pub struct Next {
    /** What "Continue" plays. */
    pub play: Option<MediaFile>,
    /** What should have been next. */
    pub gap: Option<Gap>,
    /** Everything has been watched. */
    pub done: bool,
}

/// "S2 E11 is next, but it isn't on your shelves."
pub fn words(g: &Gap, drive: &str) -> String {
    match g {
        Gap::Missing(c, false) => format!("{c} is next, but it isn't on your shelves."),
        Gap::Missing(c, true) => format!("{c} are next, but they aren't on your shelves."),
        Gap::Away(c, _) => format!("{c} is next, but it's on {drive}, which isn't plugged in."),
    }
}

fn regular(f: &MediaFile) -> Option<(i32, i32)> {
    (f.kind == "episode" && f.season != Some(0)).then_some((f.season.unwrap_or(1), f.episode?))
}
fn end(f: &MediaFile) -> Option<(i32, i32)> {
    regular(f).map(|(s, e)| (s, f.episode_end.unwrap_or(e)))
}
/// Regular episodes without a file, after one episode and before another. Without another, only those that have been shown already.
fn missing(
    files: &[MediaFile],
    known: &Known,
    after: (i32, i32),
    before: Option<(i32, i32)>,
    today: &str,
) -> Vec<(i32, i32)> {
    let rows = &known.rows;
    let there = |n: (i32, i32)| {
        known
            .over
            .iter()
            .any(|(s, a, b)| *s == n.0 && (*a..=*b).contains(&n.1))
            || files
                .iter()
                .any(|f| regular(f).is_some_and(|a| a <= n) && end(f).is_some_and(|b| b >= n))
    };
    let mut v: Vec<(i32, i32)> = vec![];
    // Files that go on where the list of their season ends are numbered in some other way, so the list says nothing about them.
    let odd = files.iter().filter_map(end).any(|(s, e)| {
        rows.iter()
            .filter(|r| r.0 == s)
            .map(|r| r.1)
            .max()
            .is_some_and(|m| e > m)
    });
    if !odd {
        v.extend(
            rows.iter()
                .filter(|r| {
                    r.0 > 0 && (before.is_some() || (!r.2.is_empty() && r.2.as_str() < today))
                })
                .map(|r| (r.0, r.1))
                .filter(|n| *n > after && before.is_none_or(|b| *n < b)),
        );
    }
    if let Some(b) = before.filter(|b| b.0 == after.0) {
        v.extend((after.1 + 1..b.1).map(|e| (b.0, e)));
    }
    v.retain(|n| !there(*n));
    v.sort_unstable();
    v.dedup();
    v
}
fn named(v: &[(i32, i32)]) -> Option<Gap> {
    let ((s, e), (t, l)) = (*v.first()?, *v.last()?);
    let first = format!("S{s} E{e}");
    Some(Gap::Missing(
        match v.len() {
            1 => first,
            _ if s == t => format!("{first} to E{l}"),
            _ => format!("{first} to S{t} E{l}"),
        },
        v.len() > 1,
    ))
}
/// Everything in watching order, whether or not its drive is there.
fn whole(files: &[MediaFile], specials: bool) -> Vec<MediaFile> {
    order::single(files)
        .into_iter()
        .map(|s| s.f)
        .filter(|f| specials || !order::special(f) || f.place.is_some())
        .cloned()
        .collect()
}
/// What a queue leaves out between two steps of the whole line.
fn between(
    files: &[MediaFile],
    known: &Known,
    line: &[MediaFile],
    from: usize,
    to: usize,
) -> Option<Gap> {
    if let Some(f) = line[from + 1..to].iter().find(|f| !f.online && !f.watched) {
        return Some(Gap::Away(crate::player::label(f), f.folder_id));
    }
    let last = line[..=from].iter().rev().find_map(end)?;
    named(&missing(files, known, last, Some(regular(&line[to])?), ""))
}

pub fn next(files: &[MediaFile], known: &Known, specials: bool, today: &str) -> Next {
    let line = whole(files, specials);
    if line.is_empty() {
        return Next::default();
    }
    let (i, seen) = (resume_point(&line), latest(&line));
    let f = &line[i];
    if !line.iter().any(|f| f.online) {
        return Next::default();
    }
    if !f.online {
        return Next {
            play: line[i + 1..]
                .iter()
                .find(|f| f.online && !f.watched)
                .cloned(),
            gap: Some(Gap::Away(crate::player::label(f), f.folder_id)),
            done: false,
        };
    }
    let done = line.iter().all(|f| f.watched);
    let gap = match seen {
        Some(l) if done => line[..=l]
            .iter()
            .rev()
            .find_map(end)
            .and_then(|a| named(&missing(files, known, a, None, today))),
        Some(l) if i > l => between(files, known, &line, l, i),
        _ => None,
    };
    Next {
        play: Some(f.clone()),
        gap,
        done,
    }
}
/// For each step of a queue, what is left out in front of it.
pub fn gaps(
    files: &[MediaFile],
    known: &Known,
    specials: bool,
    queue: &[MediaFile],
) -> Vec<Option<Gap>> {
    let line = whole(files, specials);
    let at: Vec<Option<usize>> = queue
        .iter()
        .map(|q| line.iter().position(|f| f.id == q.id || order::same(f, q)))
        .collect();
    (0..queue.len())
        .map(|i| match (i.checked_sub(1).and_then(|p| at[p]), at[i]) {
            (Some(a), Some(b)) if a < b => between(files, known, &line, a, b),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(id: i64, s: i32, e: i32, watched: bool) -> MediaFile {
        MediaFile {
            id,
            folder_id: 1,
            kind: "episode".into(),
            season: Some(s),
            episode: Some(e),
            watched,
            last_watched: if watched { id } else { 0 },
            online: true,
            ..Default::default()
        }
    }
    fn rows(v: &[(i32, i32)]) -> Known {
        Known {
            rows: v
                .iter()
                .map(|(s, n)| {
                    (0..*n)
                        .map(|e| (*s, e + 1, format!("202{s}-01-{:02}", e + 1)))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
                .concat(),
            over: vec![],
        }
    }
    fn said(n: &Next) -> Option<String> {
        n.gap.as_ref().map(|g| words(g, "H Portable"))
    }
    const NOW: &str = "2026-06-01";
    #[test]
    fn a_missing_episode_is_named() {
        let v = [
            f(1, 1, 1, true),
            f(2, 1, 2, true),
            f(3, 1, 4, false),
            f(4, 1, 5, false),
        ];
        for r in [rows(&[(1, 5)]), Known::default()] {
            let n = next(&v, &r, false, NOW);
            assert_eq!(
                (n.play.as_ref().unwrap().id, said(&n).unwrap().as_str()),
                (3, "S1 E3 is next, but it isn't on your shelves.")
            );
        }
        // Only the list knows how a season ends or where the next one starts.
        let v = [f(1, 1, 1, true), f(2, 1, 2, true), f(3, 2, 2, false)];
        assert_eq!(
            said(&next(&v, &rows(&[(1, 4), (2, 3)]), false, NOW)).unwrap(),
            "S1 E3 to S2 E1 are next, but they aren't on your shelves."
        );
        assert!(next(&v, &Known::default(), false, NOW).gap.is_none());
        // Nothing is missing from the point of view of somebody who starts in the middle, or when a file holds two episodes.
        assert!(
            next(&[f(1, 3, 4, false)], &rows(&[(3, 9)]), false, NOW)
                .gap
                .is_none()
        );
        let two = MediaFile {
            episode_end: Some(3),
            ..f(2, 1, 2, true)
        };
        assert!(
            next(
                &[f(1, 1, 1, true), two, f(3, 1, 4, false)],
                &rows(&[(1, 4)]),
                false,
                NOW
            )
            .gap
            .is_none()
        );
    }
    #[test]
    fn an_unplugged_drive_is_named_and_skipped() {
        let mut v = [f(1, 1, 1, true), f(2, 1, 2, false), f(3, 1, 3, false)];
        v[1].online = false;
        v[1].folder_id = 7;
        let n = next(&v, &Known::default(), false, NOW);
        assert_eq!(
            (
                n.play.as_ref().unwrap().id,
                n.gap.clone(),
                said(&n).unwrap().as_str()
            ),
            (
                3,
                Some(Gap::Away("S1 E2".into(), 7)),
                "S1 E2 is next, but it's on H Portable, which isn't plugged in."
            )
        );
        v[2].online = false;
        let n = next(&v, &Known::default(), false, NOW);
        assert!(n.play.is_none() && n.gap.is_some());
        v[0].online = false;
        assert!(next(&v, &Known::default(), false, NOW).gap.is_none());
        // A second copy that is there will do.
        let w = [
            f(1, 1, 1, true),
            MediaFile {
                online: false,
                ..f(2, 1, 2, false)
            },
            f(5, 1, 2, false),
        ];
        let n = next(&w, &Known::default(), false, NOW);
        assert!(n.play.unwrap().id == 5 && n.gap.is_none());
    }
    #[test]
    fn caught_up() {
        let v = [f(1, 1, 1, true), f(2, 1, 2, true)];
        let n = next(&v, &rows(&[(1, 3)]), false, NOW);
        assert!(n.done);
        assert_eq!(
            said(&n).unwrap(),
            "S1 E3 is next, but it isn't on your shelves."
        );
        assert!(
            next(&v, &rows(&[(1, 3)]), false, "2021-01-03")
                .gap
                .is_none()
        );
        assert!(next(&v, &rows(&[(1, 2)]), false, NOW).gap.is_none());
        // Numbered straight through, while the list starts again with every season.
        let v = [f(1, 1, 12, true), f(2, 1, 13, true)];
        assert!(
            next(&v, &rows(&[(1, 12), (2, 12)]), false, NOW)
                .gap
                .is_none()
        );
    }
    #[test]
    fn the_queue_says_what_it_leaves_out() {
        let mut v = vec![
            f(1, 1, 1, false),
            f(2, 1, 2, false),
            f(3, 1, 3, false),
            f(4, 1, 5, false),
        ];
        v[1].online = false;
        let q = [v[0].clone(), v[2].clone(), v[3].clone()];
        assert_eq!(
            gaps(&v, &Known::default(), false, &q),
            [
                None,
                Some(Gap::Away("S1 E2".into(), 1)),
                Some(Gap::Missing("S1 E4".into(), false))
            ]
        );
    }
    #[test]
    fn watched_and_deleted_is_not_missing() {
        let mut v = vec![f(1, 1, 1, true), f(2, 1, 2, true), f(4, 1, 4, false)];
        let mut k = rows(&[(1, 5)]);
        assert!(next(&v, &k, false, NOW).gap.is_some());
        k.over = vec![(1, 3, 3)];
        let n = next(&v, &k, false, NOW);
        assert!(n.gap.is_none() && n.play.unwrap().id == 4);
        assert_eq!(gaps(&v, &k, false, &v), [None, None, None]);
        // Caught up, with the rest watched and deleted as one double episode; then only half of what follows was.
        v.pop();
        k.over = vec![(1, 3, 3), (1, 4, 5)];
        assert!(next(&v, &k, false, NOW).gap.is_none());
        k.over.pop();
        assert_eq!(
            said(&next(&v, &k, false, NOW)).unwrap(),
            "S1 E4 to E5 are next, but they aren't on your shelves."
        );
    }
    #[test]
    fn seen_on_a_drive_that_is_away() {
        let mut v = [
            f(9, 1, 2, true),
            f(3, 1, 3, true),
            f(4, 1, 4, true),
            f(5, 1, 5, false),
        ];
        for x in &mut v[1..3] {
            x.online = false;
        }
        let n = next(&v, &Known::default(), false, NOW);
        assert!(n.gap.is_none() && n.play.unwrap().id == 5);
        v[2].watched = false;
        v[2].last_watched = 0;
        assert_eq!(
            next(&v, &Known::default(), false, NOW).gap,
            Some(Gap::Away("S1 E4".into(), 1))
        );
    }
}
