//! The page where a remembered line is looked up.
use super::*;
use crate::library::lines::{self, Hit};

#[derive(Default)]
pub struct State {
    found: Vec<(Hit, MediaFile)>,
    rows: Rc<VecModel<LineHit>>,
    words: HashMap<SharedString, Rc<VecModel<LineWord>>>,
    left: usize,
    /** Only the answer to the newest question is shown. */
    asked: u64,
}

fn key(h: &Hit) -> SharedString {
    format!("{}-{}", h.file, h.at).into()
}
/// The line word by word. A word is lit if any of it was asked for.
fn words(h: &Hit) -> Vec<LineWord> {
    let mut out: Vec<LineWord> = vec![];
    let mut open = false;
    for (text, lit) in &h.parts {
        for (i, w) in text.split(' ').enumerate() {
            if i > 0 {
                open = false;
            }
            if w.is_empty() {
                continue;
            }
            if let Some(l) = out.last_mut().filter(|_| open) {
                l.text.push_str(w);
                l.lit |= lit;
            } else {
                out.push(LineWord {
                    text: w.into(),
                    lit: *lit,
                });
            }
            open = true;
        }
    }
    out
}
/// Where in the library a line was said.
fn place(f: &MediaFile) -> String {
    if f.kind == "movie" {
        String::default()
    } else if f.title.is_empty() {
        player::label(f)
    } else {
        format!("{}  ·  {}", player::label(f), f.title)
    }
}

impl Ui {
    fn open_lines(&mut self) {
        self.app.global::<Said>().set_hot(-1);
        self.page("lines");
        self.show_lines();
        self.cx.lines.wake();
    }
    /// Asks on a thread of its own, so typing never waits.
    fn ask_line(&mut self, q: String) {
        self.lines.asked += 1;
        let n = self.lines.asked;
        let (d, ix) = (self.db(), self.cx.lines.clone());
        std::thread::spawn(move || {
            let mut files = HashMap::new();
            let r = ix.search(&q, |id| {
                let f = d.file(id).ok().flatten()?;
                files.insert(id, f.clone());
                Some(f)
            });
            later(move |u| {
                if u.lines.asked == n {
                    let Some(v) = u.ok(r) else { return };
                    u.lines.found = v
                        .into_iter()
                        .filter_map(|h| files.get(&h.file).cloned().map(|f| (h, f)))
                        .collect();
                    u.app
                        .global::<Said>()
                        .set_hot(if u.lines.found.is_empty() { -1 } else { 0 });
                    u.show_lines();
                }
            });
        });
    }
    pub(super) fn show_lines(&mut self) {
        if self.app.get_page() != "lines" {
            return;
        }
        let mut need = vec![];
        let mut kept = HashMap::new();
        let mut out = vec![];
        for (h, f) in &self.lines.found {
            let k = key(h);
            let w = self.lines.words.remove(&k).unwrap_or_default();
            drives::sync(&w, words(h), |w| w.text.clone());
            let e = self.entries.iter().find(|e| e.id == f.entry_id);
            let img = self
                .images
                .get(&f.entry_id)
                .filter(|i| e.is_some_and(|e| e.poster == i.0));
            if img.is_none() {
                need.push(f.entry_id);
            }
            let (title, place, time) = (
                e.map(|e| e.title.clone()).unwrap_or_default(),
                place(f),
                clock(h.at),
            );
            let text: String = h.parts.iter().map(|p| p.0.as_str()).collect();
            out.push(LineHit {
                key: k.clone(),
                file: f.id as i32,
                label: format!("{text}, {title}, {place}, {time}").into(),
                title: title.into(),
                place: place.into(),
                time: if f.online {
                    time
                } else {
                    "Not connected".into()
                }
                .into(),
                before: h.before.as_str().into(),
                after: h.after.as_str().into(),
                words: w.clone().into(),
                ready: img.is_some(),
                poster: img.map(|i| i.1.clone()).unwrap_or_default(),
                color: rgb(e.map_or(0, |e| e.color)),
                offline: !f.online,
            });
            kept.insert(k, w);
        }
        self.lines.words = kept;
        drives::sync(&self.lines.rows, out, |h| h.key.clone());
        let r = self.cx.lines.count();
        let c = self.ok(r).unwrap_or_default();
        let g = self.app.global::<Said>();
        g.set_hits(self.lines.rows.clone().into());
        let on = self.cx.db.on("lines");
        g.set_reading(self.lines.left > 0);
        g.set_older(on && !lines::everything(&self.cx.db));
        g.set_facts(line_facts(&c, self.lines.left).into());
        g.set_empty(empty(&g.get_asked(), on, c.files > 0).into());
        for i in need {
            self.need(i);
        }
    }
    fn play_line(&mut self, i: usize) {
        let Some((h, f)) = self.lines.found.get(i).cloned() else {
            return;
        };
        if !f.online {
            self.say("The drive with this file isn't connected.");
            return;
        }
        self.entry = f.entry_id;
        self.play_at(Some(f.id), player::From::Second(h.at));
    }
    pub(super) fn forget_lines(&mut self) {
        let r = lines::forget(&self.cx.db, &self.cx.lines);
        if self.ok(r).is_some() {
            self.lines.found.clear();
            self.say("The lines are cleared.");
        }
    }
    pub(super) fn read_older(&mut self) {
        let r = lines::read_everything(&self.cx.db, &self.cx.lines);
        if self.ok(r).is_some() {
            self.say("Reading in the background. It waits while you watch.");
            self.show_lines();
        }
    }
    pub(super) fn lines_left(&mut self, n: usize) {
        self.lines.left = n;
        self.show_lines();
    }
}
/// What the page knows, for its placard.
fn line_facts(c: &lines::Count, left: usize) -> String {
    let mut v = vec![];
    if left > 0 {
        v.push(format!("Reading {left} more"));
    }
    if c.files > 0 {
        v.push(format!(
            "{} from {}",
            plural(c.lines, "line"),
            plural(c.files, "file")
        ));
    }
    if c.pictures > 0 {
        v.push(format!(
            "{} {} only subtitles that are pictures, which can't be searched",
            plural(c.pictures, "file"),
            if c.pictures == 1 { "has" } else { "have" }
        ));
    }
    if v.is_empty() {
        "Kept on this PC only.".into()
    } else {
        v.join("  ·  ")
    }
}
fn empty(asked: &str, on: bool, some: bool) -> &'static str {
    match (asked.trim().is_empty(), on, some) {
        (false, _, true) => "Nobody said that in anything read so far. Try fewer words.",
        (_, false, false) => {
            "Keeping lines is turned off. You can turn it on in Settings, under Subtitles."
        }
        (_, true, false) => {
            "Nothing has been read yet. The subtitles of what you watch are kept here from now on."
        }
        (true, _, true) => "Type a few words that were said, and play from there.",
    }
}

