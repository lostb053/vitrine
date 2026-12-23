//! What the settings page shows. Each row is data; the page draws them all the same way.
use crate::{db::Db, meta, update};
use slint::{ModelRc, SharedString, VecModel};

pub const SECTIONS: &[&str] = &["Shelves", "Library", "Look", "Playback", "Video", "Audio", "Subtitles", "Sonarr and Radarr", "Player files", "Updates and backup", "About"];

fn row(k: &str, label: &str, help: &str, kind: &str, value: String, unit: &str) -> crate::Setting {
    crate::Setting { key: k.into(), label: label.into(), help: help.into(), kind: kind.into(), value: value.into(), unit: unit.into(), current: 0, options: slint::ModelRc::default(), values: slint::ModelRc::default() }
}
fn choice(k: &str, label: &str, help: &str, value: String, opts: &[(&str, &str)]) -> crate::Setting {
    let m = |f: fn(&(&str, &str)) -> SharedString| ModelRc::new(VecModel::from(opts.iter().map(f).collect::<Vec<_>>()));
    crate::Setting { options: m(|o| o.0.into()), values: m(|o| o.1.into()), current: opts.iter().position(|o| o.1 == value).map_or(-1, |i| i as i32), ..row(k, label, help, "choice", value.clone(), "") }
}

fn order(db: &Db) -> crate::Setting {
    let o = meta::order(db);
    let m = |v: Vec<SharedString>| ModelRc::new(VecModel::from(v));
    crate::Setting { options: m(o.iter().map(|s| s.2.into()).collect()), values: m(o.iter().map(|s| s.0.into()).collect()),
        ..row("sources", "Where details come from", "The first source that's sure about a title wins. Use \"Look up again\" below to apply a new order to titles you already have. Matches you made yourself always stay.", "order", String::default(), "") }
}

