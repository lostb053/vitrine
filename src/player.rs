//! One viewing session: builds the queue, runs embedded mpv, records progress, serves seek thumbnails.
pub mod mpv;
pub mod probe;
pub mod scenes;
pub mod screen;
pub mod track;

use crate::library::db::{Db, Entry, MediaFile};
use crate::library::order;
use crate::player::mpv::{Event, Mpv};
use crate::player::track::Tracker;
use anyhow::{Result, bail};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub fn label(f: &MediaFile) -> String {
    match (f.season, f.episode) {
        (Some(0), Some(e)) => format!("Special {e}"),
        (Some(s), Some(e)) => match f.episode_end {
            Some(x) => format!("S{s} E{e}\u{2013}{x}"),
            None => format!("S{s} E{e}"),
        },
        _ if f.kind == "movie" => "Movie".into(),
        _ => "Video".into(),
    }
}

/// Everything "Play" lines up, in watching order, with one copy of each. Specials nobody placed can be left out.
pub fn queue(files: &[MediaFile], start: Option<i64>, specials: bool) -> (Vec<MediaFile>, usize) {
    let chosen = files.iter().find(|f| Some(f.id) == start);
    if let Some(f) = chosen {
        if f.kind == "extra" {
            return (vec![f.clone()], 0);
        }
    }
    let specials = specials || chosen.is_some_and(order::special);
    let show = files.iter().any(|f| f.kind == "episode");
    let mut q: Vec<MediaFile> = vec![];
    for f in order::line(files)
        .into_iter()
        .map(|s| s.f)
        .filter(|f| f.online)
    {
        if order::special(f) && !specials && f.place.is_none() {
            continue;
        }
        match q.iter_mut().find(|x| show && order::same(x, f)) {
            Some(x) => {
                if Some(f.id) == start {
                    x.clone_from(f);
                }
            }
            None => q.push(f.clone()),
        }
    }
    let at = start
        .and_then(|s| q.iter().position(|f| f.id == s))
        .unwrap_or_else(|| resume_point(&q));
    (q, at)
}

/// One title in the player, with what it adds to the queue.
struct Part {
    entry: Entry,
    files: Vec<MediaFile>,
    queue: Vec<MediaFile>,
}
/// Lines titles up one after another, and says where to begin. One title can begin at a file of choice; several go on from what was watched last.
fn line_up(
    titles: Vec<(Entry, Vec<MediaFile>)>,
    start: Option<i64>,
    specials: bool,
) -> (Vec<Part>, usize) {
    let one = titles.len() == 1;
    let mut at = 0;
    let parts: Vec<Part> = titles
        .into_iter()
        .map(|(entry, files)| {
            let (queue, i) = queue(&files, if one { start } else { None }, specials);
            at = i;
            Part {
                entry,
                files,
                queue,
            }
        })
        .collect();
    if !one {
        at = resume_point(&whole(&parts));
    }
    (parts, at)
}
fn whole(parts: &[Part]) -> Vec<MediaFile> {
    parts.iter().flat_map(|p| p.queue.iter().cloned()).collect()
}

/// What was watched last, wholly or in part.
pub fn latest(q: &[MediaFile]) -> Option<usize> {
    q.iter()
        .enumerate()
        .filter(|(_, f)| f.last_watched > 0 && (f.watched || f.position > 0.0))
        .max_by_key(|(i, f)| (f.last_watched, *i))
        .map(|x| x.0)
}
/// Where "Continue" goes: the half-watched file touched last, else the one after the last watched, else the start.
pub fn resume_point(q: &[MediaFile]) -> usize {
    match latest(q) {
        Some(i) if !q[i].watched => i,
        Some(i) => (i + 1..q.len())
            .chain(0..i)
            .find(|n| !q[*n].watched)
            .unwrap_or(0),
        None => q.iter().position(|f| !f.watched).unwrap_or(0),
    }
}

