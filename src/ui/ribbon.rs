//! Where everything sits in a show's order row, and what a drag over it means. Pure geometry: the page only draws it.
use crate::library::db::{MediaFile, Place};
use crate::library::order::{self, Step};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /** A run of episodes from one season. */
    Season,
    Film,
    Special,
    /** Several specials nobody placed, stacked. */
    Stack,
    /** Where a dragged card would land. */
    Slot,
}
/// `from` and `len` are steps of the line this was laid out from.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub kind: Kind,
    pub season: i32,
    pub file: i64,
    pub from: usize,
    pub len: usize,
    pub x: f32,
    pub w: f32,
    /** The season began in an earlier piece. */
    pub more: bool,
}

pub const CARD: f32 = 92.0;
pub const GAP: f32 = 8.0;
/// Space inside a season's block on either side of its episodes.
pub const PAD: f32 = 12.0;
const LEAST: f32 = 64.0;
/// This many specials in a row, none of them placed, are shown as one stack.
const STACK: usize = 4;

/// The line in pieces, `width` wide if it fits: the seasons share what the cards leave, by their episodes. `slot` leaves room in front of that step.
pub fn layout(line: &[Step], slot: Option<usize>, width: f32) -> Vec<Piece> {
    let mut v: Vec<Piece> = vec![];
    let mut i = 0;
    let mut slot = slot;
    let piece = |kind, season, file, from, len| Piece {
        kind,
        season,
        file,
        from,
        len,
        x: 0.0,
        w: 0.0,
        more: false,
    };
    while i <= line.len() {
        if slot == Some(i) {
            v.push(piece(Kind::Slot, 0, 0, i, 0));
            slot = None;
            continue;
        }
        let Some(f) = line.get(i).map(|s| s.f) else {
            break;
        };
        let most = slot.map_or(line.len(), |s| if s > i { s } else { line.len() });
        let run = |same: &dyn Fn(&MediaFile) -> bool| {
            line[i..most].iter().take_while(|s| same(s.f)).count()
        };
        let bare = |f: &MediaFile| order::special(f) && f.place.is_none();
        let p = if f.kind == "movie" {
            piece(Kind::Film, 0, f.id, i, 1)
        } else if bare(f) && run(&bare) >= STACK {
            piece(Kind::Stack, 0, f.id, i, run(&bare))
        } else if order::special(f) {
            piece(Kind::Special, 0, f.id, i, 1)
        } else {
            piece(
                Kind::Season,
                f.season.unwrap_or(1),
                0,
                i,
                run(&|x| !order::loose(x) && x.season == f.season),
            )
        };
        i += p.len;
        v.push(p);
    }
    let eps: usize = v
        .iter()
        .filter(|p| p.kind == Kind::Season)
        .map(|p| p.len)
        .sum();
    let seasons = v.iter().filter(|p| p.kind == Kind::Season).count() as f32;
    let free = (width
        - GAP * v.len().saturating_sub(1) as f32
        - CARD * (v.len() as f32 - seasons)
        - LEAST * seasons)
        .max(0.0)
        / eps.max(1) as f32;
    let mut x = 0.0;
    let mut last = 0;
    for p in &mut v {
        p.x = x;
        p.w = if p.kind == Kind::Season {
            LEAST + free * p.len as f32
        } else {
            CARD
        };
        if p.kind == Kind::Season {
            p.more = p.season == last;
            last = p.season;
        }
        x += p.w + GAP;
    }
    v
}
pub fn width(v: &[Piece]) -> f32 {
    v.last().map_or(0.0, |p| p.x + p.w)
}

/// The piece under `x`, or the nearest one.
pub fn under(v: &[Piece], x: f32) -> Option<&Piece> {
    v.iter().find(|p| x < p.x + p.w + GAP / 2.0).or(v.last())
}
/// The episode of a season's piece that is under `x`, as a step of the line.
pub fn step(p: &Piece, x: f32) -> usize {
    if p.kind != Kind::Season {
        return p.from;
    }
    p.from
        + (((x - p.x - PAD) / (p.w - 2.0 * PAD).max(1.0) * p.len as f32).max(0.0) as usize)
            .min(p.len.saturating_sub(1))
}
/// The step that something let go at `x` goes in front of.
pub fn drop_at(v: &[Piece], x: f32) -> usize {
    let Some(p) = under(v, x) else { return 0 };
    match p.kind {
        Kind::Slot => p.from,
        // Near the ends of a season it goes beside it, so the gap between two seasons is easy to hit.
        Kind::Season => {
            p.from
                + ((x - p.x - PAD) / (p.w - 2.0 * PAD).max(1.0) * p.len as f32)
                    .round()
                    .clamp(0.0, p.len as f32) as usize
        }
        _ => p.from + if x > p.x + p.w / 2.0 { p.len } else { 0 },
    }
}

