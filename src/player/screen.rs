//! Lets the screen follow the film while a video fills it: a refresh rate its frames fit into, and HDR for HDR films. Whatever was set before always comes back.
//! The rate is only ever changed for the moment, never in what Windows remembers. A second, invisible Vitrine watches over the first and puts the screen back should it crash.
mod panel;
use crate::note;
use crate::player::mpv::{Mpv, NO_WINDOW};
use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, Sender};
use panel::Panel;
pub use panel::here;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The word that starts Vitrine as the one that watches over the screen.
pub const MINDER: &str = "--mind-screen";

/// How a screen is set. Rates are what Windows calls them: 23 stands for 23.976, 59 for 59.94.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub name: String,
    pub hz: u32,
    /** None if the screen can't show HDR. */
    pub hdr: Option<bool>,
}
/// What to follow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Follow {
    pub rate: bool,
    pub hdr: bool,
}

fn exact(hz: u32) -> f64 {
    if matches!(hz, 23 | 29 | 47 | 59 | 71 | 89 | 95 | 119 | 143 | 239) {
        f64::from(hz + 1) * 1000.0 / 1001.0
    } else {
        f64::from(hz)
    }
}
/// How far a rate is from showing every frame equally long, as a share. None if it isn't close.
fn off(fps: f64, hz: u32) -> Option<f64> {
    let r = exact(hz);
    let n = (r / fps).round();
    if n < 1.0 {
        return None;
    }
    let d = (r / (n * fps) - 1.0).abs();
    (d < 0.0015).then_some(d)
}
/// The rate that suits a film: one its frames fit into exactly, the highest of those, or one that comes very close. The present one stays if it's as good, or if nothing fits.
pub fn choose(fps: f64, now: u32, all: &[u32]) -> u32 {
    if !(10.0..=130.0).contains(&fps) {
        return now;
    }
    let class = |hz: u32| off(fps, hz).map(|d| u8::from(d > 0.0002));
    let have = class(now);
    all.iter()
        .filter_map(|hz| Some((class(*hz)?, *hz)))
        .filter(|(c, _)| have.is_none_or(|h| *c < h))
        .min_by_key(|(c, hz)| (*c, std::cmp::Reverse(*hz)))
        .map_or(now, |x| x.1)
}

/// What a screen can't do, as (it only has one rate, it doesn't have HDR).
pub fn lacks(name: &str) -> (bool, bool) {
    let p = panel::panel();
    (
        p.rates(name).is_ok_and(|v| v.len() == 1),
        p.look(name).is_ok_and(|l| l.hdr.is_none()),
    )
}

enum Ask {
    Watch(String, Mpv, Follow),
    Rest,
}
/// Changes the screen on a thread of its own, since that takes a second or two.
pub struct Screen {
    tx: Option<Sender<Ask>>,
    done: Option<std::thread::JoinHandle<()>>,
}
impl Screen {
    /// `marker` remembers how the screen was, in case the power goes.
    pub fn new(marker: PathBuf) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let done = std::thread::spawn(move || {
            if let Err(e) = after_a_crash(&panel::panel(), &marker) {
                note(&format!("screen: {e:#}"));
            }
            attend(&rx, &panel::panel(), &marker);
        });
        Self {
            tx: Some(tx),
            done: Some(done),
        }
    }
    /// A film fills this screen now.
    pub fn follow(&self, screen: String, mpv: Mpv, f: Follow) {
        self.ask(Ask::Watch(screen, mpv, f));
    }
    /// Nothing does any more.
    pub fn rest(&self) {
        self.ask(Ask::Rest);
    }
    /// Waits until the screen is back.
    pub fn close(&mut self) {
        self.tx = None;
        if let Some(d) = self.done.take() {
            let _ = d.join();
        }
    }
    fn ask(&self, a: Ask) {
        if let Some(t) = &self.tx {
            let _ = t.send(a);
        }
    }
}

