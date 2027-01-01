//! A drive drawn as a cabinet: every title is a spine as wide as the room it takes. Pure geometry, like `ribbon`.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Book {
    pub entry: i64,
    pub size: i64,
}
/// One spine. A big title is several volumes; entry 0 is a box with files that aren't on any shelf.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spine {
    pub entry: i64,
    pub volume: usize,
    pub of: usize,
    pub row: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Case {
    pub spines: Vec<Spine>,
    /** The boards' y, from the bottom one up. */
    pub boards: Vec<f32>,
}

const THIN: f32 = 5.0;
const THICK: f32 = 38.0;
const BOX: f32 = 64.0;
const MOST: usize = 10;

/// Something between 0 and 1 that stays the same for a title.
fn vary(entry: i64, volume: usize) -> f32 {
    let h = (entry as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (volume as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    ((h ^ (h >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9) >> 40) as f32 / (1u32 << 24) as f32
}
/// Cuts `w` into volumes no thicker than `most`.
fn cut(entry: i64, w: f32, most: f32) -> Vec<(i64, usize, usize, f32)> {
    let n = (w / most).ceil().max(1.0) as usize;
    (0..n).map(|v| (entry, v, n, w / n as f32)).collect()
}

/// Fills a cabinet of `w` by `h` from the bottom up, so that it looks as full as the drive is. `other` is the room taken by everything that isn't a title.
pub fn fill(books: &[Book], other: i64, total: i64, w: f32, h: f32) -> Case {
    let used = other + books.iter().map(|b| b.size).sum::<i64>();
    let total = total.max(used).max(1) as f32;
    // Few titles get tall shelves, many get more and lower ones, so that every spine has some width.
    let rows = (4..MOST)
        .find(|k| {
            let px = *k as f32 * w / total;
            books.iter().filter(|b| b.size as f32 * px >= THIN).count() * 10 >= books.len() * 9
        })
        // Where even that is no use, it's something between, as long as spines at their thinnest don't make the drive look fuller than it is.
        .or_else(|| {
            (6..MOST).find(|k| {
                let room = *k as f32 * w;
                let px = room / total;
                other as f32 * px
                    + books
                        .iter()
                        .map(|b| (b.size as f32 * px).max(THIN))
                        .sum::<f32>()
                    <= room * (used as f32 / total + 0.1)
            })
        })
        .unwrap_or(MOST);
    let mut squeeze = 1.0;
    loop {
        let px = rows as f32 * w / total * squeeze;
        let mut v = if other > 0 {
            cut(0, other as f32 * px, BOX)
        } else {
            vec![]
        };
        v.retain(|b| b.3 >= 3.0);
        for b in books {
            v.extend(cut(
                b.entry,
                (b.size as f32 * px).max(THIN * squeeze),
                THICK,
            ));
        }
        if let Some(c) = place(&v, rows, w, h) {
            return c;
        }
        squeeze *= 0.94; // thin titles were widened, or shelves ended early
    }
}
fn place(v: &[(i64, usize, usize, f32)], rows: usize, w: f32, h: f32) -> Option<Case> {
    let each = h / rows as f32;
    let boards: Vec<f32> = (0..rows).map(|r| h - each * r as f32).collect();
    let (mut row, mut x, mut spines) = (0, 0.0, vec![]);
    for &(entry, volume, of, sw) in v {
        if x + sw > w + 0.5 {
            row += 1;
            x = 0.0;
        }
        if row >= rows {
            return None;
        }
        // Volumes of one title are the same height, as they would be on a shelf.
        let tall = (each - 6.0)
            * if entry == 0 {
                0.62
            } else {
                0.74 + 0.24 * vary(entry, 0)
            };
        spines.push(Spine {
            entry,
            volume,
            of,
            row,
            x,
            y: boards[row] - tall,
            w: sw,
            h: tall,
        });
        x += sw;
    }
    Some(Case { spines, boards })
}

/// The spine a step in one direction leads to, by index. Each spine comes with the x its cabinet starts at.
pub fn toward(all: &[(f32, Spine)], from: usize, key: &str) -> Option<usize> {
    let mid = |i: usize| {
        let (x, s) = &all[i];
        (x + s.x + s.w / 2.0, s.y + s.h)
    };
    let (x, y) = mid(from);
    let me = &all[from];
    all.iter()
        .enumerate()
        .filter(|(i, (cx, s))| s.entry != 0 && *i != from && (s.entry != me.1.entry || *cx != me.0))
        .filter_map(|(i, _)| {
            let (a, b) = mid(i);
            let (dx, dy) = (a - x, b - y);
            let (along, aside) = match key {
                "left" => (-dx, dy.abs()),
                "right" => (dx, dy.abs()),
                "up" => (-dy, dx.abs()),
                _ => (dy, dx.abs()),
            };
            (along > 0.5).then_some((i, along + aside * 4.0))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn books(n: i64, size: i64) -> Vec<Book> {
        (1..=n)
            .map(|i| Book {
                entry: i,
                size: size + i % 7 * size / 5,
            })
            .collect()
    }
    fn sound(c: &Case, w: f32, h: f32) {
        for s in &c.spines {
            assert!(
                s.x >= 0.0 && s.x + s.w <= w + 1.0 && s.y >= 0.0 && s.y + s.h <= h + 0.1,
                "{s:?}"
            );
        }
        for p in c.spines.windows(2) {
            assert!(p[1].row > p[0].row || p[1].x + 0.01 >= p[0].x + p[0].w);
        }
    }
    fn area(c: &Case, w: f32) -> f32 {
        c.spines.iter().map(|s| s.w).sum::<f32>() / (w * c.boards.len() as f32)
    }

    #[test]
    fn looks_as_full_as_the_drive_is() {
        for (n, total, other) in [(40, 1000, 0), (12, 400, 100), (300, 4000, 200)] {
            let b = books(n, 6);
            let used = other + b.iter().map(|b| b.size).sum::<i64>();
            let c = fill(&b, other, total, 220.0, 420.0);
            sound(&c, 220.0, 420.0);
            let (is, want) = (area(&c, 220.0), used as f32 / total as f32);
            assert!((is - want).abs() < 0.12, "{n}: {is} instead of {want}");
        }
    }
    #[test]
    fn a_full_drive_and_an_empty_one_both_fit() {
        for n in [0, 1, 30, 500, 1500] {
            let b = books(n, 10);
            let used: i64 = b.iter().map(|b| b.size).sum();
            let c = fill(&b, 5, used + 5, 200.0, 400.0);
            sound(&c, 200.0, 400.0);
            for x in &b {
                assert!(c.spines.iter().any(|s| s.entry == x.entry));
            }
        }
        assert!(fill(&[], 0, 0, 200.0, 400.0).spines.is_empty());
    }
    #[test]
    fn big_titles_are_sets_of_volumes() {
        let c = fill(
            &[
                Book {
                    entry: 1,
                    size: 500,
                },
                Book { entry: 2, size: 20 },
            ],
            0,
            1000,
            200.0,
            400.0,
        );
        let one: Vec<&Spine> = c.spines.iter().filter(|s| s.entry == 1).collect();
        assert!(
            one.len() >= 10
                && one
                    .iter()
                    .all(|s| s.w <= THICK && s.h == one[0].h && s.of == one.len())
        );
    }
    #[test]
    fn arrows_reach_every_title() {
        let b = books(60, 10);
        let c = fill(&b, 0, 1500, 200.0, 400.0);
        let all: Vec<(f32, Spine)> = [0.0, 240.0]
            .iter()
            .flat_map(|x| c.spines.iter().map(move |s| (*x, s.clone())))
            .collect();
        let (mut seen, mut next) = (std::collections::HashSet::from([0usize]), vec![0usize]);
        while let Some(i) = next.pop() {
            for k in ["left", "right", "up", "down"] {
                if let Some(j) = toward(&all, i, k) {
                    if seen.insert(j) {
                        next.push(j);
                    }
                }
            }
        }
        let titles: std::collections::HashSet<(i64, bool)> = seen
            .iter()
            .map(|i| (all[*i].1.entry, all[*i].0 > 0.0))
            .collect();
        assert_eq!(titles.len(), 120);
    }
}
