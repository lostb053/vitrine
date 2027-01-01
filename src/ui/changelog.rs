//! The pages that show what changed in each version, and the privacy policy.
use super::*;
use crate::online::changelog::{self, Kind, Line, Version};

/// Anything Slint can't lay out is shown as it was written.
fn styled(text: &str) -> slint::StyledText {
    slint::StyledText::from_markdown(text)
        .unwrap_or_else(|_| slint::StyledText::from_plain_text(text))
}
fn rows(l: &[Line]) -> ModelRc<Change> {
    model(
        l.iter()
            .map(|l| Change {
                kind: match l.kind {
                    Kind::Text => 0,
                    Kind::Heading => 1,
                    Kind::Point => 2,
                },
                text: styled(&l.text),
            })
            .collect(),
    )
}
fn release(v: &Version) -> Release {
    let mine = env!("CARGO_PKG_VERSION");
    Release {
        number: v.number.as_str().into(),
        day: v.at.map(day).unwrap_or_default().into(),
        here: v.number == mine,
        newer: update::newer(&v.number, mine),
        changes: rows(&v.lines),
    }
}

impl Ui {
    pub(super) fn open_privacy(&self) {
        self.app
            .global::<Changelog>()
            .set_privacy(rows(&changelog::privacy()));
        self.app.set_page("privacy".into());
    }
    /// The notes are asked for each time the page opens. What was there before stays until the answer comes.
    pub(super) fn open_changelog(&mut self) {
        self.app.set_page("changelog".into());
        let g = self.app.global::<Changelog>();
        if g.get_asking() {
            return;
        }
        g.set_asking(true);
        std::thread::spawn(|| {
            let r = changelog::online();
            later(move |u| u.show_changelog(r));
        });
    }
    fn show_changelog(&self, r: Result<Vec<Version>>) {
        let g = self.app.global::<Changelog>();
        g.set_asking(false);
        let (v, said) = match r {
            Ok(v) => (v, ""),
            Err(e) => {
                note(&format!("changelog: {e:#}"));
                (
                    changelog::built_in(),
                    "GitHub didn't answer. These notes came with your version.",
                )
            }
        };
        let rows: Vec<Release> = v.iter().map(release).collect();
        g.set_newest(
            rows.first()
                .filter(|r| r.newer)
                .map(|r| r.number.clone())
                .unwrap_or_default(),
        );
        g.set_note(said.into());
        g.set_releases(model(rows));
    }
}

pub(super) fn wire(app: &App) {
    let g = app.global::<Changelog>();
    g.on_follow(|l| {
        if l.starts_with("https://") {
            ui(|u| u.act(&format!("web {l}")));
        }
    });
    g.on_update(|| {
        ui(|u| u.act("app-update"));
    });
}
