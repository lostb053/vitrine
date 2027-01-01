//! Decides what was really watched. Pure logic: the player feeds it, the database stores what it returns.

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Progress {
    pub file: i64,
    pub position: f64,
    pub played: f64,
    pub watched: bool,
}

pub struct Tracker {
    threshold: f64,
    cur: Option<Cur>,
}
struct Cur {
    file: i64,
    duration: f64,
    pos: f64,
    played: f64,
    watched: bool,
    last_save: f64,
}

/// A jump larger than this between two position reports is a seek, not playback.
const MAX_STEP: f64 = 3.0;
/// Reaching the end only counts if at least this share was actually played, so skipping never marks an episode.
const MIN_PLAYED: f64 = 0.4;

impl Tracker {
    pub fn new(threshold: f64) -> Self {
        Self {
            threshold: threshold.clamp(0.5, 0.99),
            cur: None,
        }
    }

    /// `played` carries over seconds from earlier sittings.
    pub fn open(&mut self, file: i64, duration: f64, start: f64, played: f64) {
        self.cur = Some(Cur {
            file,
            duration,
            pos: start,
            played,
            watched: false,
            last_save: start,
        });
    }
    pub fn duration(&mut self, d: f64) {
        if let Some(c) = &mut self.cur {
            if d > 0.0 {
                c.duration = d;
            }
        }
    }

    /// Returns something to save every few seconds, and at once when the episode becomes watched.
    pub fn tick(&mut self, pos: f64, speed: f64) -> Option<Progress> {
        let t = self.threshold;
        let c = self.cur.as_mut()?;
        let step = pos - c.pos;
        if step > 0.0 && step <= MAX_STEP * speed.max(1.0) {
            c.played += step;
        }
        c.pos = pos;
        let was = c.watched;
        c.watched |=
            c.duration > 0.0 && pos / c.duration >= t && c.played / c.duration >= MIN_PLAYED;
        if c.watched != was || (pos - c.last_save).abs() >= 5.0 {
            c.last_save = pos;
            return Some(c.out());
        }
        None
    }
    /// The file ended, was switched, or the player closed.
    pub fn close(&mut self) -> Option<Progress> {
        self.cur.take().map(|c| c.out())
    }
    pub fn current(&self) -> Option<i64> {
        self.cur.as_ref().map(|c| c.file)
    }
}
impl Cur {
    fn out(&self) -> Progress {
        Progress {
            file: self.file,
            position: if self.watched { 0.0 } else { self.pos },
            played: if self.watched { 0.0 } else { self.played },
            watched: self.watched,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn play(t: &mut Tracker, from: f64, to: f64, speed: f64) {
        let mut p = from;
        while p < to {
            p += 0.5 * speed;
            t.tick(p, speed);
        }
    }
    #[test]
    fn two_seasons_then_quit() {
        let mut t = Tracker::new(0.9);
        let mut seen = vec![];
        for e in 0..20 {
            t.open(e, 1200.0, 0.0, 0.0);
            play(&mut t, 0.0, 1195.0, 1.0);
            if t.close().unwrap().watched {
                seen.push(e);
            }
        }
        t.open(20, 1200.0, 0.0, 0.0);
        play(&mut t, 0.0, 300.0, 1.0);
        let p = t.close().unwrap();
        assert_eq!(seen.len(), 20);
        assert!(!p.watched && (p.position - 300.0).abs() < 1.0);
    }
    #[test]
    fn skipping_is_not_watching() {
        let mut t = Tracker::new(0.9);
        t.open(1, 1200.0, 0.0, 0.0);
        play(&mut t, 0.0, 5.0, 1.0);
        t.tick(1190.0, 1.0);
        play(&mut t, 1190.0, 1199.0, 1.0);
        assert!(!t.close().unwrap().watched);
    }
    #[test]
    fn resume_counts_earlier_sitting() {
        let mut t = Tracker::new(0.9);
        t.open(1, 1200.0, 900.0, 900.0);
        play(&mut t, 900.0, 1100.0, 1.0);
        assert!(t.close().unwrap().watched);
    }
    #[test]
    fn double_speed_counts() {
        let mut t = Tracker::new(0.9);
        t.open(1, 1200.0, 0.0, 0.0);
        play(&mut t, 0.0, 1150.0, 4.0);
        assert!(t.close().unwrap().watched);
    }
}
