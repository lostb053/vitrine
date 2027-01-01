//! The shelf: which titles are shown and in what order, their posters, and what is lit.
use super::*;

/// Three threads that decode posters as they are asked for.
pub(super) fn decoders(art: &std::path::Path) -> crossbeam_channel::Sender<(i64, String)> {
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

/// Whether a title stays lit: while the pointer is on it, or for as long as the keys are in charge.
pub(super) fn stays_lit(lit: i64, over: i64, keyed: bool) -> bool {
    lit != 0 && (keyed || lit == over)
}

/// Backdrop with its left and lower edges dissolved, so it melts into the room instead of ending in a line.
pub(super) fn faded(p: &std::path::Path) -> Option<Image> {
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

pub(super) fn wire_shelf(app: &App) {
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

/// Decoded posters kept in memory (about 0.6 MB each).
pub(super) const KEEP: usize = 150;

pub(super) const SORTS: [&str; 8] = [
    "title", "year", "added", "modified", "watched", "runtime", "size", "rating",
];

impl Ui {
    pub(super) fn arrange(&mut self) {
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
    pub(super) fn width(&self) -> f32 {
        let w = self.app.window();
        w.size().width as f32 / w.scale_factor()
    }
    pub(super) fn spine(&self, e: &Entry) -> f32 {
        let v = if self.app.get_spine_by() == 1 {
            (e.size as f64 / 1_073_741_824.0).sqrt() * 5.2
        } else {
            (e.duration / 60.0).sqrt() * 2.0
        };
        (v as f32).clamp(24.0, 128.0)
    }
    pub(super) fn card(&self, e: &Entry) -> Card {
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
    pub(super) fn fill(&mut self) {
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
    pub(super) fn need(&mut self, id: i64) {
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
    pub(super) fn got_poster(&mut self, id: i64, name: String, img: Image) {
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
    pub(super) fn enlarge(&mut self) {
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
    pub(super) fn touch(&mut self, id: i64) {
        if let (Some((r, i)), Some(e)) = (
            self.at.get(&id).copied(),
            self.entries.iter().find(|e| e.id == id),
        ) {
            let c = self.card(e);
            self.rows[r].set_row_data(i, c);
        }
    }
    pub(super) fn light_card(&mut self, id: i64) {
        let old = std::mem::replace(&mut self.lit, id);
        if old != id {
            self.touch(old);
            self.touch(id);
        }
        self.placard();
    }
    pub(super) fn hover(&mut self, id: i64) {
        self.over = id;
        self.select(id, false);
    }
    /// The pointer left a title. Waits a moment, so that nothing flickers on the way to the next one.
    pub(super) fn unhover(&mut self, id: i64) {
        if self.over == id {
            self.over = 0;
        }
        Timer::single_shot(Duration::from_millis(120), || {
            ui(Ui::settle);
        });
    }
    /// Lets go of a title the pointer has left. One with its menu open stays lit until that closes, and one lit by the keys stays lit.
    pub(super) fn settle(&mut self) {
        if self.app.get_page() != "shelf" || self.app.get_menu().row_count() > 0 {
            return;
        }
        self.light_card(if stays_lit(self.lit, self.over, self.keyed) {
            self.lit
        } else {
            0
        });
    }
    pub(super) fn select(&mut self, id: i64, scroll: bool) {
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
    pub(super) fn placard(&mut self) {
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
    pub(super) fn tint(&mut self, e: &Entry) {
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
    // ---- info page
    pub(super) fn open(&mut self, id: i64) {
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
}
