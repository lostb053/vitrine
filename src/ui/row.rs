//! The order row on a show's page: seasons with films and specials between them.
use super::*;
use crate::library::db::Place;
use crate::library::order::{self, Step};
use crate::ui::ribbon::{self, Drag, Kind, Piece};

#[derive(Default)]
pub struct Row {
    files: Vec<MediaFile>,
    /** One copy of everything, in order, as the row shows it. */
    line: Vec<MediaFile>,
    pieces: Vec<Piece>,
    model: Rc<VecModel<OrderPiece>>,
    drag: Option<Drag>,
    cursor: String,
}

/// "The Winter Line The Long Thaw" is just "The Long Thaw" on the page of The Winter Line.
fn short<'a>(title: &'a str, show: &str) -> &'a str {
    title
        .strip_prefix(show)
        .map(|t| t.trim_start_matches([' ', '-', ':', '\u{2013}']))
        .filter(|t| !t.is_empty())
        .unwrap_or(title)
}
fn tick(f: &MediaFile) -> OrderTick {
    OrderTick {
        watched: f.watched,
        progress: if f.duration > 0.0 {
            (f.position / f.duration) as f32
        } else {
            0.0
        },
        offline: !f.online,
    }
}
fn seen(v: &[&MediaFile]) -> String {
    let n = v.iter().filter(|f| f.watched).count();
    if n == v.len() {
        "✓".into()
    } else if n > 0 {
        format!("{n}/{}", v.len())
    } else {
        v.len().to_string()
    }
}

/// Changes a list in place, matched by id, so blocks that stay can glide to where they belong.
fn sync(m: &VecModel<OrderPiece>, new: Vec<OrderPiece>) {
    for i in (0..m.row_count()).rev() {
        if m.row_data(i)
            .is_some_and(|o| !new.iter().any(|n| n.id == o.id))
        {
            m.remove(i);
        }
    }
    for (i, n) in new.into_iter().enumerate() {
        match (i..m.row_count()).find(|j| m.row_data(*j).is_some_and(|o| o.id == n.id)) {
            Some(j) if j == i => {
                if m.row_data(i).as_ref() != Some(&n) {
                    m.set_row_data(i, n);
                }
            }
            Some(j) => {
                m.remove(j);
                m.insert(i, n);
            }
            None => m.insert(i, n),
        }
    }
}

