//! Turns file and folder names into titles, years, seasons and episodes.
use regex::Regex;
use std::sync::LazyLock;

macro_rules! re {
    ($n:ident, $s:expr) => {
        static $n: LazyLock<Regex> = LazyLock::new(|| Regex::new($s).unwrap());
    };
}
re!(
    SXE,
    r"(?i)\bs(\d{1,2})[ ._-]*e(\d{1,4})(?:[ ._]*-?[ ._]*e(\d{1,4}))?\b"
);
re!(
    S_EP,
    r"(?i)\bs(?:eason)?[ ._]*(\d{1,2})[ ._-]+ep?(?:isode)?[ ._]*(\d{1,4})\b"
);
re!(NXN, r"(?i)\b(\d{1,2})x(\d{2,3})\b");
re!(EP, r"(?i)\b(?:ep|episode)[ ._]*(\d{1,4})\b");
re!(DASH, r"(?i)\s-\s(\d{1,4})(?:v\d)?(?:\s|\[|\(|$)");
re!(YEAR, r"[\(\[ ._]((?:19|20)\d{2})(?:[\)\] ._]|$)");
re!(YEAR_TAIL, r"(?:\s*\((?:19|20)\d{2}\))+\s*$");
re!(LEAD_TAG, r"^\s*(?:\[[^\]]*\]|\([^)]*\))\s*");
re!(BRACK, r"\[[^\]]*\]");
re!(
    JUNK,
    r"(?i)\b(?:2160p|1080[pi]|720p|480p|4k|web[- ]?dl|webrip|blu-?ray|bdrip|brrip|remux|hdtv|dvdrip|x26[45]|h[ .]?26[45]|hevc|proper|repack|multi|dual[ -]audio|10bit)\b.*$"
);
re!(SEASON_DIR, r"(?i)^(?:season|series|s)[ ._]*(\d{1,3})$");
re!(
    SOURCE,
    r"(?i)\b(remux-\d+p|(?:blu-?ray|webdl|web-dl|webrip|hdtv|dvd|bdrip)(?:-\d+p)?(?: remux)?)\b"
);
re!(SPACES, r"\s+");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Movies,
    Shows,
    Anime,
    Mixed,
    Plain,
}
impl Kind {
    pub fn from_str(s: &str) -> Self {
        match s {
            "movies" => Self::Movies,
            "shows" => Self::Shows,
            "anime" => Self::Anime,
            "plain" => Self::Plain,
            _ => Self::Mixed,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    /// Title of the shelf entry the file belongs to.
    pub entry: String,
    pub year: Option<i32>,
    /// show | movie | file
    pub entry_kind: &'static str,
    /// episode | movie | extra | file
    pub file_kind: &'static str,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_end: Option<i32>,
    pub title: String,
    pub file_year: Option<i32>,
    pub source: String,
}

/// Last plausible year in a name. "2049.2017" shares a separator, so matches may overlap; future years are part of the title.
pub fn year_of(s: &str) -> Option<i32> {
    let max = i32::from(jiff::ZonedDateTime::now().year()) + 2;
    let (mut at, mut out) = (0, None);
    while let Some(c) = s.get(at..).and_then(|t| YEAR.captures(t)) {
        let m = c.get(1).unwrap();
        if let Some(y) = m.as_str().parse().ok().filter(|y| *y <= max) {
            out = Some(y);
        }
        at += m.end();
    }
    out
}

fn tidy(s: &str) -> String {
    let mut s = s.to_string();
    if !s.contains(' ') {
        s = s.replace(['.', '_'], " ");
    }
    SPACES
        .replace_all(&s, " ")
        .trim_matches([' ', '-', '.', '_'])
        .to_string()
}

/// A name without tags in brackets and without what follows the first word about its format.
fn bare(raw: &str) -> String {
    let mut s = raw;
    while let Some(m) = LEAD_TAG.find(s) {
        if m.end() >= s.len() {
            break;
        }
        s = &s[m.end()..];
    }
    JUNK.replace(&BRACK.replace_all(s, " "), "").to_string()
}
/// The same with spaces between the words, for names that have dots or underscores there.
pub fn words(raw: &str) -> String {
    let s = bare(raw);
    if s.trim().contains(' ') {
        s
    } else {
        s.replace(['.', '_'], " ")
    }
}

/// "Show (2024) (2024)" -> "Show"; keeps qualifiers such as "(US)".
pub fn clean_title(raw: &str) -> String {
    let mut t = tidy(&bare(raw));
    // Dotted release names carry the year without brackets: "Title.2017.1080p".
    if !raw.trim().contains(' ') {
        if let Some((a, b)) = t.rsplit_once(' ') {
            if year_of(&format!(" {b}")).is_some() && !a.is_empty() {
                t = a.to_string();
            }
        }
    }
    let t2 = YEAR_TAIL.replace(&t, "").to_string();
    let mut t = if t2.trim().is_empty() { t } else { t2 };
    if !t.contains('.') {
        if let (Some(y), true) = (year_of(&format!(" {t}")), t.len() > 6) {
            if let Some(p) = t.rfind(&format!("({y})")) {
                t = t[..p].to_string();
            }
        }
    }
    let t = tidy(&t);
    // "AX paper moon": a short uploader tag in front of an otherwise lowercase name.
    if let Some((a, b)) = t.split_once(' ') {
        if (2..=4).contains(&a.len())
            && a.chars().all(|c| c.is_ascii_uppercase())
            && b.chars().any(|c| c.is_alphabetic())
            && b == b.to_lowercase()
        {
            return title_case(b);
        }
    }
    if t == t.to_lowercase() {
        title_case(&t)
    } else {
        t
    }
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Comparison key: case, punctuation and "&"/"and" differences disappear.
pub fn key(s: &str) -> String {
    let s = s
        .to_lowercase()
        .replace('&', " and ")
        .replace(['\'', '\u{2019}'], "");
    let k: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    SPACES.replace_all(k.trim(), " ").to_string()
}

pub fn sort_key(s: &str) -> String {
    let k = key(s);
    for a in ["the ", "a ", "an "] {
        if let Some(r) = k.strip_prefix(a) {
            if !r.is_empty() {
                return r.to_string();
            }
        }
    }
    k
}

/// Where a name says which episode it is, and what it says.
pub struct Mark {
    pub start: usize,
    pub end: usize,
    pub season: Option<i32>,
    pub ep: i32,
    pub to: Option<i32>,
}
pub fn marker(stem: &str, loose: bool) -> Option<Mark> {
    let n = |c: &regex::Captures, i: usize| c.get(i).and_then(|m| m.as_str().parse::<i32>().ok());
    for r in [&*SXE, &*S_EP, &*NXN] {
        if let Some(c) = r.captures(stem) {
            let m = c.get(0).unwrap();
            return Some(Mark {
                start: m.start(),
                end: m.end(),
                season: n(&c, 1),
                ep: n(&c, 2)?,
                to: if c.len() > 3 { n(&c, 3) } else { None },
            });
        }
    }
    for (r, ok) in [(&*EP, true), (&*DASH, loose)] {
        if !ok {
            continue;
        }
        if let Some(c) = r.captures(stem) {
            let m = c.get(0).unwrap();
            let ep = n(&c, 1)?;
            if (1900..2100).contains(&ep) {
                continue;
            }
            return Some(Mark {
                start: m.start(),
                end: m.end(),
                season: None,
                ep,
                to: None,
            });
        }
    }
    None
}

fn is_extra(dirs: &[&str], stem: &str) -> bool {
    dirs.iter().skip(1).any(|d| {
        matches!(
            d.to_lowercase().as_str(),
            "extras"
                | "featurettes"
                | "sample"
                | "samples"
                | "behind the scenes"
                | "deleted scenes"
                | "trailers"
                | "interviews"
                | "bonus"
        )
    }) || stem.eq_ignore_ascii_case("sample")
        || stem.to_lowercase().ends_with("-trailer")
        || stem.to_lowercase().ends_with("-sample")
}

/// The folders of a path, and the file's name without its ending.
pub fn split(rel: &str) -> (Vec<&str>, &str) {
    let mut dirs: Vec<&str> = rel.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    let file = dirs.pop().unwrap_or("");
    (dirs, file.rsplit_once('.').map_or(file, |x| x.0))
}
/// The folder that names the title. One in the root that is itself only "Season 2" carries none.
pub fn named<'a>(dirs: &[&'a str]) -> Option<&'a str> {
    dirs.first()
        .copied()
        .filter(|d| !SEASON_DIR.is_match(d) && !clean_title(d).is_empty())
}

