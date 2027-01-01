//! What starts when something is played, and from where.
use super::*;

impl Ui {
    /// "Continue" from anywhere. The title's page already says when an episode is left out; elsewhere it's asked first.
    pub(super) fn go_on(&mut self) {
        let d = self.db();
        let (n, said) = self.ahead(&d, &d.files(self.entry).unwrap_or_default());
        match n.play {
            None if !said.is_empty() => self.say(&said),
            Some(f) if !said.is_empty() && !n.done && self.app.get_page() != "info" => {
                let l = player::label(&f);
                self.ask(
                    "confirm",
                    &format!("Skip to {l}?"),
                    &said,
                    "",
                    &format!("Play {l}"),
                    Pending::Play(f.id),
                );
            }
            f => self.play(f.map(|f| f.id), false),
        }
    }
    pub(super) fn play(&mut self, file: Option<i64>, from_start: bool) {
        self.play_at(
            file,
            if from_start {
                player::From::Start
            } else {
                player::From::Resume
            },
        );
    }
    pub(super) fn play_at(&mut self, file: Option<i64>, from: player::From) {
        let d = self.db();
        let Ok(Some(e)) = d.entry(self.entry) else {
            return;
        };
        // "Play from start" restarts at the first file rather than the resume point.
        let first = if from == player::From::Start && file.is_none() {
            player::queue(&d.files(e.id).unwrap_or_default(), None, false)
                .0
                .first()
                .map(|f| f.id)
        } else {
            file
        };
        self.start(vec![e], first, from);
    }
    /// Queues every title on the shelf, in the order it shows them, and goes on where that shelf was left.
    pub(super) fn play_shelf(&mut self) {
        let by: HashMap<i64, &Entry> = self.entries.iter().map(|e| (e.id, e)).collect();
        let v: Vec<Entry> = self
            .order
            .iter()
            .filter_map(|i| by.get(i))
            .filter(|e| e.online)
            .map(|e| (*e).clone())
            .collect();
        if v.is_empty() {
            self.say("Nothing to play. The drive may not be connected.");
            return;
        }
        // What a search found isn't a shelf, so nothing is remembered about it.
        let shelf =
            (self.tab > 0 && parse::key(&self.query).is_empty()).then(|| shelf_position::Shelf {
                tab: self.tab,
                titles: self.order.clone(),
            });
        self.launch(v, None, player::From::Resume, shelf);
    }
    pub(super) fn start(&mut self, titles: Vec<Entry>, first: Option<i64>, from: player::From) {
        self.launch(titles, first, from, None);
    }
}
