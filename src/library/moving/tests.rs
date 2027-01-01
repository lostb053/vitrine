//! Moves between two folders that stand in for drives. All files are throwaway ones.
use super::*;
use crate::library::disks::{Disk, tests::PRETEND};

/// The state of the running move is shared, so these take turns, and so does any other test that asks whether a title is being moved.
pub(crate) static TURN: Mutex<()> = Mutex::new(());
struct Lab {
    d: PathBuf,
    db: Db,
    a: String,
    b: String,
    entry: i64,
}
const ONE: &str = r"Harbour (2020)\Season 01\Harbour - S01E01 - Mist.mkv";
const TWO: &str = r"Harbour (2020)\Season 01\Harbour - S01E02 - Tide.mkv";
const SUB: &str = r"Harbour (2020)\Season 01\Harbour - S01E01 - Mist.en.srt";
const ART: &str = r"Harbour (2020)\poster.jpg";
const OTHER: &str = r"Lantern (2021)\Season 01\Lantern - S01E01.mkv";

fn body(rel: &str) -> Vec<u8> {
    rel.bytes()
        .cycle()
        .take(if rel.ends_with("mkv") {
            CHUNK + 12_345 + rel.len()
        } else {
            700
        })
        .collect()
}
fn old(p: &Path) {
    File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000))
        .unwrap();
}
impl Lab {
    /// Drive A holds the shelf's folder "TV". Drive B has one for the shelf too, unless `bare`, when it only has another shelf's.
    fn new(name: &str, bare: bool) -> Self {
        let d = std::env::temp_dir().join(format!("vitrine-move-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let n = i64::from(std::process::id()) * 100 + name.bytes().map(i64::from).sum::<i64>() * 2;
        let id = |x: i64| format!("v{}", n + x);
        for (x, l) in [(0, "A"), (1, "B")] {
            std::fs::create_dir_all(d.join(l).join("TV")).unwrap();
            PRETEND.lock().push(Disk {
                id: id(x),
                letter: format!("{l}:"),
                label: l.into(),
                root: d.join(l).to_string_lossy().into(),
                total: 1 << 40,
                free: 1 << 39,
            });
        }
        for r in [ONE, TWO, SUB, ART, OTHER] {
            let p = d.join(r"A\TV").join(r);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body(r)).unwrap();
            old(&p);
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        let t2 = db.add_tab("Other", "shows").unwrap();
        db.add_folder(t, d.join(r"A\TV").to_str().unwrap(), 0, "")
            .unwrap();
        db.add_folder(
            if bare { t2 } else { t },
            d.join(r"B\TV").to_str().unwrap(),
            0,
            "",
        )
        .unwrap();
        scan::scan(&db, None, |_| {}).unwrap();
        let entry = db
            .entries(None)
            .unwrap()
            .into_iter()
            .find(|e| e.title == "Harbour")
            .unwrap()
            .id;
        let f = db.files(entry).unwrap();
        db.mark(&[f[0].id], true).unwrap();
        db.lock()
            .execute("UPDATE files SET position=77.5 WHERE id=?1", [f[1].id])
            .unwrap();
        Self {
            a: id(0),
            b: id(1),
            d,
            db,
            entry,
        }
    }
    fn at(&self, l: &str, r: &str) -> PathBuf {
        self.d.join(l).join("TV").join(r)
    }
    fn plan(&self) -> Result<Plan> {
        plan(&self.db, self.entry, &self.a, &self.b)
    }
    fn files(&self) -> usize {
        walkdir::WalkDir::new(self.d.join("B"))
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .count()
    }
    fn set(&self, id: &str, f: impl Fn(&mut Disk)) {
        PRETEND.lock().iter_mut().filter(|d| d.id == id).for_each(f);
    }
    fn open(&self) -> i64 {
        self.db
            .lock()
            .query_row("SELECT COUNT(*) FROM moves", [], |r| r.get(0))
            .unwrap()
    }
    /// The title is where it started, in full, with nothing left at the other end.
    fn untouched(&self) {
        for r in [ONE, TWO, SUB, ART, OTHER] {
            assert_eq!(std::fs::read(self.at("A", r)).unwrap(), body(r), "{r}");
        }
        assert_eq!(
            (
                self.files(),
                self.at("B", "Harbour (2020)").exists(),
                self.open()
            ),
            (0, false, 0)
        );
        self.rescanned("A");
    }
    fn moved(&self) {
        for r in [ONE, TWO, SUB, ART] {
            assert_eq!(std::fs::read(self.at("B", r)).unwrap(), body(r), "{r}");
            assert_eq!(stat(&self.at("B", r)).unwrap().1, 1_600_000_000);
        }
        assert!(!self.at("A", "Harbour (2020)").exists() && self.at("A", OTHER).exists());
        assert_eq!((self.files(), self.open()), (4, 0));
        self.rescanned("B");
    }
    /// A rescan finds nothing new, and history is still there.
    fn rescanned(&self, on: &str) {
        assert_eq!(
            scan::scan(&self.db, None, |_| {}).unwrap(),
            scan::Report::default()
        );
        let f = self.db.files(self.entry).unwrap();
        assert_eq!((f.len(), f[0].watched, f[1].position), (2, true, 77.5));
        assert!(
            f.iter()
                .all(|f| Path::new(&f.root).starts_with(self.d.join(on)))
        );
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        PRETEND.lock().retain(|d| d.id != self.a && d.id != self.b);
        let _ = std::fs::remove_dir_all(&self.d);
    }
}
/// One title on its own, from start to end.
fn run(db: &Db, p: &Plan) -> Result<End> {
    match copy_in(db, p) {
        Ok((id, p)) => conclude(db, id, &p),
        Err(e) => ended(e),
    }
}
fn done(l: &Lab) {
    ACTIVE.store(0, SeqCst);
    CANCEL.store(false, SeqCst);
    recover(&l.db).unwrap();
}

#[test]
fn moves_everything_and_keeps_history() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("whole", false);
    let p = l.plan().unwrap();
    assert_eq!(
        (p.items.len(), p.videos(), p.left, p.targets[0].new),
        (4, 2, 0, false)
    );
    let ids: Vec<i64> = l.db.files(l.entry).unwrap().iter().map(|f| f.id).collect();
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(Left::default()));
    l.moved();
    assert_eq!(
        l.db.files(l.entry)
            .unwrap()
            .iter()
            .map(|f| f.id)
            .collect::<Vec<_>>(),
        ids
    );
    let log = l.db.logs(9).unwrap();
    assert_eq!(
        (log.len(), log[0].summary.as_str()),
        (1, "Harbour from A A to B B")
    );
    // and back again, though the picture there isn't ours to replace
    std::fs::create_dir_all(l.at("A", "Harbour (2020)")).unwrap();
    std::fs::write(l.at("A", ART), "mine").unwrap();
    let p = plan(&l.db, l.entry, &l.b, &l.a).unwrap();
    assert_eq!((p.items.len(), p.left), (3, 1));
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(Left::default()));
    assert_eq!(std::fs::read(l.at("A", ART)).unwrap(), b"mine");
    assert!(l.at("B", ART).exists());
    l.rescanned("A");
}
#[test]
fn adds_a_folder_to_the_shelf() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("bare", true);
    let p = l.plan().unwrap();
    assert!(p.targets[0].new && p.targets[0].path.ends_with("TV (Vitrine)"));
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(Left::default()));
    let to = l.d.join(r"B\TV (Vitrine)");
    assert!(to.join(ONE).exists());
    l.rescanned("B");
    assert_eq!(l.db.folders(None).unwrap().len(), 3);
}
#[test]
fn refuses_what_would_not_fit_or_would_replace() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("refuse", false);
    let p = l.plan().unwrap();
    l.set(&l.b, |d| d.free = spare("B:") + 1000);
    assert!(l.plan().unwrap_err().to_string().contains("enough room"));
    assert!(run(&l.db, &p).is_err());
    l.untouched();
    l.set(&l.b, |d| d.free = 1 << 39);
    std::fs::create_dir_all(l.at("B", ONE).parent().unwrap()).unwrap();
    std::fs::write(l.at("B", ONE), "someone else's").unwrap();
    assert!(l.plan().unwrap_err().to_string().contains("already"));
    assert!(run(&l.db, &p).is_err());
    // It turns up only after the check: the copy must not replace it, and clearing up must not remove it.
    std::fs::remove_file(l.at("B", ONE)).unwrap();
    begin(&l.db, &p).unwrap();
    copy(&p.items[1]).unwrap();
    std::fs::write(l.at("B", ONE), "someone else's").unwrap();
    assert!(copy(&p.items[0]).is_err());
    done(&l);
    assert_eq!(std::fs::read(l.at("B", ONE)).unwrap(), b"someone else's");
    assert_eq!((l.files(), l.open()), (1, 0));
    assert!(l.at("A", ONE).exists() && l.at("A", TWO).exists());
}
#[test]
fn cancelled_half_way() {
    let _t = TURN.lock();
    let l = Lab::new("cancel", false);
    let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap();
    copy(&p.items[0]).unwrap();
    CANCEL.store(true, SeqCst);
    assert!(copy(&p.items[1]).is_err());
    assert!(part(&p.items[1].to).exists());
    {
        let _one = scan::COMPARING.lock();
        settle(&l.db, id).unwrap();
    }
    done(&l);
    l.untouched();
}
#[test]
fn crashed_while_copying() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("crash", false);
    let p = l.plan().unwrap();
    begin(&l.db, &p).unwrap();
    copy(&p.items[0]).unwrap();
    std::fs::write(part(&p.items[1].to), "half").unwrap();
    // A scan in the meantime doesn't take the copy for a second file, and an unplugged target is waited for.
    l.rescanned("A");
    ACTIVE.store(0, SeqCst);
    std::fs::rename(l.d.join("B"), l.d.join("away")).unwrap();
    recover(&l.db).unwrap();
    assert_eq!(l.open(), 1);
    assert!(l.plan().is_err() && !busy(&l.db, l.entry).unwrap());
    std::fs::rename(l.d.join("away"), l.d.join("B")).unwrap();
    done(&l);
    l.untouched();
}
#[test]
fn crashed_while_removing() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("remove", false);
    let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap();
    copy_all(&p).unwrap();
    {
        let _one = scan::COMPARING.lock();
        commit(&l.db, id, &p).unwrap();
    }
    remove(&p.items[0].from).unwrap();
    l.rescanned("B");
    assert!(l.at("A", TWO).exists());
    // Without the target there is no proof of the copies, so what is left of the originals stays.
    ACTIVE.store(0, SeqCst);
    std::fs::rename(l.d.join("B"), l.d.join("away")).unwrap();
    recover(&l.db).unwrap();
    assert!(l.at("A", TWO).exists() && l.open() == 1);
    std::fs::rename(l.d.join("away"), l.d.join("B")).unwrap();
    done(&l);
    l.moved();
    assert_eq!(l.db.logs(9).unwrap().len(), 1);
}
#[test]
fn an_original_without_its_copy_stays() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("lost", false);
    let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap();
    copy_all(&p).unwrap();
    {
        let _one = scan::COMPARING.lock();
        commit(&l.db, id, &p).unwrap();
    }
    std::fs::remove_file(l.at("B", TWO)).unwrap();
    done(&l);
    assert!(l.at("A", TWO).exists() && !l.at("A", ONE).exists());
    assert_eq!(l.open(), 0);
    scan::scan(&l.db, None, |_| {}).unwrap();
    let f = l.db.files(l.entry).unwrap();
    assert_eq!((f.len(), f[1].position), (2, 77.5));
}
#[test]
fn unplugged_and_locked() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("plug", false);
    let p = l.plan().unwrap();
    // The library's word on the last step was lost in a power cut, but the originals had begun to go.
    begin(&l.db, &p).unwrap();
    copy_all(&p).unwrap();
    remove(&p.items[0].from).unwrap();
    done(&l);
    l.moved();
    let l = Lab::new("lock", false);
    let p = l.plan().unwrap();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(l.at("A", TWO))
        .unwrap();
    assert_eq!(
        run(&l.db, &p).unwrap(),
        End::Done(Left {
            count: 1,
            why: "another program has it open".into(),
            ..Default::default()
        })
    );
    l.rescanned("B");
    // The title is free, and its page can say what is left and why.
    assert!(l.at("A", TWO).exists() && !busy(&l.db, l.entry).unwrap());
    assert!(
        left(&l.db, l.entry)
            .unwrap()
            .starts_with("1 original is still on A A, because another program has it open.")
    );
    drop(held);
    done(&l);
    l.moved();
}
#[test]
fn deleting_the_last_original_by_hand_ends_it() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("byhand", false);
    let p = l.plan().unwrap();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(l.at("A", TWO))
        .unwrap();
    run(&l.db, &p).unwrap();
    recover(&l.db).unwrap();
    assert_eq!(l.open(), 1);
    drop(held);
    std::fs::remove_file(l.at("A", TWO)).unwrap();
    done(&l);
    assert!(left(&l.db, l.entry).is_none());
    l.moved();
    // Renamed on its new drive while an original was still held: the copy is found by what it is, not by its old name.
    let l = Lab::new("renamed", false);
    let p = l.plan().unwrap();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(l.at("A", TWO))
        .unwrap();
    run(&l.db, &p).unwrap();
    let new = l
        .at("B", TWO)
        .with_file_name("Harbour - S01E02 - High tide.mkv");
    std::fs::rename(l.at("B", TWO), &new).unwrap();
    scan::scan(&l.db, None, |_| {}).unwrap();
    drop(held);
    done(&l);
    assert!(new.exists() && !l.at("A", TWO).exists() && l.open() == 0);
}
#[test]
fn a_target_that_never_comes_back_frees_the_title() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("gone", false);
    let c = format!("{}9", l.b);
    std::fs::create_dir_all(l.d.join(r"C\TV")).unwrap();
    PRETEND.lock().push(Disk {
        id: c.clone(),
        letter: "C:".into(),
        label: "C".into(),
        root: l.d.join("C").to_string_lossy().into(),
        total: 1 << 40,
        free: 1 << 39,
    });
    let tab = l.db.entry(l.entry).unwrap().unwrap().tab_id;
    l.db.add_folder(tab, l.d.join(r"C\TV").to_str().unwrap(), 0, "")
        .unwrap();
    let p = l.plan().unwrap();
    begin(&l.db, &p).unwrap();
    copy(&p.items[0]).unwrap();
    std::fs::write(part(&p.items[1].to), "half").unwrap();
    std::fs::write(l.at("B", "note.txt"), "mine").unwrap();
    ACTIVE.store(0, SeqCst);
    assert!(busy(&l.db, l.entry).unwrap());
    std::fs::rename(l.d.join("B"), l.d.join("away")).unwrap();
    recover(&l.db).unwrap();
    assert!(!busy(&l.db, l.entry).unwrap());
    // One episode is renamed, another deleted, and the rest goes to a third drive.
    let f = l.db.files(l.entry).unwrap();
    ops::rename(&l.db, &f[0], "Harbour - S01E01 - Fog").unwrap();
    let new = l.db.file(f[0].id).unwrap().unwrap().path();
    assert!(new.ends_with("Harbour - S01E01 - Fog.mkv") && new.exists());
    let e = l.db.entry(l.entry).unwrap().unwrap();
    ops::delete(&l.db, &e, &[f[1].clone()], "Harbour", true, false).unwrap();
    assert!(!l.at("A", TWO).exists());
    let p = plan(&l.db, l.entry, &l.a, &c).unwrap();
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(Left::default()));
    assert!(!l.at("A", "Harbour (2020)").exists());
    // The old target is back: our copies go, nothing else does, and nothing is moved.
    std::fs::rename(l.d.join("away"), l.d.join("B")).unwrap();
    done(&l);
    assert_eq!((l.files(), l.open()), (1, 0));
    assert!(l.at("B", "note.txt").exists());
    let f = l.db.files(l.entry).unwrap();
    assert!(f.len() == 1 && f[0].path().starts_with(l.d.join("C")) && f[0].path().exists());
    PRETEND.lock().retain(|d| d.id != c);
}
#[test]
fn copies_stay_when_the_originals_are_gone() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("source", false);
    let p = l.plan().unwrap();
    begin(&l.db, &p).unwrap();
    copy(&p.items[0]).unwrap();
    std::fs::write(part(&p.items[1].to), "half").unwrap();
    ACTIVE.store(0, SeqCst);
    std::fs::rename(l.d.join("A"), l.d.join("away")).unwrap();
    recover(&l.db).unwrap();
    recover(&l.db).unwrap();
    assert_eq!((l.files(), l.open()), (1, 0));
    assert!(p.items[0].to.exists());
    std::fs::rename(l.d.join("away"), l.d.join("A")).unwrap();
}
#[test]
fn waits_while_the_title_is_watched() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("watch", false);
    let p = l.plan().unwrap();
    let here = watching(l.entry);
    let (db, q) = (l.db.clone(), p.clone());
    let h = std::thread::spawn(move || run(&db, &q).unwrap());
    let until = Instant::now() + Duration::from_secs(20);
    while !p.items.iter().all(|i| i.to.exists()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
    assert!(!h.is_finished());
    for f in l.db.files(l.entry).unwrap() {
        assert!(f.path().starts_with(l.d.join("A")) && f.path().exists());
    }
    drop(here);
    assert_eq!(h.join().unwrap(), End::Done(Left::default()));
    l.moved();
    // Cancelling works while it waits. Another title being watched is no reason to.
    let l = Lab::new("watch2", false);
    let p = l.plan().unwrap();
    let here = watching(l.entry);
    let db = l.db.clone();
    let q = p.clone();
    let h = std::thread::spawn(move || run(&db, &q).unwrap());
    while !p.items.iter().all(|i| i.to.exists()) {
        std::thread::sleep(Duration::from_millis(20));
    }
    cancel();
    assert_eq!(h.join().unwrap(), End::Cancelled);
    CANCEL.store(false, SeqCst);
    drop(here);
    l.untouched();
    let _other = watching(l.entry + 1000);
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(Left::default()));
    l.moved();
}
#[test]
fn a_folder_known_under_an_old_letter_is_not_added_twice() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("letter", false);
    let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap();
    copy_all(&p).unwrap();
    let path = l.d.join(r"B\TV").to_string_lossy().into_owned();
    l.db.lock()
        .execute(
            "UPDATE folders SET path=?2,volume=?3 WHERE path=?1",
            params![
                path,
                format!("Q{}", &path[1..]),
                l.b[1..].parse::<i64>().unwrap()
            ],
        )
        .unwrap();
    {
        let _one = scan::COMPARING.lock();
        commit(&l.db, id, &p).unwrap();
    }
    let v = l.db.folders(None).unwrap();
    assert_eq!(v.iter().filter(|f| f.path == path).count(), 1);
    assert_eq!(v.len(), 2);
    done(&l);
    l.moved();
}
#[test]
fn plans_of_other_versions_can_be_read() {
    let p: Plan = serde_json::from_str(r#"{"entry":4,"title":"Harbour","from":"v1","newer":true,"items":[{"from":"A","to":"B","size":3}]}"#).unwrap();
    assert!(p.entry == 4 && p.items[0].size == 3 && p.items[0].file.is_none());
}
/// Sonarr hears of the new folder only after everything else, and is never asked to move files.
#[test]
fn sonarr_is_told_if_asked() {
    use crate::online::arr::tests::stand_in;
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("tell", false);
    let (old, new) = (l.at("A", "Harbour (2020)"), l.at("B", "Harbour (2020)"));
    let (url, got) = stand_in(7, "Harbour", old.to_str().unwrap(), false);
    l.db.put("sonarr_url", &url).unwrap();
    l.db.put("sonarr_key", "k").unwrap();
    let mut p = l.plan().unwrap();
    let homes = ops::managed(&l.db, l.entry, &p.items[0].from).unwrap();
    let t = tellable(&l.db, &p, &homes).unwrap();
    assert_eq!(
        (t.item, t.name.as_str(), t.to.as_str()),
        (7, "Sonarr", new.to_str().unwrap())
    );
    // It isn't offered if two manage the title, if Sonarr sees another path, or if only a part of the title goes.
    assert!(
        tellable(&l.db, &p, &[homes[0].clone(), homes[0].clone()]).is_none()
            && tellable(&l.db, &p, &[]).is_none()
    );
    assert!(
        tellable(
            &l.db,
            &p,
            &[crate::online::arr::Home {
                path: "/tv/Harbour (2020)".into(),
                ..homes[0].clone()
            }]
        )
        .is_none()
    );
    let mut part = p.clone();
    part.items.remove(1);
    assert!(tellable(&l.db, &part, &homes).is_none());
    p.tell = Some(t);
    let held = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(l.at("A", TWO))
        .unwrap();
    let End::Done(d) = run(&l.db, &p).unwrap() else {
        panic!()
    };
    assert!(d.count == 1 && d.told.is_empty() && got.lock().is_ok_and(|g| g.is_empty()));
    drop(held);
    done(&l);
    l.moved();
    let g = got.lock().unwrap().clone();
    assert_eq!(g.len(), 2);
    assert!(
        g[0].starts_with("PUT /api/v3/series/7?moveFiles=false ") && g[1].contains("RescanSeries"),
        "{g:?}"
    );
    let sent: serde_json::Value = serde_json::from_str(g[0].split_once('|').unwrap().1).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"id": 7, "title": "Harbour", "path": new.to_str().unwrap(), "monitored": true, "tags": [4, 9], "seasons": [{"seasonNumber": 1, "monitored": false}]})
    );
    assert!(
        l.db.logs(9)
            .unwrap()
            .iter()
            .any(|x| x.kind == "Changed" && x.summary == "Folder of Harbour in Sonarr")
    );
}
#[test]
fn a_move_stays_done_if_sonarr_refuses() {
    use crate::online::arr::tests::stand_in;
    for (name, had, says) in [
        ("deaf", "Harbour (2020)", "did not accept"),
        ("else", "Harbour (2020)", "by now"),
    ] {
        let _t = TURN.lock();
        CANCEL.store(false, SeqCst);
        let l = Lab::new(name, false);
        let old = l.at("A", had);
        let (url, got) = stand_in(
            7,
            "Harbour",
            if name == "else" {
                r"X:\Elsewhere"
            } else {
                old.to_str().unwrap()
            },
            true,
        );
        l.db.put("sonarr_url", &url).unwrap();
        l.db.put("sonarr_key", "k").unwrap();
        let mut p = l.plan().unwrap();
        p.tell = Some(Tell {
            arr: "sonarr".into(),
            name: "Sonarr".into(),
            item: 7,
            from: old.to_string_lossy().into(),
            to: l.at("B", had).to_string_lossy().into(),
        });
        let End::Done(d) = run(&l.db, &p).unwrap() else {
            panic!()
        };
        assert!(
            d.told.contains(says) && d.told.contains("by hand"),
            "{}",
            d.told
        );
        assert_eq!(got.lock().unwrap().len(), usize::from(name == "deaf"));
        l.moved();
        assert!(
            l.db.logs(9)
                .unwrap()
                .iter()
                .any(|x| x.kind == "Not changed")
        );
    }
}
#[test]
fn a_move_that_never_began_leaves_the_title_free() {
    let _t = TURN.lock();
    let l = Lab::new("never", false);
    let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap();
    assert_eq!((l.open(), ACTIVE.load(SeqCst)), (1, id));
    let e = forget(&l.db.lock(), id, anyhow!("The disk is full"));
    assert_eq!(
        (e.to_string().as_str(), l.open(), ACTIVE.load(SeqCst)),
        ("The disk is full", 0, 0)
    );
    assert!(in_between(&l.db).unwrap().is_empty());
    l.plan().unwrap();
    l.untouched();
}
#[test]
fn a_read_only_original_goes_too() {
    let d = std::env::temp_dir().join(format!("vitrine-ro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("a.nfo");
    std::fs::write(&f, "x").unwrap();
    std::process::Command::new("attrib")
        .args(["+r", "+h"])
        .arg(&f)
        .status()
        .unwrap();
    assert!(std::fs::remove_file(d.join("none")).is_err());
    remove(&f).unwrap();
    assert!(!f.exists());
    let _ = std::fs::remove_dir_all(d);
}

// ---- several in line

type Ends = Arc<Mutex<Vec<(String, std::result::Result<End, String>)>>>;
use std::sync::Arc;
impl Lab {
    fn other(&self) -> i64 {
        self.db
            .entries(None)
            .unwrap()
            .into_iter()
            .find(|e| e.title == "Lantern")
            .unwrap()
            .id
    }
    /// Moves both, one after the other, and gives how each one ended. `step` is called with every end, before the line goes on.
    fn both(
        &self,
        one: Plan,
        two: Plan,
        step: impl Fn(&Plan, &Result<End>) + Send + 'static,
    ) -> Vec<(String, std::result::Result<End, String>)> {
        let ends: Ends = Arc::default();
        let e = ends.clone();
        QUEUE.lock().push_back(one); // so that both are in line from the start
        enqueue(self.db.clone(), two, move |p, r| {
            step(p, &r);
            e.lock()
                .push((p.title.clone(), r.map_err(|e| e.to_string())));
        });
        let until = Instant::now() + Duration::from_secs(20);
        while NOW.lock().is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(line().is_empty());
        let v = ends.lock().clone();
        v
    }
    fn on(&self, entry: i64, l: &str) -> bool {
        self.db
            .files(entry)
            .unwrap()
            .iter()
            .all(|f| Path::new(&f.root).starts_with(self.d.join(l)) && f.path().exists())
    }
}
impl Clone for End {
    fn clone(&self) -> Self {
        match self {
            Self::Done(l) => Self::Done(l.clone()),
            Self::Copied => Self::Copied,
            Self::Cancelled => Self::Cancelled,
        }
    }
}
fn ends(v: &[(&str, End)]) -> Vec<(String, std::result::Result<End, String>)> {
    v.iter()
        .map(|(t, e)| ((*t).to_string(), Ok(e.clone())))
        .collect()
}
fn ok() -> End {
    End::Done(Left::default())
}

#[test]
fn originals_stay_until_the_last_one_is_copied() {
    let _t = TURN.lock();
    let l = Lab::new("line", false);
    let (one, two) = (
        l.plan().unwrap(),
        plan(&l.db, l.other(), &l.a, &l.b).unwrap(),
    );
    let (db, entry, a, b) = (l.db.clone(), l.entry, l.at("A", ONE), l.at("B", ONE));
    let v = l.both(one, two, move |p, r| {
        if matches!(r, Ok(End::Copied)) {
            assert!(p.entry == entry && a.exists() && b.exists());
            assert!(
                db.files(entry)
                    .unwrap()
                    .iter()
                    .all(|f| f.path().exists() && low(&f.path()).contains(r"\a\tv\"))
            );
            assert!(busy(&db, entry).unwrap());
            // Neither a scan nor what a scan starts with takes the copies for anything else.
            recover(&db).unwrap();
            assert_eq!(
                scan::scan(&db, None, |_| {}).unwrap(),
                scan::Report::default()
            );
            assert!(b.exists());
            assert!(
                line().iter().any(|m| m.copied && m.entry == entry)
                    && line().iter().any(|m| m.behind)
            );
        }
    });
    assert_eq!(
        v,
        ends(&[
            ("Harbour", End::Copied),
            ("Harbour", ok()),
            ("Lantern", ok())
        ])
    );
    assert!(
        !l.at("A", OTHER).exists()
            && !l.at("A", ONE).exists()
            && l.on(l.entry, "B")
            && l.on(l.other(), "B")
    );
    assert_eq!(l.open(), 0);
    l.rescanned("B");
}
#[test]
fn one_in_line_can_be_taken_back() {
    let _t = TURN.lock();
    let l = Lab::new("back", false);
    let (one, two) = (
        l.plan().unwrap(),
        plan(&l.db, l.other(), &l.a, &l.b).unwrap(),
    );
    let (db, entry) = (l.db.clone(), l.entry);
    let v = l.both(one, two, move |_, r| {
        if matches!(r, Ok(End::Copied)) {
            assert_eq!(take_out(&db, entry).unwrap(), Some(Out::Copied(true)));
            assert_eq!(take_out(&db, entry).unwrap(), None);
        }
    });
    assert_eq!(v, ends(&[("Harbour", End::Copied), ("Lantern", ok())]));
    for r in [ONE, TWO, SUB, ART] {
        assert!(l.at("A", r).exists() && !l.at("B", r).exists());
    }
    assert!(l.on(l.entry, "A") && l.on(l.other(), "B"));
    assert_eq!(l.open(), 0);
    l.rescanned("A");
    // One that hasn't begun is only dropped from the line.
    let l = Lab::new("back2", false);
    let (one, two) = (
        l.plan().unwrap(),
        plan(&l.db, l.other(), &l.a, &l.b).unwrap(),
    );
    let (db, other) = (l.db.clone(), l.other());
    let v = l.both(one, two, move |_, r| {
        if matches!(r, Ok(End::Copied)) {
            assert_eq!(take_out(&db, other).unwrap(), Some(Out::Behind));
        }
    });
    assert_eq!(v, ends(&[("Harbour", End::Copied), ("Harbour", ok())]));
    assert!(l.on(l.other(), "A"));
    l.moved();
}
#[test]
fn a_copied_one_is_finished_the_next_time() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let start = |n| {
        let l = Lab::new(n, false);
        let (id, _) = copy_in(&l.db, &l.plan().unwrap()).unwrap();
        ACTIVE.store(0, SeqCst);
        assert!(id > 0 && busy(&l.db, l.entry).unwrap() && l.at("A", ONE).exists());
        l
    };
    let l = start("next");
    done(&l);
    l.moved();
    assert_eq!(l.db.logs(9).unwrap().len(), 1);
    // The drive with the originals is away: the library changes over now, and they go when it's back.
    let l = start("next2");
    std::fs::rename(l.d.join("A"), l.d.join("away")).unwrap();
    recover(&l.db).unwrap();
    assert!(l.on(l.entry, "B") && l.open() == 1 && !busy(&l.db, l.entry).unwrap());
    std::fs::rename(l.d.join("away"), l.d.join("A")).unwrap();
    done(&l);
    l.moved();
    // The drive with the copies is away: it's given up, and they go when it's back.
    let l = start("next3");
    std::fs::rename(l.d.join("B"), l.d.join("away")).unwrap();
    recover(&l.db).unwrap();
    assert!(l.on(l.entry, "A") && !busy(&l.db, l.entry).unwrap());
    std::fs::rename(l.d.join("away"), l.d.join("B")).unwrap();
    done(&l);
    l.untouched();
    // Vitrine 1.1.0 doesn't know this state and reads it as one to clear.
    let l = start("next4");
    l.db.lock()
        .execute("UPDATE moves SET state='clearing' WHERE state='copied'", [])
        .unwrap();
    done(&l);
    l.untouched();
}
#[test]
fn a_copy_that_is_out_of_date_is_never_used() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    for later in [false, true] {
        let l = Lab::new(if later { "newer2" } else { "newer" }, false);
        let (id, p) = copy_in(&l.db, &l.plan().unwrap()).unwrap();
        std::fs::write(l.at("A", TWO), "a better one").unwrap();
        if later {
            ACTIVE.store(0, SeqCst);
            done(&l);
            assert!(l.db.logs(9).unwrap().iter().any(|x| x.kind == "Not moved"));
        } else {
            assert!(
                conclude(&l.db, id, &p)
                    .unwrap_err()
                    .to_string()
                    .contains("changed after it was copied")
            );
        }
        assert_eq!((l.files(), l.open()), (0, 0));
        assert!(l.on(l.entry, "A") && l.at("A", ONE).exists());
        assert_eq!(std::fs::read(l.at("A", TWO)).unwrap(), b"a better one");
    }
    // Deleted by hand in the meantime: the copy is the last one there is, so it stays.
    let l = Lab::new("newer3", false);
    let (id, p) = copy_in(&l.db, &l.plan().unwrap()).unwrap();
    std::fs::remove_file(l.at("A", TWO)).unwrap();
    assert!(conclude(&l.db, id, &p).is_err());
    assert!(l.at("B", TWO).exists() && !l.at("B", ONE).exists() && l.at("A", ONE).exists());
    assert_eq!(l.open(), 0);
}
#[test]
fn two_can_swap_drives_without_room_for_both() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("swap", false);
    let other = l.other();
    assert_eq!(
        run(&l.db, &plan(&l.db, other, &l.a, &l.b).unwrap()).unwrap(),
        ok()
    );
    assert!(l.on(other, "B"));
    let full = spare("A:") + 1000;
    l.set(&l.a, |d| d.free = full);
    assert!(
        plan(&l.db, other, &l.b, &l.a)
            .unwrap_err()
            .to_string()
            .contains("enough room")
    );
    // With the first one in line there will be room, so the second one may join.
    let one = l.plan().unwrap();
    let size = one.bytes();
    QUEUE.lock().push_back(one.clone());
    let two = plan(&l.db, other, &l.b, &l.a).unwrap();
    QUEUE.lock().clear();
    let (a, first) = (l.a.clone(), l.entry);
    let v = l.both(one, two, move |p, r| {
        if p.entry == first && matches!(r, Ok(End::Done(_))) {
            PRETEND
                .lock()
                .iter_mut()
                .filter(|d| d.id == a)
                .for_each(|d| d.free += size);
        }
    });
    assert_eq!(
        v,
        ends(&[
            ("Harbour", End::Copied),
            ("Harbour", ok()),
            ("Lantern", ok())
        ])
    );
    assert!(l.on(l.entry, "B") && l.on(other, "A"));
    assert_eq!(l.open(), 0);
}
#[test]
fn a_copy_held_open_goes_later() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("held", false);
    let (id, _) = copy_in(&l.db, &l.plan().unwrap()).unwrap();
    ACTIVE.store(0, SeqCst);
    let held = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(l.at("B", TWO))
        .unwrap();
    give_up(&l.db, id).unwrap();
    assert!(l.at("B", TWO).exists() && !l.at("B", ONE).exists());
    // The title is free, and a scan doesn't take the copy for one more file of it.
    assert!(l.open() == 1 && !busy(&l.db, l.entry).unwrap());
    let n = l.db.files(l.entry).unwrap().len();
    scan::scan(&l.db, None, |_| {}).unwrap();
    assert_eq!(l.db.files(l.entry).unwrap().len(), n);
    assert!(l.on(l.entry, "A"));
    drop(held);
    done(&l);
    l.untouched();
}
#[test]
fn saved_scenes_go_along() {
    let _t = TURN.lock();
    CANCEL.store(false, SeqCst);
    let l = Lab::new("scene", false);
    let put = |r: &str| {
        let p = l.at("A", r);
        std::fs::write(&p, "a scene").unwrap();
        p
    };
    // In a folder of its own, everything goes. A scan never takes a scene for an episode.
    let s = r"Harbour (2020)\Season 01\Harbour - S1 E2 - 1.02-scene.mkv";
    put(s);
    assert_eq!(
        scan::scan(&l.db, None, |_| {}).unwrap(),
        scan::Report::default()
    );
    assert_eq!(run(&l.db, &l.plan().unwrap()).unwrap(), ok());
    assert!(l.at("B", s).exists() && !l.at("A", "Harbour (2020)").exists());
    l.rescanned("B");
    // Lying loose among others, only its own do.
    for r in ["Quay - S01E01.mkv", "Reef - S01E01.mkv"] {
        let p = l.at("A", r);
        std::fs::write(&p, body(r)).unwrap();
    }
    scan::scan(&l.db, None, |_| {}).unwrap();
    let quay =
        l.db.entries(None)
            .unwrap()
            .into_iter()
            .find(|e| e.title == "Quay")
            .unwrap()
            .id;
    let (mine, second, theirs) = (
        "Quay - S1 E1 - 1.02-scene.mkv",
        "Quay - S1 E1 - 1.02 (2)-scene.mkv",
        "Reef - S1 E1 - 1.02-scene.mkv",
    );
    for r in [mine, second, theirs] {
        put(r);
    }
    assert_eq!(
        run(&l.db, &plan(&l.db, quay, &l.a, &l.b).unwrap()).unwrap(),
        ok()
    );
    assert!(
        l.at("B", mine).exists()
            && l.at("B", second).exists()
            && !l.at("A", mine).exists()
            && l.at("A", theirs).exists()
            && !l.at("B", theirs).exists()
    );
}