/// What the controls ask for that takes a while: a picture for the seek bar, or a scene to save.
struct Asks {
    thumb: crossbeam_channel::Sender<f64>,
    scene: crossbeam_channel::Sender<(f64, f64)>,
}
/// Where the first file starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum From {
    Resume,
    Start,
    Second(f64),
}
pub enum Signal {
    Fullscreen(bool),
    Window(String),
    Playing,
    /** The first picture is there. */
    Shown,
    /** Back to the shelf, with the video paused and small below it. */
    Mini,
    /** Something to say once the player is gone. */
    Note(String),
    /** Show the scene that was saved last. */
    Scene,
    Closed(Option<String>),
}

pub struct Player {
    mpv: Mpv,
    thumbs: Arc<Mutex<Option<Thumbs>>>,
    closing: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
    db: Db,
    /** Its files stay where they are until this is gone. */
    _here: Vec<crate::library::moving::Watching>,
}
/// What the small player below the shelf shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Now {
    pub entry: i64,
    pub file: i64,
    pub show: String,
    pub name: String,
    pub pos: f64,
    pub dur: f64,
    pub shelf: Option<i64>,
}
struct State {
    /** What the titles are called. */
    shows: HashMap<i64, String>,
    pos: f64,
    dur: f64,
    track: Tracker,
    queue: Vec<MediaFile>,
    speed: f64,
    loaded: bool,
    seen_any: bool,
    error: Option<String>,
    /** A file only opened to hear one line again keeps its place. */
    visit: Option<i64>,
    /** The shelf that is being played. */
    shelf: Option<i64>,
}

pub struct Setup<'a> {
    pub exe: &'a Path,
    pub config: &'a Path,
    pub cache: &'a Path,
    pub wid: isize,
    pub extra: Vec<String>,
    /** The app itself is full screen. */
    pub full: bool,
    /** A whole shelf is played, and its place is kept. */
    pub shelf: Option<crate::library::shelf_position::Shelf>,
}

