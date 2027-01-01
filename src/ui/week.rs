//! The page for one week: a cabinet with a compartment for each day.
use super::*;
use crate::library::week::{self, Space, State as Is};
use jiff::{ToSpan, civil::Date};

#[derive(Default)]
pub struct State {
    first: Option<Date>,
    spaces: Vec<(SharedString, Space)>,
    days: Rc<VecModel<WeekDay>>,
    bays: Vec<Rc<VecModel<WeekSpace>>>,
    hot: SharedString,
    clock: Timer,
}

fn key(s: &Space) -> SharedString {
    format!("{}-{}-{}", s.day, s.entry, s.came).into()
}
/// "S2 E3 to E5", or how many there are when they aren't in a row.
fn codes(s: &Space) -> String {
    match &s.parts[..] {
        [one] => one.code.clone(),
        many => {
            let (a, b) = (&many[0].code, &many[many.len() - 1].code);
            match (a.split_once(" E"), b.split_once(" E")) {
                (Some(x), Some(y))
                    if x.0 == y.0
                        && x.1
                            .parse::<usize>()
                            .ok()
                            .zip(y.1.parse::<usize>().ok())
                            .is_some_and(|(x, y)| y + 1 == x + many.len()) =>
                {
                    format!("{a} to E{}", y.1)
                }
                _ => plural(many.len() as i64, "episode"),
            }
        }
    }
}
/// The line under a title: when it's shown, or what became of it.
fn note(s: &Space, on: Date, now: i64) -> String {
    let (n, here) = (s.parts.len(), here(s));
    let hour = s.at.map(|t| week::local(t).strftime("%H:%M").to_string());
    if here > 0 && here < n && !s.parts.iter().any(|p| p.state == Is::Due) {
        return format!("{here} of {n} here");
    }
    if here == 0 {
        return if s.parts.iter().any(|p| p.state == Is::Due) {
            hour.unwrap_or_else(|| "Due".into())
        } else if s.parts.iter().all(|p| p.state == Is::Gone) {
            "Watched".into()
        } else {
            "Not here yet".into()
        };
    }
    if s.parts
        .iter()
        .any(|p| matches!(p.state, Is::Here { online: false, .. }))
    {
        return "Not connected".into();
    }
    if seen(s) == n {
        return "Watched".into();
    }
    let came = s
        .parts
        .iter()
        .filter_map(|p| {
            if let Is::Here { added, .. } = p.state {
                Some(added)
            } else {
                None
            }
        })
        .max()
        .unwrap_or(0);
    let t = week::local(came);
    // Another day than the one it stands under is named, unless that's long ago.
    let same = t.date() == on;
    if !same && now - came > 6 * 86400 {
        return "Here".into();
    }
    format!(
        "Arrived {}",
        t.strftime(if same { "%H:%M" } else { "%a %H:%M" })
    )
}
fn here(s: &Space) -> usize {
    s.parts
        .iter()
        .filter(|p| matches!(p.state, Is::Here { .. }))
        .count()
}
fn seen(s: &Space) -> usize {
    s.parts
        .iter()
        .filter(|p| matches!(p.state, Is::Gone | Is::Here { watched: true, .. }))
        .count()
}
/// "in 3 hours"
fn until(s: i64) -> String {
    match s / 60 {
        0..2 => "any minute".into(),
        m @ 2..90 => format!("in {m} minutes"),
        m if m < 36 * 60 => format!("in {}", plural((m + 30) / 60, "hour")),
        m => format!("in {}", plural((m + 720) / 1440, "day")),
    }
}
/// The sentence for the placard.
fn facts(s: &Space, on: Date, now: i64) -> String {
    let mut v = vec![codes(s)];
    if let [p] = &s.parts[..] {
        if !p.title.is_empty() {
            v.push(p.title.clone());
        }
    }
    if let Some(t) = s.at.filter(|_| !s.came) {
        let d = week::local(t);
        v.push(if t > now {
            format!("Shown {}, {}", d.strftime("%A at %H:%M"), until(t - now))
        } else {
            format!("Shown {}", d.strftime("%A at %H:%M"))
        });
    }
    let n = note(s, on, now);
    if !(here(s) == 0 && s.at.is_some() && s.parts.iter().any(|p| p.state == Is::Due)) {
        v.push(n);
    }
    v.join("  ·  ")
}

