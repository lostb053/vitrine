//! A title's page: its episodes and files, and what it says about them.
use super::*;

pub(super) fn play_label(next: &up_next::Next, begun: bool, show: bool) -> String {
    match &next.play {
        Some(_) if next.done => "Watch again".into(),
        Some(n) if next.gap.is_some() => format!(
            "Skip to {}",
            if n.kind == "movie" {
                "the film".into()
            } else {
                player::label(n)
            }
        ),
        Some(n) if n.kind == "movie" && show => {
            if n.position > 5.0 {
                "Resume the film".into()
            } else {
                "Continue with the film".into()
            }
        }
        None => match &next.gap {
            Some(up_next::Gap::Away(c, _)) => format!("Continue {c}"),
            _ => "Play".into(),
        },
        Some(_) if !begun => "Play".into(),
        Some(n) if n.kind == "episode" => format!(
            "{} {}",
            if n.position > 5.0 {
                "Resume"
            } else {
                "Continue"
            },
            player::label(n)
        ),
        Some(n) if n.position > 5.0 => format!("Resume at {}", clock(n.position)),
        _ => "Play".into(),
    }
}

pub(super) fn video_label(v: &serde_json::Value) -> String {
    if v.is_null() {
        return String::default();
    }
    let parts = [
        res(v),
        v["codec"]
            .as_str()
            .unwrap_or("")
            .to_uppercase()
            .replace("H264", "H.264"),
        v["hdr"].as_str().unwrap_or("").to_string(),
    ];
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Languages of the audio or subtitle tracks; `code` adds the format of the first one.
pub(super) fn tracks(list: &serde_json::Value, code: bool) -> String {
    let mut v: Vec<String> = list
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let l = a["lang"].as_str().unwrap_or("");
            let l = if l.is_empty() || l == "und" {
                "Unknown".into()
            } else {
                l.to_uppercase()
            };
            if code {
                format!(
                    "{l} {} {}",
                    codec(a),
                    a["ch"].as_str().unwrap_or("").replace("(side)", "")
                )
                .trim()
                .to_string()
            } else {
                l
            }
        })
        .collect();
    v.dedup();
    let n = v.len();
    v.truncate(if code { 1 } else { 3 });
    let mut s = v.join(", ");
    if n > v.len() {
        s += &format!(" +{}", n - v.len());
    }
    s
}

/// Season numbers in order, with specials (season 0) last.
pub(super) fn season_numbers(files: &[MediaFile]) -> Vec<i32> {
    let mut s: Vec<i32> = files
        .iter()
        .filter(|f| f.kind == "episode")
        .filter_map(|f| f.season)
        .collect();
    s.sort_unstable();
    s.dedup();
    if s.first() == Some(&0) {
        s.rotate_left(1);
    }
    s
}

pub(super) fn contents(files: &[MediaFile], seasons: &[i32], count: i64) -> String {
    if seasons.is_empty() {
        return plural(count, "file");
    }
    let of = |k: &str| files.iter().filter(|f| f.kind == k).count() as i64;
    let mut s = format!(
        "{}, {}",
        plural(
            seasons.iter().filter(|s| **s > 0).count().max(1) as i64,
            "season"
        ),
        plural(of("episode"), "episode")
    );
    if of("movie") > 0 {
        s += &format!(", {}", plural(of("movie"), "movie"));
    }
    s
}

pub(super) fn facts(e: &Entry) -> String {
    let mut m: Vec<String> = vec![];
    if let Some(y) = e.year {
        m.push(y.to_string());
    }
    if let Some(r) = e.rating {
        m.push(format!("Rated {r:.1}"));
    }
    if !e.genres.is_empty() {
        m.push(e.genres.clone());
    }
    if let Some(c) = e.status.chars().next() {
        m.push(format!("{}{}", c.to_uppercase(), &e.status[c.len_utf8()..]));
    }
    m.join("  ·  ")
}

