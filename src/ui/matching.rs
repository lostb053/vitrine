//! Finding the right title for a folder by hand.
use super::*;

/// Saves a match made by hand, learns the names of its files, and fetches the episodes those turn out to be.
pub(super) fn settle_match(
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

impl Ui {
    pub(super) fn search_match(&mut self) {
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
    pub(super) fn show_found(&mut self, img: HashMap<usize, Image>) {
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
                        if c.kind == "movie" { "movie" } else { "show" }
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
    pub(super) fn choose(&mut self, i: usize) {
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
                        "Match saved. New files like it will be recognised.".to_string()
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
}
