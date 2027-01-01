//! What Vitrine learned from matches made by hand: which title a name stands for, so that files like it are recognised without asking again.
use crate::library::db::{Db, now};
use crate::library::parse::{
    Kind, Parsed, clean_title, key, marker, named, parse, season_of, split, words, year_of,
};
use crate::online::meta::Meta;
use anyhow::Result;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::LazyLock;

/// "Hoshi S2", "Hoshi Season 2" and "Hoshi 2nd Season".
static SEASON_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)[ ._-]+(?:(?:s|season[ ._]*)(\d{1,2})|(\d{1,2})(?:st|nd|rd|th)[ ._]+season)[ ._-]*$",
    )
    .unwrap()
});
/// What can stand between a title and the number of an episode.
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[ ._-]+(?:e|eps?|episodes?|no|part|pt|ch|#)?[ ._#-]*$").unwrap()
});
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());
static FILM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:movie|film)\b").unwrap());
/// Words that say nothing about which title it is.
const PLAIN: &[&str] = &[
    "0", "s", "e", "s0e0", "ep", "episode", "season", "part", "video", "film", "movie", "eng",
    "english", "sub", "dub", "raw",
];

/// A title picked by hand.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    pub provider: String,
    pub id: String,
    pub kind: String,
    pub title: String,
    pub year: Option<i32>,
    pub tvdb: Option<i64>,
    pub tmdb: Option<i64>,
}
impl Known {
    pub fn new(m: &Meta, kind: &str) -> Self {
        Self {
            provider: m.provider.clone(),
            id: m.id.clone(),
            kind: kind.into(),
            title: m.title.clone(),
            year: m.year,
            tvdb: m.tvdb,
            tmdb: m.tmdb,
        }
    }
    fn show(&self) -> bool {
        self.kind == "show"
    }
    /// AniList counts every season as a title of its own.
    fn by_season(&self) -> bool {
        self.provider == "AniList"
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Number {
    season: i32,
    episode: i32,
    to: Option<i32>,
}
/// One way to remember a name, and the episode it would be then.
#[derive(Debug, Clone, PartialEq)]
struct Clue {
    name: String,
    number: Option<Number>,
    /** The name with its season left in. */
    full: bool,
}

fn lead(s: &str) -> String {
    let k = key(&clean_title(s));
    match year_of(&format!(" {s}")) {
        Some(y) if !k.is_empty() => format!("{k} {y}"),
        _ => k,
    }
}
fn letters(s: &str) -> usize {
    s.matches(char::is_alphabetic).count()
}

/// Numbers in a name that can be an episode: where they start and end, and what they are. Years are left out.
fn runs(t: &str) -> Vec<(usize, usize, i32)> {
    DIGITS
        .find_iter(t)
        .filter(|m| m.len() <= 4)
        .filter_map(|m| Some((m.start(), m.end(), m.as_str().parse().ok()?)))
        .filter(|r| !(1900..2100).contains(&r.2))
        .collect()
}
/// "2 05" is season 2, episode 5.
fn paired(t: &str, r: &[(usize, usize, i32)], i: usize) -> bool {
    r.get(i + 1).is_some_and(|n| {
        (1..=30).contains(&r[i].2) && t[r[i].1..n.0].chars().all(|c| matches!(c, ' ' | '-' | '_'))
    })
}
fn number(t: &str, r: &[(usize, usize, i32)], i: usize) -> Number {
    if paired(t, r, i) {
        Number {
            season: r[i].2,
            episode: r[i + 1].2,
            to: None,
        }
    } else {
        Number {
            season: 1,
            episode: r[i].2,
            to: None,
        }
    }
}

/// The name in front of an episode's number: as it is, and without a season at its end.
fn leads(text: &str, number: Option<Number>) -> Vec<Clue> {
    let whole = lead(text);
    if letters(&whole) < 2 {
        return vec![];
    }
    let mut out = vec![Clue {
        name: format!("# {whole}"),
        number,
        full: true,
    }];
    let t = words(text);
    if let Some(c) = SEASON_TAIL.captures(&t) {
        let short = lead(&t[..c.get(0).map_or(0, |m| m.start())]);
        let s = c
            .get(1)
            .or_else(|| c.get(2))
            .and_then(|m| m.as_str().parse().ok());
        if let (Some(s), true) = (s, letters(&short) >= 2) {
            out.push(Clue {
                name: format!("# {short}"),
                number: number.map(|n| {
                    if n.season == 1 {
                        Number { season: s, ..n }
                    } else {
                        n
                    }
                }),
                full: false,
            });
        }
    }
    out
}
/// Ways to read a name whose number isn't marked as an episode, the longest title first.
fn loose(text: &str) -> Vec<Clue> {
    if year_of(text).is_some() || FILM.is_match(text) {
        return vec![];
    }
    let t = words(text);
    let r = runs(&t);
    (0..r.len())
        .rev()
        .filter_map(|i| {
            let name = lead(&LINK.replace(&t[..r[i].0], ""));
            (letters(&name) >= 3).then(|| Clue {
                name: format!("# {name}"),
                number: Some(number(&t, &r, i)),
                full: true,
            })
        })
        .collect()
}
/// The whole name with its numbers left open, for names that begin with the number.
fn template(text: &str, own: Option<Number>) -> Option<Clue> {
    let t = words(text);
    let r = runs(&t);
    if own.is_none()
        && (year_of(text).is_some()
            || FILM.is_match(text)
            || r.first().is_none_or(|r| letters(&t[..r.0]) >= 3))
    {
        return None;
    }
    let name = key(&DIGITS.replace_all(&t, "0"));
    let says: usize = name
        .split(' ')
        .filter(|w| !PLAIN.contains(w))
        .map(letters)
        .sum();
    let number = own.or_else(|| (!r.is_empty()).then(|| number(&t, &r, 0)))?;
    (says >= 3).then(|| Clue {
        name: format!("= {name}"),
        number: Some(number),
        full: true,
    })
}
/// The number of a file in a folder that carries the title, such as "05.mkv".
fn inside(stem: &str, dirs: &[&str]) -> Option<Number> {
    let dir = named(dirs)?;
    if year_of(stem).is_some() || FILM.is_match(stem) {
        return None;
    }
    let t = words(stem);
    let r = runs(&t);
    let first = r.first()?;
    let name = lead(&LINK.replace(&format!(" {}", &t[..first.0]), ""));
    (name.is_empty() || leads(dir, None).iter().any(|c| c.name[2..] == name)).then(|| {
        let n = number(&t, &r, 0);
        Number {
            season: season_of(dirs)
                .filter(|_| n.season == 1)
                .unwrap_or(n.season),
            ..n
        }
    })
}
/// Every way to recognise an episode by its name, the surest first.
fn clues(rel: &str, p: &Parsed) -> Vec<Clue> {
    let (dirs, stem) = split(rel);
    let dir = named(&dirs);
    let text = dir.unwrap_or(stem);
    let own = p.episode.map(|e| Number {
        season: p.season.unwrap_or(1),
        episode: e,
        to: p.episode_end,
    });
    let mark = marker(text, true);
    let own = own.or_else(|| {
        mark.as_ref().map(|m| Number {
            season: m.season.unwrap_or(1),
            episode: m.ep,
            to: m.to,
        })
    });
    let mut out = match (&mark, dir) {
        (Some(m), _) => leads(&text[..m.start], own),
        (None, Some(d)) => {
            let n = own.or_else(|| inside(stem, &dirs));
            let mut v = leads(d, n);
            if n.is_none() {
                v.extend(loose(d));
            }
            v
        }
        _ => loose(stem),
    };
    out.extend(template(text, own));
    out
}
fn dated(p: &Parsed) -> String {
    match p.year {
        Some(y) => format!("{} {y}", key(&p.entry)),
        None => key(&p.entry),
    }
}
fn exact(p: &Parsed, name: &str) -> String {
    format!(
        "{} {name}",
        if p.entry_kind == "movie" {
            "film"
        } else {
            p.entry_kind
        }
    )
}

/// The names to remember once a file is known to belong to this title.
fn lessons(rel: &str, kind: Kind, k: &Known) -> Vec<String> {
    let p = parse(rel, kind);
    let mut out = vec![exact(&p, &dated(&p))];
    if !k.show() || kind == Kind::Movies {
        return out;
    }
    let (dirs, stem) = split(rel);
    let dir = named(&dirs);
    let text = dir.unwrap_or(stem);
    let mark = marker(text, true);
    let front = |t: &str| {
        let v = leads(t, None);
        if k.by_season() {
            v.into_iter().next()
        } else {
            v.into_iter().last()
        }
        .map(|c| c.name)
    };
    let all = clues(rel, &p);
    let numbered = p.episode.is_some() || inside(stem, &dirs).is_some();
    let one = match (&mark, dir) {
        (Some(m), _) => front(&text[..m.start]),
        (None, Some(d)) if numbered => front(d),
        _ => pick(text, &all, k).or_else(|| dir.and_then(front)),
    };
    // A name that begins with the number is remembered whole.
    out.extend(one.or_else(|| {
        all.iter()
            .all(|c| c.name.starts_with('='))
            .then(|| all.first().map(|c| c.name.clone()))
            .flatten()
    }));
    out
}
/// Of several numbers, the one that is the episode: the first that isn't part of the title.
fn pick(text: &str, v: &[Clue], k: &Known) -> Option<String> {
    let t = words(text);
    let r = runs(&t);
    let title = key(&k.title);
    let has: Vec<i32> = DIGITS
        .find_iter(&title)
        .filter_map(|m| m.as_str().parse().ok())
        .collect();
    let i = r.iter().position(|x| !has.contains(&x.2))?;
    let i = if k.by_season() && paired(&t, &r, i) {
        i + 1
    } else {
        i
    };
    let name = format!("# {}", lead(&LINK.replace(&t[..r[i].0], "")));
    v.iter().any(|c| c.name == name).then_some(name)
}

const COLUMNS: &str = "provider,provider_id,kind,title,year,tvdb,tmdb";
fn look_up(c: &Connection, name: &str) -> Result<Option<Known>> {
    Ok(
        c.prepare_cached(&format!("SELECT {COLUMNS} FROM names WHERE name=?1"))?
            .query_row([name], |r| {
                Ok(Known {
                    provider: r.get(0)?,
                    id: r.get(1)?,
                    kind: r.get(2)?,
                    title: r.get(3)?,
                    year: r.get(4)?,
                    tvdb: r.get(5)?,
                    tmdb: r.get(6)?,
                })
            })
            .optional()?,
    )
}
/// The title picked by hand for a name like this one, by which name it was remembered, and the episode it is.
fn recall(
    c: &Connection,
    rel: &str,
    kind: Kind,
    p: &Parsed,
) -> Result<Option<(Known, String, Option<Number>)>> {
    let mut same = None;
    let name = exact(p, &dated(p));
    if let Some(k) = look_up(c, &name)? {
        same = Some((k, name, None));
    }
    // "Amber Road" was matched to the one of 1999, and this is "Amber Road (1999)".
    else if p.year.is_some() {
        let name = exact(p, &key(&p.entry));
        same = look_up(c, &name)?
            .filter(|k| k.year == p.year)
            .map(|k| (k, name, None));
    }
    if same.as_ref().is_some_and(|s| !s.0.show()) || kind == Kind::Movies {
        return Ok(same);
    }
    for x in clues(rel, p) {
        if let Some(k) = look_up(c, &x.name)?.filter(|k| k.show() && (x.full || !k.by_season())) {
            return Ok(Some((k, x.name, x.number)));
        }
    }
    Ok(same)
}

/// Where a file belongs, and the name it was recognised by if that wasn't its own title.
pub struct Spot {
    pub entry: i64,
    pub p: Parsed,
    pub by: Option<(String, String)>,
}
/// Finds or makes the entry for a file. A title picked by hand for a name like this one comes first.
pub fn place(c: &Connection, tab: i64, rel: &str, kind: Kind) -> Result<Spot> {
    let mut p = parse(rel, kind);
    if kind != Kind::Plain {
        if let Some((k, name, n)) = recall(c, rel, kind, &p)? {
            let own = entry_called(c, tab, &dated(&p))?;
            // A title that is matched already keeps its files, whatever the same name means on another shelf.
            if own.is_none_or(|e| {
                is_same(c, e, &k).unwrap_or(false) || is_open(c, e).unwrap_or(false)
            }) {
                number_it(&mut p, n, &k);
                let entry = home(c, tab, &p, &k, own)?;
                return Ok(Spot {
                    entry,
                    by: (own != Some(entry)).then_some((name, k.title)),
                    p,
                });
            }
        }
    }
    Ok(Spot {
        entry: crate::library::scan::upsert_entry(c, tab, &p)?,
        p,
        by: None,
    })
}
fn number_it(p: &mut Parsed, n: Option<Number>, k: &Known) {
    if !k.show() {
        return;
    }
    p.entry_kind = "show";
    if let Some(n) = n.filter(|_| p.file_kind != "extra") {
        if p.file_kind != "episode" {
            p.file_kind = "episode";
            p.title.clear();
        }
        p.season = Some(n.season);
        p.episode = Some(n.episode);
        p.episode_end = n.to;
    }
}
fn entry_called(c: &Connection, tab: i64, key: &str) -> Result<Option<i64>> {
    Ok(c.query_row(
        "SELECT id FROM entries WHERE tab_id=?1 AND key=?2",
        params![tab, key],
        |r| r.get(0),
    )
    .optional()?)
}
fn is_open(c: &Connection, entry: i64) -> Result<bool> {
    Ok(c.query_row(
        "SELECT match IN ('none','review') FROM entries WHERE id=?1",
        [entry],
        |r| r.get(0),
    )?)
}
const SAME: &str = "((provider=?2 AND provider_id=?3) OR (?4 IS NOT NULL AND tvdb=?4) OR (?5 IS NOT NULL AND tmdb=?5)) AND kind=?6 AND match!='review'";
fn is_same(c: &Connection, entry: i64, k: &Known) -> Result<bool> {
    Ok(c.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM entries WHERE id=?1 AND {SAME})"),
        params![entry, k.provider, k.id, k.tvdb, k.tmdb, k.kind],
        |r| r.get(0),
    )?)
}
/// The entry on this shelf that is the same show, with the most files if there are several.
fn twin(c: &Connection, tab: i64, k: &Known, but: i64) -> Result<Option<i64>> {
    if !k.show() {
        return Ok(None);
    }
    Ok(c.query_row(&format!("SELECT id FROM entries WHERE tab_id=?1 AND {SAME} AND id!=?7 ORDER BY (SELECT COUNT(*) FROM files WHERE entry_id=entries.id AND missing=0) DESC,id LIMIT 1"), params![tab, k.provider, k.id, k.tvdb, k.tmdb, k.kind, but], |r| r.get(0)).optional()?)
}
fn home(c: &Connection, tab: i64, p: &Parsed, k: &Known, own: Option<i64>) -> Result<i64> {
    if let Some(e) = own {
        if is_same(c, e, k)? {
            return Ok(e);
        }
    }
    if let Some(e) = twin(c, tab, k, 0)? {
        return Ok(e);
    }
    // Its details are fetched by number when titles are looked up next.
    let named = if k.show() {
        match k.year {
            Some(y) => format!("{} {y}", key(&k.title)),
            None => key(&k.title),
        }
    } else {
        dated(p)
    };
    let own = match own {
        Some(e) => Some(e),
        None => entry_called(c, tab, &named)?,
    };
    let id = match own {
        Some(e) if is_open(c, e)? => e,
        taken => {
            let key = if taken.is_some() {
                format!("{named} {} {}", k.provider, k.id)
            } else {
                named
            };
            c.execute(
                "INSERT INTO entries(tab_id,key,title,sort_title,kind) VALUES(?1,?2,?3,?3,?4)",
                params![tab, key, k.title, k.kind],
            )?;
            c.last_insert_rowid()
        }
    };
    c.execute("UPDATE entries SET title=?2,sort_title=?3,year=?4,kind=?5,match='none',provider=?6,provider_id=?7,tvdb=?8,tmdb=?9,tried=0 WHERE id=?1", params![id, k.title, crate::library::parse::sort_key(&k.title), k.year, k.kind, k.provider, k.id, k.tvdb, k.tmdb])?;
    Ok(id)
}
/// Moves a file to the entry it belongs to, with the numbers its name gives it.
pub fn assign(c: &Connection, file: i64, s: &Spot) -> Result<()> {
    let p = &s.p;
    c.execute("UPDATE files SET entry_id=?2,kind=?3,season=?4,episode=?5,episode_end=?6,title=?7,year=?8,source=?9 WHERE id=?1", params![file, s.entry, p.file_kind, p.season, p.episode, p.episode_end, p.title, p.file_year, p.source])?;
    crate::library::history::moved(c, file)
}

