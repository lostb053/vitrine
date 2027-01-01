//! Who may work at the same time. Up to four jobs run side by side, at most two of them on one drive, and a scan never waits for the rest.
use parking_lot::{Condvar, Mutex};
use std::collections::{HashMap, HashSet};

const ALL: usize = 4;
/// One stays free for a scan, so that a new folder shows up while a big one is still being read.
const OTHERS: usize = ALL - 1;
/// Also the most that ask services online, so that waiting for one never keeps files from being read.
const PER_DRIVE: usize = 2;

#[derive(Default)]
struct Busy {
    scans: usize,
    others: usize,
    waiting: usize,
    drives: Option<HashMap<String, usize>>,
}
impl Busy {
    fn on(&self, drive: &str) -> usize {
        self.drives
            .as_ref()
            .and_then(|d| d.get(drive))
            .copied()
            .unwrap_or(0)
    }
    fn free(&self, scan: bool, drive: &str) -> bool {
        self.scans + self.others < ALL
            && (scan || (self.others < OTHERS && self.waiting == 0))
            && self.on(drive) < PER_DRIVE
    }
}
static BUSY: Mutex<Busy> = Mutex::new(Busy {
    scans: 0,
    others: 0,
    waiting: 0,
    drives: None,
});
static FREED: Condvar = Condvar::new();

/// One of the four. It's free again when this is dropped.
pub struct Hand {
    scan: bool,
    drive: String,
}
impl Drop for Hand {
    fn drop(&mut self) {
        {
            let mut b = BUSY.lock();
            if self.scan {
                b.scans -= 1;
            } else {
                b.others -= 1;
            }
            if let Some(n) = b.drives.as_mut().and_then(|d| d.get_mut(&self.drive)) {
                *n -= 1;
            }
        }
        FREED.notify_all();
    }
}
fn take(scan: bool, path: &str) -> Hand {
    let drive = path.get(..2).unwrap_or("").to_uppercase();
    {
        let mut b = BUSY.lock();
        if scan {
            b.waiting += 1;
        }
        while !b.free(scan, &drive) {
            FREED.wait(&mut b);
        }
        if scan {
            b.waiting -= 1;
            b.scans += 1;
        } else {
            b.others += 1;
        }
        *b.drives
            .get_or_insert_default()
            .entry(drive.clone())
            .or_default() += 1;
    }
    FREED.notify_all();
    Hand { scan, drive }
}
/// Waits until this folder may be looked through.
pub fn scan(path: &str) -> Hand {
    take(true, path)
}
/// Waits for a free hand. `path`: what is read from a drive, or nothing for a question to a service.
pub fn other(path: &str) -> Hand {
    take(false, path)
}

static TITLES: Mutex<Option<HashSet<i64>>> = Mutex::new(None);
static DONE: Condvar = Condvar::new();
/// Keeps two jobs from changing the same title at once. Always asked for before a hand, never while holding one.
pub struct Title(i64);
pub fn title(id: i64) -> Title {
    let mut t = TITLES.lock();
    while !t.get_or_insert_default().insert(id) {
        DONE.wait(&mut t);
    }
    Title(id)
}
impl Drop for Title {
    fn drop(&mut self) {
        TITLES.lock().get_or_insert_default().remove(&self.0);
        DONE.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    #[test]
    fn four_at_most_and_two_on_a_drive() {
        let (now, most, on_q, most_q) = (
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
        );
        std::thread::scope(|s| {
            for i in 0..24 {
                let (now, most, on_q, most_q) = (&now, &most, &on_q, &most_q);
                s.spawn(move || {
                    let p = ["", "Q:\\a", "R:\\b"][i % 3];
                    let _h = if i % 4 == 0 { scan(p) } else { other(p) };
                    most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
                    if p.starts_with('Q') {
                        most_q.fetch_max(on_q.fetch_add(1, SeqCst) + 1, SeqCst);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    if p.starts_with('Q') {
                        on_q.fetch_sub(1, SeqCst);
                    }
                    now.fetch_sub(1, SeqCst);
                });
            }
        });
        assert!((2..=4).contains(&most.load(SeqCst)) && most_q.load(SeqCst) <= 2);
    }
    #[test]
    fn a_scan_does_not_wait_for_the_others() {
        let b = |scans, others, waiting| Busy {
            scans,
            others,
            waiting,
            drives: None,
        };
        assert!(
            b(0, 2, 0).free(false, "")
                && !b(0, 3, 0).free(false, "")
                && b(0, 3, 1).free(true, "")
                && !b(0, 1, 1).free(false, "")
                && !b(1, 3, 0).free(true, "")
        );
    }
    #[test]
    fn one_job_for_a_title() {
        let n = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    let _t = title(-7);
                    assert_eq!(n.fetch_add(1, SeqCst), 0);
                    std::thread::sleep(std::time::Duration::from_millis(3));
                    n.fetch_sub(1, SeqCst);
                });
            }
        });
    }
}