/// A film or special being dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    pub file: i64,
    pub at: usize,
}
/// The line without what is being dragged, in the order that `Drag::at` counts in.
pub fn without<'a>(files: &'a [MediaFile], id: i64) -> Vec<Step<'a>> {
    order::single(files)
        .into_iter()
        .filter(|s| s.f.id != id)
        .collect()
}
pub fn landing(files: &[MediaFile], d: Drag) -> Place {
    order::spot(&without(files, d.file), d.at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::order::tests::{ep, film};
    fn show() -> Vec<MediaFile> {
        let mut v: Vec<MediaFile> = (1..=3)
            .flat_map(|s| {
                (1..=6).map(move |e| {
                    ep(
                        i64::from(s * 10 + e),
                        s,
                        e,
                        &format!("20{}-01-0{e}", 18 + s),
                    )
                })
            })
            .collect();
        v.push(film(90, "The Long Thaw", 2020, "2020-06-01"));
        v
    }
    fn kinds(v: &[Piece]) -> Vec<(Kind, i32, usize)> {
        v.iter().map(|p| (p.kind, p.season, p.len)).collect()
    }

    #[test]
    fn seasons_with_a_film_between() {
        let v = show();
        let l = order::single(&v);
        let p = layout(&l, None, 1000.0);
        assert_eq!(
            kinds(&p),
            [
                (Kind::Season, 1, 6),
                (Kind::Season, 2, 6),
                (Kind::Film, 0, 1),
                (Kind::Season, 3, 6)
            ]
        );
        assert!(p.windows(2).all(|w| w[1].x >= w[0].x + w[0].w) && width(&p) <= 1000.0);
        // Too narrow: nothing gets thinner than it can be read, the row just grows longer.
        assert!(width(&layout(&l, None, 100.0)) > 100.0);
    }
    #[test]
    fn seasons_fill_the_row() {
        let v = show();
        let l = order::single(&v);
        for w in [800.0, 1840.0, 3760.0] {
            assert!((width(&layout(&l, None, w)) - w).abs() < 0.1);
        }
        assert!((width(&layout(&l[..6], None, 1840.0)) - 1840.0).abs() < 0.1);
    }
    #[test]
    fn a_drop_inside_a_season_splits_it() {
        let v = show();
        let l = without(&v, 90);
        let p = layout(&l, Some(9), 1000.0);
        assert_eq!(
            kinds(&p),
            [
                (Kind::Season, 1, 6),
                (Kind::Season, 2, 3),
                (Kind::Slot, 0, 0),
                (Kind::Season, 2, 3),
                (Kind::Season, 3, 6)
            ]
        );
        assert!(p[3].more && !p[1].more && !p[4].more);
        assert_eq!(
            landing(&v, Drag { file: 90, at: 9 }),
            Place {
                season: 2,
                episode: 3,
                rank: 0.0
            }
        );
    }
    /// Sweeping across the row reaches every spot, in order, and what it says is where it lands.
    #[test]
    fn every_spot_can_be_reached() {
        let v = show();
        let l = without(&v, 90);
        let p = layout(&l, None, 1000.0);
        let mut seen = vec![];
        for x in 0..=1000 {
            let at = drop_at(&p, x as f32);
            if seen.last() != Some(&at) {
                seen.push(at);
            }
        }
        assert_eq!(seen, (0..=18).collect::<Vec<_>>());
        for at in 0..=18 {
            let mut w = v.clone();
            w.last_mut().unwrap().place = Some(landing(&v, Drag { file: 90, at }));
            assert_eq!(
                order::single(&w).iter().position(|s| s.f.id == 90),
                Some(at)
            );
        }
    }
    #[test]
    fn holding_still_over_the_slot_keeps_it() {
        let v = show();
        let l = without(&v, 90);
        let p = layout(&l, Some(9), 1000.0);
        let s = p.iter().find(|p| p.kind == Kind::Slot).unwrap();
        for x in [1.0, 40.0, 91.0] {
            assert_eq!(drop_at(&p, s.x + x), 9);
        }
    }
    #[test]
    fn many_loose_specials_are_stacked() {
        let mut v = show();
        for e in 1..=5 {
            v.push(ep(100 + i64::from(e), 0, e, ""));
        }
        assert_eq!(
            kinds(&layout(&order::single(&v), None, 1000.0)).last(),
            Some(&(Kind::Stack, 0, 5))
        );
        v.last_mut().unwrap().place = Some(Place {
            season: 1,
            episode: 6,
            rank: 0.0,
        });
        assert_eq!(
            kinds(&layout(&order::single(&v), None, 1000.0))[1],
            (Kind::Special, 0, 1)
        );
    }
}
