//! Questions before something is done, and doing it once they're answered.
use super::*;

/// One title's files, agreed to be deleted.
pub(super) struct Doomed {
    pub(super) entry: i64,
    pub(super) files: Vec<i64>,
    pub(super) what: String,
    pub(super) permanent: bool,
}

pub(super) enum Pending {
    None,
    Delete(Vec<Doomed>, String),
    Rename(i64),
    Place(i64),
    Tab(i64),
    Folder(i64),
    Move(Box<moving::Plan>),
    Arr(String),
    Play(i64),
    Quit,
    Reset,
    Lines,
    Backups,
    Restore(std::path::PathBuf),
    Update(update::Update),
    Restart,
    Leave(maintenance::Goal),
    /** A title, the address of the poster it could have, and that poster once it's here. */
    Poster(i64, String, Option<Vec<u8>>),
}

impl Ui {
    pub(super) fn ask(
        &mut self,
        kind: &str,
        head: &str,
        msg: &str,
        warn: &str,
        act: &str,
        p: Pending,
    ) {
        self.app.set_dlg_heading(head.into());
        self.app.set_dlg_message(msg.into());
        self.app.set_dlg_warning(warn.into());
        self.app.set_dlg_action(act.into());
        self.app.set_dlg_arr_offer(false);
        self.app.set_dlg_other("".into());
        self.app.set_dlg_cancel_label("Cancel".into());
        self.pending = p;
        self.app.set_dialog(kind.into());
    }
    /// Asks before deleting. Each item is (entry, its files, what to call it). Looking at the files can take a while on a drive that has to wake up first.
    pub(super) fn ask_delete(&mut self, titles: Vec<(i64, Vec<MediaFile>, String)>) {
        let d = self.db();
        let asked = titles.len();
        std::thread::spawn(move || {
            let (mut jobs, mut count, mut bytes, mut whole, mut scenes) = (vec![], 0, 0, true, 0);
            for (entry, files, what) in titles {
                let files: Vec<_> = files.into_iter().filter(|f| f.online).collect();
                if files.is_empty() {
                    continue;
                }
                whole &= d.files(entry).map_or(0, |f| f.len()) == files.len();
                count += files.len() as i64;
                bytes += files.iter().map(|f| f.size).sum::<i64>();
                let saved = d
                    .entry(entry)
                    .ok()
                    .flatten()
                    .map(|e| ops::scenes(&d, &e, &files))
                    .unwrap_or_default();
                scenes += saved.len() as i64;
                bytes += saved.iter().map(|s| s.1).sum::<i64>();
                let permanent = files.iter().any(|f| !ops::recyclable(&f.path(), f.size));
                jobs.push(Doomed {
                    entry,
                    files: files.iter().map(|f| f.id).collect(),
                    what,
                    permanent,
                });
            }
            later(move |u| {
                if u.app.get_dialog() == "" && !u.app.get_playing() {
                    u.confirm_delete(jobs, asked, (count, bytes, scenes), whole);
                }
            });
        });
    }
    /// `sums`: how many videos, how many bytes and how many saved scenes. `whole`: nothing of these titles is left behind.
    pub(super) fn confirm_delete(
        &mut self,
        jobs: Vec<Doomed>,
        asked: usize,
        sums: (i64, i64, i64),
        whole: bool,
    ) {
        let d = self.db();
        let (count, bytes, scenes) = sums;
        if jobs.is_empty() {
            self.say("These files aren't available right now.");
            return;
        }
        let forever: Vec<&str> = jobs
            .iter()
            .filter(|j| j.permanent)
            .map(|j| j.what.as_str())
            .collect();
        let all_forever = forever.len() == jobs.len();
        let what = if jobs.len() == 1 {
            jobs[0].what.clone()
        } else {
            plural(jobs.len() as i64, "title")
        };
        let mut msg = format!(
            "This removes {}{} and frees {}{}.",
            plural(count, "video"),
            if scenes > 0 {
                format!(" with {}", plural(scenes, "saved scene"))
            } else {
                String::default()
            },
            size(bytes),
            if all_forever {
                ""
            } else {
                " once the Recycle Bin is emptied"
            }
        );
        if jobs.len() > 1 {
            msg = format!(
                "{}.\n\n{msg} Each title can be undone separately in Activity.",
                some_names(&jobs.iter().map(|j| j.what.as_str()).collect::<Vec<_>>())
            );
        }
        if asked > jobs.len() {
            msg += &format!(
                " {} skipped because the drive isn't connected.",
                plural((asked - jobs.len()) as i64, "title")
            );
        }
        let arr = whole && !arr::all(&d).is_empty();
        if arr {
            msg += " If Sonarr or Radarr still monitors a title, it could be downloaded again.";
        }
        let warn = if forever.is_empty() {
            String::default()
        } else if all_forever {
            "Windows can't keep files this large in the Recycle Bin, so they would be deleted permanently. This can't be undone.".into()
        } else {
            format!(
                "Too large for the Recycle Bin, so deleted permanently, with no undo: {}.",
                some_names(&forever)
            )
        };
        let act = if all_forever {
            "Delete permanently"
        } else if warn.is_empty() {
            "Move to Recycle Bin"
        } else {
            "Delete"
        };
        self.ask(
            "delete",
            &format!("Delete {what}?"),
            &msg,
            &warn,
            act,
            Pending::Delete(jobs, what),
        );
        self.app
            .set_dlg_arr_label("Also remove from Sonarr/Radarr".into());
        self.app.set_dlg_arr_offer(arr);
        self.app.set_dlg_arr(arr && d.on("arr_delete"));
    }
    pub(super) fn run_delete(&mut self, jobs: Vec<Doomed>, what: String) {
        let playing = self.let_go_of(&jobs.iter().map(|j| j.entry).collect::<Vec<_>>());
        self.app.set_dialog("".into());
        self.app.set_status("Deleting…".into());
        let arr = self.app.get_dlg_arr_offer() && self.app.get_dlg_arr();
        let d = self.db();
        std::thread::spawn(move || {
            if let Some(p) = playing {
                p.close();
            }
            let (total, mut done, mut bytes, mut failed) = (jobs.len(), 0, 0, vec![]);
            for (i, j) in jobs.into_iter().enumerate() {
                if total > 1 {
                    later(move |u| {
                        u.app
                            .set_status(format!("Deleting {} of {total}…", i + 1).into())
                    });
                }
                let r = (|| {
                    let e = d
                        .entry(j.entry)?
                        .ok_or_else(|| anyhow::anyhow!("That title is gone."))?;
                    let f: Vec<_> = j
                        .files
                        .iter()
                        .filter_map(|i| d.file(*i).ok().flatten())
                        .collect();
                    ops::delete(&d, &e, &f, &j.what, j.permanent, arr)
                })();
                match r {
                    Ok(o) => {
                        done += o.done;
                        bytes += o.size;
                        failed.extend(o.failed);
                    }
                    Err(e) => failed.push(format!("{}: {e:#}", j.what)),
                }
            }
            later(move |u| {
                u.app.set_status("".into());
                for f in &failed {
                    note(&format!("delete: {f}"));
                }
                u.say(&match failed.first() {
                    None => format!("Deleted {what}, {}.", size(bytes)),
                    Some(f) if done == 0 => format!("Nothing was deleted. {f}"),
                    Some(f) => format!("Deleted {}. Problem: {f}", plural(done as i64, "file")),
                });
                u.picked.clear();
                u.changed();
                u.app.invoke_focus_shelf();
            });
        });
    }
    pub(super) fn accept(&mut self) {
        match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::Delete(jobs, what) => {
                self.run_delete(jobs, what);
                return;
            }
            Pending::Rename(id) => {
                if !self.rename_file(id) {
                    self.pending = Pending::Rename(id);
                    return;
                }
            }
            Pending::Place(id) => {
                if !self.order_after(id) {
                    self.pending = Pending::Place(id);
                    return;
                }
            }
            Pending::Quit => {
                let _ = slint::quit_event_loop();
                return;
            }
            Pending::Restart => {
                if self.restart() {
                    return;
                }
            }
            Pending::Leave(to) => {
                if !self.save_file() {
                    self.pending = Pending::Leave(to);
                    return;
                }
                self.app.set_dialog("".into());
                self.app.invoke_focus_shelf();
                self.go(to);
                return;
            }
            Pending::Poster(id, url, got) => {
                if !self.take_poster(id, url, got) {
                    return;
                }
            }
            p => self.carry_out(p),
        }
        self.app.set_dialog("".into());
        self.changed();
        self.app.invoke_focus_shelf();
    }
    /// What was agreed to, where the question can close whatever comes of it.
    pub(super) fn carry_out(&mut self, p: Pending) {
        match p {
            Pending::Tab(id) => self.drop_tab(id),
            Pending::Folder(id) => self.drop_folder(id),
            Pending::Move(p) => self.start_move(*p),
            Pending::Play(id) => self.play(Some(id), false),
            Pending::Arr(id) => {
                let r = arr::remove(&self.db(), &id);
                self.ok(r);
                self.section(Section::Services);
            }
            Pending::Lines => self.forget_lines(),
            Pending::Backups => self.drop_open_backups(),
            Pending::Reset => self.reset_player(),
            Pending::Restore(p) => self.restore_backup(&p),
            Pending::Update(v) => self.fetch_update(v),
            // `accept` sees to these, because their question may have to stay open.
            Pending::None
            | Pending::Delete(..)
            | Pending::Rename(_)
            | Pending::Place(_)
            | Pending::Quit
            | Pending::Restart
            | Pending::Leave(_)
            | Pending::Poster(..) => {}
        }
    }
    pub(super) fn start_move(&mut self, mut p: moving::Plan) {
        if !(self.app.get_dlg_arr_offer() && self.app.get_dlg_arr()) {
            p.tell = None;
        }
        self.run_move(p);
    }
}
