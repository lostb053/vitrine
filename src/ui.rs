//! Connects the interface to the library. Everything here runs on the UI thread unless it says otherwise.
use crate::library::db::{Db, Entry, MediaFile, Tab};
use crate::library::{moving, names, ops, parse, scan, shelf_position, up_next};
use crate::online::{arr, lists, meta};
use crate::player::screen;
use crate::player::{self, Player, Signal};
use crate::system::update::{self, Paths};
use crate::system::win;
use crate::system::worker::{self, Cx, Job, News};
use crate::*;
use anyhow::Result;
use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, Timer,
    VecModel,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
mod changelog;
mod details;
mod drive_shelf;
mod drives;
mod lines;
mod maintenance;
mod ribbon;
mod row;
mod settings;
mod stage;
mod week;

const KINDS: [&str; 5] = ["movies", "shows", "anime", "mixed", "plain"];
const NEW_SHELF: &str = "New shelf";
const SORTS: [&str; 8] = [
    "title", "year", "added", "modified", "watched", "runtime", "size", "rating",
];
const CONTINUE: i64 = 0;
const REVIEW: i64 = -1;
/// Decoded posters kept in memory (about 0.6 MB each).
const KEEP: usize = 150;

/// One title's files, agreed to be deleted.
struct Doomed {
    entry: i64,
    files: Vec<i64>,
    what: String,
    permanent: bool,
}
enum Pending {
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

struct Ui {
    app: App,
    cx: Cx,
    tabs: Vec<Tab>,
    tab: i64,
    query: String,
    entries: Vec<Entry>,
    order: Vec<i64>,
    rows: Vec<Rc<VecModel<Card>>>,
    at: HashMap<i64, (usize, usize)>,
    cols: usize,
    sig: u64,
    images: HashMap<i64, (String, Image)>,
    lru: VecDeque<i64>,
    asked: HashSet<i64>,
    /** Posters whose large copy was looked for already. */
    large_asked: HashSet<String>,
    decode: crossbeam_channel::Sender<(i64, String)>,
    wants: Vec<i64>,
    /** Where the arrow keys are on the shelf. */
    selected: i64,
    /** The title that is lit, or 0. */
    lit: i64,
    /** The title under the pointer, or 0. */
    over: i64,
    /** The keys lit it, so it stays lit without the pointer. */
    keyed: bool,
    glow: String,
    entry: i64,
    season: i32,
    row: row::Row,
    drives: drives::State,
    week: week::State,
    lines: lines::State,
    screen: screen::Screen,
    maintenance: maintenance::State,
    /** The video fills the screen. */
    filled: bool,
    pending: Pending,
    found: Vec<meta::Candidate>,
    search_no: u64,
    have_seen: bool,
    host: Option<isize>,
    stage: stage::State,
    player: Option<Arc<Player>>,
    toast_no: u64,
    seed: u64,
    picked: HashSet<i64>,
    anchor: i64,
    /** Opened full screen and never been a window yet. */
    unsized_yet: bool,
}
thread_local! { static UI: RefCell<Option<Ui>> = const { RefCell::new(None) }; }
fn ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| match u.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => {
            note("interface was busy");
            None
        }
    })
}
/// From any thread, or when the current call may already hold the state.
fn later(f: impl FnOnce(&mut Ui) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        ui(f);
    });
}
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}
fn strs<S: AsRef<str>>(v: &[S]) -> ModelRc<SharedString> {
    model(v.iter().map(|s| s.as_ref().into()).collect())
}
fn rgb(c: u32) -> slint::Color {
    if c == 0 {
        slint::Color::from_rgb_u8(0x5f, 0x9c, 0x89)
    } else {
        slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
    }
}

pub fn size(b: i64) -> String {
    let g = b as f64 / 1_073_741_824.0;
    if b <= 0 {
        String::default()
    } else if g >= 1000.0 {
        format!("{:.2} TB", g / 1024.0)
    } else if g >= 10.0 {
        format!("{g:.0} GB")
    } else if g >= 1.0 {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", (g * 1024.0).max(1.0))
    }
}
pub fn time(s: f64) -> String {
    let m = (s / 60.0).round() as i64;
    if m <= 0 {
        String::default()
    } else if m < 60 {
        format!("{m}m")
    } else if m < 48 * 60 {
        format!("{}h {:02}m", m / 60, m % 60)
    } else {
        format!("{}d {}h", m / 1440, m % 1440 / 60)
    }
}
/// The first few names, then how many more.
fn some_names(v: &[&str]) -> String {
    let s = v.iter().take(6).copied().collect::<Vec<_>>().join(", ");
    if v.len() > 6 {
        format!("{s} and {} more", v.len() - 6)
    } else {
        s
    }
}
fn plural(n: i64, w: &str) -> String {
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}
fn day(t: i64) -> String {
    crate::library::week::local(t)
        .strftime("%-d %b %Y")
        .to_string()
}

pub fn run(paths: Paths) -> Result<()> {
    let db = Db::open(&paths.db())?;
    let paths = Arc::new(paths);
    if let Err(e) = update::ensure_config(&db, &paths) {
        note(&format!("player config: {e:#}"));
    }
    let app = App::new()?;
    let (jobs, jrx) = crossbeam_channel::unbounded();
    let cx = Cx {
        db: db.clone(),
        paths: paths.clone(),
        jobs,
        lines: Arc::new(crate::library::lines::open(&paths.lines())?),
    };
    let dtx = decoders(&paths.art());

    app.set_sections(strs(settings::SECTIONS));
    let last: i64 = db.get("tab").parse().unwrap_or(1);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(7, |d| d.as_nanos() as u64);
    let mut u = Ui {
        app: app.clone_strong(),
        cx: cx.clone(),
        tabs: vec![],
        tab: last,
        query: String::default(),
        entries: vec![],
        order: vec![],
        rows: vec![],
        at: HashMap::new(),
        cols: 0,
        sig: 0,
        images: HashMap::new(),
        lru: VecDeque::new(),
        asked: HashSet::new(),
        large_asked: HashSet::new(),
        decode: dtx,
        wants: vec![],
        selected: 0,
        lit: 0,
        over: 0,
        keyed: false,
        glow: String::default(),
        entry: 0,
        season: -1,
        row: row::Row::default(),
        drives: drives::State::default(),
        week: week::State::default(),
        lines: lines::State::default(),
        screen: screen::Screen::new(paths.screen()),
        maintenance: maintenance::State::default(),
        filled: false,
        pending: Pending::None,
        found: vec![],
        search_no: 0,
        have_seen: false,
        host: None,
        stage: stage::State::default(),
        player: None,
        toast_no: 0,
        seed,
        picked: HashSet::new(),
        anchor: 0,
        unsized_yet: db.on("fullscreen"),
    };
    u.look();
    u.reload();
    let found = db.get("update_found");
    if db.on("update_check") && update::newer(&found, env!("CARGO_PKG_VERSION")) {
        u.update_out(&found);
    }
    UI.with(|c| *c.borrow_mut() = Some(u));
    wire(&app);
    app.show()?;
    if db.on("fullscreen") {
        app.window().set_fullscreen(true);
        app.set_full(true);
    }
    app.invoke_focus_shelf();
    Timer::single_shot(Duration::from_millis(60), || {
        ui(|u| {
            if let Some(h) = win::slint_hwnd(u.app.window()) {
                win::frameless(h);
                win::dark_titlebar(h);
            }
            u.fill();
        });
    });

    daily_backup(&cx);
    worker::start(cx.clone(), jrx, |n| {
        later(move |u| match n {
            News::Status(s) => u.app.set_status(s.into()),
            News::Changed => u.changed(),
            News::Say(s) => u.say(&s),
            News::Update(v) => u.update_out(&v),
        })
    });
    crate::library::lines::start(db.clone(), cx.lines.clone(), |n| {
        later(move |u| u.lines_left(n))
    });
    cx.lines.wake();
    if db.on("scan_on_start") {
        let _ = cx.jobs.send(Job::Scan);
    }
    #[cfg(debug_assertions)]
    if std::env::var_os("VITRINE_DRIVE").is_some() {
        drive();
    }

    app.window().on_close_requested(closing);
    slint::run_event_loop_until_quit()?;
    if let Some(p) = ui(|u| u.player.take()).flatten() {
        p.close();
    }
    ui(|u| u.screen.close());
    moving::stop();
    Ok(())
}
/// Three threads that decode posters as they are asked for.
fn decoders(art: &std::path::Path) -> crossbeam_channel::Sender<(i64, String)> {
    let (tx, rx) = crossbeam_channel::unbounded::<(i64, String)>();
    for _ in 0..3 {
        let (rx, art) = (rx.clone(), art.to_path_buf());
        std::thread::spawn(move || {
            while let Ok((id, name)) = rx.recv() {
                let img = image::open(art.join(&name)).map(|i| i.to_rgb8());
                later(move |u| match img {
                    Ok(i) => {
                        let b = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                            i.as_raw(),
                            i.width(),
                            i.height(),
                        );
                        u.got_poster(id, name, Image::from_rgb8(b));
                    }
                    Err(e) => {
                        u.asked.remove(&id);
                        note(&format!("poster {name}: {e}"));
                    }
                });
            }
        });
    }
    tx
}
/// Backs the library up in the background if the newest copy is more than a day old.
fn daily_backup(cx: &Cx) {
    let (d, p) = (cx.db.clone(), cx.paths.clone());
    std::thread::spawn(move || {
        let newest = std::fs::read_dir(p.backups())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "db"))
            .filter_map(|e| e.metadata().ok()?.modified().ok())
            .max();
        if newest
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|e| e > Duration::from_secs(86400))
            && !d.tabs().unwrap_or_default().is_empty()
        {
            if let Err(e) = d.backup(&p.backups(), 10) {
                note(&format!("backup: {e:#}"));
            }
        }
    });
}
/// The window is about to close. A move on its way is asked about first.
fn closing() -> slint::CloseRequestResponse {
    if ui(|u| {
        if matches!(u.pending, Pending::Quit) {
            return false;
        }
        u.save_draft();
        if u.unsaved() {
            u.leave(maintenance::Goal::Close);
            return true;
        }
        let (what, why, yes) = if moving::now().is_some() {
            let more = if moving::copied() > 0 {
                " What is copied already is finished the next time Vitrine opens."
            } else {
                ""
            };
            (
                "Stop the move and close?",
                format!(
                    "A title is on its way to another drive. Closing stops that. Nothing is lost: it stays complete where it was.{more}"
                ),
                "Stop and close",
            )
        } else if crate::player::scenes::busy() {
            (
                "Close now?",
                "A scene is still being saved. If you close now, you'll have to mark it again."
                    .into(),
                "Close",
            )
        } else {
            return false;
        };
        // The question would be behind the video.
        if u.app.get_playing() {
            u.stop(None);
        }
        u.ask("confirm", what, &why, "", yes, Pending::Quit);
        true
    }) == Some(true)
    {
        return slint::CloseRequestResponse::KeepWindowShown;
    }
    ui(|u| {
        if let Some(p) = u.player.take() {
            p.close();
        }
    });
    let _ = slint::quit_event_loop();
    slint::CloseRequestResponse::HideWindow
}

