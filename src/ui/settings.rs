//! What the settings page shows. Each row is data; the page draws them all the same way.
use crate::library::db::Db;
use crate::online::arr;
use crate::online::meta;
use crate::system::update;
use slint::{ModelRc, SharedString, VecModel};

/// The pages of the settings, in the order they are listed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Shelves,
    Library,
    Look,
    Playback,
    Video,
    Audio,
    Subtitles,
    Services,
    PlayerFiles,
    Updates,
    About,
}
impl Section {
    /// `ui/pages.slint` draws "Shelves", "Player files" and "About" in its own way and knows them by these names.
    pub const ALL: [(Self, &str); 11] = [
        (Self::Shelves, "Shelves"),
        (Self::Library, "Library"),
        (Self::Look, "Look"),
        (Self::Playback, "Playback"),
        (Self::Video, "Video"),
        (Self::Audio, "Audio"),
        (Self::Subtitles, "Subtitles"),
        (Self::Services, "Sonarr and Radarr"),
        (Self::PlayerFiles, "Player files"),
        (Self::Updates, "Updates and backup"),
        (Self::About, "About"),
    ];
    /// The section at this place in the list. Anything else is the first one.
    pub fn at(i: i32) -> Self {
        let i = usize::try_from(i).unwrap_or(0);
        Self::ALL.get(i).map_or(Self::Shelves, |s| s.0)
    }
    pub fn index(self) -> i32 {
        Self::ALL.iter().position(|s| s.0 == self).unwrap_or(0) as i32
    }
}

fn row(k: &str, label: &str, help: &str, kind: &str, value: String, unit: &str) -> crate::Setting {
    crate::Setting {
        key: k.into(),
        label: label.into(),
        help: help.into(),
        kind: kind.into(),
        value: value.into(),
        unit: unit.into(),
        current: 0,
        options: slint::ModelRc::default(),
        values: slint::ModelRc::default(),
    }
}
fn choice(
    k: &str,
    label: &str,
    help: &str,
    value: String,
    opts: &[(&str, &str)],
) -> crate::Setting {
    let m = |f: fn(&(&str, &str)) -> SharedString| {
        ModelRc::new(VecModel::from(opts.iter().map(f).collect::<Vec<_>>()))
    };
    crate::Setting {
        options: m(|o| o.0.into()),
        values: m(|o| o.1.into()),
        current: opts
            .iter()
            .position(|o| o.1 == value)
            .map_or(-1, |i| i as i32),
        ..row(k, label, help, "choice", value.clone(), "")
    }
}

/// Address and key of every Sonarr and Radarr. Those after the first also have a name, and can be removed.
fn arr_rows(db: &Db) -> Vec<crate::Setting> {
    arr::ids(db).iter().flat_map(|id| one_arr(db, id)).collect()
}
fn one_arr(db: &Db, id: &str) -> Vec<crate::Setting> {
    let name = arr::name(db, id);
    let usual = arr::usual_name(id);
    let app = arr::usual_name(&id[..6]);
    let port = if app == "Sonarr" { "8989" } else { "7878" };
    let more = id.len() > 6;
    let (k_name, k_url, k_key) = (
        format!("{id}_name"),
        format!("{id}_url"),
        format!("{id}_key"),
    );
    let mut v = vec![];
    if more {
        v.push(row(
            &k_name,
            &format!("{usual}, name"),
            "Shown wherever Vitrine mentions it.",
            "text",
            db.get(&k_name),
            &usual,
        ));
    }
    let risky = if arr::exposed(&db.get(&k_url)) {
        "This address isn't encrypted and seems to be outside your home, so the key can be read on the way. Use one that starts with https:// if there is one. It's fine if you reach it through a VPN."
    } else {
        ""
    };
    v.push(row(
        &k_url,
        &format!("{name} address"),
        risky,
        "text",
        db.get(&k_url),
        &format!("http://localhost:{port}"),
    ));
    v.push(row(
        &k_key,
        &format!("{name} key"),
        &format!("In {app}: Settings, General, API Key."),
        "secret",
        db.get(&k_key),
        "Paste it here",
    ));
    if more {
        v.push(row(
            &format!("arr-remove {id}"),
            &format!("Remove {name}"),
            "",
            "button",
            String::default(),
            "Remove",
        ));
    }
    v
}
fn order(db: &Db) -> crate::Setting {
    let o = meta::order(db);
    let m = |v: Vec<SharedString>| ModelRc::new(VecModel::from(v));
    crate::Setting {
        options: m(o.iter().map(|s| s.2.into()).collect()),
        values: m(o.iter().map(|s| s.0.into()).collect()),
        ..row(
            "sources",
            "Where details come from",
            "The first source that's sure about a title wins. Use \"Look up again\" below to apply a new order to titles you already have. Matches you made yourself always stay.",
            "order",
            String::default(),
            "",
        )
    }
}

