//! Moves between two folders that stand in for drives. All files are throwaway ones.
use super::*;
use crate::disks::{tests::PRETEND, Disk};

/// The state of the running move is shared, so these take turns.
static TURN: Mutex<()> = Mutex::new(());
struct Lab { d: PathBuf, db: Db, a: String, b: String, entry: i64 }
const ONE: &str = r"Harbour (2020)\Season 01\Harbour - S01E01 - Mist.mkv";
const TWO: &str = r"Harbour (2020)\Season 01\Harbour - S01E02 - Tide.mkv";
const SUB: &str = r"Harbour (2020)\Season 01\Harbour - S01E01 - Mist.en.srt";
const ART: &str = r"Harbour (2020)\poster.jpg";
const OTHER: &str = r"Lantern (2021)\Season 01\Lantern - S01E01.mkv";

fn body(rel: &str) -> Vec<u8> { rel.bytes().cycle().take(if rel.ends_with("mkv") { CHUNK + 12_345 + rel.len() } else { 700 }).collect() }
fn old(p: &Path) { File::options().write(true).open(p).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000)).unwrap(); }
impl Lab {
    /// Drive A holds the shelf's folder "TV". Drive B has one for the shelf too, unless `bare`, when it only has another shelf's.
    fn new(name: &str, bare: bool) -> Self {
        let d = std::env::temp_dir().join(format!("vitrine-move-{name}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d);
        let n = i64::from(std::process::id()) * 100 + name.bytes().map(i64::from).sum::<i64>() * 2;
        let id = |x: i64| format!("v{}", n + x);
        for (x, l) in [(0, "A"), (1, "B")] {
            std::fs::create_dir_all(d.join(l).join("TV")).unwrap();
            PRETEND.lock().push(Disk { id: id(x), letter: format!("{l}:"), label: l.into(), root: d.join(l).to_string_lossy().into(), total: 1 << 40, free: 1 << 39 });
        }
        for r in [ONE, TWO, SUB, ART, OTHER] { let p = d.join(r"A\TV").join(r); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, body(r)).unwrap(); old(&p); }
        let db = Db::open(&d.join("v.db")).unwrap(); let t = db.add_tab("TV", "shows").unwrap(); let t2 = db.add_tab("Other", "shows").unwrap();
        db.add_folder(t, d.join(r"A\TV").to_str().unwrap(), 0, "").unwrap(); db.add_folder(if bare { t2 } else { t }, d.join(r"B\TV").to_str().unwrap(), 0, "").unwrap();
        scan::scan(&db, None, |_| {}).unwrap();
        let entry = db.entries(None).unwrap().into_iter().find(|e| e.title == "Harbour").unwrap().id;
        let f = db.files(entry).unwrap(); db.mark(&[f[0].id], true).unwrap(); db.lock().execute("UPDATE files SET position=77.5 WHERE id=?1", [f[1].id]).unwrap();
        Self { a: id(0), b: id(1), d, db, entry }
    }
    fn at(&self, l: &str, r: &str) -> PathBuf { self.d.join(l).join("TV").join(r) }
    fn plan(&self) -> Result<Plan> { plan(&self.db, self.entry, &self.a, &self.b) }
    fn files(&self) -> usize { walkdir::WalkDir::new(self.d.join("B")).into_iter().flatten().filter(|e| e.file_type().is_file()).count() }
    fn set(&self, id: &str, f: impl Fn(&mut Disk)) { PRETEND.lock().iter_mut().filter(|d| d.id == id).for_each(f); }
    fn open(&self) -> i64 { self.db.lock().query_row("SELECT COUNT(*) FROM moves", [], |r| r.get(0)).unwrap() }
    /// The title is where it started, in full, with nothing left at the other end.
    fn untouched(&self) {
        for r in [ONE, TWO, SUB, ART, OTHER] { assert_eq!(std::fs::read(self.at("A", r)).unwrap(), body(r), "{r}"); }
        assert_eq!((self.files(), self.at("B", "Harbour (2020)").exists(), self.open()), (0, false, 0)); self.rescanned("A");
    }
    fn moved(&self) {
        for r in [ONE, TWO, SUB, ART] { assert_eq!(std::fs::read(self.at("B", r)).unwrap(), body(r), "{r}"); assert_eq!(stat(&self.at("B", r)).unwrap().1, 1_600_000_000); }
        assert!(!self.at("A", "Harbour (2020)").exists() && self.at("A", OTHER).exists()); assert_eq!((self.files(), self.open()), (4, 0)); self.rescanned("B");
    }
    /// A rescan finds nothing new, and history is still there.
    fn rescanned(&self, on: &str) {
        assert_eq!(scan::scan(&self.db, None, |_| {}).unwrap(), scan::Report::default());
        let f = self.db.files(self.entry).unwrap(); assert_eq!((f.len(), f[0].watched, f[1].position), (2, true, 77.5));
        assert!(f.iter().all(|f| Path::new(&f.root).starts_with(self.d.join(on))));
    }
}
impl Drop for Lab { fn drop(&mut self) { PRETEND.lock().retain(|d| d.id != self.a && d.id != self.b); let _ = std::fs::remove_dir_all(&self.d); } }
fn done(l: &Lab) { ACTIVE.store(0, SeqCst); CANCEL.store(false, SeqCst); recover(&l.db).unwrap(); }

#[test] fn moves_everything_and_keeps_history() {
    let _t = TURN.lock(); CANCEL.store(false, SeqCst); let l = Lab::new("whole", false); let p = l.plan().unwrap();
    assert_eq!((p.items.len(), p.videos(), p.left, p.targets[0].new), (4, 2, 0, false));
    let ids: Vec<i64> = l.db.files(l.entry).unwrap().iter().map(|f| f.id).collect();
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(0)); l.moved();
    assert_eq!(l.db.files(l.entry).unwrap().iter().map(|f| f.id).collect::<Vec<_>>(), ids);
    let log = l.db.logs(9).unwrap(); assert_eq!((log.len(), log[0].summary.as_str()), (1, "Harbour from A: A to B: B"));
    // and back again, though the picture there isn't ours to replace
    std::fs::create_dir_all(l.at("A", "Harbour (2020)")).unwrap(); std::fs::write(l.at("A", ART), "mine").unwrap();
    let p = plan(&l.db, l.entry, &l.b, &l.a).unwrap(); assert_eq!((p.items.len(), p.left), (3, 1));
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(0)); assert_eq!(std::fs::read(l.at("A", ART)).unwrap(), b"mine"); assert!(l.at("B", ART).exists()); l.rescanned("A");
}
#[test] fn adds_a_folder_to_the_shelf() {
    let _t = TURN.lock(); CANCEL.store(false, SeqCst); let l = Lab::new("bare", true); let p = l.plan().unwrap();
    assert!(p.targets[0].new && p.targets[0].path.ends_with("TV (Vitrine)")); assert_eq!(run(&l.db, &p).unwrap(), End::Done(0));
    let to = l.d.join(r"B\TV (Vitrine)"); assert!(to.join(ONE).exists()); l.rescanned("B"); assert_eq!(l.db.folders(None).unwrap().len(), 3);
}
#[test] fn refuses_what_would_not_fit_or_would_replace() {
    let _t = TURN.lock(); CANCEL.store(false, SeqCst); let l = Lab::new("refuse", false); let p = l.plan().unwrap();
    l.set(&l.b, |d| d.free = SPARE + 1000); assert!(l.plan().unwrap_err().to_string().contains("enough room")); assert!(run(&l.db, &p).is_err()); l.untouched();
    l.set(&l.b, |d| d.free = 1 << 39); std::fs::create_dir_all(l.at("B", ONE).parent().unwrap()).unwrap(); std::fs::write(l.at("B", ONE), "someone else's").unwrap();
    assert!(l.plan().unwrap_err().to_string().contains("already")); assert!(run(&l.db, &p).is_err());
    // It turns up only after the check: the copy must not replace it, and clearing up must not remove it.
    std::fs::remove_file(l.at("B", ONE)).unwrap(); begin(&l.db, &p).unwrap(); copy(&p.items[1]).unwrap(); std::fs::write(l.at("B", ONE), "someone else's").unwrap();
    assert!(copy(&p.items[0]).is_err()); done(&l); assert_eq!(std::fs::read(l.at("B", ONE)).unwrap(), b"someone else's"); assert_eq!((l.files(), l.open()), (1, 0)); assert!(l.at("A", ONE).exists() && l.at("A", TWO).exists());
}
#[test] fn cancelled_half_way() {
    let _t = TURN.lock(); let l = Lab::new("cancel", false); let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap(); copy(&p.items[0]).unwrap(); CANCEL.store(true, SeqCst); assert!(copy(&p.items[1]).is_err()); assert!(part(&p.items[1].to).exists());
    { let _one = scan::COMPARING.lock(); settle(&l.db, id).unwrap(); } done(&l); l.untouched();
}
#[test] fn crashed_while_copying() {
    let _t = TURN.lock(); CANCEL.store(false, SeqCst); let l = Lab::new("crash", false); let p = l.plan().unwrap();
    begin(&l.db, &p).unwrap(); copy(&p.items[0]).unwrap(); std::fs::write(part(&p.items[1].to), "half").unwrap();
    // A scan in the meantime doesn't take the copy for a second file, and an unplugged target is waited for.
    l.rescanned("A"); ACTIVE.store(0, SeqCst); std::fs::rename(l.d.join("B"), l.d.join("away")).unwrap(); recover(&l.db).unwrap(); assert_eq!(l.open(), 1); assert!(l.plan().is_err());
    std::fs::rename(l.d.join("away"), l.d.join("B")).unwrap(); done(&l); l.untouched();
}
#[test] fn crashed_while_removing() {
    let _t = TURN.lock(); CANCEL.store(false, SeqCst); let l = Lab::new("remove", false); let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap(); copy_all(&p).unwrap(); { let _one = scan::COMPARING.lock(); commit(&l.db, id, &p).unwrap(); } remove(&p.items[0].from).unwrap();
    l.rescanned("B"); assert!(l.at("A", TWO).exists());
    // Without the target there is no proof of the copies, so what is left of the originals stays.
    ACTIVE.store(0, SeqCst); std::fs::rename(l.d.join("B"), l.d.join("away")).unwrap(); recover(&l.db).unwrap(); assert!(l.at("A", TWO).exists() && l.open() == 1);
    std::fs::rename(l.d.join("away"), l.d.join("B")).unwrap(); done(&l); l.moved(); assert_eq!(l.db.logs(9).unwrap().len(), 1);
}
#[test] fn an_original_without_its_copy_stays() {
    let _t = TURN.lock(); CANCEL.store(false, SeqCst); let l = Lab::new("lost", false); let p = l.plan().unwrap();
    let id = begin(&l.db, &p).unwrap(); copy_all(&p).unwrap(); { let _one = scan::COMPARING.lock(); commit(&l.db, id, &p).unwrap(); }
    std::fs::remove_file(l.at("B", TWO)).unwrap(); done(&l); assert!(l.at("A", TWO).exists() && !l.at("A", ONE).exists()); assert_eq!(l.open(), 0);
    scan::scan(&l.db, None, |_| {}).unwrap(); let f = l.db.files(l.entry).unwrap(); assert_eq!((f.len(), f[1].position), (2, 77.5));
}
#[test] fn unplugged_and_locked() {
    let _t = TURN.lock(); CANCEL.store(false, SeqCst); let l = Lab::new("plug", false); let p = l.plan().unwrap();
    // The library's word on the last step was lost in a power cut, but the originals had begun to go.
    begin(&l.db, &p).unwrap(); copy_all(&p).unwrap(); remove(&p.items[0].from).unwrap(); done(&l); l.moved();
    let l = Lab::new("lock", false); let p = l.plan().unwrap(); let held = OpenOptions::new().read(true).share_mode(1).open(l.at("A", TWO)).unwrap();
    assert_eq!(run(&l.db, &p).unwrap(), End::Done(1)); l.rescanned("B"); assert!(l.at("A", TWO).exists() && busy(&l.db, l.entry).unwrap());
    drop(held); done(&l); l.moved();
}