impl Player {
    /// Plays one title, or several in a row.
    pub fn play(
        db: &Db,
        set: Setup,
        titles: Vec<Entry>,
        start: Option<i64>,
        from: From,
        signal: impl Fn(Signal) + Send + Sync + 'static,
    ) -> Result<Self> {
        let here = titles
            .iter()
            .map(|e| crate::library::moving::watching(e.id))
            .collect();
        let titles = titles
            .into_iter()
            .map(|e| {
                let f = db.files(e.id)?;
                Ok((e, f))
            })
            .collect::<Result<Vec<_>>>()?;
        if titles
            .iter()
            .flat_map(|t| &t.1)
            .any(|f| Some(f.id) == start && !f.online)
        {
            bail!("The drive with this file isn't connected.");
        }
        let (parts, mut at) = line_up(titles, start, !db.on("skip_specials"));
        let q = whole(&parts);
        let mut from = from;
        if q.is_empty() {
            bail!("Nothing to play. The drive may not be connected.");
        }
        if let Some(s) = &set.shelf {
            match crate::library::shelf_position::begin(db, s, &q)? {
                Some(i) => at = i,
                None => (at, from) = (0, From::Start),
            }
        }
        let state = Arc::new(Mutex::new(State {
            shows: parts
                .iter()
                .map(|p| (p.entry.id, p.entry.title.clone()))
                .collect(),
            pos: 0.0,
            dur: 0.0,
            track: Tracker::new(db.num("threshold") / 100.0),
            queue: q.clone(),
            speed: 1.0,
            loaded: false,
            seen_any: false,
            error: None,
            visit: matches!(from, From::Second(_)).then_some(q[at].id),
            shelf: set.shelf.as_ref().map(|s| s.tab),
        }));
        let closing = Arc::new(AtomicBool::new(false));
        let thumbs: Arc<Mutex<Option<Thumbs>>> = Arc::default();
        let (thumb, rx) = crossbeam_channel::unbounded::<f64>();
        let (scene, cuts) = crossbeam_channel::unbounded();
        let asks = Asks { thumb, scene };
        let signal = Arc::new(signal);

        let (st, d, sg, cl) = (state.clone(), db.clone(), signal.clone(), closing.clone());
        let mpv = Mpv::start(
            set.exe,
            set.config,
            Some(set.wid),
            &options(db, &set, &parts),
            move |e| on_event(e, &st, &d, &*sg, &cl, &asks),
        )?;

        mpv.set("user-data/vitrine", overlay(db, &parts, set.full)?)?;
        load(&mpv, &parts, at, from)?;

        let job = Cutter {
            mpv: mpv.clone(),
            db: db.clone(),
            titles: parts.into_iter().map(|p| p.entry).collect(),
            state: state.clone(),
            closing: closing.clone(),
        };
        std::thread::spawn(move || {
            while let Ok((a, b)) = cuts.recv() {
                job.cut(a, b, signal.clone());
            }
        });

        // Thumbnails are fetched on their own thread; only the newest request matters.
        let (th, m2, st2, exe, cache) = (
            thumbs.clone(),
            mpv.clone(),
            state.clone(),
            set.exe.to_path_buf(),
            set.cache.to_path_buf(),
        );
        std::thread::spawn(move || {
            while let Ok(mut t) = rx.recv() {
                while let Ok(n) = rx.try_recv() {
                    t = n;
                }
                let Some(file) = ({
                    let s = st2.lock();
                    s.track
                        .current()
                        .and_then(|id| s.queue.iter().find(|f| f.id == id).map(|f| f.path()))
                }) else {
                    continue;
                };
                let mut g = th.lock();
                if g.as_ref().is_none_or(|x| x.file != file) {
                    *g = Thumbs::start(&exe, &file, &cache)
                        .map_err(|e| crate::note(&format!("thumbnails: {e:#}")))
                        .ok();
                }
                if let Some(x) = g.as_mut() {
                    if let Some((w, h, p)) = x.at(t) {
                        let _ = m2.cmd(json!([
                            "script-message-to",
                            "vitrine",
                            "vitrine-thumb-ready",
                            w.to_string(),
                            h.to_string(),
                            p.to_string_lossy()
                        ]));
                    }
                }
            }
        });
        Ok(Self {
            mpv,
            thumbs,
            closing,
            state,
            db: db.clone(),
            _here: here,
        })
    }
    pub fn mpv(&self) -> &Mpv {
        &self.mpv
    }
    /// What is playing, and how far it is.
    pub fn now(&self) -> Option<Now> {
        let s = self.state.lock();
        let f = s.file()?;
        let name = if f.title.is_empty() || f.kind == "movie" {
            label(f)
        } else {
            format!("{}  {}", label(f), f.title)
        };
        Some(Now {
            entry: f.entry_id,
            file: f.id,
            show: s.shows.get(&f.entry_id).cloned().unwrap_or_default(),
            name,
            pos: s.pos,
            dur: if s.dur > 0.0 { s.dur } else { f.duration },
            shelf: s.shelf,
        })
    }
    /// Sends mpv a command without waiting for it. Nothing is lost if mpv is just leaving.
    pub fn tell(&self, c: Value) {
        let m = self.mpv.clone();
        std::thread::spawn(move || {
            let _ = m.cmd(c);
        });
    }
    /// Whether this title is in the queue.
    pub fn holds(&self, entry: i64) -> bool {
        self.state.lock().shows.contains_key(&entry)
    }
    /// Saves where we are, and lets nothing after this count.
    pub fn save(&self) {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(p) = self.state.lock().track.close() {
            let _ = self.db.progress(&p);
        }
    }
    /// Saves where we are, then stops mpv.
    pub fn close(&self) {
        self.save();
        if let Some(v) = self.mpv.get("volume").ok().and_then(|v| v.as_f64()) {
            let _ = self.db.put("volume", &format!("{v:.0}"));
        }
        self.mpv.quit();
        self.thumbs.lock().take();
    }
}
impl State {
    fn file(&self) -> Option<&MediaFile> {
        let now = self.track.current()?;
        self.queue.iter().find(|f| f.id == now)
    }
}
/// What mpv is started with besides its config files.
fn options(db: &Db, set: &Setup, parts: &[Part]) -> Vec<String> {
    let mut extra = set.extra.clone();
    extra.push(format!("--volume={}", db.num("volume").clamp(0.0, 400.0)));
    // With several titles, the controls set the languages as each one comes up.
    if let [Part { entry, .. }] = parts {
        if !entry.alang.is_empty() {
            extra.push(format!("--alang={}", entry.alang));
        }
        if entry.slang == "no" {
            extra.push("--sid=no".into());
        } else if !entry.slang.is_empty() {
            extra.push(format!("--slang={}", entry.slang));
        }
    }
    if set.full {
        extra.push("--fullscreen=yes".into());
    }
    if !db.on("autoplay") {
        extra.push("--keep-open=always".into());
    }
    extra
}
/// What the controls on the video show: the queue, and how it should look.
fn overlay(db: &Db, parts: &[Part], full: bool) -> Result<Value> {
    let specials = !db.on("skip_specials");
    let mut items = vec![];
    for p in parts {
        items.extend(controls(
            p,
            &crate::library::up_next::gaps(&p.files, &db.listing(p.entry.id)?, specials, &p.queue),
            if p.entry.kind == "movie" {
                crate::online::credits_scenes::of(db, p.entry.id)
            } else {
                ""
            },
        ));
    }
    Ok(
        json!({"queue": items, "shelf": parts.len() > 1, "upnext": db.num("upnext"), "autoplay": db.on("autoplay"), "motion": db.on("motion") && crate::system::win::animations(), "full": full}),
    )
}
/// One title's part of the queue, as the controls want it.
fn controls(p: &Part, gaps: &[Option<crate::library::up_next::Gap>], sting: &str) -> Vec<Value> {
    let (entry, c) = (&p.entry, p.entry.color);
    let accent = if c == 0 {
        "BFD68F".into()
    } else {
        format!(
            "{:02X}{:02X}{:02X}",
            c & 255,
            (c >> 8) & 255,
            (c >> 16) & 255
        )
    };
    let left = |g: &Option<crate::library::up_next::Gap>| match g {
        Some(crate::library::up_next::Gap::Missing(c, _)) => format!("{c} missing"),
        Some(crate::library::up_next::Gap::Away(c, _)) => format!("{c} not connected"),
        None => String::default(),
    };
    p.queue.iter().zip(gaps).map(|(f, g)| json!({"entry": entry.id, "accent": accent, "alang": entry.alang, "slang": entry.slang, "gap": left(g), "sting": if f.kind == "movie" { sting } else { "" }, "label": label(f), "title": if f.title.is_empty() && f.kind != "episode" { stem(f) } else { f.title.clone() }, "show": entry.title, "season": f.season.unwrap_or(-1), "dur": f.duration, "watched": f.watched})).collect()
}
/// Lines the files up in mpv and starts at one of them.
fn load(mpv: &Mpv, parts: &[Part], at: usize, from: From) -> Result<()> {
    for (i, (entry, f)) in parts
        .iter()
        .flat_map(|p| p.queue.iter().map(|f| (&p.entry, f)))
        .enumerate()
    {
        let mut o = serde_json::Map::new();
        o.insert(
            "force-media-title".into(),
            json!(format!("{} \u{2013} {}", entry.title, label(f))),
        );
        // A line is easier to follow with a breath before it.
        let start = match from {
            From::Second(t) if i == at => (t - 1.2).max(0.0),
            From::Start if i == at => 0.0,
            _ => f.position,
        };
        if start > 5.0 || (i == at && start > 0.0 && from != From::Resume) {
            o.insert("start".into(), json!(format!("{start:.2}")));
        }
        mpv.cmd(json!({"name": "loadfile", "url": f.path().to_string_lossy(), "flags": "append", "options": o}))?;
    }
    mpv.set("playlist-pos", json!(at))
}
fn stem(f: &MediaFile) -> String {
    Path::new(&f.rel)
        .file_stem()
        .map(|s| s.to_string_lossy().into())
        .unwrap_or_default()
}