fn remember(c: &Connection, names: &[String], k: &Known) -> Result<()> {
    for n in names {
        c.execute(
            &format!(
                "INSERT OR REPLACE INTO names(name,{COLUMNS},at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)"
            ),
            params![
                n,
                k.provider,
                k.id,
                k.kind,
                k.title,
                k.year,
                k.tvdb,
                k.tmdb,
                now()
            ],
        )?;
    }
    Ok(())
}
type Row = (i64, String);
fn rows(c: &Connection, sql: &str, id: i64) -> Result<Vec<Row>> {
    let mut s = c.prepare(sql)?;
    let v = s
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(v)
}
fn files_of(c: &Connection, entry: i64) -> Result<Vec<Row>> {
    rows(c, "SELECT id,rel FROM files WHERE entry_id=?1", entry)
}
fn shelf_of(c: &Connection, entry: i64) -> Result<(i64, Kind)> {
    Ok(c.query_row(
        "SELECT t.id,t.kind FROM entries e JOIN tabs t ON t.id=e.tab_id WHERE e.id=?1",
        [entry],
        |r| Ok((r.get(0)?, Kind::from_str(&r.get::<_, String>(1)?))),
    )?)
}
fn teach(c: &Connection, files: &[Row], kind: Kind, k: &Known) -> Result<Vec<String>> {
    let v: std::collections::BTreeSet<String> = files
        .iter()
        .flat_map(|(_, rel)| lessons(rel, kind, k))
        .collect();
    let v: Vec<_> = v.into_iter().collect();
    remember(c, &v, k)?;
    Ok(v)
}
/// Once: learns from the matches made by hand before this was remembered.
pub fn catch_up(c: &Connection) -> Result<()> {
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE k='names_learned')",
        [],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    let all: Vec<(i64, Known)> = {
        let mut s = c.prepare(&format!(
            "SELECT id,{COLUMNS} FROM entries WHERE match='manual' AND provider_id!=''"
        ))?;
        let v = s
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    Known {
                        provider: r.get(1)?,
                        id: r.get(2)?,
                        kind: r.get(3)?,
                        title: r.get(4)?,
                        year: r.get(5)?,
                        tvdb: r.get(6)?,
                        tmdb: r.get(7)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        v
    };
    for (id, k) in all {
        let kind = shelf_of(c, id)?.1;
        if kind != Kind::Plain {
            teach(c, &files_of(c, id)?, kind, &k)?;
        }
    }
    c.execute(
        "INSERT OR REPLACE INTO settings VALUES('names_learned','1')",
        [],
    )?;
    Ok(())
}