pub(super) fn file_info(f: &MediaFile, hide: bool, now: bool) -> FileInfo {
    let i: serde_json::Value = serde_json::from_str(&f.info).unwrap_or_default();
    let stem = std::path::Path::new(&f.rel)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut det = vec![
        res(&i["video"]),
        i["video"]["codec"].as_str().unwrap_or("").to_uppercase(),
        i["audio"]
            .as_array()
            .and_then(|a| a.first())
            .map(codec)
            .unwrap_or_default(),
        f.source.clone(),
        f.aired.clone(),
    ];
    det.retain(|s| !s.is_empty());
    FileInfo {
        id: f.id as i32,
        code: if f.kind == "episode" {
            player::label(f)
        } else if f.kind == "extra" {
            "Extra".into()
        } else {
            f.year.map_or_else(|| "File".into(), |y| y.to_string())
        }
        .into(),
        title: if !f.title.is_empty() {
            f.title.clone()
        } else if f.kind == "episode" {
            format!("Episode {}", f.episode.unwrap_or(0))
        } else {
            stem
        }
        .into(),
        plot: if hide {
            String::default()
        } else {
            f.plot.replace('\n', " ")
        }
        .into(),
        detail: det.join("  ·  ").into(),
        runtime: time(f.duration).into(),
        size: size(f.size).into(),
        weight: (f.duration as f32).max(60.0),
        progress: if f.duration > 0.0 {
            (f.position / f.duration) as f32
        } else {
            0.0
        },
        watched: f.watched,
        offline: !f.online,
        now,
        season: f.season.unwrap_or(-1),
        loose: false,
    }
}

pub(super) fn res(v: &serde_json::Value) -> String {
    match (v["w"].as_i64().unwrap_or(0), v["h"].as_i64().unwrap_or(0)) {
        (0, _) => "",
        (w, h) if w >= 3400 || h >= 2000 => "4K",
        (w, h) if w >= 2400 || h >= 1400 => "1440p",
        (w, h) if w >= 1800 || h >= 1000 => "1080p",
        (w, h) if w >= 1200 || h >= 700 => "720p",
        _ => "SD",
    }
    .into()
}

pub fn codec(a: &serde_json::Value) -> String {
    let p = a["profile"].as_str().unwrap_or("");
    if p.contains("Atmos") {
        return "Atmos".into();
    }
    match a["codec"].as_str().unwrap_or("") {
        "dts" if p.contains("MA") => "DTS-HD MA".into(),
        "truehd" => "TrueHD".into(),
        c => c.to_uppercase(),
    }
}

pub(super) fn wire_info(app: &App) {
    app.on_play(|i| {
        ui(|u| {
            if i == 0 {
                u.go_on();
            } else {
                u.play(Some(i64::from(i)), false);
            }
        });
    });
    app.on_play_start(|| {
        ui(|u| u.play(None, true));
    });
    app.on_pick_season(|s| {
        ui(|u| {
            u.season = s;
            u.show_info();
        });
    });
    app.on_toggle_file(|i, w| {
        ui(|u| {
            if let Ok(Some(f)) = u.db().file(i as i64) {
                let n = format!("{} {}", u.app.get_info().title, player::label(&f));
                u.mark(vec![f], n, w);
            }
        });
    });
    app.on_toggle_season(|s, w| {
        ui(|u| {
            let n = format!("{} season {s}", u.app.get_info().title);
            let f = u.files_of(Some(s));
            u.mark(f, n, w);
        });
    });
    app.on_toggle_all(|w| {
        ui(|u| {
            let n = u.app.get_info().title.to_string();
            let f = u
                .files_of(None)
                .into_iter()
                .filter(|f| f.kind != "extra")
                .collect();
            u.mark(f, n, w);
        });
    });
    app.on_fix_match(|| {
        ui(|u| {
            if let Ok(Some(e)) = u.db().entry(u.entry) {
                u.app.set_dlg_input(e.title.into());
                u.app
                    .set_dlg_input2(e.year.map(|y| y.to_string()).unwrap_or_default().into());
                u.ask(
                    "match",
                    "Which title is this?",
                    "Your choice is kept, even when titles are looked up again.",
                    "",
                    "",
                    Pending::None,
                );
                u.search_match();
            }
        });
    });
    app.on_enlarge(|| {
        ui(|u| u.enlarge());
    });
    app.on_pick_poster(|| {
        ui(|u| {
            let (id, d, art) = (u.entry, u.db(), u.cx.paths.art());
            std::thread::spawn(move || {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("Images", &["jpg", "jpeg", "png", "webp"])
                    .pick_file()
                {
                    let r = std::fs::read(&f)
                        .map_err(anyhow::Error::from)
                        .and_then(|b| meta::choose_poster(&d, &art, id, &b));
                    later(move |u| {
                        if u.ok(r).is_some() {
                            u.changed();
                            u.need(id);
                        }
                    });
                }
            });
        });
    });
    app.on_deepen(|| {
        ui(|u| {
            let f = u.files_of(None);
            u.deepen(&f);
        });
    });
    app.on_show_file(|i| {
        ui(|u| {
            if let Some(f) = u.files_of(None).into_iter().find(|f| f.id == i64::from(i)) {
                if f.online {
                    explore(&f.path(), true);
                } else {
                    u.say("The drive isn't connected.");
                }
            }
        });
    });
    app.on_reveal(|| {
        ui(|u| {
            if let Some(f) = u.files_of(None).into_iter().find(|f| f.online) {
                explore(&f.path(), true);
            } else {
                u.say("The drive isn't connected.");
            }
        });
    });
    app.on_rename_file(|i| {
        ui(|u| {
            if let Ok(Some(f)) = u.db().file(i as i64) {
                let s = f
                    .path()
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                u.app.set_dlg_input(s.into());
                u.ask(
                    "rename",
                    "Rename file",
                    "Subtitles with the same name are renamed too.",
                    "",
                    "Rename",
                    Pending::Rename(f.id),
                );
            }
        });
    });
    app.on_remove_file(|i| {
        ui(|u| {
            if let Ok(Some(f)) = u.db().file(i as i64) {
                let t = u.app.get_info().title.to_string();
                let n = if f.kind == "episode" {
                    format!("{t} {}", player::label(&f))
                } else if f.title.is_empty() {
                    t
                } else {
                    f.title.clone()
                };
                let e = u.entry;
                u.ask_delete(vec![(e, vec![f], n)]);
            }
        });
    });
    app.on_remove_season(|s| {
        ui(|u| {
            let n = format!("{} season {s}", u.app.get_info().title);
            let f = u.files_of(Some(s));
            let e = u.entry;
            u.ask_delete(vec![(e, f, n)]);
        });
    });
    app.on_remove_entry(|| {
        ui(|u| {
            let n = u.app.get_info().title.to_string();
            let f = u.files_of(None);
            let e = u.entry;
            u.ask_delete(vec![(e, f, n)]);
        });
    });
}

