//! The drives page: each drive is a cabinet, and a title dragged to another one moves there.
use super::*;
use crate::library::disks;
use crate::library::moving;
use crate::ui::drive_shelf::{self, Book};

const PAD: f32 = 14.0;
const TOP: f32 = 24.0;
const GAP: f32 = 34.0;

/// A cabinet as it stands on the page.
struct Stand {
    disk: disks::Shown,
    x: f32,
    case: drive_shelf::Case,
}
#[derive(Default)]
pub struct State {
    stands: Vec<Stand>,
    cases: Rc<VecModel<DriveCase>>,
    spines: Vec<(String, Rc<VecModel<DriveSpine>>)>,
    w: f32,
    h: f32,
    /** The title that is lit, and which cabinet it's in. */
    hot: (i64, usize),
    held: Option<(i64, usize)>,
    aim: Option<usize>,
    tick: Timer,
}

/// Changes a list in place, matched by key, so what stays can glide to where it belongs.
pub(super) fn sync<T: Clone + PartialEq + 'static>(
    m: &VecModel<T>,
    new: Vec<T>,
    key: impl Fn(&T) -> SharedString,
) {
    let keys: HashSet<SharedString> = new.iter().map(&key).collect();
    for i in (0..m.row_count()).rev() {
        if m.row_data(i).is_none_or(|o| !keys.contains(&key(&o))) {
            m.remove(i);
        }
    }
    for (i, n) in new.into_iter().enumerate() {
        let k = key(&n);
        match m.row_data(i) {
            Some(o) if key(&o) == k => {
                if o != n {
                    m.set_row_data(i, n);
                }
            }
            Some(_) => {
                if let Some(j) =
                    (i + 1..m.row_count()).find(|j| m.row_data(*j).is_some_and(|o| key(&o) == k))
                {
                    m.remove(j);
                }
                m.insert(i, n);
            }
            None => m.push(n),
        }
    }
}
fn free_text(s: &disks::Shown) -> String {
    if s.disk.total == 0 {
        "Not measured yet".into()
    } else {
        format!("{} free", size(s.disk.free.max(1)))
    }
}
fn state_text(s: &disks::Shown) -> String {
    if !s.online {
        return if s.seen > 0 {
            format!("Last seen {}", day(s.seen))
        } else {
            "Not connected".into()
        };
    }
    if s.nearly_full() {
        "Nearly full".into()
    } else {
        "Connected".into()
    }
}