fn on_event(
    e: Event,
    st: &Mutex<State>,
    db: &Db,
    signal: &dyn Fn(Signal),
    closing: &AtomicBool,
    asks: &Asks,
) {
    // The lock ends with this statement, so the receiver of the signal is free to use the player.
    let out = react(e, &mut st.lock(), db, closing, asks);
    if let Some(x) = out {
        signal(x);
    }
}
fn save(db: &Db, p: Option<crate::player::track::Progress>) {
    if let Some(p) = p {
        if let Err(e) = db.progress(&p) {
            crate::note(&format!("saving progress: {e:#}"));
        }
    }
}
/// True for the first caller only, so the player is closed once.
fn first_close(closing: &AtomicBool) -> bool {
    !closing.swap(true, Ordering::SeqCst)
}

fn react(e: Event, s: &mut State, db: &Db, closing: &AtomicBool, asks: &Asks) -> Option<Signal> {
    match e {
        Event::Prop(n, v) => return react_prop(&n, &v, s, db, closing),
        Event::FileLoaded => {
            s.loaded = true;
            s.seen_any = true;
            s.error = None;
            return Some(Signal::Playing);
        }
        Event::Shown => return Some(Signal::Shown),
        Event::EndFile(r) => {
            if r == "error" {
                s.seen_any = true;
                s.error = Some(
                    "mpv could not open this file. It may be damaged or still downloading.".into(),
                );
            }
        }
        Event::Message(a) => match a.first().map(|x| x.as_str()) {
            Some("vitrine-close") => return first_close(closing).then_some(Signal::Closed(None)),
            Some("vitrine-mini") => return Some(Signal::Mini),
            Some("vitrine-window") => return a.get(1).map(|w| Signal::Window(w.clone())),
            Some("vitrine-thumb") => {
                if let Some(t) = a.get(1).and_then(|t| t.parse().ok()) {
                    let _ = asks.thumb.send(t);
                }
            }
            Some(k) if k.starts_with("vitrine-scene") => return on_scene(&a, asks),
            Some("vitrine-lang") => {
                if let (Some(k), Some(l)) = (a.get(1), a.get(2)) {
                    let col = if k == "audio" { "alang" } else { "slang" };
                    let now = s.track.current();
                    let title = s
                        .queue
                        .iter()
                        .find(|f| Some(f.id) == now)
                        .or_else(|| s.queue.first())
                        .map(|f| f.entry_id);
                    let _ = db.lock().execute(
                        &format!("UPDATE entries SET {col}=?2 WHERE id=?1"),
                        rusqlite::params![title, l],
                    );
                }
            }
            _ => {}
        },
        Event::Gone => {
            save(db, s.track.close());
            return first_close(closing).then_some(Signal::Closed(None));
        }
        Event::StartFile => {}
    }
    None
}
fn on_scene(a: &[String], asks: &Asks) -> Option<Signal> {
    let n = |i: usize| a.get(i).and_then(|t| t.parse::<f64>().ok());
    match a[0].as_str() {
        "vitrine-scene-stop" => crate::player::scenes::stop(),
        "vitrine-scene-show" => return Some(Signal::Scene),
        _ => {
            if let (Some(from), Some(to)) = (n(1), n(2)) {
                let _ = asks.scene.send((from, to));
            }
        }
    }
    None
}
fn react_prop(
    name: &str,
    v: &serde_json::Value,
    s: &mut State,
    db: &Db,
    closing: &AtomicBool,
) -> Option<Signal> {
    match name {
        "path" => {
            save(db, s.track.close());
            s.loaded = false;
            (s.pos, s.dur) = (0.0, 0.0);
            if let Some(p) = v.as_str() {
                opened(p, s, db);
            }
        }
        "duration" => {
            if let Some(d) = v.as_f64() {
                s.dur = d;
                s.track.duration(d);
            }
        }
        "speed" => s.speed = v.as_f64().unwrap_or(1.0),
        "time-pos" => {
            if let (true, Some(t)) = (s.loaded, v.as_f64()) {
                let sp = s.speed;
                s.pos = t;
                save(db, s.track.tick(t, sp));
            }
        }
        "fullscreen" => return v.as_bool().map(Signal::Fullscreen),
        "idle-active" => {
            if *v == json!(true) && s.seen_any && first_close(closing) {
                return Some(Signal::Closed(s.error.take()));
            }
        }
        _ => {}
    }
    None
}
fn opened(path: &str, s: &mut State, db: &Db) {
    let want = path.replace('/', "\\").to_lowercase();
    if let Some(i) = s
        .queue
        .iter()
        .position(|f| f.path().to_string_lossy().to_lowercase() == want)
    {
        if s.visit.take() == Some(s.queue[i].id) {
            return;
        }
        if let Some(tab) = s.shelf {
            if let Err(e) = crate::library::shelf_position::reached(db, tab, s.queue[i].id) {
                crate::note(&format!("keeping the shelf's place: {e:#}"));
            }
        }
        // Fresh numbers: the same episode may have been played earlier in this session.
        let f = db
            .file(s.queue[i].id)
            .ok()
            .flatten()
            .unwrap_or_else(|| s.queue[i].clone());
        s.track.open(f.id, f.duration, f.position, f.played);
    }
}

