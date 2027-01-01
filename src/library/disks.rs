//! The drives behind the shelves: which one a folder is on, how full it is and when it was last seen.
use crate::library::db::{Db, Folder, now};
use anyhow::Result;
use rusqlite::params;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Disk {
    /** Stays the same when the drive gets another letter. */
    pub id: String,
    pub letter: String,
    pub label: String,
    pub root: String,
    pub total: i64,
    pub free: i64,
}

/// Debug builds can treat folders as drives, listed in the file that VITRINE_DISKS names. None when `path` isn't on one of them.
fn pretend(path: &str) -> Option<Disk> {
    #[cfg(test)]
    {
        let l = path.to_lowercase();
        if let Some(d) = tests::PRETEND
            .lock()
            .iter()
            .find(|d| l.starts_with(&d.root.to_lowercase()))
        {
            return Some(d.clone());
        }
    }
    if !cfg!(debug_assertions) {
        return None;
    }
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(std::env::var_os("VITRINE_DISKS")?).ok()?)
            .ok()?;
    let low = path.to_lowercase();
    v.as_array()?.iter().find_map(|d| {
        let s = |k: &str| d[k].as_str().unwrap_or("").to_string();
        let root = s("root");
        let on =
            low == root.to_lowercase() || low.starts_with(&format!("{}\\", root.to_lowercase()));
        on.then(|| Disk {
            id: format!("v{}", d["serial"]),
            letter: s("letter"),
            label: s("label"),
            total: d["total"].as_i64().unwrap_or(0),
            free: d["free"].as_i64().unwrap_or(0),
            root,
        })
    })
}
/// "C: Main" as "E: Main" where the drives are pretend ones.
#[cfg(debug_assertions)]
pub fn relabel(s: String) -> String {
    let v: serde_json::Value = std::env::var_os("VITRINE_DISKS")
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    v.as_array().into_iter().flatten().fold(s, |s, d| {
        let l = d["label"].as_str().unwrap_or("-");
        s.replace(
            &format!("C: {l}"),
            &format!("{} {l}", d["letter"].as_str().unwrap_or("")),
        )
    })
}
/// The pretend drive's serial and label, or an error while its folder is away.
pub fn pretend_volume(path: &str) -> Option<Result<(i64, String), ()>> {
    pretend(path).map(|d| {
        if Path::new(&d.root).is_dir() {
            Ok((d.id[1..].parse().unwrap_or(1), d.label))
        } else {
            Err(())
        }
    })
}

fn share(path: &str) -> Option<String> {
    let mut p = path.strip_prefix(r"\\")?.split('\\');
    Some(format!(r"\\{}\{}", p.next()?, p.next()?))
}
/// The top of the drive a path is on.
fn root(path: &str) -> Option<String> {
    pretend(path)
        .map(|d| d.root)
        .or_else(|| share(path))
        .or_else(|| path.get(..2).filter(|r| r.ends_with(':')).map(Into::into))
}
/// The drive a shelf folder is on, connected or not. A share is known by its name, so that nothing waits for a server that sleeps.
pub fn id(f: &Folder) -> String {
    if let Some(s) = share(&f.path) {
        s.to_lowercase()
    } else if f.volume != 0 {
        format!("v{}", f.volume)
    } else {
        of(&f.path).map_or_else(
            || root(&f.path).unwrap_or_default().to_lowercase(),
            |d| d.id,
        )
    }
}
/// "E:" for a drive with a letter, empty for a network share.
pub fn letter(path: &str) -> String {
    pretend(path).map_or_else(
        || {
            path.get(..2)
                .filter(|r| r.ends_with(':'))
                .unwrap_or("")
                .to_uppercase()
        },
        |d| d.letter,
    )
}

/// A path as people know it.
pub fn show(path: &Path) -> String {
    let s = path.to_string_lossy();
    pretend(&s).map_or_else(
        || s.to_string(),
        |d| format!("{}{}", d.letter, &s[d.root.len()..]),
    )
}

/// The connected drive that holds `path`.
pub fn of(path: &str) -> Option<Disk> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};
    if let Some(d) = pretend(path) {
        return Path::new(&d.root).is_dir().then_some(d);
    }
    let root = root(path)?;
    let (mut free, mut total) = (0u64, 0u64);
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(format!("{root}\\")),
            Some(&mut free),
            Some(&mut total),
            None,
        )
        .ok()?;
    }
    let (id, label) = match crate::library::scan::volume(path).filter(|_| share(path).is_none()) {
        Some((serial, label)) => (format!("v{serial}"), label),
        None => (root.to_lowercase(), root.clone()),
    };
    Some(Disk {
        id,
        letter: letter(path),
        label,
        root,
        total: total as i64,
        free: free as i64,
    })
}
/// Where a path is now, if its drive is connected, perhaps under another letter.
pub fn find(path: &Path, id: &str) -> Option<PathBuf> {
    let p = path.to_string_lossy();
    if of(&p).is_some_and(|d| d.id == id) {
        return Some(path.into());
    }
    if p.get(1..2) != Some(":") {
        return None;
    }
    (b'C'..=b'Z')
        .map(|l| format!("{}{}", l as char, &p[1..]))
        .find(|q| of(q).is_some_and(|d| d.id == id))
        .map(Into::into)
}