/// What came of learning from a match.
#[derive(Debug, Default, PartialEq)]
pub struct Learned {
    /** The entry that has the files now. */
    pub entry: i64,
    /** Files that came from other cards, or went to one. */
    pub moved: Vec<i64>,
    pub names: Vec<String>,
    /** Files got other numbers. */
    pub changed: bool,
}
/// Learns from a match made by hand, and brings what is on the shelf already in line with it. `still`: files must stay with their titles, as some are being moved.
pub fn learn(db: &Db, entry: i64, k: &Known, still: bool) -> Result<Learned> {
    let out = learn_in(&mut db.lock(), entry, k, still)?;
    db.prune()?;
    Ok(out)
}
fn learn_in(c: &mut Connection, entry: i64, k: &Known, still: bool) -> Result<Learned> {
    let t = c.transaction()?;
    let (tab, kind) = shelf_of(&t, entry)?;
    let mut out = Learned {
        entry,
        ..Default::default()
    };
    if kind == Kind::Plain {
        return Ok(out);
    }
    let files = files_of(&t, entry)?;
    out.names = teach(&t, &files, kind, k)?;
    if k.show()
        || !t.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE entry_id=?1 AND kind='episode')",
            [entry],
            |r| r.get(0),
        )?
    {
        t.execute(
            "UPDATE entries SET kind=?2 WHERE id=?1",
            params![entry, k.kind],
        )?;
    }
    if k.show() && !still {
        gather(&t, tab, kind, k, files, &mut out)?;
    }
    // From now on the title is also known by its number, whatever its files are called.
    for (id, _) in files_of(&t, out.entry)? {
        crate::library::history::moved(&t, id)?;
    }
    t.commit()?;
    Ok(out)
}
fn gather(
    t: &Connection,
    tab: i64,
    kind: Kind,
    k: &Known,
    files: Vec<Row>,
    out: &mut Learned,
) -> Result<()> {
    let from = out.entry;
    let mut spots = vec![];
    for (id, rel) in files {
        let mut p = parse(&rel, kind);
        let n = recall(t, &rel, kind, &p)?.and_then(|r| r.2);
        number_it(&mut p, n, k);
        spots.push((id, p));
    }
    if let Some(other) = twin(t, tab, k, from)? {
        // Two cards with the same episode are left as they are: they may be numbered differently.
        let mut s = t.prepare("SELECT EXISTS(SELECT 1 FROM files WHERE entry_id=?1 AND missing=0 AND kind='episode' AND season=?2 AND episode=?3)")?;
        let mut free = true;
        for (_, p) in spots.iter().filter(|x| x.1.file_kind == "episode") {
            free &= !s.query_row(params![other, p.season, p.episode], |r| r.get::<_, bool>(0))?;
        }
        if free {
            out.entry = other;
        }
    }
    for (id, p) in spots {
        out.changed |= !t.query_row(
            "SELECT season IS ?2 AND episode IS ?3 FROM files WHERE id=?1",
            params![id, p.season, p.episode],
            |r| r.get::<_, bool>(0),
        )?;
        assign(
            t,
            id,
            &Spot {
                entry: out.entry,
                p,
                by: None,
            },
        )?;
        if out.entry != from {
            out.moved.push(id);
        }
    }
    // Cards that nobody matched yet and whose names say the same.
    for (id, rel) in rows(
        t,
        "SELECT f.id,f.rel FROM files f JOIN entries e ON e.id=f.entry_id WHERE e.tab_id=?1 AND e.match IN ('none','review')",
        tab,
    )? {
        let mut p = parse(&rel, kind);
        let Some((x, name, n)) = recall(t, &rel, kind, &p)? else {
            continue;
        };
        if x == *k && out.names.contains(&name) {
            number_it(&mut p, n, k);
            assign(
                t,
                id,
                &Spot {
                    entry: out.entry,
                    p,
                    by: None,
                },
            )?;
            out.moved.push(id);
        }
    }
    crate::library::order::settle(t)
}

