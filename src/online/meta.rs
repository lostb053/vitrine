//! Finds plots, posters and episode titles. Sonarr/Radarr already know what a folder is, so they are asked first.
use crate::library::db::{Db, Entry, MediaFile, now};
use crate::library::parse::key;
use crate::online::arr::Session;
use crate::online::web::{self, Silent, get, is_silence};
use anyhow::{Result, anyhow, bail};
use rusqlite::params;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

pub static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent("Vitrine")
        .build()
        .into()
});

#[derive(Debug, Clone, Default)]
pub struct Candidate {
    pub provider: String,
    pub id: String,
    pub title: String,
    pub alt: Vec<String>,
    pub year: Option<i32>,
    pub kind: String,
    pub plot: String,
    pub poster: String,
    pub score: f64,
}
#[derive(Debug, Clone, Default)]
pub struct Ep {
    pub season: i32,
    pub episode: i32,
    pub title: String,
    pub plot: String,
    pub aired: String,
    /** The exact moment it's shown, or 0 if only the day is known. */
    pub at: i64,
}
/// A moment like "2026-12-23T20:00:00Z", or 0.
pub fn moment(v: &Value) -> i64 {
    v.as_str()
        .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        .map_or(0, jiff::Timestamp::as_second)
}
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub provider: String,
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub plot: String,
    pub genres: String,
    pub people: String,
    pub status: String,
    pub rating: Option<f64>,
    pub poster: String,
    pub backdrop: String,
    pub tvdb: Option<i64>,
    pub tmdb: Option<i64>,
    pub imdb: String,
    pub episodes: Vec<Ep>,
}

pub fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}
pub fn year(v: &Value) -> Option<i32> {
    v.as_str()
        .and_then(|x| x.get(..4))
        .and_then(|x| x.parse().ok())
        .or_else(|| v.as_i64().map(|x| x as i32))
        .filter(|y| *y > 1800)
}
pub fn names(v: &Value, k: &str, n: usize) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    if k.is_empty() {
                        x.as_str()
                    } else {
                        x[k].as_str()
                    }
                })
                .take(n)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}
pub fn strip_html(t: &str) -> String {
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());
    TAG.replace_all(&t.replace("<br>", "\n"), "")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

// ---- scoring
fn lev(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let t = row[j];
            row[j] = (row[j] + 1)
                .min(row[j - 1] + 1)
                .min(prev + (a[i - 1] != b[j - 1]) as usize);
            prev = t;
        }
    }
    1.0 - row[b.len()] as f64 / a.len().max(b.len()).max(1) as f64
}
pub fn score(title: &str, yr: Option<i32>, c: &Candidate) -> f64 {
    let k = key(title);
    // "The Lighthouse (UK)" may be listed simply as "The Lighthouse".
    static REGION: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\s*\((?:us|uk|au|nz|ca|in|jp|kr)\)$").unwrap());
    let bare = key(&REGION.replace(title, ""));
    let same_year = yr.is_some() && yr == c.year;
    let inside = |a: &str, b: &str| {
        a.len() >= 4 && (b.starts_with(&format!("{a} ")) || b.ends_with(&format!(" {a}")))
    };
    let t = std::iter::once(&c.title)
        .chain(&c.alt)
        .filter(|x| !x.is_empty())
        .map(|x| {
            let x = key(x);
            if x == k {
                1.0
            } else if x == bare {
                if same_year { 0.97 } else { 0.8 }
            }
            // "Harbour" for "Far Coast - Harbour": safe with the right year, otherwise only a suggestion.
            else if inside(&x, &k) || inside(&k, &x) {
                f64::max(lev(&k, &x) * 0.95, if same_year { 0.88 } else { 0.72 })
            } else {
                lev(&k, &x) * 0.95
            }
        })
        .fold(0.0, f64::max);
    match (yr, c.year) {
        (Some(a), Some(b)) if a == b => t,
        (Some(a), Some(b)) if (a - b).abs() == 1 => t - 0.05,
        (Some(_), Some(_)) => t - 0.35,
        // Without a year an exact title is a good guess, not a certainty.
        _ => t - 0.06,
    }
}
pub const SURE: f64 = 0.86;
pub const MAYBE: f64 = 0.55;