impl Ui {
    /// The row's width: the window without the page's margins. A pixel less, so rounding never makes it scroll.
    fn row_width(&self) -> f32 {
        (self.width() - 81.0).max(200.0)
    }
    pub(super) fn show_order(&mut self, files: &[MediaFile]) {
        if self.row.drag.is_some() {
            return;
        }
        self.row.files = files.to_vec();
        self.lay_order();
    }
    /// Lays the row out again, after a change or when the window has another width.
    pub(super) fn lay_order(&mut self) {
        let files = std::mem::take(&mut self.row.files);
        let drag = self.row.drag;
        let mut specials: Vec<&MediaFile> = files.iter().filter(|f| order::special(f)).collect();
        let show = files
            .iter()
            .any(|f| f.kind == "episode" && !order::special(f));
        let line: Vec<Step> = if show {
            drag.map_or_else(
                || order::single(&files),
                |d| ribbon::without(&files, d.file),
            )
        } else {
            vec![]
        };
        // Specials keep a block of their own at the end, where all of them can be looked through.
        let shelf = if specials.is_empty() { 0.0 } else { 108.0 };
        self.row.pieces = ribbon::layout(&line, drag.map(|d| d.at), self.row_width() - shelf);
        let skip = self.cx.db.on("skip_specials");
        let mut out: Vec<OrderPiece> = self
            .row
            .pieces
            .iter()
            .map(|p| self.order_piece(p, &line, skip))
            .collect();
        let mut end = ribbon::width(&self.row.pieces);
        if !specials.is_empty() {
            specials.sort_by_key(|f| f.episode);
            let x = if out.is_empty() {
                0.0
            } else {
                end + ribbon::GAP
            };
            end = x + 100.0;
            out.push(OrderPiece {
                id: "all".into(),
                name: "Specials".into(),
                note: seen(&specials).into(),
                label: "All specials".into(),
                x,
                w: 100.0,
                on: self.season == 0,
                ticks: model(specials.iter().map(|f| tick(f)).collect()),
                ..Default::default()
            });
        }
        let cursor = out
            .iter()
            .position(|p| p.id == self.row.cursor.as_str())
            .or_else(|| out.iter().position(|p| p.on));
        let moves = show && files.iter().any(order::loose);
        self.row.line = line.iter().map(|s| s.f.clone()).collect();
        self.row.files = files;
        self.app
            .set_order_cursor_x(cursor.map_or(0.0, |i| out[i].x));
        sync(&self.row.model, out);
        self.app.set_order(self.row.model.clone().into());
        self.app.set_order_width(end);
        self.app.set_order_moves(moves);
        self.app.set_order_cursor(cursor.map_or(-1, |i| i as i32));
    }
    fn order_piece(&self, p: &Piece, line: &[Step], skip: bool) -> OrderPiece {
        let of: Vec<&MediaFile> = line[p.from..p.from + p.len].iter().map(|s| s.f).collect();
        let base = OrderPiece {
            x: p.x,
            w: p.w,
            offline: !of.is_empty() && of.iter().all(|f| !f.online),
            ..Default::default()
        };
        match p.kind {
            Kind::Season => {
                let first = of[0].episode.unwrap_or(1);
                let name = if p.more {
                    format!("from E{first}")
                } else {
                    format!("Season {}", p.season)
                };
                OrderPiece {
                    id: format!(
                        "s{}{}",
                        p.season,
                        if p.more {
                            format!("e{first}")
                        } else {
                            String::default()
                        }
                    )
                    .into(),
                    label: format!(
                        "Season {} from episode {first}, {} episodes",
                        p.season,
                        of.len()
                    )
                    .into(),
                    name: name.into(),
                    note: seen(&of).into(),
                    on: self.season == p.season,
                    ticks: model(of.iter().map(|f| tick(f)).collect()),
                    offline: false,
                    ..base
                }
            }
            Kind::Slot => OrderPiece {
                id: "slot".into(),
                kind: 4,
                ..base
            },
            Kind::Stack => OrderPiece {
                id: format!("stack{}", p.file).into(),
                kind: 3,
                name: plural(of.len() as i64, "special").into(),
                title: if skip {
                    "Left out".into()
                } else {
                    "By air date".into()
                },
                label: format!("{} specials", of.len()).into(),
                dim: skip,
                ..base
            },
            Kind::Film | Kind::Special => loose_card(of[0], &self.app.get_info().title, skip, base),
        }
    }
    /// What the person's pointer is on, in words.
    fn order_hint(&self, x: f32) -> String {
        if x > ribbon::width(&self.row.pieces) + ribbon::GAP {
            return "All specials".into();
        }
        let Some(p) = ribbon::under(&self.row.pieces, x) else {
            return String::default();
        };
        let Some(f) = self.row.line.get(ribbon::step(p, x)) else {
            return String::default();
        };
        if p.kind == Kind::Stack {
            return format!("{} specials. Open them below to give one a place.", p.len);
        }
        let how = if !order::loose(f) {
            ""
        } else if f.place.is_some() {
            "Placed by you"
        } else if order::special(f) && self.cx.db.on("skip_specials") {
            "Left out of the queue until you place it"
        } else {
            "Placed by date"
        };
        [
            player::label(f),
            f.title.clone(),
            time(f.duration),
            how.into(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("   ")
    }
    /// Takes hold of the card under `x`, if it's one that can move.
    fn order_name(&self, f: &MediaFile) -> String {
        if f.title.is_empty() {
            player::label(f)
        } else {
            short(&f.title, &self.app.get_info().title).into()
        }
    }
    fn order_grab(&mut self, x: f32) -> bool {
        let Some(p) = ribbon::under(&self.row.pieces, x)
            .filter(|p| matches!(p.kind, Kind::Film | Kind::Special) && x >= p.x && x <= p.x + p.w)
        else {
            return false;
        };
        let f = &self.row.line[p.from];
        let held = loose_card(f, &self.app.get_info().title, false, OrderPiece::default());
        self.row.drag = None;
        self.app.set_order_held(held);
        self.row.cursor = format!("f{}", f.id);
        true
    }
    fn order_drag(&mut self, x: f32) {
        let file: i64 = self
            .row
            .cursor
            .strip_prefix('f')
            .and_then(|i| i.parse().ok())
            .unwrap_or(0);
        if self.row.drag.is_none() {
            // Until it first moves it leaves its slot where it was.
            let at = self.row.line.iter().position(|f| f.id == file).unwrap_or(0);
            self.row.drag = Some(Drag { file, at });
            self.lay_order();
            self.order_where();
        }
        let d = Drag {
            file,
            at: ribbon::drop_at(&self.row.pieces, x),
        };
        if self.row.drag != Some(d) {
            self.row.drag = Some(d);
            self.lay_order();
            self.order_where();
        }
    }
    fn order_where(&self) {
        if let Some(d) = self.row.drag {
            self.app
                .set_order_where(order::describe(ribbon::landing(&self.row.files, d)).into());
        }
    }
    fn order_drop(&mut self, keep: bool) {
        let Some(d) = self.row.drag.take() else {
            return;
        };
        if keep {
            let to = ribbon::landing(&self.row.files, d);
            self.order_put(d.file, Some(to));
        } else {
            self.show_info();
        }
    }
    fn order_put(&mut self, file: i64, to: Option<Place>) {
        let Some(f) = self.row.files.iter().find(|f| f.id == file).cloned() else {
            return;
        };
        let r = self.cx.db.place(&f, to);
        if self.ok(r).is_some() {
            let n = self.order_name(&f);
            self.say(&match to {
                Some(p) => format!("{n}: {}.", order::describe(p).to_lowercase()),
                None => format!("{n} is back in its automatic place."),
            });
        }
        self.show_info();
    }
    fn order_tap(&mut self, x: f32) {
        if x > ribbon::width(&self.row.pieces) + ribbon::GAP || self.row.pieces.is_empty() {
            self.pick_season(0);
            return;
        }
        let Some(p) = ribbon::under(&self.row.pieces, x).cloned() else {
            return;
        };
        match p.kind {
            Kind::Season => self.pick_season(p.season),
            Kind::Stack => self.pick_season(0),
            Kind::Slot => {}
            Kind::Film | Kind::Special => {
                self.row.cursor = format!("f{}", p.file);
                self.order_menu(p.file);
            }
        }
    }
    fn pick_season(&mut self, s: i32) {
        self.season = s;
        self.row.cursor.clear();
        self.show_info();
    }
    fn order_menu(&mut self, file: i64) {
        let Some(f) = self.row.files.iter().find(|f| f.id == file) else {
            return;
        };
        let mut v = vec![];
        if f.online {
            v.push(MenuItem {
                key: "loose play".into(),
                label: "Play".into(),
                danger: false,
            });
        }
        v.extend(self.place_items(file));
        self.app.set_menu_for(file as i32);
        self.app.set_menu(model(v));
    }
    /// What can be done about a film's or special's place in the order. Nothing for episodes, whose place is fixed.
    pub(super) fn place_items(&self, file: i64) -> Vec<MenuItem> {
        let item = |key: &str, label: &str| MenuItem {
            key: format!("loose {key}").into(),
            label: label.into(),
            danger: false,
        };
        let Some(f) = self
            .row
            .files
            .iter()
            .find(|f| f.id == file)
            .filter(|f| order::loose(f) && self.app.get_order_moves())
        else {
            return vec![];
        };
        let mut v = vec![
            item("earlier", "Move earlier"),
            item("later", "Move later"),
            item("after", "Place after…"),
        ];
        if f.place.is_some() {
            v.push(item("auto", "Back to automatic"));
        }
        v
    }
    pub(super) fn order_act(&mut self, file: i64, act: &str) {
        match act {
            "play" => self.play(Some(file), false),
            "earlier" | "later" => {
                let r = order::nudge(
                    &self.cx.db,
                    &self.row.files,
                    file,
                    if act == "earlier" { -1 } else { 1 },
                );
                self.ok(r);
                self.show_info();
            }
            "auto" => self.order_put(file, None),
            "after" => {
                let Some(f) = self.row.files.iter().find(|f| f.id == file).cloned() else {
                    return;
                };
                let line = order::single(&self.row.files);
                let at = line.iter().position(|s| order::same(s.f, &f)).unwrap_or(0);
                let p = order::spot(&line, at);
                self.app.set_dlg_input(p.season.to_string().into());
                self.app.set_dlg_input2(p.episode.to_string().into());
                self.ask("place", &format!("Where does {} go?", self.order_name(&f)), "It plays right after this episode. Leave both empty to put it before the first one.", "", "Place", Pending::Place(file));
            }
            _ => {}
        }
    }
    /// Reads the two numbers from the dialog. False if they make no sense.
    pub(super) fn order_after(&mut self, file: i64) -> bool {
        let read = |s: SharedString| {
            if s.trim().is_empty() {
                Some(0)
            } else {
                s.trim().parse::<i32>().ok().filter(|n| *n >= 0)
            }
        };
        let (Some(season), Some(episode)) = (
            read(self.app.get_dlg_input()),
            read(self.app.get_dlg_input2()),
        ) else {
            self.say("Type a season and an episode number.");
            return false;
        };
        let line = ribbon::without(&self.row.files, file);
        // Right behind that episode, ahead of anything already waiting there.
        let at = line
            .iter()
            .take_while(|s| {
                order::loose(s.f)
                    || (s.f.season.unwrap_or(1), s.f.episode.unwrap_or(0)) <= (season, episode)
            })
            .count();
        let at = line[..at]
            .iter()
            .rposition(|s| !order::loose(s.f))
            .map_or(0, |i| i + 1);
        let to = Place {
            season,
            episode,
            ..order::spot(&line, at)
        };
        self.order_put(file, Some(to));
        true
    }
    fn order_key(&mut self, k: &str) -> bool {
        let m = &self.row.model;
        let n = m.row_count();
        let i = self.app.get_order_cursor().max(0) as usize;
        if n == 0 {
            return false;
        }
        let id = m
            .row_data(i.min(n - 1))
            .map(|p| p.id.to_string())
            .unwrap_or_default();
        let file = id.strip_prefix('f').and_then(|i| i.parse().ok());
        match (k, file) {
            ("earlier" | "later", Some(f)) => {
                self.row.cursor = id;
                self.order_act(f, k);
            }
            ("left" | "right", _) => {
                let to = if k == "left" {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(n - 1)
                };
                self.row.cursor = m.row_data(to).map(|p| p.id.to_string()).unwrap_or_default();
                self.app.set_order_cursor(to as i32);
                self.app
                    .set_order_cursor_x(m.row_data(to).map_or(0.0, |p| p.x));
            }
            _ => return false,
        }
        true
    }
}
fn loose_card(f: &MediaFile, show: &str, skip: bool, base: OrderPiece) -> OrderPiece {
    let film = f.kind == "movie";
    let left_out = !film && skip && f.place.is_none();
    OrderPiece {
        id: format!("f{}", f.id).into(),
        kind: if film { 1 } else { 2 },
        film,
        name: if film {
            "Movie".into()
        } else {
            player::label(f).into()
        },
        title: short(&f.title, show).into(),
        note: if f.watched { "✓".into() } else { "".into() },
        label: format!(
            "{} {}{}",
            player::label(f),
            f.title,
            if left_out {
                ", left out of the queue"
            } else {
                ""
            }
        )
        .into(),
        dim: left_out,
        placed: f.place.is_some(),
        offline: !f.online,
        ..base
    }
}

pub(super) fn wire(app: &App) {
    app.on_order_hint(|x| ui(|u| u.order_hint(x)).unwrap_or_default().into());
    app.on_order_grab(|x| ui(|u| u.order_grab(x)).unwrap_or(false));
    app.on_order_drag(|x| {
        ui(|u| u.order_drag(x));
    });
    app.on_order_drop(|k| {
        ui(|u| u.order_drop(k));
    });
    app.on_order_tap(|x| {
        ui(|u| u.order_tap(x));
    });
    app.on_order_menu(|i| {
        ui(|u| u.order_menu(i64::from(i)));
    });
    app.on_order_key(|k| ui(|u| u.order_key(&k)).unwrap_or(false));
}
