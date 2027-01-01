//! The menus of titles and files, and what is done to several titles at once.
use super::*;

pub(super) fn file_act(a: &App, i: i32, k: &str) {
    match k {
        "play" => a.invoke_play(i),
        "restart" => {
            ui(|u| u.play(Some(i64::from(i)), true));
        }
        "watched" => a.invoke_toggle_file(i, true),
        "unwatched" => a.invoke_toggle_file(i, false),
        "rename" => a.invoke_rename_file(i),
        "reveal" => a.invoke_show_file(i),
        "delete" => a.invoke_remove_file(i),
        _ => {}
    }
}

pub(super) fn menu_act(a: &App, k: &str) {
    let id = i64::from(a.get_menu_for());
    if let Some(b) = k.strip_prefix("bulk ") {
        a.invoke_bulk(b.into());
        return;
    }
    if let Some((f, t)) = k.strip_prefix("move ").and_then(|m| m.split_once('|')) {
        ui(|u| u.ask_move(id, f, t));
        return;
    }
    if let Some(b) = k.strip_prefix("notice ") {
        ui(|u| u.notice_act(b));
        return;
    }
    if let Some(b) = k.strip_prefix("loose ") {
        ui(|u| u.order_act(id, b));
        return;
    }
    if let Some(b) = k.strip_prefix("file ") {
        file_act(a, id as i32, b);
        return;
    }
    match k {
        "open" => {
            ui(|u| u.open(id));
            return;
        }
        "select" => {
            ui(|u| u.pick(id, false));
            return;
        }
        "unmove" => {
            ui(|u| u.take_back(id));
            return;
        }
        "moves" => {
            ui(|u| u.move_menu(id));
            return;
        }
        _ => {
            ui(|u| u.target(id));
        }
    }
    match k {
        "play" => a.invoke_play(0),
        "restart" => a.invoke_play_start(),
        "watched" => a.invoke_toggle_all(true),
        "unwatched" => a.invoke_toggle_all(false),
        "list" => {
            ui(|u| {
                let _ = u.cx.jobs.send(Job::List(id));
                u.say("Refreshing the episode list…");
            });
        }
        "fix" => a.invoke_fix_match(),
        "reveal" => a.invoke_reveal(),
        "delete" => a.invoke_remove_entry(),
        _ => {}
    }
}