// ---- TMDB
const TMDB: &str = "https://api.themoviedb.org/3";
pub fn tmdb(db: &Db, path: &str, q: &[(&str, &str)]) -> Result<Value> {
    let base = crate::address(TMDB, "VITRINE_TMDB");
    let k = db.get("tmdb_key");
    if k.is_empty() {
        bail!("no TMDB key");
    }
    let url = format!("{base}{path}");
    if k.starts_with("eyJ") {
        get(&url, q, &[("Authorization", &format!("Bearer {k}"))])
    } else {
        let mut q = q.to_vec();
        q.push(("api_key", &k));
        get(&url, &q, &[])
    }
}
fn tmdb_img(v: &Value, size: &str) -> String {
    v.as_str()
        .map(|p| format!("https://image.tmdb.org/t/p/{size}{p}"))
        .unwrap_or_default()
}
fn tmdb_search(db: &Db, title: &str, yr: Option<i32>, kind: &str) -> Result<Vec<Candidate>> {
    let k = if kind == "movie" { "movie" } else { "tv" };
    let y = yr.map(|y| y.to_string()).unwrap_or_default();
    let mut q = vec![("query", title)];
    if yr.is_some() {
        q.push((
            if k == "movie" {
                "year"
            } else {
                "first_air_date_year"
            },
            &y,
        ));
    }
    let mut v = tmdb(db, &format!("/search/{k}"), &q)?;
    if v["results"].as_array().is_some_and(|a| a.is_empty()) && yr.is_some() {
        v = tmdb(db, &format!("/search/{k}"), &[("query", title)])?;
    }
    Ok(v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .take(10)
        .map(|r| Candidate {
            provider: "TMDB".into(),
            id: r["id"].to_string(),
            kind: kind.into(),
            title: s(&r[if k == "movie" { "title" } else { "name" }]),
            alt: vec![s(&r[if k == "movie" {
                "original_title"
            } else {
                "original_name"
            }])],
            year: year(
                &r[if k == "movie" {
                    "release_date"
                } else {
                    "first_air_date"
                }],
            ),
            plot: s(&r["overview"]),
            poster: tmdb_img(&r["poster_path"], "w500"),
            score: 0.0,
        })
        .collect())
}
fn tmdb_meta(db: &Db, id: &str, kind: &str, seasons: &[i32]) -> Result<Meta> {
    let k = if kind == "movie" { "movie" } else { "tv" };
    let v = tmdb(
        db,
        &format!("/{k}/{id}"),
        &[("append_to_response", "credits,external_ids")],
    )?;
    let mut m = Meta {
        provider: "TMDB".into(),
        id: id.into(),
        title: s(&v[if k == "movie" { "title" } else { "name" }]),
        year: year(
            &v[if k == "movie" {
                "release_date"
            } else {
                "first_air_date"
            }],
        ),
        plot: s(&v["overview"]),
        genres: names(&v["genres"], "name", 4),
        people: names(&v["credits"]["cast"], "name", 8),
        status: s(&v["status"]),
        rating: v["vote_average"].as_f64().filter(|r| *r > 0.0),
        poster: tmdb_img(&v["poster_path"], "w780"),
        backdrop: tmdb_img(&v["backdrop_path"], "w1280"),
        tvdb: v["external_ids"]["tvdb_id"].as_i64(),
        tmdb: v["id"].as_i64(),
        imdb: s(&v["external_ids"]["imdb_id"]),
        episodes: vec![],
    };
    if k == "tv" {
        m.episodes = tmdb_seasons(db, id, &v, seasons)?;
    }
    Ok(m)
}
/// The episodes of the seasons that are on the shelf and of those being shown now. A season TMDB doesn't have is left out.
fn tmdb_seasons(db: &Db, id: &str, show: &Value, seasons: &[i32]) -> Result<Vec<Ep>> {
    let now = ["last_episode_to_air", "next_episode_to_air"]
        .into_iter()
        .filter_map(|k| show[k]["season_number"].as_i64())
        .map(|n| n as i32);
    let mut out = vec![];
    for n in seasons
        .iter()
        .copied()
        .chain(now)
        .collect::<std::collections::BTreeSet<_>>()
    {
        let x = match tmdb(db, &format!("/tv/{id}/season/{n}"), &[]) {
            Ok(x) => x,
            Err(e) if matches!(e.downcast_ref(), Some(ureq::Error::StatusCode(404))) => continue,
            Err(e) => return Err(e),
        };
        out.extend(x["episodes"].as_array().into_iter().flatten().map(|e| Ep {
            season: n,
            episode: e["episode_number"].as_i64().unwrap_or(0) as i32,
            title: s(&e["name"]),
            plot: s(&e["overview"]),
            aired: s(&e["air_date"]),
            at: 0,
        }));
    }
    Ok(out)
}
/// Just the status and the episodes of a show.
pub fn tmdb_list(db: &Db, id: &str, seasons: &[i32]) -> Result<(String, Vec<Ep>)> {
    let v = tmdb(db, &format!("/tv/{id}"), &[])?;
    Ok((s(&v["status"]), tmdb_seasons(db, id, &v, seasons)?))
}

// ---- TVmaze (no key needed)
fn maze_search(title: &str) -> Result<Vec<Candidate>> {
    let v = get("https://api.tvmaze.com/search/shows", &[("q", title)], &[])?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let r = &r["show"];
            Candidate {
                provider: "TVmaze".into(),
                id: r["id"].to_string(),
                kind: "show".into(),
                title: s(&r["name"]),
                alt: vec![],
                year: year(&r["premiered"]),
                plot: strip_html(&s(&r["summary"])),
                poster: s(&r["image"]["original"]),
                score: 0.0,
            }
        })
        .collect())
}
fn maze_meta(id: &str) -> Result<Meta> {
    let v = get(
        &format!("https://api.tvmaze.com/shows/{id}"),
        &[
            ("embed[]", "episodes"),
            ("embed[]", "cast"),
            ("embed[]", "images"),
        ],
        &[],
    )?;
    let e = &v["_embedded"];
    let back = e["images"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["type"] == "background")
        .map(|i| s(&i["resolutions"]["original"]["url"]))
        .unwrap_or_default();
    Ok(Meta {
        provider: "TVmaze".into(),
        id: id.into(),
        title: s(&v["name"]),
        year: year(&v["premiered"]),
        plot: strip_html(&s(&v["summary"])),
        genres: names(&v["genres"], "", 4),
        people: e["cast"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c["person"]["name"].as_str())
                    .take(8)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
        status: s(&v["status"]),
        rating: v["rating"]["average"].as_f64(),
        poster: s(&v["image"]["original"]),
        backdrop: back,
        tvdb: v["externals"]["thetvdb"].as_i64(),
        tmdb: None,
        imdb: s(&v["externals"]["imdb"]),
        episodes: e["episodes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| Ep {
                season: x["season"].as_i64().unwrap_or(0) as i32,
                episode: x["number"].as_i64().unwrap_or(0) as i32,
                title: s(&x["name"]),
                plot: strip_html(&s(&x["summary"])),
                aired: s(&x["airdate"]),
                at: if s(&x["airtime"]).is_empty() {
                    0
                } else {
                    moment(&x["airstamp"])
                },
            })
            .collect(),
    })
}

