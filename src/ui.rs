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
mod activity;
mod changelog;
mod details;
mod dialogs;
mod drive_shelf;
mod drives;
mod lines;
mod maintenance;
mod matching;
mod menus;
mod playing;
mod ribbon;
mod row;
mod settings;
mod settings_page;
mod shelf;
mod stage;
#[cfg(debug_assertions)]
mod test_driver;
mod title;
mod week;
use activity::*;
use dialogs::*;
use maintenance::checks;
use menus::*;
use settings::Section;
use settings_page::*;
use shelf::*;
use title::*;

const CONTINUE: i64 = 0;
const REVIEW: i64 = -1;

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

    app.set_sections(strs(&Section::ALL.map(|s| s.1)));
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
        test_driver::drive();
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
        let reviews = self
            .entries
            .iter()
            .filter(|e| e.matched == "review" && !plain.contains(&e.tab_id))
            .count();
        let posters = self.entries.iter().filter(|e| !e.offer.is_empty()).count();
        let key = self.cur_tab().is_some_and(|t| t.kind == "movies")
            && d.get("tmdb_key").is_empty()
            && !arr::all(&d).iter().any(|a| !a.sonarr);
        self.maintenance.checks = checks(key, reviews as i64, posters as i64);
        self.show_notices();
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
            "settings" if self.at_section(Section::Shelves) => self.tab_edits(),
            _ => {}
        }
    }
    fn cur_tab(&self) -> Option<Tab> {
        self.tabs.iter().find(|t| t.id == self.tab).cloned()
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

    // ---- settings
    fn page(&mut self, p: &str) {
        let now = self.app.get_page();
        if now != "settings" && now != "log" {
            self.app.set_before(now);
        }
        self.app.set_page(p.into());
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
                    if !u.at_section(Section::PlayerFiles) {
                        u.same_section();
                    }
                }
            });
        });
    }
}

/// Hours, minutes and seconds.
fn clock(s: f64) -> String {
    let t = s.max(0.0) as i64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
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