impl Ui {
    pub(super) fn open_drives(&mut self) {
        self.page("drives");
        self.app.global::<Drives>().set_arrived(false);
        self.drives.hot = (0, 0);
        self.show_drives();
        Timer::single_shot(Duration::from_millis(40), || {
            ui(|u| u.app.global::<Drives>().set_arrived(true));
        });
        self.app.global::<Drives>().set_settled(false);
        Timer::single_shot(Duration::from_millis(900), || {
            ui(|u| u.app.global::<Drives>().set_settled(true));
        });
        // Asking a sleeping disk how full it is can take a while.
        let d = self.db();
        std::thread::spawn(move || {
            if let Err(e) = disks::refresh(&d) {
                note(&format!("drives: {e:#}"));
            }
            later(|u| u.show_drives());
        });
    }
    /// Draws the page again, after a change or when the window has another size.
    pub(super) fn show_drives(&mut self) {
        if self.app.get_page() != "drives" || self.drives.held.is_some() {
            return;
        }
        let shown = disks::all(&self.cx.db).unwrap_or_default();
        let line = moving::line();
        let n = shown.len().max(1) as f32;
        let w = self.app.window();
        let (wide, high) = (
            w.size().width as f32 / w.scale_factor() - 80.0,
            w.size().height as f32 / w.scale_factor(),
        );
        self.drives.w = ((wide - GAP * (n - 1.0)) / n).clamp(200.0, 320.0);
        self.drives.h = (high - 112.0 - 100.0 - 72.0).max(220.0);
        let (iw, ih) = (self.drives.w - 2.0 * PAD, self.drives.h - TOP - PAD);
        let mut rows = vec![];
        self.drives.stands.clear();
        for (i, s) in shown.into_iter().enumerate() {
            let x = i as f32 * (self.drives.w + GAP);
            // Copies on their way have a place here already, marked by a negative id.
            let coming = line.iter().filter(|m| m.to_id == s.disk.id);
            let mut books: Vec<Book> = s
                .titles
                .iter()
                .map(|t| Book {
                    entry: t.entry,
                    size: t.size,
                })
                .collect();
            books.extend(coming.clone().map(|m| Book {
                entry: -m.entry,
                size: m.total / 2,
            }));
            books.sort_by_cached_key(|b| {
                self.entries
                    .iter()
                    .find(|e| e.id == b.entry.abs())
                    .map(|e| e.sort_title.clone())
            });
            let mine: i64 = s.titles.iter().map(|t| t.size).sum();
            let total = if s.disk.total > 0 {
                s.disk.total
            } else {
                mine * 3 / 2
            };
            let arrived: i64 = coming.map(|m| m.done / 2).sum();
            let other = (s.disk.total - s.disk.free - mine - arrived).max(0);
            let case = drive_shelf::fill(&books, other, total, iw, ih);
            let spines: Vec<DriveSpine> = case
                .spines
                .iter()
                .map(|p| self.drive_spine(p, &s, &line))
                .collect();
            rows.push(DriveCase {
                id: s.disk.id.as_str().into(),
                letter: s.disk.letter.trim_end_matches(':').into(),
                name: s.disk.label.as_str().into(),
                free: free_text(&s).into(),
                state: state_text(&s).into(),
                x,
                online: s.online,
                full: s.nearly_full(),
                spines: self.spine_model(&s.disk.id, spines),
                boards: model(case.boards.clone()),
            });
            self.drives.stands.push(Stand { disk: s, x, case });
        }
        let g = self.app.global::<Drives>();
        g.set_case_w(self.drives.w);
        g.set_case_h(self.drives.h);
        g.set_content(n * self.drives.w + (n - 1.0) * GAP);
        // The boards' list is new every time, so rows are told apart by everything else.
        sync(&self.drives.cases, rows, |c| c.id.clone());
        g.set_cases(self.drives.cases.clone().into());
        let hot = self.drives.hot;
        self.light(hot.0, hot.1);
        self.watch_move();
    }
    fn spine_model(&mut self, id: &str, spines: Vec<DriveSpine>) -> ModelRc<DriveSpine> {
        let m = if let Some(m) = self.drives.spines.iter().find(|m| m.0 == id) {
            m.1.clone()
        } else {
            let m = Rc::new(VecModel::default());
            self.drives.spines.push((id.into(), m.clone()));
            m
        };
        sync(&m, spines, |s| s.key.clone());
        m.into()
    }
    fn drive_spine(
        &self,
        p: &drive_shelf::Spine,
        s: &disks::Shown,
        line: &[moving::Progress],
    ) -> DriveSpine {
        let base = DriveSpine {
            key: format!("{}-{}", p.entry, p.volume).into(),
            x: p.x,
            y: p.y,
            w: p.w,
            h: p.h,
            ..Default::default()
        };
        if p.entry == 0 {
            return DriveSpine {
                r#box: true,
                ..base
            };
        }
        let e = self.entries.iter().find(|e| e.id == p.entry.abs());
        let title = e.map(|e| e.title.clone()).unwrap_or_default();
        let of = p.of as f32;
        let coming = line.iter().find(|m| m.entry == -p.entry);
        let label = if p.volume > 0 {
            String::default()
        } else if p.entry < 0 {
            format!("{title}, on its way here")
        } else {
            format!(
                "{title}, {}",
                size(
                    s.titles
                        .iter()
                        .find(|t| t.entry == p.entry)
                        .map_or(0, |t| t.size)
                )
            )
        };
        DriveSpine {
            entry: p.entry as i32,
            title: title.into(),
            color: rgb(e.map_or(0, |e| e.color)),
            ghost: p.entry < 0,
            copied: coming.is_some_and(|m| m.copied),
            behind: coming.is_some_and(|m| m.behind),
            leaving: line
                .iter()
                .any(|m| m.entry == p.entry && m.from_id == s.disk.id),
            from: p.volume as f32 / of,
            to: (p.volume + 1) as f32 / of,
            label: label.into(),
            ..base
        }
    }
    /// The title under a point of the page, with its cabinet.
    fn spine_at(&self, x: f32, y: f32) -> Option<(i64, usize)> {
        let (c, s) = self
            .drives
            .stands
            .iter()
            .enumerate()
            .find(|(_, s)| x >= s.x && x < s.x + self.drives.w)?;
        let (x, y) = (x - s.x - PAD, y - TOP);
        // The space above a spine counts too, up to the next board, so short ones aren't fiddly.
        let each = s.case.boards.first()? / s.case.boards.len() as f32;
        s.case
            .spines
            .iter()
            .find(|p| {
                p.entry != 0 && x >= p.x && x < p.x + p.w && y <= p.y + p.h && y > p.y + p.h - each
            })
            .map(|p| (p.entry, c))
    }
    fn light(&mut self, entry: i64, case: usize) {
        if entry < 0 {
            self.light_ghost(entry, case);
            return;
        }
        let g = self.app.global::<Drives>();
        let Some((s, t)) = self
            .drives
            .stands
            .get(case)
            .and_then(|s| Some((s, s.disk.titles.iter().find(|t| t.entry == entry)?)))
        else {
            self.drives.hot = (0, 0);
            g.set_hot(0);
            g.set_hot_in("".into());
            g.set_name("".into());
            g.set_facts("".into());
            return;
        };
        let e = self.entries.iter().find(|e| e.id == entry);
        let there: Vec<String> = self
            .drives
            .stands
            .iter()
            .filter(|o| {
                o.disk.disk.id != s.disk.disk.id && o.disk.titles.iter().any(|t| t.entry == entry)
            })
            .map(|o| o.disk.name())
            .collect();
        let mut facts = format!(
            "{}  ·  {} on {}",
            size(t.size),
            plural(t.count, "video"),
            s.disk.name()
        );
        if !there.is_empty() {
            facts += &format!(", more on {}", there.join(" and "));
        }
        if let Some(m) = moving::line()
            .into_iter()
            .find(|m| m.entry == entry && m.from_id == s.disk.disk.id)
        {
            facts += &format!("  ·  {}", line_words(&m));
        }
        self.drives.hot = (entry, case);
        g.set_hot(entry as i32);
        g.set_hot_in(s.disk.disk.id.as_str().into());
        g.set_name(e.map(|e| e.title.as_str()).unwrap_or_default().into());
        g.set_facts(facts.into());
        if let Some(p) = s.case.spines.iter().find(|p| p.entry == entry) {
            g.set_hot_x(s.x + PAD + p.x + p.w / 2.0);
        }
    }
    /// A title that is on its way to this drive.
    fn light_ghost(&mut self, entry: i64, case: usize) {
        let g = self.app.global::<Drives>();
        let (Some(s), Some(m)) = (
            self.drives.stands.get(case),
            moving::line().into_iter().find(|m| m.entry == -entry),
        ) else {
            self.light(0, case);
            return;
        };
        self.drives.hot = (entry, case);
        g.set_hot(entry as i32);
        g.set_hot_in(s.disk.disk.id.as_str().into());
        g.set_name(m.title.as_str().into());
        g.set_facts(line_words(&m).into());
        if let Some(p) = s.case.spines.iter().find(|p| p.entry == entry) {
            g.set_hot_x(s.x + PAD + p.x + p.w / 2.0);
        }
    }
    fn drives_hover(&mut self, x: f32, y: f32) {
        let to = self.spine_at(x, y).unwrap_or((0, 0));
        if to != self.drives.hot {
            self.light(to.0, to.1);
        }
    }
    fn drives_grab(&mut self, x: f32, y: f32) -> bool {
        let Some((entry, case)) = self.spine_at(x, y) else {
            return false;
        };
        self.light(entry, case);
        let s = &self.drives.stands[case];
        let Some(p) = s
            .case
            .spines
            .iter()
            .filter(|p| p.entry == entry)
            .min_by(|a, b| {
                (a.x + a.w / 2.0 + s.x + PAD - x)
                    .abs()
                    .total_cmp(&(b.x + b.w / 2.0 + s.x + PAD - x).abs())
            })
        else {
            return false;
        };
        let g = self.app.global::<Drives>();
        g.set_held(DriveSpine {
            ghost: false,
            leaving: false,
            copied: false,
            behind: false,
            ..self.drive_spine(p, &s.disk, &[])
        });
        g.set_home_in(s.disk.disk.id.as_str().into());
        g.set_home_x(s.x + PAD + p.x + p.w / 2.0);
        g.set_home_y(TOP + p.y + p.h / 2.0);
        true
    }
    fn drives_drag(&mut self, x: f32) {
        let from = *self.drives.held.get_or_insert(self.drives.hot);
        let aim = self
            .drives
            .stands
            .iter()
            .position(|s| x >= s.x - GAP / 2.0 && x < s.x + self.drives.w + GAP / 2.0);
        if self.drives.aim == aim && aim.is_some() {
            return;
        }
        self.drives.aim = aim;
        let (fits, text) = aim.map_or((false, "Let go over another drive".into()), |a| {
            self.verdict(from, a)
        });
        let g = self.app.global::<Drives>();
        g.set_target(
            aim.filter(|a| *a != from.1)
                .map(|a| self.drives.stands[a].disk.disk.id.as_str())
                .unwrap_or_default()
                .into(),
        );
        g.set_fits(fits);
        g.set_verdict(text.into());
    }
    /// Whether a title can go to that cabinet, and what to say about it.
    fn verdict(&self, (entry, from): (i64, usize), to: usize) -> (bool, String) {
        let (a, b) = (&self.drives.stands[from].disk, &self.drives.stands[to].disk);
        if entry < 0 {
            return self.back_verdict(-entry, to);
        }
        let free = moving::room(&b.disk);
        let need = a
            .titles
            .iter()
            .find(|t| t.entry == entry)
            .map_or(0, |t| t.size);
        if from == to {
            (false, "Let go over another drive".into())
        } else if !a.online {
            (false, format!("{} isn't connected", a.name()))
        } else if !b.online {
            (false, format!("{} isn't connected", b.name()))
        } else if free < need + moving::spare(&b.disk.letter) {
            (
                false,
                format!(
                    "Not enough room on {}: {} free, {} needed",
                    b.name(),
                    size(free.max(1)),
                    size(need)
                ),
            )
        } else {
            (true, format!("Move it to {}, {}", b.name(), size(need)))
        }
    }
    /// What can be done with a title that is still on its way: it can go back.
    fn back_verdict(&self, entry: i64, to: usize) -> (bool, String) {
        let b = &self.drives.stands[to].disk;
        if moving::line()
            .iter()
            .any(|m| m.entry == entry && m.from_id == b.disk.id)
        {
            (true, format!("Leave it on {}", b.name()))
        } else {
            (false, "Take it back to where it came from".into())
        }
    }
    /// Takes a title out of the line of moves.
    pub(super) fn take_back(&mut self, entry: i64) {
        let d = self.db();
        let title = self
            .entries
            .iter()
            .find(|e| e.id == entry)
            .map(|e| e.title.clone())
            .unwrap_or_default();
        std::thread::spawn(move || {
            let r = moving::take_out(&d, entry);
            let _ = disks::refresh(&d);
            later(move |u| {
                match u.ok(r) {
                    Some(Some(moving::Out::Copied(gone))) => u.say(&format!(
                        "{title} stays where it is. {}",
                        if gone {
                            "The copies are gone."
                        } else {
                            "Another program has a copy open, so that one goes later."
                        }
                    )),
                    Some(Some(moving::Out::Behind)) => {
                        u.say(&format!("{title} stays where it is."))
                    }
                    Some(None) => u.say(&format!("{title} has been moved already.")),
                    _ => {}
                }
                u.changed();
            });
        });
    }
    /// The menu's way to do that, if the title is in line.
    pub(super) fn back_item(&self, entry: i64) -> Option<MenuItem> {
        moving::line()
            .iter()
            .find(|m| m.entry == entry)
            .map(|m| MenuItem {
                key: "unmove".into(),
                label: if m.behind {
                    "Don't move it"
                } else {
                    "Undo the move"
                }
                .into(),
                danger: false,
            })
    }
    fn drives_drop(&mut self, keep: bool) {
        let (held, aim) = (self.drives.held.take(), self.drives.aim.take());
        self.app.global::<Drives>().set_target("".into());
        if let (true, Some(h), Some(a)) = (keep, held, aim) {
            if h.1 != a {
                match self.verdict(h, a) {
                    (true, _) if h.0 < 0 => self.take_back(-h.0),
                    (true, _) => {
                        let id = |i: usize| self.drives.stands[i].disk.disk.id.clone();
                        let (f, t) = (id(h.1), id(a));
                        self.ask_move(h.0, &f, &t);
                    }
                    (false, why) => self.say(&format!("{why}.")),
                }
            }
        }
        self.show_drives();
    }
    fn drives_tap(&mut self, x: f32, y: f32, menu: bool) {
        // From the keyboard there is no point, only the title that is lit.
        let hit = if y < 0.0 {
            (self.drives.hot.0 != 0).then_some(self.drives.hot)
        } else {
            self.spine_at(x, y)
        };
        let Some((entry, case)) = hit else { return };
        if !menu {
            self.app.set_home("drives".into());
            self.open(entry.abs());
            return;
        }
        self.light(entry, case);
        let entry = entry.abs();
        let from = self.drives.stands[case].disk.disk.id.clone();
        let mut v = vec![MenuItem {
            key: "open".into(),
            label: "Details".into(),
            danger: false,
        }];
        v.extend(self.move_items(entry, Some(&from)));
        self.app.set_menu_for(entry as i32);
        self.app.set_menu(model(v));
    }
    fn drives_key(&mut self, k: &str) -> bool {
        let all: Vec<(f32, drive_shelf::Spine)> = self
            .drives
            .stands
            .iter()
            .flat_map(|s| {
                s.case
                    .spines
                    .iter()
                    .filter(|p| p.entry != 0)
                    .map(|p| (s.x, p.clone()))
            })
            .collect();
        let hot = self.drives.hot;
        let at = |s: &(f32, drive_shelf::Spine)| {
            self.drives
                .stands
                .iter()
                .position(|c| c.x == s.0)
                .unwrap_or(0)
        };
        let to = match all
            .iter()
            .position(|s| s.1.entry == hot.0 && at(s) == hot.1)
        {
            Some(i) => drive_shelf::toward(&all, i, k),
            None => (!all.is_empty()).then_some(0),
        };
        let Some(i) = to else { return false };
        let (e, c) = (all[i].1.entry, at(&all[i]));
        self.light(e, c);
        true
    }

