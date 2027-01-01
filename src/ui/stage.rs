//! Where the video is: over the whole window, or small and paused in the bar below the shelf. It is one window all the time, and the video slides and shrinks inside it.
use super::*;
use crate::player::Now;
use serde_json::json;
use std::time::Instant;

/// How long the video takes from one place to another. The same as `T.glide`.
const GLIDE: f32 = 260.0;

/// Where the video is going.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /** In from below, over the shelf. */
    In,
    /** Into the bar. */
    Down,
    /** Out of the bar. */
    Up,
    /** Away, down and out. */
    Out,
}
impl Way {
    /// How far the video has shrunk and slid in the end.
    fn end(self) -> (f32, f32) {
        match self {
            Self::In | Self::Up => (0.0, 0.0),
            Self::Down => (1.0, 0.0),
            Self::Out => (0.0, 1.0),
        }
    }
}
/// Between two places, fast at first and slower towards the end. `k` goes from 0 to 1.
fn between(from: (f32, f32), to: (f32, f32), k: f32) -> (f32, f32) {
    let e = 1.0 - (1.0 - k.clamp(0.0, 1.0)).powi(3);
    (from.0 + (to.0 - from.0) * e, from.1 + (to.1 - from.1) * e)
}
/// What was clicked is what plays already, so its video comes back instead of starting again.
fn same(
    now: &Now,
    titles: &[Entry],
    first: Option<i64>,
    from: player::From,
    shelf: Option<i64>,
) -> bool {
    from == player::From::Resume
        && if shelf.is_some() {
            shelf == now.shelf
        } else {
            titles.len() == 1 && titles[0].id == now.entry && first.is_none_or(|f| f == now.file)
        }
}

#[derive(Default)]
pub struct State {
    glide: Timer,
    /** Counts players, so that one that is gone isn't heard any more. */
    no: u64,
    /** The video has come in. */
    shown: bool,
}