/// What the activity log needs to take it back.
pub fn undo_of(names: &[String], files: &[i64]) -> String {
    serde_json::json!({"op": "match", "names": names, "files": files}).to_string()
}
/// Forgets names, and gives the files that were recognised by them cards of their own again.
pub fn undo(db: &Db, v: &serde_json::Value) -> Result<String> {
    if crate::library::moving::now().is_some() || crate::library::moving::waiting() > 0 {
        anyhow::bail!("Wait until the move to another drive is done.");
    }
    forget(&mut db.lock(), v)?;
    db.prune()?;
    Ok("The match is forgotten, and the files have their own cards again.".into())
}
fn forget(c: &mut Connection, v: &serde_json::Value) -> Result<()> {
    let t = c.transaction()?;
    for n in v["names"].as_array().into_iter().flatten() {
        t.execute("DELETE FROM names WHERE name=?1", [n.as_str()])?;
    }
    for id in v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_i64)
    {
        let Some((tab, kind, rel)) = t.query_row("SELECT t.id,t.kind,f.rel FROM files f JOIN folders d ON d.id=f.folder_id JOIN tabs t ON t.id=d.tab_id WHERE f.id=?1", [id], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).optional()? else { continue };
        let p = parse(&rel, Kind::from_str(&kind));
        assign(
            &t,
            id,
            &Spot {
                entry: crate::library::scan::upsert_entry(&t, tab, &p)?,
                p,
                by: None,
            },
        )?;
    }
    crate::library::order::settle(&t)?;
    t.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    fn known(provider: &str, id: &str, kind: &str, title: &str, year: i32) -> Known {
        Known {
            provider: provider.into(),
            id: id.into(),
            kind: kind.into(),
            title: title.into(),
            year: Some(year),
            ..Default::default()
        }
    }
    fn learned(rel: &str, k: &Known) -> Vec<String> {
        lessons(rel, Kind::Mixed, k)[1..].to_vec()
    }
    /// The episode a file would be if this name had been learned.
    fn heard(rel: &str, name: &str) -> Option<(i32, i32)> {
        clues(rel, &parse(rel, Kind::Mixed))
            .into_iter()
            .find(|c| c.name == name)
            .and_then(|c| c.number)
            .map(|n| (n.season, n.episode))
    }

    #[test]
    fn one_file_teaches_the_rest() {
        let hoshi = known("TMDB", "7", "show", "Hoshi no Tomari", 2020);
        // What was matched, and a later file with the episode it is.
        for (a, b, want) in [
            (
                "Hoshi no Tomari 28 [1080p].mkv",
                "Hoshi no Tomari 29 [1080p].mkv",
                (1, 29),
            ),
            (
                "[Group] Hoshi no Tomari 28v2 (1080p) [ABCD1234].mkv",
                "[Other] Hoshi no Tomari - 29 (720p).mkv",
                (1, 29),
            ),
            (
                "Hoshi.no.Tomari.E05.1080p.WEB.x264.mkv",
                "Hoshi.no.Tomari.E06.720p.mkv",
                (1, 6),
            ),
            (
                "hoshi no tomari 2 05.mkv",
                "hoshi no tomari 3 01 eng.mkv",
                (3, 1),
            ),
            ("Hoshi S2 - 05.mkv", "Hoshi S3 - 01.mkv", (3, 1)),
            (
                "Hoshi 2nd Season - 05.mkv",
                "Hoshi 3rd Season - 02.mkv",
                (3, 2),
            ),
            ("28 - hoshi tomari.mkv", "29 - hoshi tomari.mkv", (1, 29)),
            (
                "S04E25 hoshi tomari eng.mp4",
                "S04E26 hoshi tomari eng.mp4",
                (4, 26),
            ),
            (
                "Hoshi.S01E05.1080p.WEB-GRP/hs105.mkv",
                "Hoshi.S01E06.1080p.WEB-GRP/hs106.mkv",
                (1, 6),
            ),
            (
                "Hoshi Tomari 28 [1080p]/video.mkv",
                "Hoshi Tomari 29 [1080p]/video.mkv",
                (1, 29),
            ),
            (
                "Hoshi Season 2/01.mkv",
                "Hoshi Season 2/02 - The Lamp.mkv",
                (2, 2),
            ),
            ("Hoshi/Season 02/01.mkv", "Hoshi/Season 03/04.mkv", (3, 4)),
            (
                "AX hoshi s4 ep 24 eng.mp4",
                "AX hoshi s4 ep 25 eng.mp4",
                (4, 25),
            ),
        ] {
            let l = learned(a, &hoshi);
            assert!(
                l.iter().any(|n| heard(b, n) == Some(want)),
                "{a} taught {l:?}, which doesn't know {b}"
            );
        }
    }
    #[test]
    fn numbers_in_titles_and_films_are_left_alone() {
        let ship = known("TMDB", "8", "show", "Harbour 13", 2020);
        assert_eq!(
            learned("harbour 13 02 the 3 wishes.mkv", &ship),
            ["# harbour 13"]
        );
        assert_eq!(
            heard("harbour 13 03 the 9 lamps.mkv", "# harbour 13"),
            Some((1, 3))
        );
        assert!(learned("Harbour 13.mkv", &ship).is_empty());
        // A film teaches only its own name, and one with a year is never an episode.
        assert_eq!(
            lessons(
                "Iron Road 2.mkv",
                Kind::Mixed,
                &known("TMDB", "9", "movie", "Iron Road 2", 2001)
            ),
            ["film iron road 2"]
        );
        assert!(
            clues(
                "Hoshi 2 (2023).mkv",
                &parse("Hoshi 2 (2023).mkv", Kind::Mixed)
            )
            .is_empty()
                && clues(
                    "Hoshi the Movie 2.mkv",
                    &parse("Hoshi the Movie 2.mkv", Kind::Mixed)
                )
                .is_empty()
        );
        for bare in ["28.mkv", "Episode 5.mkv", "AX 28 eng.mkv", "S01E05.mkv"] {
            assert!(learned(bare, &ship).is_empty(), "{bare}");
        }
        // AniList has each season as its own title, so the season stays in the name.
        assert_eq!(
            learned(
                "Hoshi S2 - 05.mkv",
                &known("AniList", "3", "show", "Hoshi 2", 2021)
            ),
            ["# hoshi s2"]
        );
    }

    fn library(n: &str, kind: &str) -> (Db, PathBuf, i64) {
        let d = std::env::temp_dir().join(format!("vitrine-names-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", kind).unwrap();
        db.add_folder(t, d.join("lib").to_str().unwrap(), 0, "")
            .unwrap();
        (db, d, t)
    }
    fn put(d: &std::path::Path, rel: &str) {
        let p = d.join("lib").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, rel).unwrap();
    }
    fn scan(db: &Db) {
        crate::library::scan::scan(db, None, |_| {}).unwrap();
    }
    type Card = (String, Vec<(Option<i32>, Option<i32>)>);
    /// Every card, with its files as season and episode.
    fn cards(db: &Db) -> Vec<Card> {
        let mut e = db.entries(None).unwrap();
        e.sort_by(|a, b| a.title.cmp(&b.title));
        e.into_iter()
            .map(|e| {
                (
                    e.title,
                    db.files(e.id)
                        .unwrap()
                        .into_iter()
                        .map(|f| (f.season, f.episode))
                        .collect(),
                )
            })
            .collect()
    }
    /// What picking a title in the window does to the card.
    fn pick_by_hand(db: &Db, title: &str, k: &Known) -> Learned {
        let e = db
            .entries(None)
            .unwrap()
            .into_iter()
            .find(|e| e.title == title)
            .unwrap()
            .id;
        db.lock().execute("UPDATE entries SET match='manual',title=?2,year=?3,provider=?4,provider_id=?5 WHERE id=?1", params![e, k.title, k.year, k.provider, k.id]).unwrap();
        learn(db, e, k, false).unwrap()
    }
    #[test]
    fn a_match_brings_its_likes_along_and_can_be_undone() {
        let (db, d, _) = library("likes", "mixed");
        let hoshi = known("TMDB", "7", "show", "The Star Inn", 2020);
        let ep = |s, e| (Some(s), Some(e));
        for f in [
            "Hoshi Tomari 28.mkv",
            "Hoshi Tomari 29.mkv",
            "Iron Road 2.mkv",
        ] {
            put(&d, f);
        }
        scan(&db);
        assert_eq!(cards(&db).len(), 3);
        let l = pick_by_hand(&db, "Hoshi Tomari 28", &hoshi);
        assert_eq!((l.moved.len(), l.changed), (1, true));
        assert_eq!(
            cards(&db),
            [
                ("Iron Road 2".into(), vec![(None, None)]),
                ("The Star Inn".into(), vec![ep(1, 28), ep(1, 29)])
            ]
        );
        // The next one needs nobody, and says so in Activity.
        put(&d, "Hoshi Tomari 30.mkv");
        scan(&db);
        assert_eq!(cards(&db)[1].1.len(), 3);
        let log = db.logs(1).unwrap().remove(0);
        assert_eq!(
            (log.kind.as_str(), log.summary.as_str()),
            ("Recognized", "1 new file as The Star Inn")
        );
        // Undone, the file has its own card, and the name is forgotten.
        crate::library::ops::undo(&db, log.id).unwrap();
        assert_eq!(
            cards(&db).iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
            ["Hoshi Tomari 30", "Iron Road 2", "The Star Inn"]
        );
        put(&d, "Hoshi Tomari 31.mkv");
        scan(&db);
        assert_eq!(cards(&db).len(), 4);
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn a_match_joins_the_show_that_is_there() {
        let (db, d, _) = library("joins", "mixed");
        let k = known("TMDB", "7", "show", "The Star Inn", 2020);
        put(&d, "The Star Inn (2020)/The Star Inn - S01E01.mkv");
        put(&d, "hoshi - 02.mkv");
        put(&d, "yado - 01.mkv");
        scan(&db);
        db.lock().execute("UPDATE entries SET match='auto',provider='Sonarr',provider_id='1',tmdb=7 WHERE title='The Star Inn'", []).unwrap();
        let k = Known { tmdb: Some(7), ..k };
        let star = db
            .entries(None)
            .unwrap()
            .into_iter()
            .find(|e| e.title == "The Star Inn")
            .unwrap()
            .id;
        assert_eq!(pick_by_hand(&db, "Hoshi", &k).entry, star);
        assert_eq!(cards(&db)[0].1.len(), 2);
        // Numbered in another way, perhaps: a card with an episode that is there already stays on its own.
        assert_ne!(pick_by_hand(&db, "Yado", &k).entry, star);
        assert_eq!(cards(&db).len(), 2);
        put(&d, "yado - 03.mkv");
        put(&d, "hoshi - 03.mkv");
        scan(&db);
        let mut n: Vec<_> = cards(&db).iter().map(|c| c.1.len()).collect();
        n.sort_unstable();
        assert_eq!(n, [2, 3]);
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn a_name_outlives_its_files() {
        let (db, d, t) = library("outlives", "mixed");
        let (k, f) = (
            known("TVmaze", "7", "show", "The Star Inn", 2020),
            known("TMDB", "5", "movie", "Amber Road", 1999),
        );
        put(&d, "hoshi s01e01.mkv");
        put(&d, "amber raod.mkv");
        scan(&db);
        pick_by_hand(&db, "Hoshi", &k);
        pick_by_hand(&db, "Amber Raod", &f);
        let folder = db.folders(None).unwrap()[0].id;
        db.remove_folder(folder).unwrap();
        assert!(db.entries(None).unwrap().is_empty());
        put(&d, "hoshi s01e02.mkv");
        db.add_folder(t, d.join("lib").to_str().unwrap(), 0, "")
            .unwrap();
        scan(&db);
        // The titles are back before anything was looked up, with the number their details are fetched by.
        let e = db.entries(None).unwrap();
        let mut v: Vec<_> = e
            .iter()
            .map(|e| {
                (
                    e.title.as_str(),
                    e.kind.as_str(),
                    e.provider_id.as_str(),
                    e.matched.as_str(),
                    e.count,
                )
            })
            .collect();
        v.sort_unstable();
        assert_eq!(
            v,
            [
                ("Amber Road", "movie", "5", "none", 1),
                ("The Star Inn", "show", "7", "none", 2)
            ]
        );
        // On another shelf the same name can be something else.
        let o = db.add_tab("Other", "shows").unwrap();
        let (key, title) = ("hoshi", "Hoshi");
        db.lock().execute("INSERT INTO entries(tab_id,key,title,sort_title,kind,match,provider,provider_id) VALUES(?1,?2,?3,?2,'show','auto','TVmaze','99')", params![o, key, title]).unwrap();
        let s = place(&db.lock(), o, "hoshi s01e03.mkv", Kind::Shows).unwrap();
        assert_eq!(
            db.lock()
                .query_row(
                    "SELECT provider_id FROM entries WHERE id=?1",
                    [s.entry],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "99"
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn earlier_matches_count_too() {
        let (db, d, _) = library("earlier", "mixed");
        put(&d, "hoshi s01e01.mkv");
        scan(&db);
        db.lock().execute_batch("UPDATE entries SET match='manual',title='The Star Inn',provider='TVmaze',provider_id='7'; DELETE FROM names; DELETE FROM settings WHERE k='names_learned'").unwrap();
        put(&d, "[Group] Hoshi 02 [720p].mkv");
        scan(&db);
        assert_eq!(
            cards(&db),
            [(
                "The Star Inn".to_string(),
                vec![(Some(1), Some(1)), (Some(1), Some(2))]
            )]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}
