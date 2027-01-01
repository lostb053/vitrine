//! What must not be lost or sprung on anyone: text that isn't saved yet, posters somebody chose, and updates that wait for a good moment.
use super::*;

/// Where the person was going when they were asked about their changes.
#[derive(Clone, Copy)]
pub enum Goal {
    File(i32),
    Section(Section),
    Back,
    Close,
}

#[derive(Default)]
pub struct State {
    /** The player file that is open, by name: the list can change underneath it. */
    file: String,
    /** What the line below the shelf asks for, besides an update. */
    pub checks: Vec<MenuItem>,
    /** What it says about a new version, or nothing. */
    update_note: String,
    /** Downloaded, and only waiting for a restart. */
    ready: Option<update::Update>,
    /** It's already looking for a good moment. */
    looking: bool,
    /** mpv's version, once it has been asked. */
    mpv: String,
    /** Backups that still hold readable keys. */
    pub open: Vec<std::path::PathBuf>,
}

impl Ui {
    // ---- text that isn't saved yet
    /// Saves what was typed into a field that hasn't lost the keyboard yet. It would be gone with the page otherwise.
    pub(super) fn save_draft(&mut self) {
        let g = self.app.global::<Draft>();
        let (k, v) = (g.get_key(), g.get_value());
        if k.is_empty() {
            return;
        }
        g.set_key("".into());
        match k.strip_prefix("shelf ").and_then(|i| i.parse().ok()) {
            Some(id) => self.name_tab(id, &v),
            None => self.change(&k, &v),
        }
    }
    /// Goes there, after asking about changes to a player file.
    pub(super) fn leave(&mut self, to: Goal) {
        self.save_draft();
        if self.unsaved() {
            let n = self.maintenance.file.clone();
            self.ask(
                "confirm",
                &format!("Save {n}?"),
                "You changed it, and it isn't saved yet.",
                "",
                "Save",
                Pending::Leave(to),
            );
            self.app.set_dlg_other("Discard".into());
            return;
        }
        self.go(to);
    }
    pub(super) fn unsaved(&self) -> bool {
        self.app.get_page() == "settings"
            && self.at_section(Section::PlayerFiles)
            && self.app.get_body_dirty()
    }
    pub(super) fn go(&mut self, to: Goal) {
        match to {
            Goal::File(i) => self.load_file(i),
            Goal::Section(s) => self.section(s),
            Goal::Back => {
                let p = self.app.get_before();
                self.app.set_page(p);
                self.app.invoke_focus_shelf();
                self.changed();
            }
            Goal::Close => later(|u| u.window("close")),
        }
    }
    /// The button between "Cancel" and the main one.
    pub(super) fn other(&mut self) {
        match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::Leave(to) => {
                self.app.set_body_dirty(false);
                self.app.set_dialog("".into());
                self.app.invoke_focus_shelf();
                self.go(to);
            }
            Pending::Poster(id, ..) => {
                let r = meta::keep_poster(&self.db(), id);
                self.ok(r);
                self.app.set_dialog("".into());
                self.app.invoke_focus_shelf();
                self.changed();
                self.next_poster();
            }
            p => self.pending = p,
        }
    }

    // ---- player files
    fn conf_files(&self) -> Vec<String> {
        let c = self.cx.paths.config();
        let mut v: Vec<String> = ["mpv.conf", "input.conf"].map(String::from).to_vec();
        for (d, x) in [("scripts", "lua"), ("script-opts", "conf")] {
            let mut l: Vec<_> = std::fs::read_dir(c.join(d))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.ends_with(&format!(".{x}")))
                .map(|n| format!("{d}/{n}"))
                .collect();
            l.sort();
            v.extend(l);
        }
        v.truncate(9);
        v
    }
    /// Opens one of the player files. One that can't be read as text is only named, so that saving never empties it.
    pub(super) fn load_file(&mut self, i: i32) {
        let f = self.conf_files();
        let i = i.clamp(0, f.len() as i32 - 1);
        let n = f[i as usize].clone();
        let (body, said) = match std::fs::read(self.cx.paths.config().join(&n)) {
            Ok(b) => match String::from_utf8(b) {
                Ok(t) => (t, String::default()),
                Err(_) => (
                    String::default(),
                    format!(
                        "{n} isn't plain text (UTF-8), so it can't be edited here. The player still uses it."
                    ),
                ),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (String::default(), String::default())
            }
            Err(e) => (
                String::default(),
                format!("{n} can't be read right now: {e}"),
            ),
        };
        let held = update::held(&self.db(), &self.cx.paths);
        self.app.set_files(strs(&f));
        self.app.set_file(i);
        self.app.set_body(body.into());
        self.app.set_body_dirty(false);
        self.app.set_file_shut(!said.is_empty());
        self.app.set_file_note(if !said.is_empty() { said } else if held.contains(&n.as_str()) { "There's a newer version of this file. Yours stays, because you edited it. Settings, Updates and backup, can change that.".into() } else { String::default() }.into());
        self.maintenance.file = n;
    }
    pub(super) fn reload_file(&mut self) {
        let f = self.conf_files();
        let i = f
            .iter()
            .position(|n| *n == self.maintenance.file)
            .unwrap_or(0);
        self.load_file(i as i32);
    }
    pub(super) fn save_file(&mut self) -> bool {
        if self.app.get_file_shut() || self.maintenance.file.is_empty() {
            return true;
        }
        let n = self.maintenance.file.clone();
        let r = std::fs::write(
            self.cx.paths.config().join(&n),
            self.app.get_body().as_str(),
        )
        .map_err(anyhow::Error::from);
        if self.ok(r).is_none() {
            return false;
        }
        self.app.set_body_dirty(false);
        self.say(&format!("Saved {n}."));
        true
    }

    // ---- mpv's version, which takes a moment to ask for
    pub(super) fn mpv_version(&mut self) -> String {
        let (d, p) = (self.db(), self.cx.paths.clone());
        std::thread::spawn(move || {
            let v = update::mpv_exe(&d, &p)
                .ok()
                .and_then(|e| update::version(&e))
                .unwrap_or_else(|| "not installed".into());
            let open = crate::library::db::open_backups(&p.backups());
            later(move |u| {
                if u.maintenance.mpv != v || u.maintenance.open != open {
                    u.maintenance.mpv = v;
                    u.maintenance.open = open;
                    if u.app.get_page() == "settings" && u.at_section(Section::Updates) {
                        u.save_draft();
                        u.show_section(Section::Updates);
                    }
                }
            });
        });
        if self.maintenance.mpv.is_empty() {
            "…".into()
        } else {
            self.maintenance.mpv.clone()
        }
    }

    /// Deletes the backups that still hold readable keys.
    pub(super) fn drop_open_backups(&mut self) {
        let all = std::mem::take(&mut self.maintenance.open);
        let n = all.len();
        let mut left = vec![];
        for p in all {
            if let Err(e) = std::fs::remove_file(&p) {
                crate::note(&format!("removing {}: {e}", p.display()));
                left.push(p);
            }
        }
        let gone = n - left.len();
        if gone > 0 {
            let _ = self.db().log(
                "Removed",
                &format!("{} with readable keys", plural(gone as i64, "old backup")),
                "",
                0,
                "",
            );
        }
        self.say(&if left.is_empty() {
            "Old backups removed.".to_string()
        } else {
            format!(
                "{} couldn't be removed. Another program may be using it.",
                plural(left.len() as i64, "backup")
            )
        });
        self.maintenance.open = left;
        self.section(Section::Updates);
    }

    // ---- posters
    /// Asks about the next poster that could take the place of one the person chose.
    pub(super) fn next_poster(&mut self) {
        if let Some(id) = self
            .entries
            .iter()
            .find(|e| !e.offer.is_empty())
            .map(|e| e.id)
        {
            self.ask_poster(id);
        }
    }
    pub(super) fn ask_poster(&mut self, id: i64) {
        let Some(e) = self
            .entries
            .iter()
            .find(|e| e.id == id && !e.offer.is_empty())
            .cloned()
        else {
            return;
        };
        self.app.set_dlg_old(
            Image::load_from_path(&self.cx.paths.art().join(&e.poster)).unwrap_or_default(),
        );
        self.app.set_dlg_new(Image::default());
        self.app.set_dlg_note("Getting it…".into());
        self.ask(
            "poster",
            &format!("Which poster for {}?", e.title),
            &format!(
                "You chose the one on the left. {} has another one.",
                if e.provider.is_empty() {
                    "The place its details come from".into()
                } else {
                    e.provider.clone()
                }
            ),
            "",
            "Use the new one",
            Pending::Poster(id, e.offer.clone(), None),
        );
        self.app.set_dlg_other("Keep mine".into());
        self.app.set_dlg_cancel_label("Decide later".into());
        std::thread::spawn(move || {
            let r = meta::download(&e.offer).and_then(|b| {
                let p = image::load_from_memory(&b)?.thumbnail(720, 1080).to_rgb8();
                Ok((b, p))
            });
            later(move |u| {
                let Pending::Poster(i, url, got) = &mut u.pending else {
                    return;
                };
                if *i != e.id || *url != e.offer {
                    return;
                }
                match r {
                    Ok((b, p)) => {
                        *got = Some(b);
                        u.app.set_dlg_note("".into());
                        u.app
                            .set_dlg_new(Image::from_rgb8(SharedPixelBuffer::clone_from_slice(
                                p.as_raw(),
                                p.width(),
                                p.height(),
                            )));
                    }
                    Err(x) => {
                        note(&format!("offered poster for {}: {x:#}", e.title));
                        u.app
                            .set_dlg_note("It couldn't be fetched right now.".into());
                    }
                }
            });
        });
    }
    /// False if the new one isn't here yet.
    pub(super) fn take_poster(&mut self, id: i64, url: String, got: Option<Vec<u8>>) -> bool {
        let Some(b) = got else {
            self.say("The new poster isn't here yet.");
            self.pending = Pending::Poster(id, url, None);
            return false;
        };
        let (d, art) = (self.db(), self.cx.paths.art());
        std::thread::spawn(move || {
            let r = meta::take_poster(&d, &art, id, &url, &b);
            later(move |u| {
                let fine = u.ok(r).is_some();
                u.changed();
                if fine {
                    u.need(id);
                    if u.app.get_dialog() == "" {
                        u.next_poster();
                    }
                }
            });
        });
        true
    }

    // ---- a new version of Vitrine
    /// Says so on the shelf, and nothing more.
    pub(super) fn update_out(&mut self, version: &str) {
        if self.maintenance.ready.is_none() {
            self.say_update(if version.is_empty() {
                String::default()
            } else {
                format!("Vitrine {version} is out")
            });
        }
    }
    fn say_update(&mut self, note: String) {
        self.maintenance.update_note = note;
        self.show_notices();
    }
    /// What the line below the shelf asks for. `menu_act` answers when one of them is clicked.
    pub(super) fn show_notices(&self) {
        let mut v = self.maintenance.checks.clone();
        if !self.maintenance.update_note.is_empty() {
            v.push(notice("update", &self.maintenance.update_note));
        }
        self.app.set_notices(model(v));
    }
    pub(super) fn notice_act(&mut self, k: &str) {
        match k {
            "key" => {
                self.page("settings");
                self.section(Section::Library);
            }
            "matches" => {
                self.tab = REVIEW;
                self.query.clear();
                self.app.set_query("".into());
                self.reload();
            }
            "posters" => self.next_poster(),
            "update" => self.update_act(),
            _ => {}
        }
    }
    pub(super) fn update_act(&mut self) {
        if self.maintenance.ready.is_none() {
            self.find_update();
        } else if let Some(w) = self.in_the_way() {
            self.say(w);
        } else {
            self.ask_restart();
        }
    }
    /// Looks for a newer Vitrine and asks before doing anything with it.
    pub(super) fn find_update(&mut self) {
        if self.maintenance.ready.is_some() {
            self.update_act();
            return;
        }
        self.say("Checking…");
        std::thread::spawn(move || {
            let r = update::app_check();
            later(move |u| match u.ok(r) {
                Some(None) => {
                    u.update_out("");
                    u.say("Vitrine is up to date.");
                }
                Some(Some(v)) => {
                    u.update_out(&v.version);
                    if u.app.get_dialog() != "" || u.app.get_playing() {
                        return;
                    }
                    u.app.set_toast("".into());
                    u.ask("confirm", &format!("Get Vitrine {}?", v.version), &format!("You have {}. The new version is downloaded from GitHub while you go on. Vitrine asks again before it restarts.", env!("CARGO_PKG_VERSION")), "", "Download", Pending::Update(v));
                }
                None => {}
            });
        });
    }
    pub(super) fn fetch_update(&mut self, v: update::Update) {
        let p = self.cx.paths.clone();
        self.say_update(format!("Downloading Vitrine {}…", v.version));
        std::thread::spawn(move || {
            let r = update::app_download(&p, &v);
            later(move |u| {
                if u.ok(r).is_some() {
                    u.maintenance.ready = Some(v);
                    u.say_update("Restart to update".into());
                    u.wait_for_restart();
                } else {
                    u.update_out(&v.version);
                }
            });
        });
    }
    /// Why now is no time to restart.
    fn in_the_way(&self) -> Option<&'static str> {
        if self.player.is_some() || self.app.get_playing() {
            Some("Vitrine restarts once you're done watching.")
        } else if moving::now().is_some() || moving::waiting() > 0 {
            Some("A title is still on its way to another drive. Restart when that's done.")
        } else if crate::player::scenes::busy() {
            Some("A scene is still being saved. Try again in a moment.")
        } else if self.unsaved() {
            Some("Save your player file first.")
        } else {
            None
        }
    }
    /// Asks as soon as nothing would be interrupted by it.
    fn wait_for_restart(&mut self) {
        if self.maintenance.looking || self.maintenance.ready.is_none() {
            return;
        }
        if self.in_the_way().is_none()
            && self.app.get_dialog() == ""
            && self.app.get_menu().row_count() == 0
        {
            self.ask_restart();
            return;
        }
        self.maintenance.looking = true;
        Timer::single_shot(Duration::from_secs(4), || {
            ui(|u| {
                u.maintenance.looking = false;
                u.wait_for_restart();
            });
        });
    }
    fn ask_restart(&mut self) {
        let Some(v) = self.maintenance.ready.as_ref().map(|v| v.version.clone()) else {
            return;
        };
        self.save_draft();
        self.ask("confirm", "Restart now?", &format!("Vitrine {v} is ready. Vitrine closes, installs it and opens again. Your library, history and settings stay as they are."), "", "Restart now", Pending::Restart);
        self.app.set_dlg_cancel_label("Later".into());
    }
    /// True if Vitrine is about to close.
    pub(super) fn restart(&mut self) -> bool {
        if let Some(w) = self.in_the_way() {
            self.say(w);
            return false;
        }
        let Some(v) = self.maintenance.ready.take() else {
            return false;
        };
        let r = update::app_start(&self.cx.paths, &v);
        if self.ok(r).is_none() {
            self.update_out(&v.version);
            return false;
        }
        let _ = slint::quit_event_loop();
        true
    }
}