// ---- AniList (no key needed)
const ANI: &str = "id seasonYear startDate{year} format status episodes averageScore genres description(asHtml:false) bannerImage coverImage{extraLarge} title{romaji english} synonyms";
fn anilist(q: &str, vars: Value) -> Result<Value> {
    web::post(
        "https://graphql.anilist.co",
        &json!({"query": q, "variables": vars}),
    )
}
fn ani_title(m: &Value) -> String {
    let e = s(&m["title"]["english"]);
    if e.is_empty() {
        s(&m["title"]["romaji"])
    } else {
        e
    }
}
/// AniList knows no names, only when each episode is shown. It counts every season as a title of its own, so this is only of use for the first.
fn ani_dates(m: &Value) -> Vec<Ep> {
    m["airingSchedule"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| {
            Some(Ep {
                season: 1,
                episode: n["episode"].as_i64()? as i32,
                aired: crate::library::week::local(n["airingAt"].as_i64()?)
                    .date()
                    .to_string(),
                at: n["airingAt"].as_i64()?,
                ..Default::default()
            })
        })
        .collect()
}
fn ani_search(title: &str) -> Result<Vec<Candidate>> {
    let v = anilist(
        &format!("query($q:String){{Page(perPage:10){{media(search:$q,type:ANIME){{{ANI}}}}}}}"),
        json!({"q": title}),
    )?;
    Ok(v["data"]["Page"]["media"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let mut alt: Vec<String> = m["synonyms"]
                .as_array()
                .into_iter()
                .flatten()
                .map(s)
                .collect();
            alt.push(s(&m["title"]["romaji"]));
            Candidate {
                provider: "AniList".into(),
                id: m["id"].to_string(),
                kind: if m["format"] == "MOVIE" {
                    "movie"
                } else {
                    "show"
                }
                .into(),
                title: ani_title(m),
                alt,
                year: year(&m["startDate"]["year"]),
                plot: strip_html(&s(&m["description"])),
                poster: s(&m["coverImage"]["extraLarge"]),
                score: 0.0,
            }
        })
        .collect())
}
fn ani_meta(id: &str) -> Result<Meta> {
    let v = anilist(
        &format!(
            "query($i:Int){{Media(id:$i){{{ANI} airingSchedule(perPage:50){{nodes{{episode airingAt}}}}}}}}"
        ),
        json!({"i": id.parse::<i64>()?}),
    )?;
    let m = &v["data"]["Media"];
    if m.is_null() {
        bail!("AniList has no such title");
    }
    Ok(Meta {
        provider: "AniList".into(),
        id: id.into(),
        title: ani_title(m),
        year: year(&m["startDate"]["year"]),
        plot: strip_html(&s(&m["description"])),
        genres: names(&m["genres"], "", 4),
        status: s(&m["status"]).replace('_', " ").to_lowercase(),
        rating: m["averageScore"].as_f64().map(|x| x / 10.0),
        poster: s(&m["coverImage"]["extraLarge"]),
        backdrop: s(&m["bannerImage"]),
        episodes: ani_dates(m),
        ..Default::default()
    })
}