pub(super) fn wire(app: &App) {
    let g = app.global::<Said>();
    app.on_open_lines(|| {
        later(|u| u.open_lines());
    });
    g.on_opened(|| {
        later(|u| u.show_lines());
    });
    g.on_search(|q| {
        ui(|u| u.ask_line(q.into()));
    });
    g.on_play(|i| {
        later(move |u| u.play_line(usize::try_from(i).unwrap_or(0)));
    });
    g.on_read_older(|| {
        later(|u| u.read_older());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_line_is_lit_word_by_word() {
        let p = |v: &[(&str, bool)]| Hit {
            file: 1,
            at: 1.0,
            parts: v.iter().map(|x| (x.0.to_string(), x.1)).collect(),
            before: String::default(),
            after: String::default(),
        };
        let of = |h: &Hit| {
            words(h)
                .iter()
                .map(|w| format!("{}{}", if w.lit { "*" } else { "" }, w.text))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            of(&p(&[
                ("The ", false),
                ("train", true),
                (" is ", false),
                ("late", true),
                (", yes.", false)
            ])),
            ["The", "*train", "is", "*late,", "yes."]
        );
        assert_eq!(
            of(&p(&[("\u{ab}", false), ("Late", true), ("ly", false)])),
            ["*\u{ab}Lately"]
        );
    }
    #[test]
    fn the_placard_says_what_can_be_searched() {
        let c = |lines, files, pictures| lines::Count {
            lines,
            files,
            pictures,
        };
        assert_eq!(line_facts(&c(0, 0, 0), 0), "Kept on this PC only.");
        assert_eq!(
            line_facts(&c(900, 2, 1), 3),
            "Reading 3 more  ·  900 lines from 2 files  ·  1 file has only subtitles that are pictures, which can't be searched"
        );
    }
}