/// Hands scenes over to be saved, and tells the player how that goes.
struct Cutter {
    mpv: Mpv,
    db: Db,
    titles: Vec<Entry>,
    state: Arc<Mutex<State>>,
    closing: Arc<AtomicBool>,
}
impl Cutter {
    fn cut(&self, from: f64, to: f64, signal: Arc<impl Fn(Signal) + Send + Sync + 'static>) {
        use crate::player::scenes::{Word, enqueue};
        let (m, closing) = (self.mpv.clone(), self.closing.clone());
        let tell = move |w: Word| {
            let (kind, what, more) = match w {
                Word::Part(p) => ("part", format!("{p:.3}"), String::default()),
                Word::Saved(p, more) => (
                    "saved",
                    p.file_stem().unwrap_or_default().to_string_lossy().into(),
                    more,
                ),
                Word::Stopped => ("stopped", String::default(), String::default()),
                Word::Failed(e) => ("failed", e, String::default()),
            };
            if !closing.load(Ordering::SeqCst) {
                let _ = m.cmd(json!([
                    "script-message-to",
                    "vitrine",
                    "vitrine-scene-state",
                    kind,
                    what,
                    more
                ]));
            } else if kind == "saved" {
                signal(Signal::Note(format!(
                    "Saved {what}{}{more}.",
                    if more.is_empty() { "" } else { ", " }
                )));
            } else if kind == "failed" {
                signal(Signal::Note(format!("The scene wasn't saved. {what}")));
            }
        };
        match self.plan(from, to) {
            Ok(c) => enqueue(c, tell),
            Err(e) => {
                crate::note(&format!("saving a scene: {e:#}"));
                tell(Word::Failed(e.to_string()));
            }
        }
    }
    fn plan(&self, from: f64, to: f64) -> Result<crate::player::scenes::Cut> {
        // Not by its place in mpv's list: that one can have been put in another order.
        let now = self.state.lock().file().cloned();
        let Some((f, entry)) = now
            .as_ref()
            .and_then(|f| Some((f, self.titles.iter().find(|e| e.id == f.entry_id)?)))
        else {
            bail!("Nothing is playing.")
        };
        use crate::player::scenes::{Cut, ffmpeg, name, room, tracks};
        if crate::library::moving::busy(&self.db, entry.id)? {
            bail!("This title is being moved. Save the scene when that's done.");
        }
        let (exe, file) = (ffmpeg(&self.db)?, f.path());
        let length = self.mpv.get("duration")?.as_f64().unwrap_or(0.0);
        room(
            &file,
            (to - from) / length.max(1.0),
            crate::library::disks::of(&file.to_string_lossy()),
        )?;
        Ok(Cut {
            exe,
            probe: crate::player::probe::ffprobe(&self.db),
            db: self.db.clone(),
            entry: entry.id,
            from,
            to,
            name: name(&entry.title, &label(f), from),
            audio: tracks(&self.mpv, "audio")?,
            subs: tracks(&self.mpv, "sub")?,
            _here: crate::library::moving::watching(entry.id),
            file,
        })
    }
}