/// For picking by hand: films and shows, as a name doesn't always tell which it is.
pub fn search_all(db: &Db, title: &str, yr: Option<i32>, kind: &str) -> Finds {
    let (mut out, a) = search(db, title, yr, kind, true);
    let (more, b) = search(
        db,
        title,
        yr,
        if kind == "movie" { "show" } else { "movie" },
        true,
    );
    for c in more {
        if !out
            .iter()
            .any(|o| (&o.provider, &o.id, &o.kind) == (&c.provider, &c.id, &c.kind))
        {
            out.push(c);
        }
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    (out, a && b)
}

/// What was found, and whether every service that was asked did answer.
pub type Finds = (Vec<Candidate>, bool);
/// Search engines trip over " - " and symbols, so simpler spellings are tried until one gives a sure answer.
pub fn search(db: &Db, title: &str, yr: Option<i32>, kind: &str, anime: bool) -> Finds {
    let mut tries = vec![title.to_string(), key(title)];
    if let Some((a, b)) = title.split_once(" - ") {
        tries.push(b.into());
        tries.push(a.into());
    }
    if let Some((a, _)) = title.rsplit_once(" (") {
        tries.push(a.into());
    }
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Candidate> = vec![];
    let mut heard = true;
    for q in tries {
        if q.is_empty() || !seen.insert(q.to_lowercase()) {
            continue;
        }
        let (mut v, all) = search_once(db, &q, yr, kind, anime);
        heard &= all;
        for (i, c) in v.iter_mut().enumerate() {
            c.score = score(title, yr, c);
            // Listed under a foreign name: the site's own first answer with the right year is worth suggesting.
            if i == 0 && c.score < MAYBE && yr.is_some() && c.year == yr {
                c.score = MAYBE;
            }
        }
        for c in v {
            if !out.iter().any(|o| o.provider == c.provider && o.id == c.id) {
                out.push(c);
            }
        }
        if out.iter().any(|c| c.score >= SURE) {
            break;
        }
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    (out, heard)
}
fn search_once(db: &Db, title: &str, yr: Option<i32>, kind: &str, anime: bool) -> Finds {
    let (mut out, mut heard) = (vec![], true);
    let mut add = |n: &str, r: Result<Vec<Candidate>>| match r {
        Ok(v) => out.extend(v),
        Err(e) => {
            heard &= !is_silence(&e);
            crate::note(&format!("{n} search failed: {e:#}"));
        }
    };
    // Equal scores keep this order, so the preferred source is also suggested first.
    for (key, name, _) in order(db) {
        match *key {
            "tmdb" if !db.get("tmdb_key").is_empty() => add(name, tmdb_search(db, title, yr, kind)),
            "anilist" if anime => add(name, ani_search(title)),
            "tvmaze" if kind != "movie" => add(name, maze_search(title)),
            _ => {}
        }
    }
    (out, heard)
}
pub fn details(db: &Db, provider: &str, id: &str, kind: &str, seasons: &[i32]) -> Result<Meta> {
    match provider {
        "TMDB" => tmdb_meta(db, id, kind, seasons),
        "TVmaze" => maze_meta(id),
        "AniList" => ani_meta(id),
        p => Err(anyhow!("cannot look up {p} titles directly")),
    }
}

/// Places details can come from, as (setting, name on a match, label), in the usual order.
pub const SOURCES: &[(&str, &str, &str)] = &[
    ("arr", "", "Sonarr and Radarr"),
    ("tmdb", "TMDB", "TMDB"),
    ("anilist", "AniList", "AniList, for anime"),
    ("tvmaze", "TVmaze", "TVmaze, for TV shows"),
];

/// The chosen order. Anything unknown is dropped and anything missing goes last, so no source is ever lost.
pub fn order(db: &Db) -> Vec<&'static (&'static str, &'static str, &'static str)> {
    let set = db.get("sources");
    let mut v: Vec<_> = set
        .split(',')
        .filter_map(|k| SOURCES.iter().find(|s| s.0 == k.trim()))
        .collect();
    v.extend(SOURCES);
    let mut seen = std::collections::HashSet::new();
    v.retain(|s| seen.insert(s.0));
    v
}
/// Moves one source up (-1) or down (1) and returns the new setting.
pub fn reorder(db: &Db, key: &str, by: isize) -> String {
    let mut v: Vec<&str> = order(db).iter().map(|s| s.0).collect();
    if let Some(i) = v.iter().position(|k| *k == key) {
        if let Some(j) = i.checked_add_signed(by).filter(|j| *j < v.len()) {
            v.swap(i, j);
        }
    }
    v.join(",")
}

/// The TMDB title that Sonarr or Radarr has for something.
fn by_number(db: &Db, show: bool, v: &Value, seasons: &[i32]) -> Option<Meta> {
    let id = v["tmdbId"].as_i64().filter(|i| *i > 0)?;
    tmdb_meta(
        db,
        &id.to_string(),
        if show { "show" } else { "movie" },
        seasons,
    )
    .ok()
}
/// Asks the sources in order; the first that is sure wins. Otherwise the closest guess is offered for checking.
fn best(
    db: &Db,
    ses: &Session,
    e: &Entry,
    file: Option<&Path>,
    tab_kind: &str,
    seasons: &[i32],
) -> Result<Option<(Meta, &'static str)>> {
    let anime = tab_kind == "anime" || tab_kind == "mixed";
    let own = file.and_then(|f| ses.owner(e, f));
    let has_tmdb = !db.get("tmdb_key").is_empty();
    let mut found: Option<Finds> = None;
    let take = |b: &Candidate| -> Result<Meta> {
        let mut m = details(db, &b.provider, &b.id, &b.kind, seasons)?;
        // AniList lists every season as its own title; the shelf keeps one entry per show.
        if b.provider == "AniList" {
            m.title.clone_from(&e.title);
        }
        Ok(m)
    };
    for (key, name, _) in order(db) {
        match *key {
            "arr" => {
                if let Some((a, v)) = own {
                    return Ok(Some((a.meta(v)?, "auto")));
                }
                continue;
            }
            "tmdb" if !has_tmdb => continue,
            "anilist" if !anime => continue,
            "tvmaze" if e.kind == "movie" => continue,
            // Sonarr and Radarr know the exact TMDB title, which beats searching by name.
            "tmdb" => {
                if let Some(m) = own.and_then(|(a, v)| by_number(db, a.sonarr, v, seasons)) {
                    return Ok(Some((m, "auto")));
                }
            }
            _ => {}
        }
        let c = found.get_or_insert_with(|| search(db, &e.title, e.year, &e.kind, anime));
        if let Some(b) = c.0.iter().find(|c| c.provider == *name && c.score >= SURE) {
            return Ok(Some((take(b)?, "auto")));
        }
    }
    // Without every answer, the closest guess may only be the closest of what is left.
    if found.as_ref().is_some_and(|f| !f.1) {
        return Err(anyhow!(Silent("not every service answered".into())));
    }
    match found
        .iter()
        .flat_map(|f| &f.0)
        .next()
        .filter(|b| b.score >= MAYBE)
    {
        Some(b) => Ok(Some((take(b)?, "review"))),
        None => Ok(None),
    }
}

/// Identifies one entry. Returns the new match state. An error that is only silence leaves it as it was, so that it's asked about again soon.
pub fn identify(
    db: &Db,
    ses: &Session,
    art: &Path,
    e: &Entry,
    tab_kind: &str,
) -> Result<&'static str> {
    let files = db.files(e.id)?;
    let seasons: Vec<i32> = {
        let mut v: Vec<i32> = files.iter().filter_map(|f| f.season).collect();
        v.sort();
        v.dedup();
        v
    };
    let first = files.first().map(MediaFile::path);
    // Recognised by a match made by hand: which title it is, is known already.
    if e.matched == "none" && !e.provider_id.is_empty() {
        let mut m = details(db, &e.provider, &e.provider_id, &e.kind, &seasons)?;
        if e.provider == "AniList" {
            m.title.clone_from(&e.title);
        }
        apply(db, art, e, &m, "manual", &first)?;
        return Ok("manual");
    }
    let known = best(db, ses, e, first.as_deref(), tab_kind, &seasons);
    if known.is_err() && e.poster.is_empty() {
        if let Some(b) = first
            .as_deref()
            .and_then(local_poster)
            .and_then(|p| std::fs::read(p).ok())
        {
            let _ = save_poster(db, art, e.id, &b);
        }
    }
    let state = if let Some((m, state)) = known? {
        apply(db, art, e, &m, state, &first)?;
        state
    } else {
        db.lock().execute(
            "UPDATE entries SET tried=?2 WHERE id=?1 AND match!='manual'",
            params![e.id, now()],
        )?;
        if let Some(p) = first
            .as_deref()
            .and_then(local_poster)
            .filter(|_| !posters(db, e.id).own)
        {
            let _ = save_poster(db, art, e.id, &std::fs::read(p)?);
        }
        "none"
    };
    Ok(state)
}

/// TMDB lets apps keep its details for six months at most, so they are fetched again after five.
pub fn stale(e: &Entry, tried: i64, now: i64) -> bool {
    e.provider == "TMDB" && !e.provider_id.is_empty() && now - tried > 150 * 86400
}
/// Fetches the details of a matched title again, keeping the match.
pub fn refresh(db: &Db, art: &Path, e: &Entry) -> Result<()> {
    let seasons: Vec<i32> = {
        let mut v: Vec<i32> = db.files(e.id)?.iter().filter_map(|f| f.season).collect();
        v.sort();
        v.dedup();
        v
    };
    // Films and shows are numbered separately, and a match made by hand can be of the other sort.
    let other = if e.kind == "movie" { "show" } else { "movie" };
    for kind in [e.kind.as_str(), other] {
        let m = match tmdb_meta(db, &e.provider_id, kind, &seasons) {
            Ok(m) if key(&m.title) == key(&e.title) => m,
            Ok(_) => continue,
            Err(x) if kind == other => return Err(x),
            Err(_) => continue,
        };
        return apply(db, art, e, &m, &e.matched, &None);
    }
    Err(anyhow!("TMDB no longer lists it under the same name"))
}