/// Notes how full every connected drive is.
pub fn refresh(db: &Db) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for f in db.folders(None)?.into_iter().filter(|f| f.online) {
        let Some(d) = of(&f.path).filter(|d| seen.insert(d.id.clone())) else {
            continue;
        };
        db.lock().execute("INSERT INTO drives(id,letter,label,total,free,seen) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET letter=?2,label=?3,total=?4,free=?5,seen=?6", params![d.id, d.letter, d.label, d.total, d.free, now()])?;
    }
    Ok(())
}

/// What people call the drive that a shelf folder is on.
pub fn called(db: &Db, folder: i64) -> String {
    db.folders(None)
        .ok()
        .and_then(|v| {
            let id = id(v.iter().find(|f| f.id == folder)?);
            all(db)
                .ok()?
                .into_iter()
                .find(|s| s.disk.id == id)
                .map(|s| s.name())
        })
        .unwrap_or_else(|| "a drive".into())
}

/// A title on one drive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Held {
    pub entry: i64,
    pub size: i64,
    pub count: i64,
}
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub disk: Disk,
    pub online: bool,
    pub seen: i64,
    pub titles: Vec<Held>,
}
impl Shown {
    pub fn nearly_full(&self) -> bool {
        const GB: i64 = 1 << 30;
        let d = &self.disk;
        self.online
            && d.total > 0
            && (d.free < d.total / 20 || (d.free < 50 * GB && d.free < d.total / 7))
    }
    /// "F Anime"
    pub fn name(&self) -> String {
        [self.disk.letter.trim_end_matches(':'), &self.disk.label]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ")
    }
}
/// Every drive a shelf uses, by letter, with what is on it.
pub fn all(db: &Db) -> Result<Vec<Shown>> {
    let folders = db.folders(None)?;
    let mut out: Vec<Shown> = vec![];
    for f in &folders {
        let id = id(f);
        if let Some(s) = out.iter_mut().find(|s| s.disk.id == id) {
            s.online |= f.online;
            continue;
        }
        let known = db.lock().query_row(
            "SELECT letter,label,total,free,seen FROM drives WHERE id=?1",
            [&id],
            |r| {
                Ok((
                    Disk {
                        id: id.clone(),
                        letter: r.get(0)?,
                        label: r.get(1)?,
                        total: r.get(2)?,
                        free: r.get(3)?,
                        root: String::default(),
                    },
                    r.get(4)?,
                ))
            },
        );
        let (mut disk, seen) = known.unwrap_or_else(|_| {
            (
                Disk {
                    id,
                    letter: letter(&f.path),
                    label: f.label.clone(),
                    ..Default::default()
                },
                0,
            )
        });
        if disk.label.is_empty() {
            disk.label = "Drive".into();
        }
        out.push(Shown {
            disk,
            online: f.online,
            seen,
            titles: vec![],
        });
    }
    let sums: Vec<(i64, Held)> = {
        let c = db.lock();
        let mut s = c.prepare("SELECT f.folder_id,f.entry_id,SUM(f.size),COUNT(*) FROM files f JOIN entries e ON e.id=f.entry_id WHERE f.missing=0 GROUP BY 1,2 ORDER BY e.sort_title,e.id")?;
        let v = s
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    Held {
                        entry: r.get(1)?,
                        size: r.get(2)?,
                        count: r.get(3)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        v
    };
    for (folder, h) in sums {
        let Some(id) = folders.iter().find(|f| f.id == folder).map(id) else {
            continue;
        };
        let Some(s) = out.iter_mut().find(|s| s.disk.id == id) else {
            continue;
        };
        match s.titles.iter_mut().find(|t| t.entry == h.entry) {
            Some(t) => {
                t.size += h.size;
                t.count += h.count;
            }
            None => s.titles.push(h),
        }
    }
    out.sort_by(|a, b| {
        (a.disk.letter.is_empty(), &a.disk.letter, &a.disk.label).cmp(&(
            b.disk.letter.is_empty(),
            &b.disk.letter,
            &b.disk.label,
        ))
    });
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub static PRETEND: parking_lot::Mutex<Vec<Disk>> = parking_lot::Mutex::new(vec![]);
    #[test]
    fn drives_are_known_by_volume_or_share() {
        let f = |p: &str, v| Folder {
            path: p.into(),
            volume: v,
            ..Default::default()
        };
        assert_eq!(
            (
                id(&f(r"E:\TV", 77)),
                id(&f(r"\\NAS\Media\TV", 0)),
                letter(r"e:\TV"),
                letter(r"\\NAS\Media")
            ),
            (
                "v77".into(),
                r"\\nas\media".into(),
                "E:".into(),
                String::default()
            )
        );
        let here = std::env::temp_dir();
        let d = of(&here.to_string_lossy()).unwrap();
        assert!(d.total > d.free && d.free > 0);
        assert_eq!(find(&here, &d.id), Some(here.clone()));
        assert_eq!(find(&here, "v1"), None);
    }
    #[test]
    fn nearly_full() {
        let s = |total: i64, free: i64| {
            Shown {
                disk: Disk {
                    total: total << 30,
                    free: free << 30,
                    ..Default::default()
                },
                online: true,
                ..Default::default()
            }
            .nearly_full()
        };
        assert!(
            s(4000, 38) && s(1000, 45) && s(16000, 700) && !s(128, 40) && !s(4000, 410) && !s(0, 0)
        );
    }
}