impl Ui {
    fn db(&self) -> Db {
        self.cx.db.clone()
    }
    fn say(&mut self, s: &str) {
        self.toast_no += 1;
        let n = self.toast_no;
        self.app.set_toast(s.into());
        Timer::single_shot(
            Duration::from_millis(2600 + s.len() as u64 * 45),
            move || {
                ui(|u| {
                    if u.toast_no == n {
                        u.app.set_toast("".into());
                    }
                });
            },
        );
    }
    fn ok<T>(&mut self, r: Result<T>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                note(&format!("{e:#}"));
                self.say(&format!("{e}"));
                None
            }
        }
    }
    fn look(&mut self) {
        let d = self.db();
        self.app.set_cover_width(d.num("covers") as f32);
        self.app.set_glow_on(d.on("glow"));
        self.app
            .global::<T>()
            .set_motion(d.on("motion") && win::animations());
        self.app.set_spine_by((d.get("spine_by") == "size") as i32);
    }

    // ---- shelf
    fn reload(&mut self) {
        let d = self.db();
        self.tabs = d.tabs().unwrap_or_default();
        self.entries = d.entries(None).unwrap_or_default();
        let going = self
            .entries
            .iter()
            .any(|e| e.started && e.watched < e.count);
        if !(self.tabs.iter().any(|t| t.id == self.tab)
            || (self.tab == CONTINUE && going)
            || self.tab == REVIEW)
        {
            self.tab = self.tabs.first().map_or(1, |t| t.id);
        }
        let mut t: Vec<TabInfo> = vec![];
        if going {
            t.push(TabInfo {
                id: 0,
                name: "Continue".into(),
                kind: 0,
            });
        }
        t.extend(self.tabs.iter().map(|x| TabInfo {
            id: x.id as i32,
            name: x.name.as_str().into(),
            kind: 0,
        }));
        self.app.set_tabs(model(t));
        self.app.set_tab(self.tab as i32);
        let plain: HashSet<i64> = self
            .tabs
            .iter()
            .filter(|t| t.kind == "plain")
            .map(|t| t.id)
            .collect();
        self.app.set_review_count(
            self.entries
                .iter()
                .filter(|e| e.matched == "review" && !plain.contains(&e.tab_id))
                .count() as i32,
        );
        self.app
            .set_poster_count(self.entries.iter().filter(|e| !e.offer.is_empty()).count() as i32);
        self.app.set_need_key(
            self.cur_tab().is_some_and(|t| t.kind == "movies")
                && d.get("tmdb_key").is_empty()
                && !arr::all(&d).iter().any(|a| !a.sonarr),
        );
        self.arrange();
    }
    /// New data arrived in the background: refresh in place without losing the scroll position.
    fn changed(&mut self) {
        self.reload();
        self.cx.lines.wake();
        match self.app.get_page().as_str() {
            "info" => self.show_info(),
            "drives" => self.show_drives(),
            "week" => self.show_week(),
            "lines" => self.show_lines(),
            "settings" if self.app.get_section() == 0 => self.tab_edits(),
            _ => {}
        }
    }
    fn cur_tab(&self) -> Option<Tab> {
        self.tabs.iter().find(|t| t.id == self.tab).cloned()
    }
    fn arrange(&mut self) {
        let q = parse::key(&self.query);
        let virt = Tab {
            id: self.tab,
            sort: if self.tab == CONTINUE {
                "watched".into()
            } else {
                "title".into()
            },
            desc: self.tab == CONTINUE,
            view: "covers".into(),
            ..Default::default()
        };
        let t = self.cur_tab().unwrap_or(virt);
        let mut v: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| {
                if !q.is_empty() {
                    q.split(' ').all(|w| {
                        parse::key(&format!(
                            "{} {} {} {}",
                            e.title,
                            e.year.unwrap_or(0),
                            e.genres,
                            e.people
                        ))
                        .contains(w)
                    })
                } else if self.tab == CONTINUE {
                    e.started && e.watched < e.count
                } else if self.tab == REVIEW {
                    e.matched == "review"
                } else {
                    e.tab_id == self.tab
                }
            })
            .collect();
        v.sort_by(|a, b| {
            let o = match t.sort.as_str() {
                "year" => a.year.cmp(&b.year),
                "added" => a.added.cmp(&b.added),
                "modified" => a.modified.cmp(&b.modified),
                "watched" => a.last_watched.cmp(&b.last_watched),
                "runtime" => a.duration.total_cmp(&b.duration),
                "size" => a.size.cmp(&b.size),
                "rating" => a.rating.unwrap_or(0.0).total_cmp(&b.rating.unwrap_or(0.0)),
                _ => a.sort_title.cmp(&b.sort_title),
            };
            (if t.desc { o.reverse() } else { o }).then_with(|| a.sort_title.cmp(&b.sort_title))
        });
        self.order = v.iter().map(|e| e.id).collect();
        // Only what is on this shelf can stay picked, so nothing hidden is ever deleted.
        let here: HashSet<i64> = self.order.iter().copied().collect();
        self.picked.retain(|i| here.contains(i));
        self.show_picks();
        self.app
            .set_sort(SORTS.iter().position(|s| *s == t.sort).unwrap_or(0) as i32);
        self.app.set_desc(t.desc);
        self.app.set_spines(t.view == "spines");
        self.app.set_total(self.order.len() as i32);
        let (a, b, c) = if self.tabs.is_empty() {
            let s = suggest();
            if s.is_empty() {
                (
                    "Set up your first shelf".into(),
                    "A shelf is a tab, such as Movies, filled from as many folders as you like."
                        .to_string(),
                    "Add a shelf",
                )
            } else {
                (
                    "Your media is already sorted".into(),
                    format!(
                        "Vitrine found folders for {}. Each becomes a shelf that pools the matching folders from every drive.",
                        s.iter()
                            .map(|x| x.0.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    "Set up these shelves",
                )
            }
        } else if self.order.is_empty() {
            if !q.is_empty() {
                (
                    "Nothing matches".to_string(),
                    format!("No title, genre or name contains \"{}\".", self.query),
                    "",
                )
            } else if self.tab == REVIEW {
                ("All matches checked".into(), String::default(), "")
            } else if t.kind.is_empty() && self.tab > 0 {
                ("What does this shelf hold?".into(), "Say whether it's for movies, shows, anime or plain files, and then choose its folders.".into(), "Set it up")
            } else {
                (
                    "This shelf is empty".into(),
                    "Titles appear here as soon as videos are added to its folders.".into(),
                    "Choose folders",
                )
            }
        } else {
            (String::default(), String::default(), "")
        };
        self.app.set_empty_title(a.into());
        self.app.set_empty_text(b.into());
        self.app.set_empty_action(c.into());
        self.fill();
    }
    fn width(&self) -> f32 {
        let w = self.app.window();
        w.size().width as f32 / w.scale_factor()
    }
    fn spine(&self, e: &Entry) -> f32 {
        let v = if self.app.get_spine_by() == 1 {
            (e.size as f64 / 1_073_741_824.0).sqrt() * 5.2
        } else {
            (e.duration / 60.0).sqrt() * 2.0
        };
        (v as f32).clamp(24.0, 128.0)
    }
    fn card(&self, e: &Entry) -> Card {
        let img = self.images.get(&e.id).filter(|i| i.0 == e.poster);
        let what = if e.kind == "show" {
            if e.seasons > 1 {
                plural(e.seasons, "season")
            } else {
                plural(e.count, "episode")
            }
        } else {
            time(e.duration)
        };
        let yr = e.year.map(|y| y.to_string()).unwrap_or_default();
        Card {
            id: e.id as i32,
            title: e.title.as_str().into(),
            sub: [yr.as_str(), &what]
                .iter()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join("  ·  ")
                .into(),
            year: yr.into(),
            ready: img.is_some(),
            poster: img.map(|i| i.1.clone()).unwrap_or_default(),
            color: rgb(e.color),
            spine: self.spine(e),
            offline: !e.online,
            drive: e.drives.as_str().into(),
            left: (e.shortest_left / 60.0).ceil() as i32,
            picked: self.picked.contains(&e.id),
            done: e.count > 0 && e.watched == e.count,
            watched: if e.count > 0 {
                ((e.watched as f64 + e.partly) / e.count as f64) as f32
            } else {
                0.0
            },
            selected: e.id == self.lit,
            review: e.matched == "review",
        }
    }
    /// Lays titles out in rows. Rebuilds rows only if their contents moved, otherwise updates cards in place.
    fn fill(&mut self) {
        let w = self.width();
        if w < 50.0 {
            return;
        }
        let by: HashMap<i64, &Entry> = self.entries.iter().map(|e| (e.id, e)).collect();
        let usable = w - 80.0;
        let mut plan: Vec<Vec<i64>> = vec![];
        if self.app.get_spines() {
            let mut x = f32::MAX;
            for id in &self.order {
                let s = self.spine(by[id]);
                if x + s > usable {
                    plan.push(vec![]);
                    x = 0.0;
                }
                plan.last_mut().unwrap().push(*id);
                x += s;
            }
        } else {
            let c = self.app.get_cover_width();
            self.cols = (((usable + 26.0) / (c + 26.0)) as usize).max(1);
            plan = self.order.chunks(self.cols).map(|c| c.to_vec()).collect();
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        (&plan, self.app.get_spines(), self.tab, &self.query).hash(&mut h);
        let sig = h.finish();
        if sig == self.sig {
            for id in self.order.clone() {
                let c = self.card(by[&id]);
                if let Some((r, i)) = self.at.get(&id) {
                    if self.rows[*r].row_data(*i).as_ref() != Some(&c) {
                        self.rows[*r].set_row_data(*i, c);
                    }
                }
            }
        } else {
            self.sig = sig;
            self.at.clear();
            self.rows = plan
                .iter()
                .map(|r| {
                    Rc::new(VecModel::from(
                        r.iter().map(|i| self.card(by[i])).collect::<Vec<_>>(),
                    ))
                })
                .collect();
            for (r, row) in plan.iter().enumerate() {
                for (i, id) in row.iter().enumerate() {
                    self.at.insert(*id, (r, i));
                }
            }
            self.app.set_shelves(model(
                self.rows
                    .iter()
                    .map(|r| Shelf {
                        cards: r.clone().into(),
                        from: 0,
                    })
                    .collect(),
            ));
        }
        // Posters that changed while their card stayed on screen.
        let stale: Vec<i64> = self
            .lru
            .iter()
            .copied()
            .filter(|i| {
                by.get(i).is_some_and(|e| {
                    !e.poster.is_empty() && self.images.get(i).is_some_and(|x| x.0 != e.poster)
                })
            })
            .collect();
        let bare: Vec<i64> = self
            .order
            .iter()
            .copied()
            .filter(|i| self.have_seen && !self.images.contains_key(i) && !by[i].poster.is_empty())
            .take(60)
            .collect();
        for i in stale.into_iter().chain(bare) {
            self.need(i);
        }
        self.have_seen = true;
        if !self.at.contains_key(&self.selected) {
            self.selected = self.order.first().copied().unwrap_or(0);
        }
        if !self.at.contains_key(&self.lit) {
            self.lit = 0;
            self.keyed = false;
        }
        self.placard();
    }
    fn need(&mut self, id: i64) {
        let Some(name) = self
            .entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.poster.clone())
            .filter(|p| !p.is_empty())
        else {
            return;
        };
        if self.images.get(&id).is_some_and(|i| i.0 == name) {
            self.lru.retain(|x| *x != id);
            self.lru.push_back(id);
            return;
        }
        if self.asked.insert(id) {
            let _ = self.decode.send((id, name));
        }
    }
    fn got_poster(&mut self, id: i64, name: String, img: Image) {
        self.asked.remove(&id);
        self.images.insert(id, (name, img));
        self.lru.retain(|x| *x != id);
        self.lru.push_back(id);
        self.touch(id);
        if self.app.get_page() == "week" {
            self.show_week();
        }
        self.show_lines();
        while self.lru.len() > KEEP {
            let Some(old) = self.lru.pop_front() else {
                break;
            };
            self.images.remove(&old);
            self.touch(old);
        }
        if self.app.get_page() == "info" && id == self.entry {
            let mut i = self.app.get_info();
            i.poster.clone_from(&self.images[&id].1);
            self.app.set_info(i);
        }
    }
    /// Shows the poster of the open title as large as the window allows. One without a large copy is shown as it is until that has been fetched.
    fn enlarge(&mut self) {
        let Some(e) = self
            .entries
            .iter()
            .find(|e| e.id == self.entry && !e.poster.is_empty())
            .cloned()
        else {
            return;
        };
        let art = self.cx.paths.art();
        let large = art.join(meta::large_name(&e.poster));
        let here = large
            .is_file()
            .then(|| Image::load_from_path(&large).ok())
            .flatten();
        if here.is_none() && self.large_asked.insert(e.poster.clone()) {
            let d = self.db();
            std::thread::spawn(move || match meta::fetch_large(&d, &art, &e) {
                Ok(true) => later(move |u| {
                    if u.entry == e.id && u.app.get_poster_open() {
                        if let Ok(i) = Image::load_from_path(&large) {
                            u.app.set_large(i);
                        }
                    }
                }),
                Ok(false) => {}
                Err(x) => {
                    note(&format!("large poster for {}: {x:#}", e.title));
                    later(move |u| {
                        u.large_asked.remove(&e.poster);
                    });
                }
            });
        }
        self.app
            .set_large(here.unwrap_or_else(|| self.app.get_info().poster));
        self.app.set_poster_open(true);
    }
    fn touch(&mut self, id: i64) {
        if let (Some((r, i)), Some(e)) = (
            self.at.get(&id).copied(),
            self.entries.iter().find(|e| e.id == id),
        ) {
            let c = self.card(e);
            self.rows[r].set_row_data(i, c);
        }
    }
    fn light_card(&mut self, id: i64) {
        let old = std::mem::replace(&mut self.lit, id);
        if old != id {
            self.touch(old);
            self.touch(id);
        }
        self.placard();
    }
    fn hover(&mut self, id: i64) {
        self.over = id;
        self.select(id, false);
    }
    /// The pointer left a title. Waits a moment, so that nothing flickers on the way to the next one.
    fn unhover(&mut self, id: i64) {
        if self.over == id {
            self.over = 0;
        }
        Timer::single_shot(Duration::from_millis(120), || {
            ui(Ui::settle);
        });
    }
    /// Lets go of a title the pointer has left. One with its menu open stays lit until that closes, and one lit by the keys stays lit.
    fn settle(&mut self) {
        if self.app.get_page() != "shelf" || self.app.get_menu().row_count() > 0 {
            return;
        }
        self.light_card(if stays_lit(self.lit, self.over, self.keyed) {
            self.lit
        } else {
            0
        });
    }
    fn select(&mut self, id: i64, scroll: bool) {
        self.selected = id;
        self.keyed = scroll;
        self.light_card(id);
        if scroll {
            if let Some((r, _)) = self.at.get(&id) {
                let row = if self.app.get_spines() {
                    372.0
                } else {
                    self.app.get_cover_width() * 1.5 + 84.0
                };
                let (top, view, y) = (
                    *r as f32 * row,
                    self.app.get_shelf_height(),
                    -self.app.get_shelf_scroll(),
                );
                if top < y {
                    self.app.invoke_scroll_to(-top);
                } else if top + row > y + view {
                    self.app.invoke_scroll_to(-(top + row - view));
                }
            }
        }
    }
    fn placard(&mut self) {
        // With nothing lit the line stays empty, and the wall takes its colour from the first title.
        let on = if self.app.get_page() == "info" {
            self.entry
        } else {
            self.lit
        };
        if !self.entries.iter().any(|e| e.id == on) {
            self.app.set_plate_title("".into());
            self.app.set_plate_line("".into());
            self.app.set_plate_more("".into());
        }
        let Some(e) = self
            .entries
            .iter()
            .find(|e| e.id == on)
            .or_else(|| {
                self.order
                    .first()
                    .and_then(|f| self.entries.iter().find(|e| e.id == *f))
            })
            .cloned()
        else {
            return;
        };
        self.tint(&e);
        if e.id != on {
            return;
        }
        self.app.set_plate_title(e.title.as_str().into());
        let mut l: Vec<String> = vec![];
        if let Some(r) = e.rating {
            l.push(format!("{r:.1}"));
        }
        l.push(time(e.duration));
        l.push(size(e.size));
        l.retain(|s| !s.is_empty());
        self.app.set_plate_line(l.join("  ·  ").into());
        let m = if !e.online {
            format!("Connect {} to watch", e.drives)
        } else if e.watched > 0 && e.watched < e.count {
            format!("{} of {} watched", e.watched, e.count)
        } else if e.watched == e.count && e.count > 0 {
            "Watched".into()
        } else {
            format!("Added {}", day(e.added))
        };
        self.app.set_plate_more(
            if e.genres.is_empty() {
                m
            } else {
                format!("{m}   {}", e.genres)
            }
            .into(),
        );
    }
    /// Gives the wall the colours of a title.
    fn tint(&mut self, e: &Entry) {
        self.app.global::<T>().set_light(if e.color == 0 {
            slint::Color::from_rgb_u8(0x8f, 0xd6, 0xbf)
        } else {
            rgb(e.color)
        });
        if self.app.get_glow_on() && self.glow != e.poster {
            self.glow.clone_from(&e.poster);
            if let Some(i) = if e.poster.is_empty() {
                Some(Image::default())
            } else {
                Image::load_from_path(&self.cx.paths.art().join(meta::glow_name(&e.poster))).ok()
            } {
                let f = !self.app.get_glow_flip();
                if f {
                    self.app.set_glow(i);
                } else {
                    self.app.set_glow_old(i);
                }
                self.app.set_glow_flip(f);
            }
        }
    }
    fn key(&mut self, k: &str) -> bool {
        let Some(i) = self.order.iter().position(|x| *x == self.selected) else {
            return false;
        };
        if k == "first" {
            let s = self.order[0];
            self.select(s, true);
            return true;
        }
        // The first key only shows where you are, so that Enter never opens something that isn't lit.
        if self.lit != self.selected {
            let s = self.selected;
            self.select(s, true);
            return true;
        }
        let (r, c) = self.at.get(&self.selected).copied().unwrap_or((0, 0));
        let at = |row: usize| {
            self.rows
                .get(row)
                .map(|m| m.row_data(c.min(m.row_count() - 1)).unwrap().id as i64)
        };
        let to = match k {
            "first" => None,
            "left" => i.checked_sub(1).map(|n| self.order[n]),
            "right" => self.order.get(i + 1).copied(),
            "up" => r.checked_sub(1).and_then(at),
            "down" => at(r + 1),
            _ => {
                let s = self.selected;
                later(move |u| u.open(s));
                return true;
            }
        };
        if let Some(t) = to {
            self.select(t, true);
        }
        true
    }

    // ---- info page
    fn open(&mut self, id: i64) {
        self.entry = id;
        self.season = -1;
        self.selected = id;
        self.need(id);
        self.show_info();
        if self.entry != 0 {
            self.app.set_page("info".into());
            self.app.invoke_focus_shelf();
        }
        self.placard();
    }
    fn show_info(&mut self) {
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
    fn ahead(&self, d: &Db, files: &[MediaFile]) -> (up_next::Next, String) {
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
    /// "Continue" from anywhere. The title's page already says when an episode is left out; elsewhere it's asked first.
    fn go_on(&mut self) {
        let d = self.db();
        let (n, said) = self.ahead(&d, &d.files(self.entry).unwrap_or_default());
        match n.play {
            None if !said.is_empty() => self.say(&said),
            Some(f) if !said.is_empty() && !n.done && self.app.get_page() != "info" => {
                let l = player::label(&f);
                self.ask(
                    "confirm",
                    &format!("Skip to {l}?"),
                    &said,
                    "",
                    &format!("Play {l}"),
                    Pending::Play(f.id),
                );
            }
            f => self.play(f.map(|f| f.id), false),
        }
    }
    fn play(&mut self, file: Option<i64>, from_start: bool) {
        self.play_at(
            file,
            if from_start {
                player::From::Start
            } else {
                player::From::Resume
            },
        );
    }
    fn play_at(&mut self, file: Option<i64>, from: player::From) {
        let d = self.db();
        let Ok(Some(e)) = d.entry(self.entry) else {
            return;
        };
        // "Play from start" restarts at the first file rather than the resume point.
        let first = if from == player::From::Start && file.is_none() {
            player::queue(&d.files(e.id).unwrap_or_default(), None, false)
                .0
                .first()
                .map(|f| f.id)
        } else {
            file
        };
        self.start(vec![e], first, from);
    }
    /// Queues every title on the shelf, in the order it shows them, and goes on where that shelf was left.
    fn play_shelf(&mut self) {
        let by: HashMap<i64, &Entry> = self.entries.iter().map(|e| (e.id, e)).collect();
        let v: Vec<Entry> = self
            .order
            .iter()
            .filter_map(|i| by.get(i))
            .filter(|e| e.online)
            .map(|e| (*e).clone())
            .collect();
        if v.is_empty() {
            self.say("Nothing to play. The drive may not be connected.");
            return;
        }
        // What a search found isn't a shelf, so nothing is remembered about it.
        let shelf =
            (self.tab > 0 && parse::key(&self.query).is_empty()).then(|| shelf_position::Shelf {
                tab: self.tab,
                titles: self.order.clone(),
            });
        self.launch(v, None, player::From::Resume, shelf);
    }
    fn start(&mut self, titles: Vec<Entry>, first: Option<i64>, from: player::From) {
        self.launch(titles, first, from, None);
    }
    /// What this screen can't do, for the page about video.
    fn lacks(&self, section: i32) -> (bool, bool) {
        if section != 4 {
            return (false, false);
        }
        win::slint_hwnd(self.app.window())
            .and_then(screen::here)
            .map_or((false, false), |s| screen::lacks(&s))
    }
    fn set_full(&mut self, on: bool) {
        self.app.set_full(on);
        self.app.window().set_fullscreen(on);
        self.filled = on;
        if !on && std::mem::take(&mut self.unsized_yet) {
            Timer::single_shot(Duration::from_millis(60), || {
                ui(|u| {
                    u.app
                        .window()
                        .set_size(slint::LogicalSize::new(1280.0, 800.0))
                });
            });
        }
    }
    /// What the title bar's buttons used to do, asked for by the shelf or by the player.
    fn window(&mut self, act: &str) {
        let w = self.app.window();
        let Some(h) = win::slint_hwnd(w) else { return };
        match act {
            "min" => w.set_minimized(true),
            "max" => {
                if !w.is_fullscreen() {
                    w.set_maximized(!w.is_maximized());
                }
            }
            "full" => self.set_full(!self.app.get_full()),
            "drag" => win::drag(h),
            "close" => win::close(h),
            _ => {}
        }
    }
    /// Fills the opened info strip; long shows only pay for it when someone looks.
    fn deepen(&mut self, files: &[MediaFile]) {
        if !self.app.get_deep() {
            return;
        }
        self.app.set_specs(model(details::specs(files)));
        self.app.set_paths(model(details::paths(files)));
    }
    fn files_of(&self, season: Option<i32>) -> Vec<MediaFile> {
        self.db()
            .files(self.entry)
            .unwrap_or_default()
            .into_iter()
            .filter(|f| season.is_none() || (f.kind == "episode" && f.season == season))
            .collect()
    }
    fn mark(&mut self, files: Vec<MediaFile>, what: String, w: bool) {
        let r = ops::mark(&self.db(), &what, &files, w);
        self.ok(r);
        self.changed();
    }
    fn ask(&mut self, kind: &str, head: &str, msg: &str, warn: &str, act: &str, p: Pending) {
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
    fn ask_delete(&mut self, titles: Vec<(i64, Vec<MediaFile>, String)>) {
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
    fn confirm_delete(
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
    fn run_delete(&mut self, jobs: Vec<Doomed>, what: String) {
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

    // ---- picking several titles, and the right-click menu
    fn pick(&mut self, id: i64, range: bool) {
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
    fn show_picks(&mut self) {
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
    fn bulk(&mut self, act: &str) {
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
    fn open_menu(&mut self, id: i64) {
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
                v.push(item("reveal", "Open folder"));
                v.push(item("delete", "Delete"));
            }
            v
        };
        self.app.set_menu_for(id as i32);
        self.app.set_menu(model(v));
    }
    /// The menu of the lit title, for the keyboard.
    fn key_menu(&mut self) {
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
    fn file_menu(&mut self, id: i64) {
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
    /// Loads a title as if its page were open, so the page's own actions work from the shelf.
    fn target(&mut self, id: i64) {
        self.entry = id;
        self.season = -1;
        self.show_info();
    }
    fn accept(&mut self) {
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
    fn carry_out(&mut self, p: Pending) {
        match p {
            Pending::Tab(id) => self.drop_tab(id),
            Pending::Folder(id) => self.drop_folder(id),
            Pending::Move(p) => self.start_move(*p),
            Pending::Play(id) => self.play(Some(id), false),
            Pending::Arr(id) => {
                let r = arr::remove(&self.db(), &id);
                self.ok(r);
                self.section(7);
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
    /// False when the new name can't be used, so that it can be changed.
    fn rename_file(&mut self, id: i64) -> bool {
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
    fn start_move(&mut self, mut p: moving::Plan) {
        if !(self.app.get_dlg_arr_offer() && self.app.get_dlg_arr()) {
            p.tell = None;
        }
        self.run_move(p);
    }
    fn reset_player(&mut self) {
        let r = update::reset_config(&self.db(), &self.cx.paths);
        if self.ok(r).is_some() {
            self.say("Player reset. Your previous files are in the backups folder.");
            self.reload_file();
        }
    }
    fn restore_backup(&mut self, p: &std::path::Path) {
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
    fn drop_tab(&mut self, id: i64) {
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
    fn drop_folder(&mut self, id: i64) {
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
    fn search_match(&mut self) {
        let Ok(Some(e)) = self.db().entry(self.entry) else {
            return;
        };
        let (t, y) = (
            self.app.get_dlg_input().trim().to_string(),
            self.app.get_dlg_input2().trim().parse().ok(),
        );
        if t.is_empty() {
            return;
        }
        self.search_no += 1;
        let n = self.search_no;
        self.app.set_searching(true);
        self.app.set_found(ModelRc::default());
        let d = self.db();
        std::thread::spawn(move || {
            let (mut v, heard) = crate::online::web::first(|| meta::search_all(&d, &t, y, &e.kind));
            v.truncate(20);
            later(move |u| {
                if u.search_no == n {
                    u.app.set_searching(false);
                    if !heard {
                        u.say(if v.is_empty() {
                            "No service answered. Is this computer online?"
                        } else {
                            "Not every service answered, so something may be missing here."
                        });
                    }
                    u.found.clone_from(&v);
                    u.show_found(HashMap::new());
                }
            });
        });
    }
    fn show_found(&mut self, img: HashMap<usize, Image>) {
        self.app.set_found(model(
            self.found
                .iter()
                .enumerate()
                .map(|(i, c)| Found {
                    index: i as i32,
                    title: c.title.as_str().into(),
                    year: c.year.map(|y| y.to_string()).unwrap_or_default().into(),
                    provider: format!(
                        "{} {}",
                        c.provider,
                        if c.kind == "movie" { "film" } else { "show" }
                    )
                    .into(),
                    plot: c.plot.replace('\n', " ").into(),
                    poster: img.get(&i).cloned().unwrap_or_default(),
                })
                .collect(),
        ));
        let n = self.search_no;
        let urls: Vec<_> = self.found.iter().map(|c| c.poster.clone()).collect();
        if img.is_empty() {
            std::thread::spawn(move || {
                for (i, u) in urls.into_iter().enumerate().filter(|x| !x.1.is_empty()) {
                    let Ok(p) = meta::download(&u.replace("/w500/", "/w185/")).and_then(|b| {
                        Ok(image::load_from_memory(&b)?.thumbnail(116, 176).to_rgb8())
                    }) else {
                        continue;
                    };
                    later(move |u| {
                        if u.search_no == n {
                            let m = u.app.get_found();
                            if let Some(mut f) = m.row_data(i) {
                                f.poster = Image::from_rgb8(SharedPixelBuffer::clone_from_slice(
                                    p.as_raw(),
                                    p.width(),
                                    p.height(),
                                ));
                                m.set_row_data(i, f);
                            }
                        }
                    });
                }
            });
        }
    }
    fn choose(&mut self, i: usize) {
        let (Some(c), Ok(Some(e))) = (self.found.get(i).cloned(), self.db().entry(self.entry))
        else {
            return;
        };
        self.app.set_dialog("".into());
        self.app.set_status("Fetching details…".into());
        self.search_no += 1;
        let (d, art) = (self.db(), self.cx.paths.art());
        std::thread::spawn(move || {
            let r = crate::online::web::first(|| settle_match(&d, &art, &e, &c));
            later(move |u| {
                u.app.set_status("".into());
                let mut id = e.id;
                if let Some(l) = u.ok(r) {
                    id = l.entry;
                    let n = l.moved.len() as i64;
                    if u.entry == e.id {
                        u.entry = id;
                    }
                    if u.selected == e.id {
                        u.selected = id;
                    }
                    if u.lit == e.id {
                        u.lit = id;
                    }
                    u.say(&if n == 0 {
                        "Match saved. New files like it will be recognized.".to_string()
                    } else {
                        format!(
                            "Match saved. {} joined the title. You can undo that in Activity.",
                            plural(n, "file")
                        )
                    });
                }
                u.app.set_info(Info::default());
                u.changed();
                u.need(id);
                u.app.invoke_focus_shelf();
                u.ask_poster(id);
            });
        });
    }

    // ---- settings
    fn page(&mut self, p: &str) {
        let now = self.app.get_page();
        if now != "settings" && now != "log" {
            self.app.set_before(now);
        }
        self.app.set_page(p.into());
    }
    fn section(&mut self, i: i32) {
        self.app.set_section(i);
        self.show_section(i);
        if i == 0 {
            self.tab_edits();
        }
        if i == 8 {
            self.reload_file();
        }
    }
    fn section_rows(&mut self, i: i32) -> Vec<Setting> {
        let v = if i == 9 {
            self.mpv_version()
        } else {
            String::default()
        };
        let held = if i == 9 {
            update::held(&self.db(), &self.cx.paths).join(", ")
        } else {
            String::default()
        };
        settings::rows(
            &self.db(),
            i,
            &v,
            self.lacks(i),
            &held,
            self.maintenance.open.len(),
        )
    }
    fn show_section(&mut self, i: i32) {
        let r = self.section_rows(i);
        self.app.set_settings(model(r));
    }
    fn name_tab(&mut self, id: i64, name: &str) {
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
    fn kind_tab(&mut self, id: i64, k: usize) {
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
    fn add_folders(&mut self, tab: i64) {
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
    fn tab_edits(&mut self) {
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
    fn change(&mut self, k: &str, v: &str) {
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
            self.section(self.app.get_section());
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
            self.section(self.app.get_section());
            return;
        }
        let s = self.app.get_section();
        let rows = self.section_rows(s);
        let m = self.app.get_settings();
        for (i, r) in rows.into_iter().enumerate() {
            if r.key == k {
                m.set_row_data(i, r);
            }
        }
    }
    fn background(&mut self, busy: &str, f: impl FnOnce() -> Result<String> + Send + 'static) {
        self.say(busy);
        std::thread::spawn(move || {
            let r = f();
            later(move |u| {
                if let Some(s) = u.ok(r) {
                    u.say(&s);
                }
                if u.app.get_page() == "settings" {
                    let i = u.app.get_section();
                    if i != 8 {
                        u.section(i);
                    }
                }
            });
        });
    }
    /// Reads the API keys from Sonarr's and Radarr's own config files.
    fn find_keys(&mut self) {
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
        self.section(7);
    }
    fn act(&mut self, k: &str) {
        let (d, p) = (self.db(), self.cx.paths.clone());
        match k {
            "rematch" => { let _ = self.cx.jobs.send(Job::Rematch); self.say("Looking titles up again."); }
            k if k.starts_with("arr-") => self.act_arr(k),
            "mpv-update" | "mpv-rollback" if self.player.is_some() => self.say("Close the player first."),
            "mpv-update" => { self.background("Checking mpv…", move || update::mpv_update(&d, &p)) }
            "mpv-rollback" => self.background("Switching…", move || update::mpv_rollback(&d, &p)),
            "app-update" => self.find_update(), "changelog" => self.open_changelog(), "privacy" => self.open_privacy(),
            "licences" => { if self.app.get_licences().row_count() == 0 { self.app.set_licences(model(licence_lines())); } self.app.set_page("licences".into()); }
            k if k.starts_with("web https://") => { let _ = std::process::Command::new("explorer.exe").arg(&k[4..]).spawn(); }
            "backup" => self.background("Backing up…", move || d.backup(&p.backups(), 10).map(|_| "Backup saved.".into())),
            "restore" if moving::now().is_some() => self.say(NOT_NOW),
            "restore" => { let dir = p.backups(); std::thread::spawn(move || if let Some(f) = rfd::FileDialog::new().set_directory(dir).add_filter("Vitrine backup", &["db"]).pick_file() { later(move |u| u.ask("confirm", "Restore this backup?", &format!("{} replaces the current library, watch history and settings. Today's state is backed up first.", f.file_name().unwrap_or_default().to_string_lossy()), "", "Restore", Pending::Restore(f.clone()))); }); }
            "open-backups" => self.ask("confirm", "Remove these backups?", "They're deleted for good, not put in the Recycle Bin, because your keys can be read in them. Newer backups and your library stay.", "", "Remove", Pending::Backups),
            "open-data" => explore(&p.data, false), "open-config" => explore(&p.config(), false),
            "lines-all" => self.read_older(),
            "lines-clear" => self.ask("confirm", "Clear the lines?", "The lines kept so far are removed from this PC. What you watch from now on is still read, unless you turn that off.", "", "Clear", Pending::Lines),
            "reset-config" => self.ask("confirm", "Reset the player?", "Player files and the player options in Settings go back to their defaults. Your current files are kept in the backups folder.", "", "Reset player", Pending::Reset),
            _ => {}
        }
    }
    /// The buttons of the Sonarr and Radarr settings.
    fn act_arr(&mut self, k: &str) {
        let d = self.db();
        match k {
            "arr-detect" => self.find_keys(),
            "arr-add sonarr" | "arr-add radarr" => {
                let r = arr::add(&d, &k[8..]);
                self.ok(r);
                self.section(7);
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
}

fn play_label(next: &up_next::Next, begun: bool, show: bool) -> String {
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
fn video_label(v: &serde_json::Value) -> String {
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
fn tracks(list: &serde_json::Value, code: bool) -> String {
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
fn season_numbers(files: &[MediaFile]) -> Vec<i32> {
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
fn contents(files: &[MediaFile], seasons: &[i32], count: i64) -> String {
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
fn facts(e: &Entry) -> String {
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
fn file_info(f: &MediaFile, hide: bool, now: bool) -> FileInfo {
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

fn test_arr(d: &Db) -> String {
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

/// Backdrop with its left and lower edges dissolved, so it melts into the room instead of ending in a line.
fn faded(p: &std::path::Path) -> Option<Image> {
    let i = image::open(p).ok()?.thumbnail(1280, 720).to_rgb8();
    let (w, h) = i.dimensions();
    let ease = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    let mut b = SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    for ((n, d), s) in b.make_mut_slice().iter_mut().enumerate().zip(i.pixels()) {
        let (x, y) = (
            (n as u32 % w) as f32 / w as f32,
            (n as u32 / w) as f32 / h as f32,
        );
        let a = ease(x / 0.6) * ease((1.0 - y) / 0.7);
        let c = |v: u8| (v as f32 * a) as u8;
        *d = slint::Rgba8Pixel {
            r: c(s[0]),
            g: c(s[1]),
            b: c(s[2]),
            a: (a * 255.0) as u8,
        };
    }
    Some(Image::from_rgba8_premultiplied(b))
}
fn clock(s: f64) -> String {
    let s = s as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
fn res(v: &serde_json::Value) -> String {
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
fn explore(p: &std::path::Path, select: bool) {
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new("explorer.exe");
    if select {
        c.raw_arg(format!("/select,\"{}\"", p.display()));
    } else {
        c.arg(p);
    }
    let _ = c.spawn();
}
const NOT_NOW: &str = "A title is on its way to another drive. Wait for it or cancel the move, then restore the backup.";
fn restore(cx: &Cx, from: &std::path::Path) -> Result<()> {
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
fn licence_lines() -> Vec<SharedString> {
    let mut out = vec![];
    for l in [
        "Vitrine\n",
        include_str!("../LICENSE"),
        "\n",
        include_str!("../assets/third-party.txt"),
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
fn usual_folders(places: &[std::path::PathBuf]) -> Vec<(String, &'static str, Vec<String>)> {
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

/// Whether a title stays lit: while the pointer is on it, or for as long as the keys are in charge.
fn stays_lit(lit: i64, over: i64, keyed: bool) -> bool {
    lit != 0 && (keyed || lit == over)
}
fn wire(app: &App) {
    maintenance::wire(app);
    row::wire(app);
    drives::wire(app);
    week::wire(app);
    lines::wire(app);
    stage::wire(app);
    changelog::wire(app);
    wire_shelf(app);
    wire_info(app);
    wire_settings(app);
    wire_log(app);
}
fn wire_shelf(app: &App) {
    app.on_pick_tab(|i| {
        ui(|u| {
            u.tab = i as i64;
            let _ = u.cx.db.put("tab", &i.to_string());
            u.query.clear();
            u.app.set_query("".into());
            u.app.invoke_scroll_to(0.0);
            u.reload();
            u.app.invoke_focus_shelf();
        });
    });
    app.on_open(|i| {
        ui(|u| u.open(i as i64));
    });
    app.on_hover(|i| {
        ui(|u| u.hover(i as i64));
    });
    app.on_unhover(|i| {
        ui(|u| u.unhover(i as i64));
    });
    app.on_settle(|| {
        ui(Ui::settle);
    });
    // Called while the window is laying itself out, so it only takes a note.
    app.on_need(|i| {
        let id = i as i64;
        let _ = slint::invoke_from_event_loop(move || {
            ui(|u| {
                u.wants.push(id);
                if u.wants.len() == 1 {
                    Timer::single_shot(Duration::from_millis(1), || {
                        ui(|u| {
                            for i in std::mem::take(&mut u.wants) {
                                u.need(i);
                            }
                        });
                    });
                }
            });
        });
    });
    app.on_set_sort(|i| {
        ui(|u| {
            if let Some(mut t) = u.cur_tab() {
                let s = SORTS[i as usize];
                t.desc = if t.sort == s {
                    t.desc
                } else {
                    !matches!(s, "title")
                };
                t.sort = s.into();
                let _ = u.cx.db.save_tab(&t);
                u.reload();
            }
        });
    });
    app.on_flip_desc(|| {
        ui(|u| {
            if let Some(mut t) = u.cur_tab() {
                t.desc = !t.desc;
                let _ = u.cx.db.save_tab(&t);
                u.reload();
            }
        });
    });
    app.on_set_view(|s| {
        ui(|u| {
            if let Some(mut t) = u.cur_tab() {
                t.view = if s { "spines" } else { "covers" }.into();
                let _ = u.cx.db.save_tab(&t);
                u.app.invoke_scroll_to(0.0);
                u.reload();
            }
        });
    });
    app.on_set_spine_by(|i| {
        ui(|u| {
            let _ =
                u.cx.db
                    .put("spine_by", if i == 1 { "size" } else { "runtime" });
            u.app.set_spine_by(i);
            u.sig = 0;
            u.fill();
        });
    });
    app.on_searched(|t| {
        ui(|u| {
            u.query = t.into();
            u.app.invoke_scroll_to(0.0);
            u.arrange();
        });
    });
    app.on_surprise(|| {
        ui(|u| {
            let have = u.app.get_have();
            let v: Vec<i64> = u
                .order
                .iter()
                .copied()
                .filter(|i| {
                    u.entries.iter().any(|e| {
                        e.id == *i
                            && e.online
                            && e.watched < e.count
                            && (have < 5.0
                                || (e.shortest_left > 0.0 && e.shortest_left / 60.0 <= have as f64))
                    })
                })
                .collect();
            if v.is_empty() {
                u.say("Nothing unwatched fits.");
                return;
            }
            u.seed = u
                .seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let i = v[(u.seed >> 33) as usize % v.len()];
            u.open(i);
        });
    });
    app.on_play_shelf(|| {
        ui(Ui::play_shelf);
    });
    app.on_review(|| {
        ui(|u| {
            u.tab = REVIEW;
            u.query.clear();
            u.app.set_query("".into());
            u.reload();
        });
    });
    app.on_scan(|| {
        ui(|u| {
            let _ = u.cx.jobs.send(Job::Scan);
        });
    });
    app.on_empty_act(|| {
        ui(|u| {
            if u.tabs.is_empty() {
                let s = suggest();
                let d = u.db();
                if s.is_empty() {
                    let _ = d.add_tab(NEW_SHELF, "");
                    u.page("settings");
                    u.section(0);
                } else {
                    for (n, k, p) in s {
                        if let Ok(t) = d.add_tab(&n, k) {
                            for f in p {
                                let v = scan::volume(&f).unwrap_or_default();
                                let _ = d.add_folder(t, &f, v.0, &v.1);
                            }
                        }
                    }
                    let _ = u.cx.jobs.send(Job::Scan);
                }
                u.reload();
            } else {
                u.page("settings");
                u.section(0);
            }
        });
    });
    app.on_key(|k| ui(|u| u.key(&k)).unwrap_or(false));
    app.on_pick(|i, range| {
        ui(|u| u.pick(i64::from(i), range));
    });
    app.on_bulk(|a| {
        ui(|u| u.bulk(&a));
    });
    app.on_file_menu(|i| {
        ui(|u| u.file_menu(i64::from(i)));
    });
    app.on_key_menu(|| {
        ui(Ui::key_menu);
    });
    let weak = app.as_weak();
    app.global::<Keyboard>().on_home(move || {
        if let Some(a) = weak.upgrade() {
            a.invoke_focus_shelf();
        }
    });
    app.on_open_menu(|i| {
        ui(|u| u.open_menu(i64::from(i)));
    });
    let weak = app.as_weak();
    app.on_menu_act(move |k| {
        if let Some(a) = weak.upgrade() {
            menu_act(&a, &k);
        }
    });
    app.on_win_act(|a| {
        later(move |u| u.window(&a));
    });
    app.on_resized(|| {
        let _ = slint::invoke_from_event_loop(|| {
            ui(|u| {
                u.fill();
                if u.app.get_page() == "info" {
                    u.lay_order();
                }
                u.show_drives();
                u.show_week();
            });
        });
    });
}
fn file_act(a: &App, i: i32, k: &str) {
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
fn menu_act(a: &App, k: &str) {
    let id = i64::from(a.get_menu_for());
    if let Some(b) = k.strip_prefix("bulk ") {
        a.invoke_bulk(b.into());
        return;
    }
    if let Some((f, t)) = k.strip_prefix("move ").and_then(|m| m.split_once('|')) {
        ui(|u| u.ask_move(id, f, t));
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
fn wire_info(app: &App) {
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
fn wire_settings(app: &App) {
    app.on_open_settings(|| {
        ui(|u| {
            u.page("settings");
            let s = u.app.get_section();
            u.section(s);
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
    app.on_remove_tab(|i| { ui(|u| { let n = u.tabs.iter().find(|t| t.id == i as i64).map(|t| t.name.clone()).unwrap_or_default(); u.ask("confirm", &format!("Remove the {n} shelf?"), "Your files stay where they are. If you add them again, Vitrine still knows what you've watched.", "", "Remove shelf", Pending::Tab(i as i64)); }); });
    app.on_add_folder(|i| {
        ui(|u| u.add_folders(i64::from(i)));
    });
    app.on_remove_folder(|i| { ui(|u| { let n = u.db().folders(None).unwrap_or_default().into_iter().find(|f| f.id == i as i64).map(|f| f.path).unwrap_or_default(); u.ask("confirm", "Remove this folder from the shelf?", &format!("{n} and its files stay on the drive. If you add it again, Vitrine still knows what you've watched."), "", "Remove folder", Pending::Folder(i as i64)); }); });
}
fn wire_log(app: &App) {
    app.on_open_log(|| {
        ui(|u| {
            u.page("log");
            show_log(u);
        });
    });
    app.on_undo(|i| {
        ui(|u| {
            let d = u.db();
            u.say("Undoing…");
            std::thread::spawn(move || {
                let r = ops::undo(&d, i as i64);
                later(move |u| {
                    if let Some(s) = u.ok(r) {
                        u.say(&s);
                    }
                    show_log(u);
                    u.changed();
                });
            });
        });
    });
    app.on_open_errors(|| {
        ui(|u| {
            let p = u.cx.paths.errors();
            if p.exists() {
                explore(&p, false);
            } else {
                u.say("No errors recorded.");
            }
        });
    });
    app.on_dlg_accept(|| {
        ui(|u| u.accept());
    });
    app.on_dlg_cancel(|| {
        ui(|u| {
            u.pending = Pending::None;
            u.search_no += 1;
        });
    });
    app.on_dlg_search(|| {
        ui(|u| u.search_match());
    });
    app.on_dlg_choose(|i| {
        ui(|u| u.choose(i as usize));
    });
}
fn show_log(u: &mut Ui) {
    u.app.set_lines(model(
        u.cx.db
            .logs(500)
            .unwrap_or_default()
            .into_iter()
            .map(|l| {
                let n = l.detail.lines().count();
                let first = l.detail.lines().next().unwrap_or("").to_string();
                LogLine {
                    id: l.id as i32,
                    time: crate::library::week::local(l.ts)
                        .strftime("%-d %b, %H:%M")
                        .to_string()
                        .into(),
                    kind: l.kind.into(),
                    summary: l.summary.into(),
                    detail: if n > 1 {
                        format!("{first}  and {} more", n - 1)
                    } else {
                        first
                    }
                    .into(),
                    size: size(l.size).into(),
                    can_undo: !l.undo.is_empty(),
                    undone: l.undone,
                }
            })
            .collect(),
    ));
}

/// Saves a match made by hand, learns the names of its files, and fetches the episodes those turn out to be.
fn settle_match(
    d: &Db,
    art: &std::path::Path,
    e: &Entry,
    c: &meta::Candidate,
) -> Result<names::Learned> {
    let mut m = meta::details(d, &c.provider, &c.id, &c.kind, &lists::seasons(d, e.id)?)?;
    if m.title.is_empty() {
        m.title.clone_from(&c.title);
    }
    meta::apply(d, art, e, &m, "manual", &None)?;
    let still =
        moving::now().is_some() || moving::waiting() > 0 || !moving::in_between(d)?.is_empty();
    let l = names::learn(d, e.id, &names::Known::new(&m, &c.kind), still)?;
    let undo = if l.moved.is_empty() {
        String::default()
    } else {
        names::undo_of(&l.names, &l.moved)
    };
    d.log(
        "Matched",
        &format!(
            "{} as {} ({})",
            e.title,
            m.title,
            m.year.map(|y| y.to_string()).unwrap_or_default()
        ),
        &format!("{} {}", c.provider, c.id),
        0,
        &undo,
    )?;
    if l.changed || !l.moved.is_empty() {
        if let Some(x) = d.entry(l.entry)?.filter(|x| x.kind == "show") {
            let ses = if x.provider == "Sonarr" {
                arr::Session::new(d)
            } else {
                arr::Session::default()
            };
            if let Err(err) = lists::refresh(d, &ses, &x) {
                note(&format!("episodes of {}: {err:#}", x.title));
            }
        }
    }
    Ok(l)
}

/// Debug builds only: lets a test script press buttons and take pictures of the window.
#[cfg(debug_assertions)]
fn drive() {
    std::thread::spawn(|| {
        for l in std::io::stdin().lines().map_while(Result::ok) {
            let a: Vec<String> = l.splitn(3, ' ').map(String::from).collect();
            let g = move |i: usize| a.get(i).cloned().unwrap_or_default();
            let n = g(1).parse::<i32>().unwrap_or(0);
            if g(0) == "sleep" {
                std::thread::sleep(Duration::from_millis(n as u64));
                continue;
            }
            if g(0) == "mpv" {
                let (t, r) = std::sync::mpsc::channel();
                later(move |u| {
                    let _ = t.send(u.player.clone());
                });
                if let Ok(Some(p)) = r.recv() {
                    println!(
                        "mpv {} -> {:?}",
                        &l[4..],
                        serde_json::from_str(&l[4..]).map(|c| p.mpv().cmd(c))
                    );
                } else {
                    println!("mpv: no player");
                }
                continue;
            }
            let app = std::sync::mpsc::channel();
            later(move |u| {
                let _ = app.0.send(u.app.as_weak());
            });
            let Ok(w) = app.1.recv() else { continue };
            let _ = w.upgrade_in_event_loop(move |x| {
                if !drive_input(&x, &g, &l) && !drive_view(&x, &g, n, &l) && !drive_act(&x, &g, n) {
                    println!("? {l}");
                }
            });
        }
    });
}
/// Films the window: raw pictures into one file, and how many a second came out in another.
#[cfg(debug_assertions)]
fn film(x: &App, to: String) {
    thread_local! { static REC: RefCell<Option<(Timer, std::time::Instant, Rc<std::cell::Cell<u32>>, String)>> = const { RefCell::new(None) }; }
    if to.is_empty() {
        REC.with(|r| {
            if let Some((_, t, n, p)) = r.borrow_mut().take() {
                let _ = std::fs::write(
                    format!("{p}.fps"),
                    format!("{:.3}", f64::from(n.get()) / t.elapsed().as_secs_f64()),
                );
            }
        });
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<slint::SharedPixelBuffer<slint::Rgba8Pixel>>();
    let p = to.clone();
    std::thread::spawn(move || {
        if let Ok(mut f) = std::fs::File::create(p) {
            while let Ok(b) = rx.recv() {
                let _ = std::io::Write::write_all(&mut f, b.as_bytes());
            }
        }
    });
    let (n, w, t) = (
        Rc::new(std::cell::Cell::new(0)),
        x.as_weak(),
        Timer::default(),
    );
    let c = n.clone();
    t.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(33),
        move || {
            if let Some(Ok(b)) = w.upgrade().map(|x| x.window().take_snapshot()) {
                c.set(c.get() + 1);
                let _ = tx.send(b);
            }
        },
    );
    REC.with(|r| *r.borrow_mut() = Some((t, std::time::Instant::now(), n, to)));
}
#[cfg(debug_assertions)]
fn drive_view(x: &App, g: &dyn Fn(usize) -> String, n: i32, l: &str) -> bool {
    match g(0).as_str() {
        "shot" => match x.window().take_snapshot() {
            Ok(b) => {
                let _ = image::save_buffer(
                    g(1),
                    b.as_bytes(),
                    b.width(),
                    b.height(),
                    image::ColorType::Rgba8,
                );
                println!("shot {}", g(1));
            }
            Err(e) => println!("shot failed {e}"),
        },
        "film" => film(x, g(1)),
        "size" => x.window().set_size(slint::LogicalSize::new(
            n as f32,
            g(2).parse().unwrap_or(800.0),
        )),
        "pos" => x.window().set_position(slint::PhysicalPosition::new(n, 40)),
        "win" => x.invoke_win_act(g(1).into()),
        "deep" => {
            x.set_deep(n == 1);
            x.invoke_deepen();
        }
        "tab" => x.invoke_pick_tab(n),
        "open" => {
            ui(|u| {
                if let Some(i) = u
                    .entries
                    .iter()
                    .find(|e| e.title.starts_with(&l[5..]))
                    .map(|e| e.id)
                {
                    u.open(i);
                }
            });
        }
        "hover" => x.invoke_hover(n),
        "act0" => x.invoke_empty_act(),
        "play" => x.invoke_play(n),
        "play-shelf" => x.invoke_play_shelf(),
        "season" => x.invoke_pick_season(n),
        "page" => x.set_page(g(1).into()),
        "settings" => {
            x.set_section(n);
            x.invoke_open_settings();
        }
        "log" => x.invoke_open_log(),
        "drives" => x.invoke_open_drives(),
        "week" => x.invoke_open_week(),
        "lines" => x.invoke_open_lines(),
        "view" => x.invoke_set_view(n == 1),
        "have" => x.set_have(n as f32),
        _ => return false,
    }
    true
}
#[cfg(debug_assertions)]
fn key_named(n: &str) -> SharedString {
    use slint::platform::Key;
    match n {
        "ctrl" => Key::Control.into(),
        "shift" => Key::Shift.into(),
        "del" => Key::Delete.into(),
        "tab" => Key::Tab.into(),
        "enter" => Key::Return.into(),
        "left" => Key::LeftArrow.into(),
        "right" => Key::RightArrow.into(),
        "esc" => Key::Escape.into(),
        "space" => " ".into(),
        "above" => Key::UpArrow.into(),
        "below" => Key::DownArrow.into(),
        "next" => Key::PageDown.into(),
        "menu" => Key::Menu.into(),
        k => k.into(),
    }
}
#[cfg(debug_assertions)]
fn drive_input(x: &App, g: &dyn Fn(usize) -> String, l: &str) -> bool {
    match g(0).as_str() {
        "click" | "rclick" => {
            let p: Vec<f32> = l
                .split(' ')
                .skip(1)
                .filter_map(|v| v.parse().ok())
                .collect();
            let position = slint::LogicalPosition::new(p[0], p[1]);
            let button = if g(0) == "click" {
                slint::platform::PointerEventButton::Left
            } else {
                slint::platform::PointerEventButton::Right
            };
            let w = x.window();
            for e in [
                slint::platform::WindowEvent::PointerMoved { position },
                slint::platform::WindowEvent::PointerPressed { position, button },
                slint::platform::WindowEvent::PointerReleased { position, button },
            ] {
                w.dispatch_event(e);
            }
        }
        // "press x y", "move x y" and "release x y" drag things about, step by step.
        "press" | "move" | "release" => {
            let p: Vec<f32> = l
                .split(' ')
                .skip(1)
                .filter_map(|v| v.parse().ok())
                .collect();
            let position = slint::LogicalPosition::new(p[0], p[1]);
            let button = slint::platform::PointerEventButton::Left;
            x.window().dispatch_event(match g(0).as_str() {
                "press" => slint::platform::WindowEvent::PointerPressed { position, button },
                "move" => slint::platform::WindowEvent::PointerMoved { position },
                _ => slint::platform::WindowEvent::PointerReleased { position, button },
            });
        }
        "down" | "up" => {
            let text: SharedString = key_named(&g(1));
            x.window().dispatch_event(if g(0) == "down" {
                slint::platform::WindowEvent::KeyPressed { text }
            } else {
                slint::platform::WindowEvent::KeyReleased { text }
            });
        }
        _ => return false,
    }
    true
}
#[cfg(debug_assertions)]
fn drive_act(x: &App, g: &dyn Fn(usize) -> String, n: i32) -> bool {
    match g(0).as_str() {
        "carry" => {
            let way = g(2);
            let (f, t) = way.split_once(' ').unwrap_or_default();
            ui(|u| {
                let all = crate::library::disks::all(&u.cx.db).unwrap_or_default();
                let of = |l: &str| {
                    all.iter()
                        .find(|d| d.disk.letter.starts_with(l))
                        .map(|d| d.disk.id.clone())
                        .unwrap_or_default()
                };
                u.ask_move(i64::from(n), &of(f), &of(t));
            });
        }
        "sort" => x.invoke_set_sort(n),
        "search" => {
            x.set_query(g(1).into());
            x.invoke_searched(g(1).into());
        }
        "key" => {
            x.invoke_key(g(1).into());
        }
        "set" => x.invoke_change(g(1).into(), g(2).into()),
        "act" => x.invoke_act(format!("{} {}", g(1), g(2)).trim_end().into()),
        "fix" => x.invoke_fix_match(),
        "delete" => x.invoke_remove_entry(),
        "accept" => x.invoke_dlg_accept(),
        "choose" => x.invoke_dlg_choose(n),
        "cancel" => {
            x.invoke_dlg_cancel();
            x.set_dialog("".into());
            x.invoke_focus_shelf();
        }
        "undo" => x.invoke_undo(n),
        "say" => println!(
            "{} | page {} | toast {} | status {} | plate {} {} | total {}",
            g(1),
            x.get_page(),
            x.get_toast(),
            x.get_status(),
            x.get_plate_title(),
            x.get_plate_line(),
            x.get_total()
        ),
        "files" => {
            ui(|u| {
                for f in u.files_of(None) {
                    println!(
                        "{} {} pos {:.0} played {:.0} watched {}",
                        f.id,
                        player::label(&f),
                        f.position,
                        f.played,
                        f.watched
                    );
                }
            });
        }
        "quit" => {
            ui(|u| {
                if let Some(p) = u.player.take() {
                    p.close();
                }
            });
            let _ = slint::quit_event_loop();
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_title_goes_out_when_the_pointer_leaves_unless_the_keys_lit_it() {
        assert!(stays_lit(7, 7, false), "the pointer is on it");
        assert!(!stays_lit(7, 0, false), "the pointer left the shelf");
        assert!(!stays_lit(7, 8, false), "the pointer is on another one");
        assert!(
            stays_lit(7, 0, true) && stays_lit(7, 8, true),
            "the keys lit it"
        );
        assert!(!stays_lit(0, 0, true), "there is nothing to light");
    }
    #[test]
    fn usual_folders_become_shelves() {
        let d = std::env::temp_dir().join(format!("vitrine-suggest-{}", std::process::id()));
        for p in ["a/Shows", "a/Films", "a/Photos", "b/shows"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        let v = usual_folders(&[d.join("a"), d.join("b"), d.join("none")]);
        assert_eq!(
            v.iter()
                .map(|x| (x.0.as_str(), x.1, x.2.len()))
                .collect::<Vec<_>>(),
            [("Films", "movies", 1), ("Shows", "shows", 2)]
        );
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn licence_lines_fit() {
        let l = licence_lines();
        assert!(l.len() > 1000 && l[0] == "Vitrine" && l[1] == "MIT License");
    }
}