/// Finds the day each film inside a show came out, so it can take its place between the episodes. Asked once; "-" means nobody knew.
pub fn release_dates(db: &Db, again: bool) -> Result<()> {
    if again {
        db.lock()
            .execute("UPDATE files SET released='' WHERE released='-'", [])?;
    }
    let films: Vec<(i64, i64, String, Option<i32>)> = {
        let c = db.lock();
        let mut s = c.prepare("SELECT f.id,f.entry_id,f.title,f.year FROM files f JOIN entries e ON e.id=f.entry_id WHERE f.kind='movie' AND e.kind='show' AND f.released='' AND f.missing=0")?;
        let v = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        v
    };
    let has_key = !db.get("tmdb_key").is_empty();
    for (id, entry, title, yr) in films {
        // Many shows list their films among the specials, with the date.
        let listed: Vec<(String, String)> = {
            let c = db.lock();
            let mut s = c.prepare(
                "SELECT title,aired FROM episodes WHERE entry_id=?1 AND season=0 AND aired!=''",
            )?;
            let v = s
                .query_map([entry], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            v
        };
        let k = key(&title);
        let near = |d: &str| yr.is_none_or(|y| year(&json!(d)).is_some_and(|a| (a - y).abs() <= 1));
        let day = listed
            .into_iter()
            .find(|(t, d)| {
                let t = key(t);
                !t.is_empty() && (t == k || k.ends_with(&format!(" {t}"))) && near(d)
            })
            .map(|x| x.1);
        let day = match day {
            Some(d) => d,
            None if has_key => film_day(db, &title, yr)?.unwrap_or_else(|| "-".into()),
            None => continue,
        };
        db.lock()
            .execute("UPDATE files SET released=?2 WHERE id=?1", params![id, day])?;
    }
    Ok(())
}
fn film_day(db: &Db, title: &str, yr: Option<i32>) -> Result<Option<String>> {
    let y = yr.map(|y| y.to_string()).unwrap_or_default();
    let mut q = vec![("query", title)];
    if yr.is_some() {
        q.push(("year", &y));
    }
    let v = tmdb(db, "/search/movie", &q)?;
    Ok(v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|r| {
            let c = Candidate {
                title: s(&r["title"]),
                alt: vec![s(&r["original_title"])],
                year: year(&r["release_date"]),
                ..Default::default()
            };
            (score(title, yr, &c) >= SURE).then(|| s(&r["release_date"]))
        })
        .filter(|d| d.len() == 10))
}

fn local_poster(file: &Path) -> Option<PathBuf> {
    let d = file.parent()?;
    let up = d.parent();
    std::iter::once(d)
        .chain(up)
        .flat_map(|d| ["poster.jpg", "folder.jpg", "cover.jpg", "poster.png"].map(|n| d.join(n)))
        .find(|p| p.is_file())
}