impl Ui {
    fn open_week(&mut self) {
        self.page("week");
        self.week.first = None;
        self.week.hot = SharedString::default();
        self.light_week();
        self.show_week();
    }
    /// Lets the light go through the cabinet once more.
    fn light_week(&self) {
        self.app.global::<Week>().set_arrived(false);
        Timer::single_shot(Duration::from_millis(40), || {
            ui(|u| u.app.global::<Week>().set_arrived(true));
        });
    }
    pub(super) fn show_week(&mut self) {
        if self.app.get_page() != "week" {
            self.week.clock.stop();
            return;
        }
        let now = crate::library::db::now();
        let today = week::local(now).date();
        let this = week::monday(today);
        let first = self.week.first.unwrap_or(this);
        let r = week::week(&self.cx.db, first, now);
        let Some(w) = self.ok(r) else { return };
        let win = self.app.window();
        let wide = win.size().width as f32 / win.scale_factor() - 80.0;
        let bay = (wide / 7.0).clamp(118.0, 216.0);
        let row = (bay - 24.0) * 1.5 + 88.0;
        let g = self.app.global::<Week>();
        g.set_bay(bay);
        g.set_row(row);
        g.set_away(first != this);
        let last = first + 6.days();
        g.set_range(
            if first.month() == last.month() {
                format!("{} to {}", first.strftime("%-d"), last.strftime("%-d %B"))
            } else {
                format!(
                    "{} to {}",
                    first.strftime("%-d %B"),
                    last.strftime("%-d %B")
                )
            }
            .into(),
        );
        g.set_empty(if w.spaces.is_empty() { "No episodes this week, and nothing came in. Shows that are still running turn up here by themselves." } else { "" }.into());
        while self.week.bays.len() < 7 {
            self.week.bays.push(Rc::default());
        }
        let mut rows = 1;
        let mut need = vec![];
        for d in 0..7 {
            let day = first + (d as i64).days();
            let v: Vec<WeekSpace> = w
                .spaces
                .iter()
                .filter(|s| s.day == d)
                .map(|s| self.week_space(s, day, now))
                .collect();
            rows = rows.max(v.len());
            need.extend(v.iter().filter(|s| !s.ready).map(|s| i64::from(s.entry)));
            drives::sync(&self.week.bays[d], v, |s| s.key.clone());
            let more = if w.more[d] > 0 {
                format!("{} more", w.more[d])
            } else {
                String::default()
            };
            let line = WeekDay {
                name: if day == today {
                    "Today".into()
                } else {
                    day.strftime("%A").to_string().into()
                },
                date: day.strftime("%-d %b").to_string().into(),
                today: day == today,
                past: day < today,
                more: more.into(),
                spaces: self.week.bays[d].clone().into(),
            };
            if self.week.days.row_data(d).is_none() {
                self.week.days.push(line);
            } else if self.week.days.row_data(d).as_ref() != Some(&line) {
                self.week.days.set_row_data(d, line);
            }
        }
        g.set_rows(rows as i32);
        g.set_days(self.week.days.clone().into());
        self.week.clock.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs((week::next_change(&w, now) - now + 1).clamp(5, 86400) as u64),
            || {
                ui(|u| u.show_week());
            },
        );
        self.week.spaces = w.spaces.into_iter().map(|s| (key(&s), s)).collect();
        let hot = self.week.hot.clone();
        self.week_hover(&hot);
        for i in need {
            self.need(i);
        }
    }
    fn week_space(&self, s: &Space, on: Date, now: i64) -> WeekSpace {
        let e = self.entries.iter().find(|e| e.id == s.entry);
        let img = self
            .images
            .get(&s.entry)
            .filter(|i| e.is_some_and(|e| e.poster == i.0));
        let n = note(s, on, now);
        let (title, code) = (e.map(|e| e.title.clone()).unwrap_or_default(), codes(s));
        let file = s
            .parts
            .iter()
            .filter_map(|p| {
                if let Is::Here {
                    file,
                    watched,
                    online: true,
                    ..
                } = p.state
                {
                    Some((watched, file))
                } else {
                    None
                }
            })
            .min_by_key(|x| x.0)
            .map_or(0, |x| x.1);
        WeekSpace {
            key: key(s),
            entry: s.entry as i32,
            file: file as i32,
            label: format!("{title}, {code}, {n}").into(),
            title: title.into(),
            code: code.into(),
            note: n.into(),
            ready: img.is_some(),
            poster: img.map(|i| i.1.clone()).unwrap_or_default(),
            color: rgb(e.map_or(0, |e| e.color)),
            n: s.parts.len() as i32,
            got: here(s) as i32,
            seen: seen(s) as i32,
            late: s.parts.iter().any(|p| p.state == Is::Late),
            offline: s
                .parts
                .iter()
                .any(|p| matches!(p.state, Is::Here { online: false, .. })),
        }
    }
    fn week_hover(&mut self, k: &str) {
        let g = self.app.global::<Week>();
        let hit = self.week.spaces.iter().find(|s| s.0 == k);
        self.week.hot = hit.map(|s| s.0.clone()).unwrap_or_default();
        g.set_hot(self.week.hot.clone());
        let Some((_, s)) = hit else {
            g.set_name("".into());
            g.set_facts("".into());
            return;
        };
        g.set_name(
            self.entries
                .iter()
                .find(|e| e.id == s.entry)
                .map(|e| e.title.as_str())
                .unwrap_or_default()
                .into(),
        );
        let now = crate::library::db::now();
        let first = self
            .week
            .first
            .unwrap_or_else(|| week::monday(week::local(now).date()));
        g.set_facts(facts(s, first + (s.day as i64).days(), now).into());
        let row = self
            .week
            .spaces
            .iter()
            .filter(|o| o.1.day == s.day)
            .position(|o| o.0 == k)
            .unwrap_or(0);
        g.set_hot_y(row as f32 * g.get_row());
        g.set_hot_x(s.day as f32 * g.get_bay());
    }
    fn week_turn(&mut self, by: i32) {
        let this = week::monday(week::local(crate::library::db::now()).date());
        let at = self.week.first.unwrap_or(this);
        // A year either way is as far as anyone needs to look.
        let to = if by == 0 {
            this
        } else {
            (at + (i64::from(by) * 7).days()).clamp(this - 364.days(), this + 364.days())
        };
        if to == at {
            return;
        }
        self.week.first = (to != this).then_some(to);
        self.week.hot = SharedString::default();
        for b in &self.week.bays {
            b.set_vec(vec![]);
        }
        self.light_week();
        self.show_week();
    }
    fn week_key(&mut self, k: &str) -> bool {
        let at: Vec<(usize, usize)> = (0..7)
            .flat_map(|d| {
                (0..self.week.spaces.iter().filter(|s| s.1.day == d).count()).map(move |r| (d, r))
            })
            .collect();
        if at.is_empty() {
            return false;
        }
        let to = match self.week.spaces.iter().position(|s| s.0 == self.week.hot) {
            None => {
                let today = (0..7)
                    .find(|d| self.week.days.row_data(*d).is_some_and(|x| x.today))
                    .unwrap_or(0);
                at.iter().position(|p| p.0 >= today).unwrap_or(0)
            }
            Some(i) => {
                let (d, r) = at[i];
                let near = |day: usize| {
                    at.iter()
                        .enumerate()
                        .filter(|(_, p)| p.0 == day)
                        .min_by_key(|(_, p)| p.1.abs_diff(r))
                        .map(|x| x.0)
                };
                let f = match k {
                    "left" => (0..d).rev().find_map(near),
                    "right" => (d + 1..7).find_map(near),
                    "up" => i.checked_sub(1).filter(|n| at[*n].0 == d),
                    _ => Some(i + 1).filter(|n| at.get(*n).is_some_and(|p| p.0 == d)),
                };
                let Some(f) = f else { return false };
                f
            }
        };
        let k = self.week.spaces[to].0.clone();
        self.week_hover(&k);
        true
    }
    fn week_open(&mut self, k: &str) {
        let Some(s) = self
            .week
            .spaces
            .iter()
            .find(|s| s.0 == k)
            .map(|s| s.1.clone())
        else {
            return;
        };
        let season = s.parts[0]
            .code
            .strip_prefix('S')
            .and_then(|c| c.split(' ').next())
            .and_then(|n| n.parse().ok());
        self.app.set_home("week".into());
        self.open(s.entry);
        if let Some(n) = season {
            if self.entry != 0 {
                self.season = n;
                self.show_info();
            }
        }
    }
}