/// The smallest and largest number a setting takes.
pub fn range(k: &str) -> Option<(f64, f64)> {
    Some(match k {
        "upnext" => (0.0, 600.0),
        "threshold" => (50.0, 99.0),
        "mpv.volmax" => (100.0, 400.0),
        "mpv.subsize" => (10.0, 120.0),
        "mpv.subpos" => (0.0, 150.0),
        _ => return None,
    })
}

/// `lacks`: what the screen can't do, as (it only has one rate, it doesn't have HDR). `open`: backups that still hold readable keys. `held`: player files that are older than Vitrine's, because the person edited them.
pub fn rows(
    db: &Db,
    section: Section,
    mpv: &str,
    lacks: (bool, bool),
    held: &str,
    open: usize,
) -> Vec<crate::Setting> {
    let g = |k: &str| {
        if k.starts_with("mpv.") {
            update::mpv_get(db, k)
        } else {
            db.get(k)
        }
    };
    let tog = |k: &str, l: &str, h: &str| row(k, l, h, "toggle", g(k), "");
    let txt = |k: &str, l: &str, h: &str, ph: &str| row(k, l, h, "text", g(k), ph);
    let num = |k: &str, l: &str, h: &str, u: &str| row(k, l, h, "number", g(k), u);
    let sec = |k: &str, l: &str, h: &str| row(k, l, h, "secret", g(k), "Paste it here");
    let btn = |k: &str, l: &str, h: &str, b: &str| row(k, l, h, "button", String::default(), b);
    match section {
        Section::Library => vec![
            sec(
                "tmdb_key",
                "TMDB key",
                "Free from themoviedb.org, under Settings, API. Used for movies and TV shows.",
            ),
            order(db),
            tog(
                "scan_on_start",
                "Scan when Vitrine opens",
                "Folders are also watched while it's open.",
            ),
            btn(
                "rematch",
                "Look up titles again",
                "Tries everything that isn't matched by hand.",
                "Look up again",
            ),
            txt(
                "ffprobe",
                "ffprobe location",
                "Reads runtimes and formats. Leave empty to find it automatically.",
                "Automatic",
            ),
        ],
        Section::Look => vec![
            tog(
                "fullscreen",
                "Full screen",
                "How Vitrine opens. F11 switches any time.",
            ),
            choice(
                "covers",
                "Cover size",
                "",
                g("covers"),
                &[("Small", "146"), ("Medium", "176"), ("Large", "216")],
            ),
            tog(
                "glow",
                "Glow behind posters",
                "The room takes on the colours of the poster you're on.",
            ),
            tog(
                "motion",
                "Motion",
                "Things glide, tilt and light up. Always off when Windows has animation effects turned off.",
            ),
            tog(
                "hide_spoilers",
                "Hide spoilers",
                "Plots of episodes you haven't watched stay hidden.",
            ),
        ],
        Section::Playback => vec![
            tog(
                "autoplay",
                "Continue to the next episode",
                "Play lines up the whole show, in order.",
            ),
            num(
                "upnext",
                "Next episode card",
                "How long before the end it appears.",
                "seconds",
            ),
            tog(
                "stings",
                "Scenes in the credits",
                "Says so near the end of a movie that has one. Needs a TMDB key.",
            ),
            num(
                "threshold",
                "Counts as watched at",
                "Skipping to the end doesn't count.",
                "percent",
            ),
            tog("skip_specials", "Leave specials out of the queue", ""),
            choice(
                "mpv.speed",
                "Normal speed",
                "",
                g("mpv.speed"),
                &[("1×", "1"), ("1.25×", "1.25"), ("1.5×", "1.5"), ("2×", "2")],
            ),
            tog(
                "mpv.exact",
                "Exact seeking",
                "Lands on the exact moment, a little slower on large files.",
            ),
        ],
        Section::Video => vec![
            choice(
                "mpv.quality",
                "Quality",
                "High uses more of the graphics card.",
                g("mpv.quality"),
                &[("Fast", "fast"), ("Balanced", "balanced"), ("High", "high")],
            ),
            choice(
                "mpv.hwdec",
                "Hardware decoding",
                "",
                g("mpv.hwdec"),
                &[
                    ("Off", "no"),
                    ("Safe copy", "auto-copy-safe"),
                    ("Direct", "auto-safe"),
                ],
            ),
            tog("mpv.deband", "Smooth out colour banding", ""),
            tog(
                "mpv.smooth",
                "Smooth motion",
                "Blends frames to match your screen's refresh rate.",
            ),
            tog(
                "screen_rate",
                "Match the screen to the movie",
                if lacks.0 {
                    "This screen only has one refresh rate, so nothing changes on it."
                } else {
                    "In full screen, the refresh rate changes to one the movie's frames fit into. The screen goes black for a moment, and goes back when you're done."
                },
            ),
            tog(
                "screen_hdr",
                "Turn on HDR for HDR movies",
                if lacks.1 {
                    "This screen doesn't have HDR, so nothing changes on it."
                } else {
                    "In full screen. It's turned off again when you're done."
                },
            ),
        ],
        Section::Audio => vec![
            txt(
                "mpv.alang",
                "Preferred languages",
                "Codes in order, such as jpn,eng. A language you pick while watching is remembered for that show.",
                "Any",
            ),
            tog(
                "mpv.night",
                "Even out loudness",
                "Quiet speech gets louder and loud scenes quieter.",
            ),
            num("mpv.volmax", "Loudest volume", "", "percent"),
        ],
        Section::Subtitles => vec![
            tog("mpv.subson", "Show subtitles", ""),
            txt(
                "mpv.slang",
                "Preferred languages",
                "Codes in order, such as eng,en.",
                "Any",
            ),
            txt("mpv.subfont", "Font", "Any font installed in Windows.", ""),
            num("mpv.subsize", "Size", "", ""),
            num(
                "mpv.subpos",
                "Height on screen",
                "100 is the bottom, lower numbers move it up.",
                "",
            ),
            choice(
                "mpv.subback",
                "Style",
                "Applies to plain subtitles.",
                g("mpv.subback"),
                &[("Outline", "outline"), ("Shadow", "shadow"), ("Box", "box")],
            ),
            tog(
                "lines",
                "Keep subtitle lines for Find a line",
                "So you can find something that was said in what you've watched. Kept on this PC only. Subtitles that are pictures can't be searched.",
            ),
            btn(
                "lines-all",
                "Read what you've already watched",
                "Reads the subtitles of everything you've watched so far. It works through whole files, so this can take hours. It waits while you watch.",
                "Read them",
            ),
            btn(
                "lines-clear",
                "Clear subtitle lines",
                "Removes all lines kept so far.",
                "Clear",
            ),
        ],
        Section::Services => {
            let mut v = arr_rows(db);
            v.extend([
                btn(
                    "arr-add sonarr",
                    "Another Sonarr",
                    "If you run several, such as one for anime. Each title remembers which one manages it.",
                    "Add Sonarr",
                ),
                btn("arr-add radarr", "Another Radarr", "", "Add Radarr"),
                btn(
                    "arr-detect",
                    "Saved API keys",
                    "Reads both keys from Sonarr's and Radarr's own settings files on this PC.",
                    "Find keys",
                ),
                btn(
                    "arr-test",
                    "Connection",
                    "Titles they manage are matched exactly.",
                    "Test",
                ),
                tog(
                    "arr_delete",
                    "Also remove titles there when I delete them",
                    "This only sets the starting position of the switch in the delete window.",
                ),
            ]);
            v
        }
        Section::Updates => {
            let mut v = vec![
                btn(
                    "mpv-update",
                    "mpv",
                    &format!(
                        "Vitrine's own copy: {mpv}.{}",
                        if update::mpv_behind(db) {
                            " Update gets the one that this version of Vitrine was tested with."
                        } else {
                            ""
                        }
                    ),
                    "Update mpv",
                ),
                btn(
                    "mpv-rollback",
                    "Previous mpv",
                    "Goes back to the build used before the last update.",
                    "Go back",
                ),
                btn(
                    "app-update",
                    "Vitrine",
                    &format!("Version {}", env!("CARGO_PKG_VERSION")),
                    "Check for updates",
                ),
                tog(
                    "update_check",
                    "Look for updates once a week",
                    "Asks GitHub for the newest version number and shows it on the shelf. Nothing is downloaded until you say so.",
                ),
                tog(
                    "player_force",
                    "Always update player files",
                    &if held.is_empty() {
                        "A player file you edited normally stays as it is. With this on, Vitrine's newer version replaces it, and yours goes to the backups folder.".to_string()
                    } else {
                        format!(
                            "Held back because you edited it: {held}. With this on, Vitrine's newer version replaces it, and yours goes to the backups folder."
                        )
                    },
                ),
                btn(
                    "changelog",
                    "Changelog",
                    "What's new in each version.",
                    "Read it",
                ),
                btn(
                    "backup",
                    "Library backup",
                    "Made automatically once a day. The newest 10 are kept.",
                    "Back up now",
                ),
                btn(
                    "restore",
                    "Restore a backup",
                    "Replaces the library, history and settings with an earlier copy.",
                    "Choose backup",
                ),
                btn(
                    "open-data",
                    "Data folder",
                    "Library, posters, player files and backups.",
                    "Open",
                ),
            ];
            if open > 0 {
                let (count, which, act) = if open == 1 {
                    ("One backup is".to_string(), "it", "Remove it")
                } else {
                    (format!("{open} backups are"), "one", "Remove them")
                };
                v.insert(
                    v.len() - 1,
                    btn(
                        "open-backups",
                        "Old backups with readable keys",
                        &format!(
                            "{count} from before Vitrine encrypted your TMDB, Sonarr and Radarr keys. Anyone who gets hold of {which} can read them."
                        ),
                        act,
                    ),
                );
            }
            v
        }
        Section::About => vec![
            btn(
                "web https://github.com/lostb053/vitrine",
                &format!("Vitrine {}", env!("CARGO_PKG_VERSION")),
                "Free and open source under the MIT licence. Copyright © 2026 lostb053.",
                "Source code",
            ),
            btn(
                "changelog",
                "Changelog",
                "What's new in each version.",
                "Read it",
            ),
            btn(
                "privacy",
                "Privacy policy",
                "What Vitrine keeps on this PC and what it sends.",
                "Read it",
            ),
            btn(
                "licences",
                "Third-party licences",
                "The libraries built into Vitrine, with their licences in full.",
                "Read them",
            ),
            btn(
                "web https://github.com/mpv-player/mpv",
                "mpv and FFmpeg",
                "Separate programs that Vitrine runs. They aren't part of it and keep their own licences, the GPL and LGPL.",
                "mpv source",
            ),
            btn(
                "web https://sourceforge.net/projects/mpv-player-windows/",
                "mpv for Windows",
                "Updates to mpv come from shinchiro's builds, which include FFmpeg.",
                "Builds",
            ),
            btn(
                "web https://www.tvmaze.com",
                "TVmaze",
                "Show details, shared under CC BY-SA.",
                "Open TVmaze",
            ),
            btn(
                "web https://anilist.co",
                "AniList",
                "Anime details.",
                "Open AniList",
            ),
        ],
        Section::Shelves | Section::PlayerFiles => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_section_finds_its_place() {
        for (i, (s, _)) in Section::ALL.iter().enumerate() {
            assert_eq!((s.index(), Section::at(i as i32)), (i as i32, *s));
        }
        let page = include_str!("../../ui/pages.slint");
        for s in [Section::Shelves, Section::PlayerFiles, Section::About] {
            let name = Section::ALL[s.index() as usize].1;
            assert!(page.contains(&format!("== \"{name}\"")), "{name}");
        }
    }
}