pub fn rows(db: &Db, section: i32, mpv: &str) -> Vec<crate::Setting> {
    let g = |k: &str| if k.starts_with("mpv.") { update::mpv_get(db, k) } else { db.get(k) };
    let tog = |k: &str, l: &str, h: &str| row(k, l, h, "toggle", g(k), "");
    let txt = |k: &str, l: &str, h: &str, ph: &str| row(k, l, h, "text", g(k), ph);
    let num = |k: &str, l: &str, h: &str, u: &str| row(k, l, h, "number", g(k), u);
    let sec = |k: &str, l: &str, h: &str| row(k, l, h, "secret", g(k), "Paste it here");
    let btn = |k: &str, l: &str, h: &str, b: &str| row(k, l, h, "button", String::default(), b);
    match SECTIONS.get(section as usize).copied().unwrap_or("") {
        "Library" => vec![
            sec("tmdb_key", "TMDB key", "Free from themoviedb.org, under Settings, API. Used for movies and TV shows."),
            order(db),
            tog("scan_on_start", "Scan when Vitrine opens", "Folders are also watched while it's open."),
            btn("rematch", "Look up titles again", "Tries everything that isn't matched by hand.", "Look up again"),
            txt("ffprobe", "ffprobe location", "Reads runtimes and formats. Leave empty to find it automatically.", "Automatic"),
        ],
        "Look" => vec![
            tog("fullscreen", "Full screen", "How Vitrine opens. F11 switches any time."),
            choice("covers", "Cover size", "", g("covers"), &[("Small", "146"), ("Medium", "176"), ("Large", "216")]),
            tog("glow", "Poster light", "The room takes on the colours of the poster you're on."),
            tog("motion", "Motion", "Things glide, tilt and light up. Always off when Windows has animation effects turned off."),
            tog("hide_spoilers", "Hide spoilers", "Plots of episodes you haven't watched stay hidden."),
        ],
        "Playback" => vec![
            tog("autoplay", "Continue to the next episode", "Play lines up the whole show, in order."),
            num("upnext", "Next episode card", "How long before the end it appears.", "seconds"),
            num("threshold", "Counts as watched at", "Skipping to the end doesn't count.", "percent"),
            tog("skip_specials", "Leave specials out of the queue", ""),
            choice("mpv.speed", "Normal speed", "", g("mpv.speed"), &[("1×", "1"), ("1.25×", "1.25"), ("1.5×", "1.5"), ("2×", "2")]),
            tog("mpv.exact", "Exact seeking", "Lands on the exact moment, a little slower on large files."),
        ],
        "Video" => vec![
            choice("mpv.quality", "Quality", "High uses more of the graphics card.", g("mpv.quality"), &[("Fast", "fast"), ("Balanced", "balanced"), ("High", "high")]),
            choice("mpv.hwdec", "Hardware decoding", "", g("mpv.hwdec"), &[("Off", "no"), ("Safe copy", "auto-copy-safe"), ("Direct", "auto-safe")]),
            tog("mpv.deband", "Smooth out colour banding", ""),
            tog("mpv.smooth", "Smooth motion", "Blends frames to match your screen's refresh rate."),
        ],
        "Audio" => vec![
            txt("mpv.alang", "Preferred languages", "Codes in order, such as jpn,eng. A language you pick while watching is remembered for that show.", "Any"),
            tog("mpv.night", "Even out loudness", "Quiet speech gets louder and loud scenes quieter."),
            num("mpv.volmax", "Loudest volume", "", "percent"),
        ],
        "Subtitles" => vec![
            tog("mpv.subson", "Show subtitles", ""),
            txt("mpv.slang", "Preferred languages", "Codes in order, such as eng,en.", "Any"),
            txt("mpv.subfont", "Font", "Any font installed in Windows.", ""),
            num("mpv.subsize", "Size", "", ""),
            num("mpv.subpos", "Height on screen", "100 is the bottom, lower numbers move it up.", ""),
            choice("mpv.subback", "Style", "Applies to plain subtitles.", g("mpv.subback"), &[("Outline", "outline"), ("Shadow", "shadow"), ("Box", "box")]),
        ],
        "Sonarr and Radarr" => vec![
            txt("sonarr_url", "Sonarr address", "", "http://localhost:8989"), sec("sonarr_key", "Sonarr key", "In Sonarr: Settings, General, API Key."),
            txt("radarr_url", "Radarr address", "", "http://localhost:7878"), sec("radarr_key", "Radarr key", "In Radarr: Settings, General, API Key."),
            btn("arr-detect", "Keys on this PC", "Reads both keys from Sonarr's and Radarr's own settings files.", "Find keys"),
            btn("arr-test", "Connection", "Titles they manage are matched exactly.", "Test"),
            tog("arr_delete", "Also remove titles there when I delete them", "This only sets the starting position of the switch in the delete window."),
        ],
        "Updates and backup" => vec![
            btn("mpv-update", "mpv", &format!("Vitrine's own copy: {mpv}"), "Update mpv"), btn("mpv-rollback", "Previous mpv", "Goes back to the build used before the last update.", "Go back"),
            btn("app-update", "Vitrine", &format!("Version {}", env!("CARGO_PKG_VERSION")), "Check for updates"),
            btn("backup", "Library backup", "Made automatically once a day. The newest 10 are kept.", "Back up now"), btn("restore", "Restore a backup", "Replaces the library, history and settings with an earlier copy.", "Choose backup"),
            btn("open-data", "Data folder", "Library, posters, player files and backups.", "Open"),
        ],
        "About" => vec![
            btn("web https://github.com/lostb053/vitrine", &format!("Vitrine {}", env!("CARGO_PKG_VERSION")), "Free and open source under the MIT licence. Copyright © 2026 lostb053.", "Source code"),
            btn("licences", "Third-party licences", "The libraries built into Vitrine, with their licences in full.", "Read them"),
            btn("web https://github.com/mpv-player/mpv", "mpv and FFmpeg", "Separate programs that Vitrine runs. They aren't part of it and keep their own licences, the GPL and LGPL.", "mpv source"),
            btn("web https://github.com/zhongfly/mpv-winbuild", "mpv for Windows", "Updates to mpv come from zhongfly's builds, which include FFmpeg.", "Builds"),
            btn("web https://www.tvmaze.com", "TVmaze", "Show details, shared under CC BY-SA.", "Open TVmaze"),
            btn("web https://anilist.co", "AniList", "Anime details.", "Open AniList"),
        ],
        _ => vec![],
    }
}