impl Ui {
    // ---- picking several titles, and the right-click menu
    pub(super) fn pick(&mut self, id: i64, range: bool) {
        let at = |x: i64| self.order.iter().position(|o| *o == x);
        if let (true, Some(a), Some(b)) = (range, at(self.anchor), at(id)) {
            self.picked.extend(&self.order[a.min(b)..=a.max(b)]);
        } else {
            if !self.picked.remove(&id) {
                self.picked.insert(id);
            }
            self.anchor = id;
        }
        self.show_picks();
        self.fill();
    }
    pub(super) fn show_picks(&mut self) {
        self.app.set_picks(self.picked.len() as i32);
        self.app
            .set_picks_all(self.picked.len() == self.order.len());
        self.app.set_picks_size(
            size(
                self.entries
                    .iter()
                    .filter(|e| self.picked.contains(&e.id))
                    .map(|e| e.size)
                    .sum(),
            )
            .into(),
        );
    }
    /// Acts on the picked titles, or on the highlighted one when nothing is picked.
    pub(super) fn bulk(&mut self, act: &str) {
        match act {
            "all" => {
                self.picked = self.order.iter().copied().collect();
                self.show_picks();
                self.fill();
                return;
            }
            "none" => {
                self.picked.clear();
                self.show_picks();
                self.fill();
                return;
            }
            "toggle" => {
                let s = self.lit;
                if self.at.contains_key(&s) {
                    self.pick(s, false);
                }
                return;
            }
            _ => {}
        }
        let d = self.db();
        let one = self.picked.is_empty();
        let ids: Vec<i64> = self
            .order
            .iter()
            .copied()
            .filter(|i| {
                if one {
                    *i == self.lit
                } else {
                    self.picked.contains(i)
                }
            })
            .collect();
        let titles: Vec<_> = ids
            .into_iter()
            .filter_map(|i| {
                Some((
                    i,
                    d.files(i).ok()?,
                    self.entries.iter().find(|e| e.id == i)?.title.clone(),
                ))
            })
            .collect();
        if act == "delete" {
            if !titles.is_empty() {
                self.ask_delete(titles);
            }
            return;
        }
        let (n, watched) = (titles.len(), act == "watched");
        for (_, files, t) in titles {
            let f: Vec<_> = files.into_iter().filter(|f| f.kind != "extra").collect();
            let r = ops::mark(&d, &t, &f, watched);
            self.ok(r);
        }
        self.picked.clear();
        self.changed();
        self.say(&format!("Marked {} as {act}.", plural(n as i64, "title")));
    }
    pub(super) fn open_menu(&mut self, id: i64) {
        self.select(id, false);
        let Some(e) = self.entries.iter().find(|e| e.id == id) else {
            return;
        };
        let item = |key: &str, label: &str| MenuItem {
            key: key.into(),
            label: label.into(),
            danger: key.ends_with("delete"),
        };
        let v = if self.picked.contains(&id) {
            vec![
                item("bulk watched", "Mark watched"),
                item("bulk unwatched", "Mark unwatched"),
                item("bulk none", "Clear selection"),
                item(
                    "bulk delete",
                    &if self.picked.len() == 1 {
                        "Delete".into()
                    } else {
                        format!("Delete {} titles", self.picked.len())
                    },
                ),
            ]
        } else {
            let begun = e.started && e.watched < e.count;
            let done = e.count > 0 && e.watched == e.count;
            let mut v = vec![];
            if e.online {
                v.push(item("play", if begun { "Continue" } else { "Play" }));
                if begun {
                    v.push(item("restart", "Play from start"));
                }
            }
            v.push(item("open", "Details"));
            if self.app.get_page() == "shelf" {
                v.push(item("select", "Select"));
            }
            v.push(if done {
                item("unwatched", "Mark unwatched")
            } else {
                item("watched", "Mark watched")
            });
            v.push(item("fix", "Fix match"));
            if e.kind != "movie" && !e.provider_id.is_empty() {
                v.push(item("list", "Refresh episode list"));
            }
            if e.online {
                v.push(
                    self.back_item(e.id)
                        .unwrap_or_else(|| item("moves", "Move to another drive")),
                );
                v.push(item("reveal", "Show in folder"));
                v.push(item("delete", "Delete"));
            }
            v
        };
        self.app.set_menu_for(id as i32);
        self.app.set_menu(model(v));
    }
    /// The menu of the lit title, for the keyboard.
    pub(super) fn key_menu(&mut self) {
        let s = self.selected;
        let Some((r, c)) = self.at.get(&s).copied() else {
            return;
        };
        if self.lit != s {
            self.select(s, true);
        }
        let (w, row) = if self.app.get_spines() {
            (0.0, 372.0)
        } else {
            (
                self.app.get_cover_width() + 26.0,
                self.app.get_cover_width() * 1.5 + 84.0,
            )
        };
        let x = 40.0
            + if w > 0.0 {
                c as f32 * w
            } else {
                (0..c)
                    .filter_map(|i| self.rows[r].row_data(i))
                    .map(|k| k.spine)
                    .sum::<f32>()
            };
        self.app.set_menu_x(x + 24.0);
        self.app
            .set_menu_y(110.0 + r as f32 * row + self.app.get_shelf_scroll() + 60.0);
        self.open_menu(s);
    }
    /// The menu of one episode, film or file on a title's page.
    pub(super) fn file_menu(&mut self, id: i64) {
        let Ok(Some(f)) = self.db().file(id) else {
            return;
        };
        let item = |key: &str, label: &str| MenuItem {
            key: key.into(),
            label: label.into(),
            danger: key == "file delete",
        };
        let mut v = vec![];
        let begun = f.position > 5.0 && !f.watched;
        if f.online {
            v.push(item("file play", if begun { "Resume" } else { "Play" }));
            if begun {
                v.push(item("file restart", "Play from start"));
            }
        }
        if f.kind != "extra" {
            v.push(if f.watched {
                item("file unwatched", "Mark unwatched")
            } else {
                item("file watched", "Mark watched")
            });
        }
        v.extend(self.place_items(id));
        if f.online {
            v.extend([
                item("file rename", "Rename"),
                item("file reveal", "Show in folder"),
                item("file delete", "Delete"),
            ]);
        }
        self.app.set_menu_for(id as i32);
        self.app.set_menu(model(v));
    }
}