fn notice(key: &str, label: &str) -> MenuItem {
    MenuItem {
        key: format!("notice {key}").into(),
        label: label.into(),
        danger: false,
    }
}
/// What is waiting for the person: a key for posters, matches that are a guess, and posters to choose between.
pub(super) fn checks(key: bool, matches: i64, posters: i64) -> Vec<MenuItem> {
    let mut v = vec![];
    if key {
        v.push(notice("key", "Add a key for movie posters"));
    }
    for (k, n, one, many) in [
        ("matches", matches, "match", "matches"),
        ("posters", posters, "poster", "posters"),
    ] {
        if n > 0 {
            v.push(notice(
                k,
                &format!("Check {n} {}", if n == 1 { one } else { many }),
            ));
        }
    }
    v
}

pub(super) fn wire(app: &App) {
    app.on_leave_settings(|| {
        ui(|u| u.leave(Goal::Back));
    });
    app.on_pick_section(|i| {
        ui(|u| {
            if i != u.app.get_section() {
                u.leave(Goal::Section(Section::at(i)));
            }
        });
    });
    app.on_pick_file(|i| {
        ui(|u| {
            if i != u.app.get_file() {
                u.leave(Goal::File(i));
            }
        });
    });
    app.on_save_file(|| {
        ui(|u| u.save_file());
    });
    app.on_dlg_other_act(|| {
        ui(|u| u.other());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_what_waits_is_listed() {
        let said = |k, m, p| {
            checks(k, m, p)
                .iter()
                .map(|n| (n.key.to_string(), n.label.to_string()))
                .collect::<Vec<_>>()
        };
        assert!(said(false, 0, 0).is_empty());
        let v = said(true, 1, 2);
        assert_eq!(v[0].0, "notice key");
        assert_eq!(v[1], ("notice matches".into(), "Check 1 match".into()));
        assert_eq!(v[2], ("notice posters".into(), "Check 2 posters".into()));
    }
}