/// A second, silent mpv that writes one small raw frame per seek.
struct Thumbs {
    mpv: Mpv,
    file: PathBuf,
    out: PathBuf,
    w: i64,
    h: i64,
}
impl Thumbs {
    fn start(exe: &Path, file: &Path, cache: &Path) -> Result<Self> {
        std::fs::create_dir_all(cache)?;
        let out = cache.join(format!("thumb-{}.bgra", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let cfg = cache.join("thumb-config");
        std::fs::create_dir_all(&cfg)?;
        let args: Vec<String> = [
            "--no-config",
            "--load-scripts=no",
            "--osc=no",
            "--ytdl=no",
            "--pause=yes",
            "--aid=no",
            "--sid=no",
            "--hr-seek=no",
            "--hwdec=no",
            "--vd-lavc-skiploopfilter=all",
            "--vd-lavc-fast",
            "--vd-lavc-threads=2",
            "--demuxer-readahead-secs=0",
            "--demuxer-max-bytes=512KiB",
            "--force-window=no",
            "--sws-scaler=fast-bilinear",
            "--audio-file-auto=no",
            "--sub-auto=no",
            "--vf=scale=w=240:h=-2,format=bgra",
            "--ovc=rawvideo",
            "--of=image2",
            "--ofopts=update=1",
            "--ocopy-metadata=no",
        ]
        .iter()
        .map(|s| s.to_string())
        .chain([format!("--o={}", out.display())])
        .collect();
        let mpv = Mpv::start(exe, &cfg, None, &args, |_| {})?;
        mpv.cmd(json!(["loadfile", file.to_string_lossy()]))?;
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(6) {
            if let (Some(w), Some(h)) = (
                mpv.get("video-out-params/w").ok().and_then(|v| v.as_i64()),
                mpv.get("video-out-params/h").ok().and_then(|v| v.as_i64()),
            ) {
                return Ok(Self {
                    mpv,
                    file: file.into(),
                    out,
                    w,
                    h,
                });
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        mpv.quit();
        bail!("no picture for {}", file.display())
    }
    fn at(&mut self, t: f64) -> Option<(i64, i64, PathBuf)> {
        let want = (self.w * self.h * 4) as u64;
        let stamp = || {
            std::fs::metadata(&self.out)
                .ok()
                .and_then(|m| m.modified().ok())
        };
        let before = stamp();
        self.mpv
            .cmd(json!(["seek", t, "absolute+keyframes"]))
            .ok()?;
        let s = Instant::now();
        while s.elapsed() < Duration::from_millis(1500) {
            if stamp() != before && std::fs::metadata(&self.out).is_ok_and(|m| m.len() == want) {
                // Copy so mpv never reads a frame that is being rewritten.
                let shown = self
                    .out
                    .with_extension(format!("{}.bgra", (t * 10.0) as i64 % 2));
                std::fs::copy(&self.out, &shown).ok()?;
                return Some((self.w, self.h, shown));
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        None
    }
}
impl Drop for Thumbs {
    fn drop(&mut self) {
        self.mpv.quit();
        let _ = std::fs::remove_file(&self.out);
        for i in 0..2 {
            let _ = std::fs::remove_file(self.out.with_extension(format!("{i}.bgra")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(id: i64, s: i32, e: i32, w: bool, aired: &str) -> MediaFile {
        MediaFile {
            id,
            kind: "episode".into(),
            season: Some(s),
            episode: Some(e),
            watched: w,
            last_watched: if w { id } else { 0 },
            online: true,
            aired: aired.into(),
            ..Default::default()
        }
    }
    #[test]
    fn whole_show_from_next_unwatched() {
        let v = vec![
            f(1, 1, 1, true, ""),
            f(2, 1, 2, true, ""),
            f(3, 2, 1, false, ""),
            f(4, 0, 1, false, ""),
        ];
        let (q, at) = queue(&v, None, false);
        assert_eq!((q.len(), at), (3, 2));
        let (q, at) = queue(&v, Some(4), false);
        assert_eq!((q.len(), q[at].id), (4, 4));
        // A special that was given a place plays there, whatever the setting says.
        let mut v = v;
        v[3].place = Some(crate::library::db::Place {
            season: 1,
            episode: 2,
            rank: 0.0,
        });
        let (q, at) = queue(&v, None, false);
        assert_eq!(
            (q.iter().map(|f| f.id).collect::<Vec<_>>(), at),
            (vec![1, 2, 4, 3], 2)
        );
    }
    #[test]
    fn half_watched_wins() {
        let mut v = vec![
            f(1, 1, 1, true, ""),
            f(2, 1, 2, false, ""),
            f(3, 1, 3, false, ""),
        ];
        v[2].position = 60.0;
        v[2].last_watched = 99;
        assert_eq!(queue(&v, None, false).1, 2);
    }
    #[test]
    fn a_shelf_plays_in_a_row() {
        let film = |id: i64, seen: i64| {
            (
                Entry {
                    id,
                    kind: "movie".into(),
                    title: format!("Film {id}"),
                    color: 0x112233,
                    ..Default::default()
                },
                vec![MediaFile {
                    id: id * 10,
                    entry_id: id,
                    kind: "movie".into(),
                    online: true,
                    watched: seen > 0,
                    last_watched: seen,
                    ..Default::default()
                }],
            )
        };
        let show = |online: bool| {
            (
                Entry {
                    id: 2,
                    kind: "show".into(),
                    ..Default::default()
                },
                vec![
                    f(21, 1, 1, false, ""),
                    MediaFile {
                        online,
                        ..f(22, 1, 2, false, "")
                    },
                    f(23, 0, 1, false, ""),
                ],
            )
        };
        let ids = |p: &[Part]| whole(p).iter().map(|f| f.id).collect::<Vec<_>>();
        // The order of the shelf stays, a show brings all its episodes, and what is unplugged is left out.
        let (p, at) = line_up(vec![film(3, 0), show(true), film(1, 0)], None, false);
        assert_eq!((ids(&p), at), (vec![30, 21, 22, 10], 0));
        let (p, _) = line_up(vec![film(3, 0), show(false), film(1, 0)], None, false);
        assert_eq!(ids(&p), [30, 21, 10]);
        // It goes on after what was watched last, over the end if need be, and from what was left half way.
        assert_eq!(
            line_up(vec![film(3, 5), show(true), film(1, 0)], None, false).1,
            1
        );
        assert_eq!(
            line_up(vec![film(3, 0), show(true), film(1, 9)], None, false).1,
            0
        );
        let mut half = vec![film(3, 5), show(true), film(1, 0)];
        half[1].1[1].position = 60.0;
        half[1].1[1].last_watched = 8;
        assert_eq!(line_up(half, None, false).1, 2);
        // One title still begins where it's told to.
        assert_eq!(line_up(vec![show(true)], Some(22), false).1, 1);
        let c = controls(&p[0], &[None], "after");
        assert_eq!(
            (
                c[0]["entry"].as_i64(),
                c[0]["accent"].as_str(),
                c[0]["show"].as_str(),
                c[0]["sting"].as_str()
            ),
            (Some(3), Some("332211"), Some("Film 3"), Some("after"))
        );
    }
    #[test]
    fn film_goes_after_last_aired_season() {
        let film = MediaFile {
            id: 9,
            kind: "movie".into(),
            year: Some(2020),
            online: true,
            ..Default::default()
        };
        let v = vec![
            f(1, 1, 1, false, "2018-01-01"),
            f(2, 2, 1, false, "2020-03-01"),
            f(3, 3, 1, false, "2022-01-01"),
            film.clone(),
        ];
        assert_eq!(
            queue(&v, None, false)
                .0
                .iter()
                .map(|x| x.id)
                .collect::<Vec<_>>(),
            [1, 2, 9, 3]
        );
        let v = vec![f(1, 1, 1, false, ""), film];
        assert_eq!(queue(&v, None, false).0.last().unwrap().id, 9);
    }
}
