//! The settings page: changing a setting, shelves and folders, backups and services.
use super::*;

pub(super) fn test_arr(d: &Db) -> String {
    let v = arr::all(d);
    if v.is_empty() {
        return "There's no key yet.".into();
    }
    let said: Vec<String> = v
        .iter()
        .map(|a| match a.test() {
            Ok(v) => format!("{} {v} connected", a.name),
            Err(e) => {
                note(&format!("{e:#}"));
                if e.is::<arr::Elsewhere>() {
                    e.to_string()
                } else {
                    format!("{} did not answer", a.name)
                }
            }
        })
        .collect();
    format!("{}.", said.join(", "))
}

pub(super) const NOT_NOW: &str = "A title is on its way to another drive. Wait for it or cancel the move, then restore the backup.";

pub(super) fn restore(cx: &Cx, from: &std::path::Path) -> Result<()> {
    let src =
        rusqlite::Connection::open_with_flags(from, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let n: i64 = src.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('tabs','files','settings')",
        [],
        |r| r.get(0),
    )?;
    if n != 3 {
        anyhow::bail!("That file isn't a Vitrine backup.");
    }
    cx.db.backup(&cx.paths.backups(), 11)?;
    cx.db.replace(&src)?;
    let _ = cx.db.log(
        "Restored",
        "Library from a backup",
        &from.display().to_string(),
        0,
        "",
    );
    let _ = cx.jobs.send(Job::Scan);
    Ok(())
}

/// Vitrine's own licence and everyone else's, cut into lines short enough to show.
pub(super) fn licence_lines() -> Vec<SharedString> {
    let mut out = vec![];
    for l in [
        "Vitrine\n",
        include_str!("../../LICENSE"),
        "\n",
        include_str!("../../assets/third-party.txt"),
    ]
    .into_iter()
    .flat_map(str::lines)
    {
        let mut line = String::default();
        for w in l.split_inclusive(' ') {
            if !line.is_empty() && line.chars().count() + w.trim_end().chars().count() > 100 {
                out.push(line.trim_end().into());
                line.clear();
            }
            line += w;
        }
        out.push(line.trim_end().into());
    }
    out
}

/// Folders with a usual name at the top of a drive, in its "Media" folder or in Windows' own Videos folder, as (name, kind, paths).
pub fn suggest() -> Vec<(String, &'static str, Vec<String>)> {
    let mut places: Vec<std::path::PathBuf> = (b'C'..=b'Z')
        .flat_map(|l| {
            [
                format!("{}:\\", l as char).into(),
                format!("{}:\\Media", l as char).into(),
            ]
        })
        .collect();
    places.extend(std::env::var_os("USERPROFILE").map(|p| std::path::Path::new(&p).join("Videos")));
    usual_folders(&places)
}

pub(super) fn usual_folders(
    places: &[std::path::PathBuf],
) -> Vec<(String, &'static str, Vec<String>)> {
    let mut out: Vec<(String, &str, Vec<String>)> = vec![];
    for e in places
        .iter()
        .flat_map(|p| std::fs::read_dir(p).into_iter().flatten().flatten())
        .filter(|e| e.path().is_dir())
    {
        let n = e.file_name().to_string_lossy().to_string();
        let k = match n.to_lowercase().as_str() {
            "movies" | "films" => "movies",
            "tv shows" | "tv" | "shows" | "series" => "shows",
            "anime" => "anime",
            _ => continue,
        };
        let p = e.path().to_string_lossy().to_string();
        match out.iter_mut().find(|x| x.0.eq_ignore_ascii_case(&n)) {
            Some(x) => x.2.push(p),
            None => out.push((n, k, vec![p])),
        }
    }
    out.sort_by_key(|x| KINDS.iter().position(|k| *k == x.1));
    out
}

pub(super) fn wire_settings(app: &App) {
    app.on_open_settings(|| {
        ui(|u| {
            u.page("settings");
            u.same_section();
        });
    });
    app.on_add_key(|| {
        ui(|u| {
            u.page("settings");
            u.section(Section::Library);
        });
    });
    app.on_change(|k, v| {
        ui(|u| u.change(&k, &v));
    });
    app.on_act(|k| {
        ui(|u| u.act(&k));
    });
    app.on_add_tab(|| {
        ui(|u| {
            let _ = u.db().add_tab(NEW_SHELF, "");
            u.changed();
        });
    });
    app.on_name_tab(|i, n| {
        ui(|u| u.name_tab(i64::from(i), &n));
    });
    app.on_kind_tab(|i, k| {
        ui(|u| u.kind_tab(i64::from(i), k as usize));
    });
    app.on_move_tab(|i, d| {
        ui(|u| {
            let _ = u.db().move_tab(i as i64, d);
            u.changed();
        });
    });
    app.on_remove_tab(|i| {
        ui(|u| u.ask_drop_tab(i64::from(i)));
    });
    app.on_add_folder(|i| {
        ui(|u| u.add_folders(i64::from(i)));
    });
    app.on_remove_folder(|i| {
        ui(|u| u.ask_drop_folder(i64::from(i)));
    });
}