impl Ui {
    fn mini(&self) -> bool {
        self.app.global::<Mini>().get_up()
    }
    fn glide(&mut self, way: Way) {
        let (from, to, began) = (win::lies(), way.end(), Instant::now());
        let long = if self.app.global::<T>().get_motion() {
            GLIDE
        } else {
            0.0
        };
        self.stage.glide.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(8),
            move || {
                let k = if long > 0.0 {
                    began.elapsed().as_secs_f32() * 1000.0 / long
                } else {
                    1.0
                };
                win::lay(between(from, to, k));
                if k >= 1.0 {
                    ui(|u| u.arrived(way));
                }
            },
        );
    }
    fn arrived(&mut self, way: Way) {
        self.stage.glide.stop();
        match way {
            Way::In => {
                win::focus_player();
            }
            Way::Down => self.changed(),
            Way::Out => win::show_host(false),
            Way::Up => {
                self.set_bar(false);
                win::listens(true);
                if let Some(p) = &self.player {
                    p.tell(json!([
                        "script-message-to",
                        "vitrine",
                        "vitrine-mini",
                        "no",
                        if self.app.get_full() { "yes" } else { "no" }
                    ]));
                    p.tell(json!(["set_property", "fullscreen", self.filled]));
                }
                self.app.window().set_fullscreen(self.filled);
                win::focus_player();
                self.match_screen();
            }
        }
    }
    fn set_bar(&mut self, on: bool) {
        self.app.global::<Mini>().set_up(on);
        if on {
            self.show_now();
        }
    }
    fn show_now(&mut self) {
        let Some(n) = self.player.as_ref().and_then(|p| p.now()) else {
            return;
        };
        let m = self.app.global::<Mini>();
        m.set_title(n.show.into());
        m.set_name(n.name.into());
        m.set_at(if n.dur > 0.0 {
            (n.pos / n.dur) as f32
        } else {
            0.0
        });
        m.set_time(format!("{}  /  {}", clock(n.pos), clock(n.dur)).into());
    }
    /// The video waits, small and paused, and the shelf is there again. It only ever plays large.
    fn shrink(&mut self) {
        if self.player.is_none() || self.mini() {
            return;
        }
        if let Some(p) = &self.player {
            p.tell(json!([
                "script-message-to",
                "vitrine",
                "vitrine-mini",
                "yes"
            ]));
        }
        win::listens(false);
        self.screen.rest();
        self.stage.shown = true;
        self.set_bar(true);
        self.app.set_playing(false);
        if self.app.window().is_fullscreen() != self.app.get_full() {
            self.app.window().set_fullscreen(self.app.get_full());
        }
        self.app.invoke_focus_shelf();
        self.glide(Way::Down);
    }
    fn grow(&mut self) {
        if self.mini() && self.player.is_some() && !self.app.get_playing() {
            self.app.set_playing(true);
            self.glide(Way::Up);
        }
    }

    pub(super) fn launch(
        &mut self,
        titles: Vec<Entry>,
        first: Option<i64>,
        from: player::From,
        shelf: Option<shelf_position::Shelf>,
    ) {
        if self.app.get_playing() {
            return;
        }
        if self
            .player
            .as_ref()
            .and_then(|p| p.now())
            .is_some_and(|n| same(&n, &titles, first, from, shelf.as_ref().map(|s| s.tab)))
        {
            self.grow();
            return;
        }
        let d = self.db();
        let r = (|| -> Result<_> {
            let exe = update::mpv_exe(&d, &self.cx.paths)?;
            update::ensure_config(&d, &self.cx.paths)?;
            let host = match self.host {
                Some(h) => h,
                None => {
                    let p = win::slint_hwnd(self.app.window())
                        .ok_or_else(|| anyhow::anyhow!("no window handle"))?;
                    win::create_host(p)?
                }
            };
            Ok((exe, host))
        })();
        let Some((exe, host)) = self.ok(r) else {
            return;
        };
        // Something else may still be waiting in the bar.
        let last = self.player.take();
        self.set_bar(false);
        self.stage.glide.stop();
        self.stage.no += 1;
        self.stage.shown = false;
        self.filled = false;
        let no = self.stage.no;
        // The video waits below the window until it has a picture, and the name of the title stands there until then.
        self.host = Some(host);
        win::lay(Way::Out.end());
        win::show_host(true);
        win::listens(true);
        crate::library::lines::let_go();
        self.app
            .global::<Mini>()
            .set_coming(if let [e] = titles.as_slice() {
                e.title.as_str().into()
            } else {
                SharedString::default()
            });
        self.app.set_playing(true);
        let paths = self.cx.paths.clone();
        let full = self.app.get_full();
        std::thread::spawn(move || {
            if let Some(p) = last {
                p.close();
            }
            let r = Player::play(
                &d,
                player::Setup {
                    exe: &exe,
                    config: &paths.config(),
                    cache: &paths.cache(),
                    wid: host,
                    extra: vec![],
                    full,
                    shelf,
                },
                titles,
                first,
                from,
                move |s| later(move |u| u.heard(no, s)),
            );
            later(move |u| u.started(no, r));
        });
    }
    fn started(&mut self, no: u64, r: Result<Player>) {
        let here = self.stage.no == no && self.app.get_playing();
        match r {
            Ok(p) if here => {
                self.player = Some(Arc::new(p));
                win::focus_player();
                self.match_screen();
                // A drive that is asleep takes its time. The player's own controls are better company than a black window.
                Timer::single_shot(Duration::from_millis(1500), move || {
                    ui(|u| {
                        if u.stage.no == no {
                            u.come_in();
                        }
                    });
                });
            }
            Ok(p) => {
                std::thread::spawn(move || p.close());
            }
            Err(e) => {
                note(&format!("play: {e:#}"));
                if here {
                    self.stop(Some(e.to_string()));
                }
            }
        }
    }
    fn come_in(&mut self) {
        if !std::mem::replace(&mut self.stage.shown, true) {
            self.glide(Way::In);
        }
    }
    /// What the player has to say.
    fn heard(&mut self, no: u64, s: Signal) {
        if let Signal::Note(t) = s {
            self.say(&t);
            return;
        }
        if no != self.stage.no {
            return;
        }
        match s {
            Signal::Playing => {
                win::focus_player();
                self.match_screen();
                if self.mini() {
                    self.show_now();
                }
            }
            Signal::Shown => self.come_in(),
            Signal::Mini => self.shrink(),
            Signal::Window(a) => self.window(&a),
            Signal::Fullscreen(b) => {
                if !self.mini() {
                    self.filled = b;
                    self.match_screen();
                    self.app.window().set_fullscreen(b);
                    if !b && std::mem::take(&mut self.unsized_yet) {
                        self.app
                            .window()
                            .set_size(slint::LogicalSize::new(1280.0, 800.0));
                    }
                    Timer::single_shot(Duration::from_millis(80), || {
                        win::focus_player();
                    });
                }
            }
            Signal::Scene => {
                if let Some(p) = crate::player::scenes::last() {
                    explore(&p, true);
                }
            }
            Signal::Closed(err) => self.stop(err),
            Signal::Note(_) => {}
        }
    }
    /// Lets the screen follow the film for as long as the video fills it.
    pub(super) fn match_screen(&self) {
        let (d, w) = (&self.cx.db, self.app.window());
        let f = screen::Follow {
            rate: d.on("screen_rate"),
            hdr: d.on("screen_hdr"),
        };
        match (&self.player, win::slint_hwnd(w).and_then(screen::here)) {
            (Some(p), Some(s)) if self.filled && !self.mini() && (f.rate || f.hdr) => {
                self.screen.follow(s, p.mpv().clone(), f)
            }
            _ => self.screen.rest(),
        }
    }
    pub(super) fn stop(&mut self, err: Option<String>) {
        let small = self.mini();
        self.stage.no += 1;
        self.set_bar(false);
        win::listens(false);
        self.filled = false;
        self.screen.rest();
        // From the bar it just goes. Whoever is typing on the shelf keeps the keyboard.
        if small {
            self.stage.glide.stop();
            win::show_host(false);
        } else {
            self.season = -1;
            self.glide(Way::Out);
        }
        if self.app.window().is_fullscreen() != self.app.get_full() {
            self.app.window().set_fullscreen(self.app.get_full());
        }
        self.app.set_playing(false);
        if let Some(p) = self.player.take() {
            std::thread::spawn(move || {
                // The last picture stays until it has slid away.
                p.save();
                if !small {
                    let _ = p.mpv().set("pause", json!(true));
                    std::thread::sleep(Duration::from_millis(GLIDE as u64 + 40));
                }
                p.close();
                drop(p);
                later(|u| u.changed());
            });
        } else {
            self.changed();
        }
        if let Some(e) = err {
            self.say(&e);
        }
        if !small {
            self.app.invoke_focus_shelf();
        }
    }
    /// Ends the small player if it holds one of these titles, because their files are about to change. Gives it back to be closed.
    pub(super) fn let_go_of(&mut self, titles: &[i64]) -> Option<Arc<Player>> {
        if !self
            .player
            .as_ref()
            .is_some_and(|p| titles.iter().any(|t| p.holds(*t)))
        {
            return None;
        }
        self.end()
    }
    /// Ends the small player. Gives it back to be closed.
    pub(super) fn end(&mut self) -> Option<Arc<Player>> {
        let p = self.player.take();
        if p.is_some() {
            self.stop(None);
        }
        p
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

pub(super) fn wire(app: &App) {
    let m = app.global::<Mini>();
    m.on_open(|| {
        ui(Ui::grow);
    });
    m.on_close(|| {
        ui(|u| u.stop(None));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_video_starts_and_ends_where_it_should() {
        for w in [Way::In, Way::Down, Way::Up, Way::Out] {
            assert_eq!(between((0.3, 0.6), w.end(), 0.0), (0.3, 0.6));
            assert_eq!(between((0.3, 0.6), w.end(), 7.0), w.end());
        }
        assert!(
            between((0.0, 0.0), (1.0, 0.0), 0.5).0 > 0.5,
            "fast at first"
        );
    }
    #[test]
    fn what_plays_already_comes_back() {
        use player::From;
        let now = Now {
            entry: 3,
            file: 31,
            ..Default::default()
        };
        let e = |id| Entry {
            id,
            ..Default::default()
        };
        assert!(
            same(&now, &[e(3)], None, From::Resume, None)
                && same(&now, &[e(3)], Some(31), From::Resume, None)
        );
        assert!(
            !same(&now, &[e(3)], Some(32), From::Resume, None),
            "another episode"
        );
        assert!(
            !same(&now, &[e(4)], None, From::Resume, None),
            "another title"
        );
        assert!(
            !same(&now, &[e(3)], Some(31), From::Start, None),
            "from the start"
        );
        let on = Now {
            shelf: Some(7),
            ..now.clone()
        };
        assert!(
            same(&on, &[e(3), e(4)], None, From::Resume, Some(7))
                && !same(&on, &[e(3), e(4)], None, From::Resume, Some(8))
                && !same(&now, &[e(3)], None, From::Resume, Some(7))
        );
    }
    #[test]
    fn times_are_short() {
        assert_eq!(
            [0.0, 65.4, 3725.0, -3.0].map(clock),
            ["0:00", "1:05", "1:02:05", "0:00"]
        );
    }
}