/// Notes when an episode is shown, or forgets it.
pub fn hour(t: &rusqlite::Transaction, entry: i64, x: &Ep) -> Result<()> {
    if x.at > 0 {
        t.execute(
            "INSERT OR REPLACE INTO airs(entry_id,season,episode,at) VALUES(?1,?2,?3,?4)",
            params![entry, x.season, x.episode, x.at],
        )?;
    } else {
        t.execute(
            "DELETE FROM airs WHERE entry_id=?1 AND season=?2 AND episode=?3",
            params![entry, x.season, x.episode],
        )?;
    }
    Ok(())
}
pub fn apply(
    db: &Db,
    art: &Path,
    e: &Entry,
    m: &Meta,
    state: &str,
    file: &Option<PathBuf>,
) -> Result<()> {
    {
        let mut c = db.lock();
        let t = c.transaction()?;
        let n = t.execute("UPDATE entries SET title=?2,sort_title=?3,year=COALESCE(?4,year),match=?5,provider=?6,provider_id=?7,tvdb=?8,tmdb=?9,imdb=?10,plot=?11,genres=?12,people=?13,status=?14,rating=?15,tried=?16
            WHERE id=?1 AND (match!='manual' OR ?5='manual')", params![e.id, if m.title.is_empty() { &e.title } else { &m.title }, crate::library::parse::sort_key(if m.title.is_empty() { &e.title } else { &m.title }), m.year, state, m.provider, m.id, m.tvdb, m.tmdb, m.imdb, m.plot, m.genres, m.people, m.status, m.rating, now()])?;
        t.execute("UPDATE entries SET listed=?2 WHERE id=?1", [e.id, now()])?;
        if n == 0 {
            return Ok(());
        }
        t.execute("DELETE FROM episodes WHERE entry_id=?1", [e.id])?;
        t.execute("DELETE FROM airs WHERE entry_id=?1", [e.id])?;
        for x in &m.episodes {
            if x.episode > 0 {
                t.execute(
                    "INSERT OR REPLACE INTO episodes VALUES(?1,?2,?3,?4,?5,?6)",
                    params![e.id, x.season, x.episode, x.title, x.plot, x.aired],
                )?;
                hour(&t, e.id, x)?;
            }
        }
        t.commit()?;
    }
    if !offer_poster(db, art, e, m)? {
        let poster = if m.poster.is_empty() {
            file.as_deref()
                .and_then(local_poster)
                .and_then(|p| std::fs::read(p).ok())
        } else {
            download(&m.poster)
                .map_err(|x| crate::note(&format!("poster for {}: {x:#}", m.title)))
                .ok()
        };
        if let Some(b) = poster {
            save_poster(db, art, e.id, &b)?;
            db.lock().execute(
                "UPDATE entries SET poster_url=?2 WHERE id=?1",
                params![e.id, m.poster],
            )?;
        }
    }
    if !m.backdrop.is_empty() {
        if let Ok(b) = download(&m.backdrop) {
            save_backdrop(db, art, e.id, &b)?;
        }
    }
    Ok(())
}
/// Whether the person chose the poster. Then they're asked before another takes its place: not about the same picture, nor twice about one they didn't want.
fn offer_poster(db: &Db, art: &Path, e: &Entry, m: &Meta) -> Result<bool> {
    let was = posters(db, e.id);
    if !was.own {
        return Ok(false);
    }
    if !m.poster.is_empty() && m.poster != was.declined && m.poster != was.offer {
        let same = download(&m.poster)
            .ok()
            .and_then(|b| image::load_from_memory(&b).ok())
            .zip(image::open(art.join(&was.name)).ok())
            .is_some_and(|(a, b)| same_picture(&a.to_rgb8(), &b.to_rgb8()));
        db.lock().execute(
            if same {
                "UPDATE entries SET declined=?2,offer='' WHERE id=?1"
            } else {
                "UPDATE entries SET offer=?2 WHERE id=?1"
            },
            params![e.id, m.poster],
        )?;
    }
    Ok(true)
}

pub fn download(url: &str) -> Result<Vec<u8>> {
    Ok(HTTP
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(40 << 20)
        .read_to_vec()?)
}

const SHELF: (u32, u32) = (360, 540);
/// More than most screens show, and still a small file.
const LARGE: (u32, u32) = (1400, 2100);
/// Fills the shape that posters have on the shelf. What sticks out is cut off evenly.
fn shelf_size(img: &image::RgbImage) -> image::RgbImage {
    let (w, h) = SHELF;
    let scale = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let big = image::imageops::resize(
        img,
        (img.width() as f32 * scale).ceil() as u32,
        (img.height() as f32 * scale).ceil() as u32,
        image::imageops::FilterType::Lanczos3,
    );
    image::imageops::crop_imm(&big, (big.width() - w) / 2, (big.height() - h) / 2, w, h).to_image()
}
fn write_jpeg(to: &Path, img: &image::RgbImage) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(to)?);
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
        &mut f, 88,
    ))?;
    Ok(())
}
/// The whole picture, for a look at it up close. One that is no larger than on the shelf isn't kept twice.
fn save_large(art: &Path, poster: &str, img: &image::RgbImage) -> Result<bool> {
    if img.width() <= SHELF.0 && img.height() <= SHELF.1 {
        return Ok(false);
    }
    let to = art.join(large_name(poster));
    if img.width() <= LARGE.0 && img.height() <= LARGE.1 {
        write_jpeg(&to, img)?;
    } else {
        write_jpeg(
            &to,
            &image::DynamicImage::ImageRgb8(img.clone())
                .resize(LARGE.0, LARGE.1, image::imageops::FilterType::Lanczos3)
                .to_rgb8(),
        )?;
    }
    Ok(true)
}
/// Whether both show the same, whatever their size and quality.
fn same_picture(a: &image::RgbImage, b: &image::RgbImage) -> bool {
    let small = |i: &image::RgbImage| {
        image::imageops::resize(
            &shelf_size(i),
            24,
            36,
            image::imageops::FilterType::Triangle,
        )
        .into_raw()
    };
    let (a, b) = (small(a), small(b));
    a.iter()
        .zip(&b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum::<u64>()
        < 8 * a.len() as u64
}
/// Fetches the large copy of a poster that was saved before there were any. Only if it is the same picture: the person may have chosen another.
pub fn fetch_large(db: &Db, art: &Path, e: &Entry) -> Result<bool> {
    let url = match e.provider.as_str() {
        "TMDB" | "TVmaze" | "AniList" => {
            details(db, &e.provider, &e.provider_id, &e.kind, &[])?.poster
        }
        _ => {
            let ses = Session::new(db);
            let file = db.files(e.id)?.first().map(MediaFile::path);
            match file.and_then(|f| ses.owner(e, &f)) {
                Some((a, v)) => a.meta(v)?.poster,
                None => String::default(),
            }
        }
    };
    if url.is_empty() {
        return Ok(false);
    }
    let img = image::load_from_memory(&download(&url)?)?.to_rgb8();
    if !same_picture(&image::open(art.join(&e.poster))?.to_rgb8(), &img) {
        return Ok(false);
    }
    save_large(art, &e.poster, &img)
}

/// Poster at shelf size and a large copy, plus its accent colour and a tiny pre-blurred copy used as light.
pub fn save_poster(db: &Db, art: &Path, id: i64, bytes: &[u8]) -> Result<()> {
    std::fs::create_dir_all(art)?;
    let img = image::load_from_memory(bytes)?.to_rgb8();
    let stamp = now();
    let p = shelf_size(&img);
    let name = format!("{id}-{stamp}.jpg");
    write_jpeg(&art.join(&name), &p)?;
    if let Err(e) = save_large(art, &name, &img) {
        crate::note(&format!("large poster {name}: {e:#}"));
    }
    let tiny = image::imageops::resize(&p, 24, 36, image::imageops::FilterType::Triangle);
    let color = accent(&tiny);
    let glow = image::imageops::blur(
        &image::imageops::resize(&tiny, 96, 54, image::imageops::FilterType::CatmullRom),
        9.0,
    );
    glow.save(art.join(format!("{id}-{stamp}-glow.png")))?;
    let old: String = {
        let c = db.lock();
        let o = c
            .query_row("SELECT poster FROM entries WHERE id=?1", [id], |r| r.get(0))
            .unwrap_or_default();
        c.execute(
            "UPDATE entries SET poster=?2,color=?3 WHERE id=?1",
            params![id, name, color],
        )?;
        o
    };
    if !old.is_empty() && old != name {
        let _ = std::fs::remove_file(art.join(&old));
        let _ = std::fs::remove_file(art.join(glow_name(&old)));
        let _ = std::fs::remove_file(art.join(large_name(&old)));
    }
    Ok(())
}
#[derive(Default)]
struct Posters {
    own: bool,
    name: String,
    offer: String,
    declined: String,
}
fn posters(db: &Db, id: i64) -> Posters {
    db.lock()
        .query_row(
            "SELECT own_poster,poster,offer,declined FROM entries WHERE id=?1",
            [id],
            |r| {
                Ok(Posters {
                    own: r.get(0)?,
                    name: r.get(1)?,
                    offer: r.get(2)?,
                    declined: r.get(3)?,
                })
            },
        )
        .unwrap_or_default()
}
/// A poster the person picked. The one it takes the place of isn't offered again.
pub fn choose_poster(db: &Db, art: &Path, id: i64, bytes: &[u8]) -> Result<()> {
    save_poster(db, art, id, bytes)?;
    db.lock().execute(
        "UPDATE entries SET own_poster=1,declined=poster_url,offer='' WHERE id=?1",
        [id],
    )?;
    Ok(())
}
/// The person wants the offered poster after all.
pub fn take_poster(db: &Db, art: &Path, id: i64, url: &str, bytes: &[u8]) -> Result<()> {
    save_poster(db, art, id, bytes)?;
    db.lock().execute(
        "UPDATE entries SET own_poster=0,poster_url=?2,declined='',offer='' WHERE id=?1",
        params![id, url],
    )?;
    Ok(())
}
/// They'd rather keep their own.
pub fn keep_poster(db: &Db, id: i64) -> Result<()> {
    db.lock().execute(
        "UPDATE entries SET declined=offer,offer='' WHERE id=?1",
        [id],
    )?;
    Ok(())
}
pub fn glow_name(poster: &str) -> String {
    poster.replace(".jpg", "-glow.png")
}
pub fn large_name(poster: &str) -> String {
    poster.replace(".jpg", "-large.jpg")
}
fn save_backdrop(db: &Db, art: &Path, id: i64, bytes: &[u8]) -> Result<()> {
    let img = image::load_from_memory(bytes)?;
    let name = format!("{id}-back.jpg");
    let mut f = std::io::BufWriter::new(std::fs::File::create(art.join(&name))?);
    img.resize_to_fill(1280, 720, image::imageops::FilterType::Triangle)
        .to_rgb8()
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut f, 84,
        ))?;
    db.lock().execute(
        "UPDATE entries SET backdrop=?2 WHERE id=?1",
        params![id, name],
    )?;
    Ok(())
}