    // ---- moving
    /// "Move to G Spare" for every drive that is there, from one drive or from all that hold the title.
    fn move_items(&self, entry: i64, from: Option<&str>) -> Vec<MenuItem> {
        if let Some(b) = self.back_item(entry) {
            return vec![b];
        }
        let all = disks::all(&self.cx.db).unwrap_or_default();
        let holds: Vec<&disks::Shown> = all
            .iter()
            .filter(|s| {
                s.online
                    && from.is_none_or(|f| f == s.disk.id)
                    && s.titles.iter().any(|t| t.entry == entry)
            })
            .collect();
        holds
            .iter()
            .flat_map(|a| {
                all.iter()
                    .filter(|b| b.online && b.disk.id != a.disk.id)
                    .map(|b| MenuItem {
                        key: format!("move {}|{}", a.disk.id, b.disk.id).into(),
                        label: if holds.len() > 1 {
                            format!("Move from {} to {}", a.name(), b.name())
                        } else {
                            format!("Move to {}", b.name())
                        }
                        .into(),
                        danger: false,
                    })
            })
            .collect()
    }
    pub(super) fn move_menu(&mut self, entry: i64) {
        let v = self.move_items(entry, None);
        if v.is_empty() {
            self.say("There's no other drive on your shelves that is connected. Add a folder from one in Settings, Shelves.");
            return;
        }
        self.app.set_menu_for(entry as i32);
        self.app.set_menu(model(v));
    }
    /// Works out what a move would do, then asks.
    pub(super) fn ask_move(&mut self, entry: i64, from: &str, to: &str) {
        let (d, from, to) = (self.db(), from.to_string(), to.to_string());
        self.say("Looking at the files…");
        std::thread::spawn(move || {
            let r = moving::plan(&d, entry, &from, &to).map(|mut p| {
                let who = ops::managed(&d, entry, &p.items[0].from);
                p.tell = who.as_ref().ok().and_then(|w| moving::tellable(&d, &p, w));
                let left = disks::of(&p.targets[0].path.to_string_lossy())
                    .map_or(0, |x| x.free - p.bytes());
                (p, who, left)
            });
            later(move |u| {
                let Some((p, who, left)) = u.ok(r) else {
                    return;
                };
                if u.app.get_dialog() != "" {
                    return;
                }
                u.app.set_toast("".into());
                let (msg, warn) = move_words(&p, &who, left);
                u.ask(
                    "confirm",
                    &format!("Move {} to {}?", p.title, p.to_name),
                    &msg,
                    &warn,
                    "Move",
                    Pending::Move(Box::new(p.clone())),
                );
                if let Some(t) = &p.tell {
                    u.app
                        .set_dlg_arr_label(format!("Change its folder in {} too", t.name).into());
                    u.app.set_dlg_arr(false);
                    u.app.set_dlg_arr_offer(true);
                }
            });
        });
    }
    pub(super) fn run_move(&mut self, p: moving::Plan) {
        moving::enqueue(self.db(), p, |p, r| {
            let (title, to) = (p.title.clone(), p.to_name.clone());
            let jobs = r.is_ok();
            later(move |u| {
                let said = match r {
                    Ok(moving::End::Done(l)) if l.count == 0 => {
                        format!("{title} is on {to} now. {}", l.told)
                            .trim_end()
                            .into()
                    }
                    Ok(moving::End::Done(l)) => format!(
                        "{title} is on {to} now. {} couldn't be removed yet, because {}.",
                        plural(l.count as i64, "original"),
                        l.why
                    ),
                    Ok(moving::End::Copied) => {
                        format!("{title} is copied. The originals go when the rest is done.")
                    }
                    Ok(moving::End::Cancelled) => format!("Stopped. {title} is where it was."),
                    Err(e) => {
                        note(&format!("moving {title}: {e:#}"));
                        format!("{title} was not moved. {e:#}.")
                    }
                };
                u.say(&said);
                if jobs {
                    let _ = u.cx.jobs.send(Job::Scan);
                }
                let d = u.db();
                std::thread::spawn(move || {
                    let _ = disks::refresh(&d);
                    later(|u| u.changed());
                });
                u.changed();
            });
        });
        self.watch_move();
    }
    /// Follows the running move a few times a second, and not at all when there is none.
    fn watch_move(&mut self) {
        self.move_progress();
        if moving::now().is_none() || self.drives.tick.running() {
            return;
        }
        self.drives.tick.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(250),
            || {
                ui(|u| {
                    if !u.move_progress() {
                        u.drives.tick.stop();
                        u.show_drives();
                    }
                });
            },
        );
    }
    fn move_progress(&self) -> bool {
        let g = self.app.global::<Drives>();
        let Some(n) = moving::now() else {
            g.set_moving("".into());
            g.set_moving_more("".into());
            return false;
        };
        if n.entry == 0 {
            return true;
        }
        let part = if n.total > 0 {
            n.done as f64 / n.total as f64
        } else {
            0.0
        };
        let (more, copied) = (moving::waiting(), moving::copied());
        g.set_part(part as f32);
        g.set_moving(format!("Moving {} to {}", n.title, n.to).into());
        let how = if n.waiting {
            "copied, waiting until you've stopped watching".into()
        } else if n.copied {
            "tidying up".into()
        } else {
            format!(
                "{:.0}%{}",
                (part * 100.0).floor(),
                n.left()
                    .map(|s| format!(", {}", soon(s)))
                    .unwrap_or_default()
            )
        };
        g.set_moving_more(
            format!(
                "{how}{}{}",
                if copied > 0 {
                    format!(", {copied} copied")
                } else {
                    String::default()
                },
                if more > 0 {
                    format!(", {more} waiting")
                } else {
                    String::default()
                }
            )
            .into(),
        );
        true
    }
}
/// Where a title is in the line of moves.
fn line_words(m: &moving::Progress) -> String {
    if m.behind {
        format!("waiting to go to {}", m.to)
    } else if m.copied {
        format!("copied to {}, the originals go when the rest is done", m.to)
    } else {
        format!("on its way to {}", m.to)
    }
}
/// "about 4 min left"
fn soon(s: f64) -> String {
    if s < 60.0 {
        "less than a minute left".into()
    } else {
        format!("about {} left", time(s))
    }
}
/// What the dialog says: the message, and the warning if there is one.
fn move_words(
    p: &moving::Plan,
    who: &Result<Vec<crate::online::arr::Home>>,
    left: i64,
) -> (String, String) {
    let others = p.items.len() - p.videos();
    let to = p
        .targets
        .iter()
        .map(|t| disks::show(&t.path))
        .collect::<Vec<_>>()
        .join(" and ");
    let mut m = format!(
        "{}{}, {}, go from {} to {to}. That leaves {} free there.",
        plural(p.videos() as i64, "video"),
        if others > 0 {
            format!(
                " and {}",
                plural(others as i64, "file").replace("file", "other file")
            )
        } else {
            String::default()
        },
        size(p.bytes()),
        p.from_name,
        size(left.max(1))
    );
    if p.targets.iter().any(|t| t.new) {
        m += " It's a new folder for this shelf.";
    }
    if p.targets.iter().any(|t| t.used) {
        m += " What is in it already will show up on the shelf too.";
    }
    if p.left > 0 {
        m += &format!(
            " {} there already and won't be replaced.",
            if p.left == 1 {
                "1 small file is".into()
            } else {
                format!("{} small files are", p.left)
            }
        );
    }
    m += "\n\nVitrine copies everything, reads the copies back to check them, and only then removes the originals. If more titles are in line, the originals stay until all are copied, so you can still take one back. You can go on using Vitrine and stop at any time. History and watching order stay.";
    let warn = match who {
        Ok(v) if v.is_empty() => String::default(),
        Ok(v) => {
            let n = v.iter().map(|h| h.name.as_str()).collect::<Vec<_>>();
            format!(
                "{} {} this title. Its path there has to change to the new folder too, or it will think the files are gone and may download them again.",
                n.join(" and "),
                if v.len() == 1 { "manages" } else { "manage" }
            )
        }
        Err(_) => "Sonarr or Radarr didn't answer. If one of them manages this title, its path there has to change to the new folder too, or it may download the files again.".into(),
    };
    (m, warn)
}

pub(super) fn wire(app: &App) {
    let g = app.global::<Drives>();
    app.on_open_drives(|| {
        later(|u| u.open_drives());
    });
    g.on_opened(|| {
        later(|u| {
            if !u.app.global::<Drives>().get_arrived() {
                u.app.global::<Drives>().set_arrived(true);
            }
            u.show_drives();
        });
    });
    g.on_hover(|x, y| {
        ui(|u| u.drives_hover(x, y));
    });
    g.on_grab(|x, y| ui(|u| u.drives_grab(x, y)).unwrap_or(false));
    g.on_drag(|x| {
        ui(|u| u.drives_drag(x));
    });
    g.on_drop(|k| {
        ui(|u| u.drives_drop(k));
    });
    g.on_tap(|x, y, m| {
        ui(|u| u.drives_tap(x, y, m));
    });
    g.on_key(|k| ui(|u| u.drives_key(&k)).unwrap_or(false));
    g.on_cancel(moving::cancel);
}