/// The season that a folder inside the title's own stands for.
pub fn season_of(dirs: &[&str]) -> Option<i32> {
    dirs.iter().skip(1).rev().find_map(|d| {
        if d.eq_ignore_ascii_case("specials") {
            Some(0)
        } else {
            SEASON_DIR.captures(d).and_then(|c| c[1].parse().ok())
        }
    })
}

/// `rel` is the path below the tab's folder.
pub fn parse(rel: &str, kind: Kind) -> Parsed {
    let (dirs, stem) = split(rel);
    let dirs = dirs.as_slice();
    let mut p = Parsed {
        source: SOURCE
            .captures(stem)
            .map(|c| c[1].to_string())
            .unwrap_or_default(),
        ..Default::default()
    };
    p.file_year = year_of(stem);

    if kind == Kind::Plain {
        p.entry = dirs
            .first()
            .map_or_else(|| stem.to_string(), |d| d.to_string());
        p.entry_kind = "file";
        p.file_kind = "file";
        p.title = stem.to_string();
        return p;
    }
    let mark = if kind == Kind::Movies {
        None
    } else {
        marker(stem, kind != Kind::Shows || !dirs.is_empty())
    };
    let season_dir = season_of(dirs);
    let own = match &mark {
        Some(m) => &stem[..m.start],
        None => stem,
    };
    let named = named(dirs);
    p.entry = named.map_or_else(|| clean_title(own), clean_title);
    p.year = named.and_then(year_of).or_else(|| year_of(own));
    if p.entry.is_empty() {
        p.entry = stem.to_string();
    }

    if is_extra(dirs, stem) {
        p.file_kind = "extra";
        p.title = clean_title(stem);
        p.entry_kind = if kind == Kind::Movies {
            "movie"
        } else {
            "show"
        };
        return p;
    }
    if let Some(m) = mark {
        p.entry_kind = "show";
        p.file_kind = "episode";
        p.season = Some(m.season.or(season_dir).unwrap_or(1));
        p.episode = Some(m.ep);
        p.episode_end = m.to.filter(|t| *t > m.ep);
        let tail = BRACK.replace_all(&stem[m.end..], "|").to_string();
        let tail = tail.split('|').next().unwrap_or("");
        let t = tidy(&JUNK.replace(tail, ""));
        if t.len() > 1
            && !matches!(
                t.to_lowercase().as_str(),
                "eng" | "tba" | "sub" | "dub" | "english" | "raw"
            )
        {
            p.title = t;
        }
    } else {
        let in_show = kind == Kind::Shows || (kind == Kind::Anime && dirs.len() > 1);
        p.entry_kind = if in_show && !dirs.is_empty() {
            "show"
        } else {
            "movie"
        };
        p.file_kind = "movie";
        p.title = clean_title(stem.split(" - [").next().unwrap_or(stem));
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ep(rel: &str, k: Kind) -> (String, Option<i32>, Option<i32>, Option<i32>, String) {
        let p = parse(rel, k);
        assert_eq!(p.file_kind, "episode", "{rel}");
        (p.entry, p.year, p.season, p.episode, p.title)
    }
    fn t(
        e: &str,
        y: i32,
        s: i32,
        n: i32,
        x: &str,
    ) -> (String, Option<i32>, Option<i32>, Option<i32>, String) {
        (e.into(), (y > 0).then_some(y), Some(s), Some(n), x.into())
    }

    #[test]
    fn sonarr_names() {
        assert_eq!(
            ep(
                r"Glass Orchard (2024) (2024)\Season 02\Glass Orchard (2024) - S02E03 - Every Window Every Door [ATVP WEBDL-1080p][EAC3 Atmos 5.1][h264]-GRP.mkv",
                Kind::Shows
            ),
            t("Glass Orchard", 2024, 2, 3, "Every Window Every Door")
        );
        assert_eq!(
            ep(
                r"The Lighthouse (UK) (2005)\Season 03\The Lighthouse (UK) (2005) - S03E06 - Low Tide [Bluray-1080p][AC3 5.1][x264]-GRP.mkv",
                Kind::Shows
            ),
            t("The Lighthouse (UK)", 2005, 3, 6, "Low Tide")
        );
        assert_eq!(
            ep(
                r"4 Quiet Rooms (2024)\Season 01\4 Quiet Rooms (2024) - S01E03 - The Long Hallway [NF WEBDL-1080p][EAC3 5.1][x264]-GRP.mkv",
                Kind::Shows
            ),
            t("4 Quiet Rooms", 2024, 1, 3, "The Long Hallway")
        );
        assert_eq!(
            ep(
                r"82nd Avenue (2022)\Season 01\82nd Avenue (2022) - S01E08 - Red Light [x].mkv",
                Kind::Shows
            ),
            t("82nd Avenue", 2022, 1, 8, "Red Light")
        );
        assert_eq!(
            ep(
                r"Millbrook (2020)\Season 05\Millbrook (2020) - S05E02 - TBA [WEBDL-1080p].mkv",
                Kind::Shows
            ),
            t("Millbrook", 2020, 5, 2, "")
        );
        assert_eq!(
            ep(
                r"Mr. Lantern (2015)\Season 04\Mr. Lantern (2015) - S04E12 - hello [AMZN WEBDL-1080p].mkv",
                Kind::Shows
            ),
            t("Mr. Lantern", 2015, 4, 12, "hello")
        );
        assert_eq!(ep(r"Finch - Lost+Found (2017)\Season 01\Finch - Lost+Found (2017) - S01E01 - Lost or Found [x].mkv", Kind::Shows).0, "Finch - Lost+Found");
    }
    #[test]
    fn double_episode() {
        let p = parse(
            r"Neighbours Below (1994)\Season 10\Neighbours Below (1994) - S10E17-E18 - The Last Key [x].mkv",
            Kind::Shows,
        );
        assert_eq!((p.episode, p.episode_end), (Some(17), Some(18)));
    }
    #[test]
    fn film_inside_show() {
        let p = parse(
            r"The Old Harbour (2015)\The Old Harbour Nine Ships Must Sail (2023) - [Remux-1080p][DTS-HD MA 5.1][AVC]-GRP.mkv",
            Kind::Shows,
        );
        assert_eq!(
            (
                p.entry.as_str(),
                p.entry_kind,
                p.file_kind,
                p.file_year,
                p.title.as_str()
            ),
            (
                "The Old Harbour",
                "show",
                "movie",
                Some(2023),
                "The Old Harbour Nine Ships Must Sail"
            )
        );
    }
    #[test]
    fn loose_names() {
        assert_eq!(
            ep("AX paper moon s4 ep 24 eng.mp4", Kind::Mixed),
            t("Paper Moon", 0, 4, 24, "")
        );
        assert_eq!(
            ep("AX lanterns ep 195 eng.mp4", Kind::Mixed),
            t("Lanterns", 0, 1, 195, "")
        );
        assert_eq!(
            ep(
                "[SomeGroup] Hoshi no Tomari - 28 (1080p) [ABCD1234].mkv",
                Kind::Mixed
            ),
            t("Hoshi no Tomari", 0, 1, 28, "")
        );
        assert_eq!(
            ep("Some.Show.S01E02.1080p.WEB-DL.x264.mkv", Kind::Mixed),
            t("Some Show", 0, 1, 2, "")
        );
        assert_eq!(
            ep(
                "Ada Finch - The Patient Gardener (2026) - S01E12 - A First Harvest [ADN WEBDL-1080p].mkv",
                Kind::Mixed
            ),
            t(
                "Ada Finch - The Patient Gardener",
                2026,
                1,
                12,
                "A First Harvest"
            )
        );
    }
    #[test]
    fn movies() {
        let p = parse(
            r"The Amber Road (1999)\The Amber Road (1999) - [v2][Remux-1080p Proper][TrueHD Atmos 7.1][x264]-GRP.mkv",
            Kind::Movies,
        );
        assert_eq!(
            (
                p.entry.as_str(),
                p.year,
                p.entry_kind,
                p.title.as_str(),
                p.source.as_str()
            ),
            (
                "The Amber Road",
                Some(1999),
                "movie",
                "The Amber Road",
                "Remux-1080p"
            )
        );
        let p = parse(
            "Copper.Runner.2049.2017.1080p.BluRay.x264.mkv",
            Kind::Movies,
        );
        assert_eq!(
            (p.entry.as_str(), p.year),
            ("Copper Runner 2049", Some(2017))
        );
        let p = parse(
            r"Hollow The Silent House (2026)\Hollow Out of the Dark (2026) - [x].mkv",
            Kind::Movies,
        );
        assert_eq!(p.entry, "Hollow The Silent House");
    }
    #[test]
    fn keys() {
        assert_eq!(key("The Tinker & Moss"), key("The Tinker and Moss"));
        assert_eq!(key("Look Who's Here"), key("Look Whos Here"));
        assert_eq!(sort_key("The Heron"), "heron");
    }
}