/// The most vivid colour that covers a fair share of the poster, lifted so it always reads on a dark wall.
fn accent(img: &image::RgbImage) -> u32 {
    let mut bins = [(0f32, 0f32, 0f32, 0f32); 12];
    for p in img.pixels() {
        let [r, g, b] = p.0.map(|c| c as f32 / 255.0);
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        let d = mx - mn;
        if d < 0.08 || mx < 0.15 {
            continue;
        }
        let h = if mx == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if mx == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        let w = d * d.sqrt() * mx;
        let x = &mut bins[((h * 2.0) as usize).min(11)];
        x.0 += r * w;
        x.1 += g * w;
        x.2 += b * w;
        x.3 += w;
    }
    let b = bins.iter().max_by(|a, b| a.3.total_cmp(&b.3)).unwrap();
    if b.3 < 0.5 {
        return 0xc9a56a;
    }
    let (r, g, bl) = (b.0 / b.3, b.1 / b.3, b.2 / b.3);
    let k = 0.85 / r.max(g).max(bl);
    let c = |v: f32| (v * k * 255.0).min(255.0) as u32;
    (c(r) << 16) | (c(g) << 8) | c(bl)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_order() {
        let d = std::env::temp_dir().join(format!("vitrine-order-{}", std::process::id()));
        let db = Db::open(&d.join("v.db")).unwrap();
        let keys = || order(&db).iter().map(|s| s.0).collect::<Vec<_>>().join(",");
        assert_eq!(keys(), "arr,tmdb,anilist,tvmaze");
        db.put("sources", &reorder(&db, "anilist", -1)).unwrap();
        assert_eq!(keys(), "arr,anilist,tmdb,tvmaze");
        assert_eq!(reorder(&db, "arr", -1), "arr,anilist,tmdb,tvmaze");
        assert_eq!(reorder(&db, "tvmaze", 1), "arr,anilist,tmdb,tvmaze");
        db.put("sources", "tvmaze,junk,tvmaze").unwrap();
        assert_eq!(keys(), "tvmaze,arr,tmdb,anilist");
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn film_dates_come_from_the_specials_first() {
        let d = std::env::temp_dir().join(format!("vitrine-days-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = Db::open(&d.join("v.db")).unwrap();
        db.lock()
            .execute_batch(
                include_str!("../../tests/library-1.0.5.sql")
                    .split_once("INSERT INTO tabs")
                    .map(|x| format!("INSERT INTO tabs{}", x.1))
                    .unwrap()
                    .as_str(),
            )
            .unwrap();
        db.lock().execute("INSERT INTO episodes(entry_id,season,episode,title,aired) VALUES(1,0,2,'The Long Thaw','2020-02-14')", []).unwrap();
        release_dates(&db, false).unwrap();
        let f = db.files(1).unwrap();
        let film = f.iter().find(|f| f.kind == "movie").unwrap();
        assert_eq!(film.released, "2020-02-14");
        assert_eq!(
            crate::library::order::line(&f)
                .iter()
                .map(|s| s.f.id)
                .collect::<Vec<_>>(),
            [1, 2, 4, 5, 3]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn large_posters() {
        let d = std::env::temp_dir().join(format!("vitrine-large-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = Db::open(&d.join("v.db")).unwrap();
        let art = d.join("art");
        db.lock()
            .execute_batch(
                include_str!("../../tests/library-1.0.5.sql")
                    .split_once("INSERT INTO tabs")
                    .map(|x| format!("INSERT INTO tabs{}", x.1))
                    .unwrap()
                    .as_str(),
            )
            .unwrap();
        let poster = || {
            db.lock()
                .query_row("SELECT poster FROM entries WHERE id=1", [], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap()
        };
        let picture = |w: u32, h: u32, turned: bool| {
            image::RgbImage::from_fn(w, h, |x, y| {
                let (a, b) = ((x * 255 / w) as u8, (y * 255 / h) as u8);
                image::Rgb(if turned { [b, a, 200] } else { [a, b, 40] })
            })
        };
        let bytes = |i: &image::RgbImage| {
            let mut v = std::io::Cursor::new(vec![]);
            i.write_to(&mut v, image::ImageFormat::Png).unwrap();
            v.into_inner()
        };
        let size = |p: &str| image::image_dimensions(art.join(p)).unwrap();
        // Larger than any screen: the shelf's copy stays small, and the large one keeps its shape.
        save_poster(&db, &art, 1, &bytes(&picture(2000, 3000, false))).unwrap();
        let first = poster();
        assert_eq!(
            (size(&first), size(&large_name(&first))),
            ((360, 540), (1400, 2100))
        );
        // Another one takes its place. A small one has no large copy.
        let small = "1-1.jpg";
        db.lock()
            .execute("UPDATE entries SET poster=?1 WHERE id=1", [small])
            .unwrap();
        std::fs::rename(art.join(&first), art.join(small)).unwrap();
        std::fs::rename(art.join(large_name(&first)), art.join(large_name(small))).unwrap();
        save_poster(&db, &art, 1, &bytes(&picture(300, 450, false))).unwrap();
        let next = poster();
        assert!(
            next != small
                && !art.join(small).exists()
                && !art.join(large_name(small)).exists()
                && art.join(&next).exists()
                && !art.join(large_name(&next)).exists()
        );
        assert!(
            same_picture(&picture(360, 540, false), &picture(780, 1170, false))
                && !same_picture(&picture(360, 540, false), &picture(780, 1170, true))
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn a_chosen_poster_is_only_replaced_on_request() {
        use std::io::{Read, Write};
        let d = std::env::temp_dir().join(format!("vitrine-chosen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = Db::open(&d.join("v.db")).unwrap();
        let art = d.join("art");
        db.lock()
            .execute_batch(
                include_str!("../../tests/library-1.0.5.sql")
                    .split_once("INSERT INTO tabs")
                    .map(|x| format!("INSERT INTO tabs{}", x.1))
                    .unwrap()
                    .as_str(),
            )
            .unwrap();
        let bytes = |turned: bool, w: u32| {
            let i = image::RgbImage::from_fn(w, w * 3 / 2, |x, y| {
                let (a, b) = ((x * 255 / w) as u8, (y * 170 / w) as u8);
                image::Rgb(if turned { [b, a, 200] } else { [a, b, 40] })
            });
            let mut v = std::io::Cursor::new(vec![]);
            i.write_to(&mut v, image::ImageFormat::Png).unwrap();
            v.into_inner()
        };
        // "/a…" is one picture and "/b…" another, whatever follows.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let (a, b) = (bytes(false, 400), bytes(true, 400));
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                let mut q = [0; 2048];
                let n = c.read(&mut q).unwrap_or(0);
                let p = if q[..n].starts_with(b"GET /a") {
                    &a
                } else {
                    &b
                };
                let _ = c.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        p.len()
                    )
                    .as_bytes(),
                );
                let _ = c.write_all(p);
            }
        });
        let look = |url: &str| {
            let e = db.entry(1).unwrap().unwrap();
            apply(
                &db,
                &art,
                &e,
                &Meta {
                    title: e.title.clone(),
                    poster: if url.is_empty() {
                        String::default()
                    } else {
                        format!("{at}{url}")
                    },
                    ..Default::default()
                },
                "auto",
                &None,
            )
            .unwrap();
            let e = db.entry(1).unwrap().unwrap();
            (e.poster, e.offer.trim_start_matches(&at).to_string())
        };
        db.lock()
            .execute(
                "UPDATE entries SET match='none',own_poster=0,poster='' WHERE id=1",
                [],
            )
            .unwrap();
        let (first, offer) = look("/a1");
        assert!(!first.is_empty() && offer.is_empty());
        // The person picks another one. What it replaced isn't offered back, and neither is the same picture from elsewhere.
        db.lock()
            .execute("UPDATE entries SET poster='1-1.jpg' WHERE id=1", [])
            .unwrap();
        choose_poster(&db, &art, 1, &bytes(true, 500)).unwrap();
        let mine = db.entry(1).unwrap().unwrap().poster;
        for u in ["/a1", "", "/b7"] {
            assert_eq!(look(u), (mine.clone(), String::default()), "{u}");
        }
        assert_eq!(look("/a2"), (mine.clone(), "/a2".into()));
        keep_poster(&db, 1).unwrap();
        assert_eq!(look("/a2"), (mine.clone(), String::default()));
        assert_eq!(look("/a3").1, "/a3");
        db.lock()
            .execute("UPDATE entries SET poster='1-2.jpg' WHERE id=1", [])
            .unwrap();
        take_poster(&db, &art, 1, &format!("{at}/a3"), &bytes(false, 400)).unwrap();
        let e = db.entry(1).unwrap().unwrap();
        assert!(e.offer.is_empty() && e.poster != "1-2.jpg");
        db.lock()
            .execute("UPDATE entries SET poster='1-3.jpg' WHERE id=1", [])
            .unwrap();
        let (p, o) = look("/b9");
        assert!(p != "1-3.jpg" && o.is_empty());
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    fn c(t: &str, y: i32) -> Candidate {
        Candidate {
            title: t.into(),
            year: Some(y),
            ..Default::default()
        }
    }
    #[test]
    fn old_tmdb_details_are_fetched_again() {
        let e = |p: &str| Entry {
            provider: p.into(),
            provider_id: "5".into(),
            ..Default::default()
        };
        let day = 86400;
        assert!(
            stale(&e("TMDB"), 0, 151 * day)
                && !stale(&e("TMDB"), 0, 149 * day)
                && !stale(&e("TVmaze"), 0, 900 * day)
        );
    }
    #[test]
    fn scoring() {
        assert!(score("Glass Orchard", Some(2024), &c("Glass Orchard", 2024)) >= SURE);
        assert!(score("Glass Orchard", Some(2024), &c("Glass Orchard", 2015)) < SURE);
        assert!(
            score(
                "The Tinker and Moss",
                Some(2026),
                &c("The Tinker & Moss", 2026)
            ) >= SURE
        );
        assert!(score("Lantern", None, &c("Lantern of the Valley", 2023)) < SURE);
        assert!(
            score(
                "The Lighthouse (UK)",
                Some(2005),
                &c("The Lighthouse", 2005)
            ) >= SURE
        );
        assert!(
            score(
                "The Lighthouse (UK)",
                Some(2005),
                &c("The Lighthouse", 2001)
            ) < MAYBE
        );
        assert!(score("Far Coast - Harbour", Some(2022), &c("Harbour", 2022)) >= SURE);
        let s = score("Lantern", None, &c("Lantern of the Valley", 2023));
        assert!((MAYBE..SURE).contains(&s));
        assert!(score("Neighbours Below", None, &c("Neighbours Below", 1994)) >= SURE);
    }
}