pub(super) fn wire(app: &App) {
    let g = app.global::<Week>();
    app.on_open_week(|| {
        later(|u| u.open_week());
    });
    g.on_opened(|| {
        later(|u| {
            u.app.global::<Week>().set_arrived(true);
            u.show_week();
        });
    });
    g.on_hover(|k| {
        ui(|u| u.week_hover(&k));
    });
    g.on_turn(|n| {
        ui(|u| u.week_turn(n));
    });
    g.on_open(|k| {
        later(move |u| u.week_open(&k));
    });
    g.on_play(|f| {
        later(move |u| {
            if let Ok(Some(x)) = u.db().file(i64::from(f)) {
                u.entry = x.entry_id;
                u.play(Some(x.id), false);
            }
        });
    });
    g.on_menu(|k| {
        ui(|u| {
            if let Some(e) = u.week.spaces.iter().find(|s| s.0 == k).map(|s| s.1.entry) {
                u.open_menu(e);
            }
        });
    });
    g.on_key(|k| ui(|u| u.week_key(&k)).unwrap_or(false));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::week::Part;
    fn part(c: &str, state: Is) -> Part {
        Part {
            code: c.into(),
            title: String::default(),
            state,
        }
    }
    #[test]
    fn what_a_space_says() {
        let now = 1_800_000_000;
        let on = week::local(now - 60).date();
        let got = |watched, online| Is::Here {
            file: 1,
            watched,
            online,
            added: now - 60,
        };
        let one = |state, at| Space {
            entry: 1,
            day: 0,
            at,
            came: false,
            parts: vec![part("S1 E3", state)],
        };
        assert_eq!(note(&one(Is::Late, None), on, now), "Not here yet");
        assert_eq!(note(&one(Is::Due, None), on, now), "Due");
        assert_eq!(note(&one(Is::Gone, None), on, now), "Watched");
        assert_eq!(
            note(&one(got(false, false), None), on, now),
            "Not connected"
        );
        assert!(note(&one(got(false, true), None), on, now).starts_with("Arrived "));
        let hour = week::local(now - 60).strftime("%H:%M").to_string();
        assert_eq!(
            note(&one(got(false, true), None), on, now),
            format!("Arrived {hour}")
        );
        assert!(
            note(&one(got(false, true), None), on - 1.days(), now).ends_with(&format!(" {hour}"))
                && note(&one(got(false, true), None), on - 1.days(), now).len() > hour.len() + 8
        );
        let many = Space {
            parts: vec![
                part("S1 E3", got(true, true)),
                part("S1 E4", Is::Late),
                part("S1 E5", Is::Late),
            ],
            ..one(Is::Due, None)
        };
        assert_eq!(
            (codes(&many).as_str(), note(&many, on, now).as_str()),
            ("S1 E3 to E5", "1 of 3 here")
        );
        let gaps = Space {
            parts: vec![part("S1 E3", Is::Late), part("S1 E9", Is::Late)],
            ..one(Is::Due, None)
        };
        assert_eq!(codes(&gaps), "2 episodes");
        assert_eq!(
            [30, 600, 3 * 3600, 40 * 3600, 5 * 86400].map(until),
            [
                "any minute",
                "in 10 minutes",
                "in 3 hours",
                "in 2 days",
                "in 5 days"
            ]
            .map(String::from)
        );
    }
}