impl Ui {
    pub(super) fn show_info(&mut self) {
        let d = self.db();
        let Ok(Some(e)) = d.entry(self.entry) else {
            self.entry = 0;
            if self.app.get_page() == "info" {
                self.app.set_page("shelf".into());
                self.app.invoke_focus_shelf();
            }
            return;
        };
        let files = d.files(e.id).unwrap_or_default();
        let ahead = self.ahead(&d, &files);
        let next = ahead.0.play.clone();
        let begun = files.iter().any(|f| f.watched || f.position > 0.0);
        let play = play_label(&ahead.0, begun, e.kind == "show");
        let info: serde_json::Value = files
            .iter()
            .find(|f| !f.info.is_empty())
            .and_then(|f| serde_json::from_str(&f.info).ok())
            .unwrap_or_default();
        let seasons = season_numbers(&files);
        if !seasons.contains(&self.season) {
            self.season = next
                .as_ref()
                .and_then(|n| n.season)
                .filter(|s| seasons.contains(s))
                .or(seasons.first().copied())
                .unwrap_or(-1);
        }
        let contents = contents(&files, &seasons, e.count);
        let art = self.cx.paths.art();
        let load = |n: &str| {
            (!n.is_empty())
                .then(|| Image::load_from_path(&art.join(n)).ok())
                .flatten()
        };
        let old = self.app.get_info();
        let same = old.id as i64 == e.id;
        let back = if same && old.has_backdrop {
            Some(old.backdrop.clone())
        } else if e.backdrop.is_empty() {
            None
        } else {
            faded(&art.join(&e.backdrop))
        };
        self.app.set_info(Info {
            id: e.id as i32,
            title: e.title.as_str().into(),
            meta: facts(&e).into(),
            plot: e.plot.as_str().into(),
            genres: e.genres.as_str().into(),
            people: e.people.as_str().into(),
            source: e.provider.as_str().into(),
            size: size(e.size).into(),
            runtime: time(e.duration).into(),
            count: contents.into(),
            video: video_label(&info["video"]).into(),
            audio: tracks(&info["audio"], true).into(),
            subs: tracks(&info["subs"], false).into(),
            drive: e.drives.as_str().into(),
            poster: self
                .images
                .get(&e.id)
                .map(|i| i.1.clone())
                .unwrap_or_default(),
            has_backdrop: back.is_some(),
            backdrop: back.unwrap_or_default(),
            glow: if e.poster.is_empty() {
                Image::default()
            } else {
                load(&meta::glow_name(&e.poster)).unwrap_or_default()
            },
            color: rgb(e.color),
            play: play.into(),
            offline: !e.online,
            watched_all: e.count > 0 && e.watched == e.count,
            matched: e.matched.as_str().into(),
            gap: ahead.1.as_str().into(),
            note: moving::left(&d, e.id).unwrap_or_default().into(),
            stuck: next.is_none() && !ahead.1.is_empty(),
        });
        self.deepen(&files);
        self.show_order(&files);
        let hide = d.on("hide_spoilers");
        let now = next.map_or(0, |n| n.id);
        let show = seasons.iter().any(|s| *s > 0);
        let conv = |f: &MediaFile| FileInfo {
            loose: show && crate::library::order::loose(f),
            ..file_info(f, hide && !f.watched, f.id == now && begun)
        };
        self.app.set_seasons(model(
            seasons
                .iter()
                .map(|s| {
                    let v: Vec<_> = files
                        .iter()
                        .filter(|f| f.kind == "episode" && f.season == Some(*s))
                        .collect();
                    SeasonInfo {
                        name: if *s == 0 {
                            "Specials".into()
                        } else {
                            format!("Season {s}").into()
                        },
                        number: *s,
                        watched: v.iter().filter(|f| f.watched).count() as i32,
                        total: v.len() as i32,
                        runtime: time(v.iter().map(|f| f.duration).sum()).into(),
                        size: size(v.iter().map(|f| f.size).sum()).into(),
                    }
                })
                .collect(),
        ));
        self.app.set_ribbon(model(
            files
                .iter()
                .filter(|f| f.kind == "episode" && f.season == Some(self.season))
                .map(conv)
                .collect(),
        ));
        self.app.set_films(model(
            files
                .iter()
                .filter(|f| f.kind != "episode")
                .map(conv)
                .collect(),
        ));
        self.app.set_season(self.season);
    }
    /// What "Continue" plays, and a sentence if something should have come before it.
    pub(super) fn ahead(&self, d: &Db, files: &[MediaFile]) -> (up_next::Next, String) {
        let n = up_next::next(
            files,
            &d.listing(self.entry).unwrap_or_default(),
            !d.on("skip_specials"),
            &crate::library::week::local(crate::library::db::now())
                .date()
                .to_string(),
        );
        let said = n
            .gap
            .as_ref()
            .map(|g| {
                up_next::words(
                    g,
                    &if let up_next::Gap::Away(_, f) = g {
                        crate::library::disks::called(d, *f)
                    } else {
                        String::default()
                    },
                )
            })
            .unwrap_or_default();
        (n, said)
    }
    /// Fills the opened info strip; long shows only pay for it when someone looks.
    pub(super) fn deepen(&mut self, files: &[MediaFile]) {
        if !self.app.get_deep() {
            return;
        }
        self.app.set_specs(model(details::specs(files)));
        self.app.set_paths(model(details::paths(files)));
    }
    pub(super) fn files_of(&self, season: Option<i32>) -> Vec<MediaFile> {
        self.db()
            .files(self.entry)
            .unwrap_or_default()
            .into_iter()
            .filter(|f| season.is_none() || (f.kind == "episode" && f.season == season))
            .collect()
    }
    pub(super) fn mark(&mut self, files: Vec<MediaFile>, what: String, w: bool) {
        let r = ops::mark(&self.db(), &what, &files, w);
        self.ok(r);
        self.changed();
    }
    /// Loads a title as if its page were open, so the page's own actions work from the shelf.
    pub(super) fn target(&mut self, id: i64) {
        self.entry = id;
        self.season = -1;
        self.show_info();
    }
    /// False when the new name can't be used, so that it can be changed.
    pub(super) fn rename_file(&mut self, id: i64) -> bool {
        let d = self.db();
        let n = self.app.get_dlg_input().trim().to_string();
        let Ok(Some(f)) = d.file(id) else { return true };
        if let Some(p) = self.let_go_of(&[f.entry_id]) {
            p.close();
        }
        let r = ops::rename(&d, &f, &n);
        let fine = self.ok(r).is_some();
        if fine {
            self.say("Renamed.");
        }
        fine
    }
}
