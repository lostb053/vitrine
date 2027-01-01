//! The Activity page.
use super::*;

pub(super) fn wire_log(app: &App) {
    app.on_open_log(|| {
        ui(|u| {
            u.page("log");
            show_log(u);
        });
    });
    app.on_undo(|i| {
        ui(|u| {
            let d = u.db();
            u.say("Undoing…");
            std::thread::spawn(move || {
                let r = ops::undo(&d, i as i64);
                later(move |u| {
                    if let Some(s) = u.ok(r) {
                        u.say(&s);
                    }
                    show_log(u);
                    u.changed();
                });
            });
        });
    });
    app.on_open_errors(|| {
        ui(|u| {
            let p = u.cx.paths.errors();
            if p.exists() {
                explore(&p, false);
            } else {
                u.say("No errors recorded.");
            }
        });
    });
    app.on_dlg_accept(|| {
        ui(|u| u.accept());
    });
    app.on_dlg_cancel(|| {
        ui(|u| {
            u.pending = Pending::None;
            u.search_no += 1;
        });
    });
    app.on_dlg_search(|| {
        ui(|u| u.search_match());
    });
    app.on_dlg_choose(|i| {
        ui(|u| u.choose(i as usize));
    });
}

pub(super) fn show_log(u: &mut Ui) {
    u.app.set_lines(model(
        u.cx.db
            .logs(500)
            .unwrap_or_default()
            .into_iter()
            .map(|l| {
                let n = l.detail.lines().count();
                let first = l.detail.lines().next().unwrap_or("").to_string();
                LogLine {
                    id: l.id as i32,
                    time: crate::library::week::local(l.ts)
                        .strftime("%-d %b, %H:%M")
                        .to_string()
                        .into(),
                    // Older entries have it with a z.
                    kind: l.kind.replace("Recognized", "Recognised").into(),
                    summary: l.summary.into(),
                    detail: if n > 1 {
                        format!("{first}  and {} more", n - 1)
                    } else {
                        first
                    }
                    .into(),
                    size: size(l.size).into(),
                    can_undo: !l.undo.is_empty(),
                    undone: l.undone,
                }
            })
            .collect(),
    ));
}