/// The screen as it was, for as long as it's different.
struct Held {
    was: Look,
    minder: Child,
}
fn attend(rx: &Receiver<Ask>, p: &dyn Panel, marker: &Path) {
    let mut held: Option<Held> = None;
    while let Ok(mut a) = rx.recv() {
        // Going in and out of full screen quickly only counts once.
        while let Ok(n) = rx.recv_timeout(Duration::from_millis(250)) {
            a = n;
        }
        let keep = match a {
            Ask::Rest => Ok(false),
            Ask::Watch(name, mpv, f) => film(&mpv, f.hdr).and_then(|(fps, hdr)| {
                suit(p, &mut held, &name, (fps, hdr), f, marker, &|on| {
                    hold(&mpv, on)
                })
            }),
        };
        if let Err(e) = &keep {
            note(&format!("matching the screen: {e:#}"));
        }
        if !keep.unwrap_or(false) {
            give_back(p, &mut held, marker);
        }
    }
    give_back(p, &mut held, marker);
}
/// Frames a second and whether it's HDR. Both are only known once mpv shows a picture.
fn film(mpv: &Mpv, ask_hdr: bool) -> Result<(f64, bool)> {
    for _ in 0..40 {
        let fps = mpv.get("container-fps").ok().and_then(|v| v.as_f64());
        let light = mpv
            .get("video-params/gamma")
            .ok()
            .and_then(|v| v.as_str().map(str::to_string));
        if let Some(f) = fps {
            if light.is_some() || !ask_hdr {
                return Ok((f, light.is_some_and(|g| g == "pq" || g == "hlg")));
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("mpv doesn't say how many frames a second it plays")
}
/// The film waits while the screen is black. True if it was playing.
fn hold(mpv: &Mpv, on: bool) -> bool {
    let was = mpv.get("pause").is_ok_and(|v| v == json!(false));
    if on != was {
        return false;
    }
    mpv.set("pause", json!(on)).is_ok()
}

/// Sets the screen for a film. True if it's now set differently from before.
fn suit(
    p: &dyn Panel,
    held: &mut Option<Held>,
    name: &str,
    (fps, light): (f64, bool),
    f: Follow,
    marker: &Path,
    pause: &dyn Fn(bool) -> bool,
) -> Result<bool> {
    // The window went to another screen: the first one gets its own look back.
    if held.as_ref().is_some_and(|h| h.was.name != name) {
        give_back(p, held, marker);
    }
    let is = p.look(name)?;
    let was = held.as_ref().map_or_else(|| is.clone(), |h| h.was.clone());
    let hz = if f.rate {
        choose(fps, was.hz, &p.rates(name)?)
    } else {
        was.hz
    };
    let hdr = was.hdr.map(|on| on || (f.hdr && light));
    let want = Look {
        hz,
        hdr,
        ..was.clone()
    };
    if want == was {
        return Ok(false);
    }
    if want == is {
        return Ok(true);
    }
    if held.is_none() {
        std::fs::write(marker, serde_json::to_string(&was)?)?;
        *held = Some(Held {
            minder: minder(&was, marker)?,
            was,
        });
    }
    let waits = pause(true);
    let r = set(p, &is, &want);
    if waits {
        std::thread::sleep(p.settles());
        pause(false);
    }
    r.map(|()| true)
}
/// Changes only what differs.
fn set(p: &dyn Panel, is: &Look, want: &Look) -> Result<()> {
    if let Some(on) = want.hdr.filter(|_| want.hdr != is.hdr) {
        p.hdr(&want.name, on)?;
    }
    if want.hz != is.hz {
        p.rate(&want.name, want.hz)?;
    }
    Ok(())
}
fn restore(p: &dyn Panel, was: &Look) -> Result<()> {
    // Once more if it didn't take: a screen that is just waking up can refuse.
    for i in 0..3 {
        let is = p.look(&was.name)?;
        if is == *was {
            return Ok(());
        }
        if let Err(e) = set(p, &is, was) {
            if i == 2 {
                return Err(e);
            }
            std::thread::sleep(p.settles());
        }
    }
    if p.look(&was.name)? == *was {
        Ok(())
    } else {
        bail!("The screen didn't go back to how it was")
    }
}
fn give_back(p: &dyn Panel, held: &mut Option<Held>, marker: &Path) {
    let Some(mut h) = held.take() else { return };
    let r = restore(p, &h.was);
    match r {
        Ok(()) => {
            let _ = std::fs::remove_file(marker);
            if let Some(i) = h.minder.stdin.as_mut() {
                let _ = i.write_all(b".");
            }
        }
        Err(e) => note(&format!("putting the screen back: {e:#}")),
    }
    // Without the full stop the other one tries, too.
    h.minder.stdin = None;
    let _ = h.minder.wait();
}
/// Starts the one that watches. It isn't tied to this one, so it survives whatever happens here.
fn minder(was: &Look, marker: &Path) -> Result<Child> {
    let exe = std::env::current_exe()?;
    Command::new(exe)
        .arg(MINDER)
        .arg(serde_json::to_string(was)?)
        .arg(marker)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .spawn()
        .context("nothing would put the screen back after a crash")
}
/// The watching Vitrine: waits until the first one says that all is well or is gone.
pub fn mind(args: &[String]) -> Result<()> {
    let was: Look = serde_json::from_str(args.first().context("no screen")?)?;
    let mut said = vec![];
    let _ = std::io::stdin().read_to_end(&mut said);
    if said == b"." {
        return Ok(());
    }
    restore(&panel::panel(), &was)?;
    if let Some(m) = args.get(1) {
        let _ = std::fs::remove_file(m);
    }
    Ok(())
}
/// For when both were ended at once, or the power went. HDR goes back to what it was; the rate to what Windows remembers, since that may have been changed in the meantime.
fn after_a_crash(p: &dyn Panel, marker: &Path) -> Result<()> {
    let Ok(t) = std::fs::read_to_string(marker) else {
        return Ok(());
    };
    let was: Look = serde_json::from_str(&t)?;
    let _ = std::fs::remove_file(marker);
    let is = p.look(&was.name)?;
    let want = Look {
        hz: p.usual(&was.name).unwrap_or(is.hz),
        hdr: is.hdr.and(was.hdr),
        ..was
    };
    if is != want {
        restore(p, &want)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::process::Stdio;
    #[test]
    fn frames_fit_into_the_rate() {
        let tv = [23, 24, 25, 29, 30, 50, 59, 60, 100, 119, 120];
        let desk = [60, 120, 144];
        let plain = [60];
        // Exactly, and the highest: 120 for 24, 119.88 for 23.976, 100 for 25.
        assert_eq!(
            [24.0, 23.976, 25.0, 50.0, 29.97, 59.94, 30.0].map(|f| choose(f, 60, &tv)),
            [120, 119, 100, 100, 119, 119, 60]
        );
        assert_eq!(choose(59.94, 144, &tv), 119);
        assert_eq!(choose(24.0, 60, &desk), 144);
        assert_eq!(
            choose(24.0, 120, &desk),
            120,
            "it's as good, so nothing changes"
        );
        assert_eq!(choose(23.976, 60, &desk), 144, "close enough");
        assert_eq!(choose(23.976, 60, &[60, 24]), 24);
        assert_eq!(choose(24.0, 60, &plain), 60);
        assert_eq!(choose(25.0, 60, &desk), 60, "nothing fits");
        assert_eq!(
            [0.0, 1.0, 1000.0, f64::NAN].map(|f| choose(f, 60, &tv)),
            [60; 4]
        );
    }
    /// A screen that only exists here, and that can refuse.
    struct Fake {
        is: Mutex<Look>,
        log: Mutex<Vec<String>>,
        refuse: Mutex<usize>,
    }
    impl Fake {
        fn new(hz: u32, hdr: Option<bool>) -> Self {
            Self {
                is: Mutex::new(Look {
                    name: "one".into(),
                    hz,
                    hdr,
                }),
                log: Mutex::default(),
                refuse: Mutex::new(0),
            }
        }
        fn no(&self) -> Result<()> {
            let mut n = self.refuse.lock();
            if *n > 0 {
                *n -= 1;
                bail!("refused");
            }
            Ok(())
        }
        fn log(&self) -> String {
            std::mem::take(&mut *self.log.lock()).join(" ")
        }
    }
    impl Panel for Fake {
        fn look(&self, n: &str) -> Result<Look> {
            Ok(Look {
                name: n.into(),
                ..self.is.lock().clone()
            })
        }
        fn rates(&self, _: &str) -> Result<Vec<u32>> {
            Ok(vec![24, 60, 120])
        }
        fn usual(&self, _: &str) -> Option<u32> {
            Some(60)
        }
        fn settles(&self) -> Duration {
            Duration::ZERO
        }
        fn rate(&self, _: &str, hz: u32) -> Result<()> {
            self.no()?;
            self.is.lock().hz = hz;
            self.log.lock().push(format!("{hz}"));
            Ok(())
        }
        fn hdr(&self, _: &str, on: bool) -> Result<()> {
            self.no()?;
            self.is.lock().hdr = Some(on);
            self.log.lock().push(format!("hdr:{on}"));
            Ok(())
        }
    }
    /// Stands in for the watching Vitrine: something that ends when its input does.
    fn waiter() -> Child {
        Command::new("cmd")
            .args(["/c", "more"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()
            .unwrap()
    }
    fn held(was: &Look) -> Option<Held> {
        Some(Held {
            was: was.clone(),
            minder: waiter(),
        })
    }
    #[test]
    fn the_screen_always_comes_back() {
        let m = std::env::temp_dir().join(format!("vitrine-screen-{}.json", std::process::id()));
        let both = Follow {
            rate: true,
            hdr: true,
        };
        let quiet = |_: bool| false;
        let p = Fake::new(60, Some(false));
        let was = p.look("one").unwrap();
        std::fs::write(&m, "x").unwrap();
        let mut h = held(&was);
        assert!(suit(&p, &mut h, "one", (24.0, true), both, &m, &quiet).unwrap());
        assert_eq!(p.log(), "hdr:true 120");
        assert!(suit(&p, &mut h, "one", (24.0, true), both, &m, &quiet).unwrap());
        assert_eq!(p.log(), "", "the next film is the same");
        // An ordinary film after it, then one that needs nothing at all.
        assert!(suit(&p, &mut h, "one", (24.0, false), both, &m, &quiet).unwrap());
        assert_eq!(p.log(), "hdr:false");
        assert!(!suit(&p, &mut h, "one", (60.0, false), both, &m, &quiet).unwrap());
        give_back(&p, &mut h, &m);
        assert_eq!(p.log(), "60");
        assert!(h.is_none() && !m.exists() && p.look("one").unwrap() == was);
        // Only what was asked for, and never without somebody watching over it.
        assert!(
            !suit(
                &p,
                &mut None,
                "one",
                (24.0, true),
                Follow {
                    rate: false,
                    hdr: false
                },
                &m,
                &quiet
            )
            .unwrap()
        );
        let none = Fake::new(60, None);
        let mut h = held(&none.look("one").unwrap());
        assert!(!suit(&none, &mut h, "one", (60.0, true), both, &m, &quiet).unwrap());
        assert_eq!(none.log(), "", "this screen can't show HDR");
        give_back(&none, &mut h, &m);
        // HDR that was already on stays on.
        let on = Fake::new(60, Some(true));
        let mut h = held(&on.look("one").unwrap());
        assert!(suit(&on, &mut h, "one", (24.0, false), both, &m, &quiet).unwrap());
        give_back(&on, &mut h, &m);
        assert_eq!(on.log(), "120 60");
        // It refuses at first, on the way there and on the way back.
        *p.refuse.lock() = 1;
        let mut h = held(&was);
        assert!(suit(&p, &mut h, "one", (24.0, true), both, &m, &quiet).is_err());
        give_back(&p, &mut h, &m);
        assert_eq!(p.look("one").unwrap(), was);
        p.rate("one", 24).unwrap();
        *p.refuse.lock() = 2;
        restore(&p, &was).unwrap();
        assert_eq!(p.look("one").unwrap(), was);
        // The power went while HDR was on.
        p.hdr("one", true).unwrap();
        p.rate("one", 24).unwrap();
        std::fs::write(
            &m,
            serde_json::to_string(&Look {
                hz: 120,
                ..was.clone()
            })
            .unwrap(),
        )
        .unwrap();
        after_a_crash(&p, &m).unwrap();
        assert!(p.look("one").unwrap() == was && !m.exists());
        after_a_crash(&p, &m).unwrap();
        std::fs::write(&m, "broken").unwrap();
        assert!(after_a_crash(&p, &m).is_err());
        let _ = std::fs::remove_file(m);
    }
}