/// Lets the person pick a backup file, and asks before it replaces anything.
fn choose_backup(dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        let Some(f) = rfd::FileDialog::new()
            .set_directory(dir)
            .add_filter("Vitrine backup", &["db"])
            .pick_file()
        else {
            return;
        };
        let name = f.file_name().unwrap_or_default();
        let text = format!(
            "{} replaces the current library, watch history and settings. Today's state is backed up first.",
            name.to_string_lossy()
        );
        later(move |u| {
            u.ask(
                "confirm",
                "Restore this backup?",
                &text,
                "",
                "Restore",
                Pending::Restore(f.clone()),
            );
        });
    });
}

pub(super) const NEW_SHELF: &str = "New shelf";

pub(super) const KINDS: [&str; 5] = ["movies", "shows", "anime", "mixed", "plain"];

impl Ui {
    /// What this screen can't do, for the page about video.
    pub(super) fn lacks(&self, section: Section) -> (bool, bool) {
        if section != Section::Video {
            return (false, false);
        }
        win::slint_hwnd(self.app.window())
            .and_then(screen::here)
            .map_or((false, false), |s| screen::lacks(&s))
    }
    pub(super) fn at_section(&self, s: Section) -> bool {
        Section::at(self.app.get_section()) == s
    }
    /// Draws the open section again.
    pub(super) fn same_section(&mut self) {
        self.section(Section::at(self.app.get_section()));
    }
    pub(super) fn section(&mut self, s: Section) {
        self.app.set_section(s.index());
        self.show_section(s);
        if s == Section::Shelves {
            self.tab_edits();
        }
        if s == Section::PlayerFiles {
            self.reload_file();
        }
    }
    pub(super) fn section_rows(&mut self, s: Section) -> Vec<Setting> {
        let v = if s == Section::Updates {
            self.mpv_version()
        } else {
            String::default()
        };
        let held = if s == Section::Updates {
            update::held(&self.db(), &self.cx.paths).join(", ")
        } else {
            String::default()
        };
        settings::rows(
            &self.db(),
            s,
            &v,
            self.lacks(s),
            &held,
            self.maintenance.open.len(),
        )
    }
    pub(super) fn show_section(&mut self, s: Section) {
        let r = self.section_rows(s);
        self.app.set_settings(model(r));
    }
    pub(super) fn name_tab(&mut self, id: i64, name: &str) {
        let n = name.trim();
        if n.is_empty() {
            return;
        }
        if let Some(mut t) = self
            .tabs
            .iter()
            .find(|t| t.id == id && t.name != n)
            .cloned()
        {
            t.name = n.into();
            let r = self.cx.db.save_tab(&t);
            self.ok(r);
            self.changed();
        }
    }
    /// What a shelf holds decides how its files are read and where names are looked up, so nothing goes online before this is chosen.
    pub(super) fn kind_tab(&mut self, id: i64, k: usize) {
        let Some(mut t) = self.tabs.iter().find(|t| t.id == id).cloned() else {
            return;
        };
        let new = t.kind.is_empty();
        if t.kind == KINDS[k] {
            return;
        }
        t.kind = KINDS[k].into();
        if new {
            if t.name == NEW_SHELF {
                t.name = ["Movies", "TV shows", "Anime", "Mixed", "Videos"][k].into();
            }
            if t.kind == "mixed" {
                (t.sort, t.desc) = ("added".into(), true);
            }
        }
        let r = self
            .cx
            .db
            .save_tab(&t)
            .and_then(|_| scan::reparse(&self.cx.db, t.id));
        self.ok(r);
        let _ = self.cx.jobs.send(Job::Scan);
        self.changed();
    }
    pub(super) fn add_folders(&mut self, tab: i64) {
        if self.tabs.iter().any(|t| t.id == tab && t.kind.is_empty()) {
            self.say("Say what this shelf holds first.");
            return;
        }
        let d = self.db();
        std::thread::spawn(move || {
            if let Some(v) = rfd::FileDialog::new()
                .set_title("Choose folders for this shelf")
                .pick_folders()
            {
                for f in v {
                    let p = f.to_string_lossy().to_string();
                    let x = scan::volume(&p).unwrap_or_default();
                    let _ = d.add_folder(tab, &p, x.0, &x.1);
                }
                later(|u| {
                    let _ = u.cx.jobs.send(Job::Scan);
                    u.changed();
                });
            }
        });
    }
    pub(super) fn tab_edits(&mut self) {
        let f = self.db().folders(None).unwrap_or_default();
        self.tabs = self.db().tabs().unwrap_or_default();
        self.app.set_tab_edits(model(
            self.tabs
                .iter()
                .map(|t| TabEdit {
                    id: t.id as i32,
                    name: t.name.as_str().into(),
                    kind: KINDS
                        .iter()
                        .position(|k| *k == t.kind)
                        .map_or(-1, |i| i as i32),
                    folders: model(
                        f.iter()
                            .filter(|x| x.tab_id == t.id)
                            .map(|x| FolderInfo {
                                id: x.id as i32,
                                path: x.path.as_str().into(),
                                label: x.label.as_str().into(),
                                online: x.online,
                            })
                            .collect(),
                    ),
                })
                .collect(),
        ));
    }
    pub(super) fn change(&mut self, k: &str, v: &str) {
        let d = self.db();
        let v = v.trim();
        let v = if k.starts_with("mpv.") && v.is_empty() {
            "-"
        } else {
            v
        };
        if let Some((s, by)) = (k == "sources").then(|| v.split_once(':')).flatten() {
            let v = meta::reorder(&d, s, by.parse().unwrap_or(0));
            self.change(k, &v);
            return;
        }
        if let Some((lo, hi)) = settings::range(k)
            .filter(|(lo, hi)| !v.parse::<f64>().is_ok_and(|n| (*lo..=*hi).contains(&n)))
        {
            self.say(&format!("That needs to be a number from {lo} to {hi}."));
        } else {
            let r = d.put(k, v);
            self.ok(r);
        }
        if k.starts_with("mpv.") {
            let r = update::write_managed(&d, &self.cx.paths);
            self.ok(r);
        }
        if k.ends_with("_name") {
            self.same_section();
            return;
        }
        if k == "fullscreen" {
            self.set_full(v == "1");
        }
        if matches!(k, "covers" | "glow" | "motion") {
            self.look();
            self.arrange();
        }
        if (k == "tmdb_key" || arr::is_key(k)) && !v.is_empty() {
            let _ = self.cx.jobs.send(Job::Rematch);
        }
        if k == "update_check" && v == "0" {
            self.update_out("");
        }
        if k == "player_force" && v == "1" {
            let r = update::ensure_config(&d, &self.cx.paths);
            self.ok(r);
            self.same_section();
            return;
        }
        let s = Section::at(self.app.get_section());
        let rows = self.section_rows(s);
        let m = self.app.get_settings();
        for (i, r) in rows.into_iter().enumerate() {
            if r.key == k {
                m.set_row_data(i, r);
            }
        }
    }
    /// Reads the API keys from Sonarr's and Radarr's own config files.
    pub(super) fn find_keys(&mut self) {
        let d = self.db();
        let mut got = vec![];
        for n in ["Sonarr", "Radarr"] {
            let f = std::path::Path::new(&std::env::var_os("ProgramData").unwrap_or_default())
                .join(n)
                .join("config.xml");
            if let Some(x) = std::fs::read_to_string(f).ok().and_then(|t| {
                Some(
                    t.split("<ApiKey>")
                        .nth(1)?
                        .split("</ApiKey>")
                        .next()?
                        .to_string(),
                )
            }) {
                if d.put(&format!("{}_key", n.to_lowercase()), &x).is_ok() {
                    got.push(n);
                }
            }
        }
        if got.is_empty() {
            self.say("No keys found. Copy them from Settings, General in each app.");
        } else {
            self.say(&format!("Found {}.", got.join(" and ")));
            let _ = self.cx.jobs.send(Job::Rematch);
        }
        self.section(Section::Services);
    }
    pub(super) fn act(&mut self, k: &str) {
        let (d, p) = (self.db(), self.cx.paths.clone());
        match k {
            "rematch" => {
                let _ = self.cx.jobs.send(Job::Rematch);
                self.say("Looking titles up again.");
            }
            k if k.starts_with("arr-") => self.act_arr(k),
            "mpv-update" | "mpv-rollback" if self.player.is_some() => {
                self.say("Close the player first.");
            }
            "mpv-update" => self.background("Checking mpv…", move || update::mpv_update(&d, &p)),
            "mpv-rollback" => self.background("Switching…", move || update::mpv_rollback(&d, &p)),
            "app-update" => self.find_update(),
            "changelog" => self.open_changelog(),
            "privacy" => self.open_privacy(),
            "licences" => {
                if self.app.get_licences().row_count() == 0 {
                    self.app.set_licences(model(licence_lines()));
                }
                self.app.set_page("licences".into());
            }
            k if k.starts_with("web https://") => {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(&k[4..])
                    .spawn();
            }
            "backup" => self.background("Backing up…", move || {
                d.backup(&p.backups(), 10).map(|_| "Backup saved.".into())
            }),
            "restore" if moving::now().is_some() => self.say(NOT_NOW),
            "restore" => choose_backup(p.backups()),
            "open-data" => explore(&p.data, false),
            "open-config" => explore(&p.config(), false),
            "lines-all" => self.read_older(),
            _ => self.ask_act(k),
        }
    }
    /// The buttons that ask before they do anything.
    fn ask_act(&mut self, k: &str) {
        let (head, text, act, then) = match k {
            "open-backups" => (
                "Remove these backups?",
                "They're deleted for good, not put in the Recycle Bin, because your keys can be read in them. Newer backups and your library stay.",
                "Remove",
                Pending::Backups,
            ),
            "lines-clear" => (
                "Clear subtitle lines?",
                "The subtitle lines kept so far are removed from this PC. What you watch from now on is still read, unless you turn that off.",
                "Clear",
                Pending::Lines,
            ),
            "reset-config" => (
                "Reset player files?",
                "Player files and the player options in Settings go back to their defaults. Your current files are kept in the backups folder.",
                "Reset player files",
                Pending::Reset,
            ),
            _ => return,
        };
        self.ask("confirm", head, text, "", act, then);
    }
    /// The buttons of the Sonarr and Radarr settings.
    pub(super) fn act_arr(&mut self, k: &str) {
        let d = self.db();
        match k {
            "arr-detect" => self.find_keys(),
            "arr-add sonarr" | "arr-add radarr" => {
                let r = arr::add(&d, &k[8..]);
                self.ok(r);
                self.section(Section::Services);
            }
            k if k.starts_with("arr-remove ") => {
                let id = k[11..].to_string();
                let n = arr::name(&d, &id);
                self.ask("confirm", &format!("Remove {n}?"), "Vitrine forgets its address and key. Nothing changes in Sonarr or Radarr, and your titles keep their details.", "", "Remove", Pending::Arr(id));
            }
            "arr-test" => self.background("Testing…", move || Ok(test_arr(&d))),
            _ => {}
        }
    }
    fn ask_drop_tab(&mut self, id: i64) {
        let n = self.tabs.iter().find(|t| t.id == id);
        let n = n.map(|t| t.name.clone()).unwrap_or_default();
        self.ask(
            "confirm",
            &format!("Remove the {n} shelf?"),
            "Your files stay where they are. If you add them again, Vitrine still knows what you've watched.",
            "",
            "Remove shelf",
            Pending::Tab(id),
        );
    }
    fn ask_drop_folder(&mut self, id: i64) {
        let all = self.db().folders(None).unwrap_or_default();
        let n = all.into_iter().find(|f| f.id == id);
        let n = n.map(|f| f.path).unwrap_or_default();
        self.ask(
            "confirm",
            "Remove this folder from the shelf?",
            &format!(
                "{n} and its files stay on the drive. If you add it again, Vitrine still knows what you've watched."
            ),
            "",
            "Remove folder",
            Pending::Folder(id),
        );
    }
    pub(super) fn drop_tab(&mut self, id: i64) {
        let d = self.db();
        let n = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.name.clone())
            .unwrap_or_default();
        let r = d.remove_tab(id);
        if self.ok(r).is_some() {
            let _ = d.log(
                "Removed",
                &format!("Shelf {n}"),
                "Files on disk were not touched.",
                0,
                "",
            );
        }
    }
    pub(super) fn drop_folder(&mut self, id: i64) {
        let d = self.db();
        let n = d
            .folders(None)
            .unwrap_or_default()
            .into_iter()
            .find(|f| f.id == id)
            .map(|f| f.path)
            .unwrap_or_default();
        let r = d.remove_folder(id);
        if self.ok(r).is_some() {
            let _ = d.log(
                "Removed",
                &format!("Folder {n} from its shelf"),
                "Files on disk were not touched.",
                0,
                "",
            );
        }
    }
    pub(super) fn restore_backup(&mut self, p: &std::path::Path) {
        if moving::now().is_some() {
            self.say(NOT_NOW);
            return;
        }
        if let Some(p) = self.end() {
            p.close();
        }
        let r = restore(&self.cx, p);
        if self.ok(r).is_some() {
            self.say("Backup restored.");
            self.look();
        }
    }
    pub(super) fn reset_player(&mut self) {
        let r = update::reset_config(&self.db(), &self.cx.paths);
        if self.ok(r).is_some() {
            self.say("Player reset. Your previous files are in the backups folder.");
            self.reload_file();
        }
    }
}
