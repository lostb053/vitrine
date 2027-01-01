//! Things that change files: delete, rename, and undoing them. Every one is written to the activity log.
use crate::library::db::{Db, Entry, MediaFile};
use crate::online::arr;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const SIDE: &[&str] = &[
    "srt", "ass", "ssa", "sub", "idx", "vtt", "sup", "nfo", "jpg", "png", "txt",
];

/// Subtitles, thumbnails and notes that share the video's name.
pub fn sidecars(video: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (
        video.parent(),
        video
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase()),
    ) else {
        return vec![];
    };
    let all: Vec<(PathBuf, String, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .map(|p| {
            let low = |s: Option<&std::ffi::OsStr>| {
                s.unwrap_or_default().to_string_lossy().to_lowercase()
            };
            let (n, x) = (low(p.file_name()), low(p.extension()));
            (p, n, x)
        })
        .collect();
    // "name.eng.srt" belongs to "name.mkv", "name 2.srt" does not
    let fits = |n: &str, stem: &str| {
        n.strip_prefix(stem)
            .is_some_and(|r| r.starts_with('.') || r.starts_with("-thumb."))
    };
    // "Dune.Part.Two.srt" fits "Dune.mkv" as well, but it belongs to "Dune.Part.Two.mkv".
    let closer: Vec<&str> = all
        .iter()
        .filter(|(_, _, x)| crate::library::scan::VIDEO.contains(&x.as_str()))
        .filter_map(|(_, n, _)| n.rsplit_once('.').map(|s| s.0))
        .filter(|s| s.len() > stem.len() && s.starts_with(stem.as_str()))
        .collect();
    all.iter()
        .filter(|(_, n, x)| {
            SIDE.contains(&x.as_str()) && fits(n, &stem) && !closer.iter().any(|s| fits(n, s))
        })
        .map(|x| x.0.clone())
        .collect()
}

/// Whether Windows will keep a file of this size in the Recycle Bin instead of deleting it for good.
pub fn recyclable(path: &Path, size: i64) -> bool {
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeNameForVolumeMountPointW,
    };
    use windows::Win32::System::Registry::*;
    use windows::core::{HSTRING, w};
    let s = path.to_string_lossy();
    let Some(root) = s
        .get(..2)
        .filter(|r| r.ends_with(':'))
        .map(|r| HSTRING::from(format!("{r}\\")))
    else {
        return false;
    };
    unsafe {
        if GetDriveTypeW(&root) != 3 {
            return false;
        } // only fixed drives have a bin
        let mut buf = [0u16; 64];
        if GetVolumeNameForVolumeMountPointW(&root, &mut buf).is_err() {
            return false;
        }
        let name = String::from_utf16_lossy(&buf);
        let guid = name.split(['{', '}']).nth(1).unwrap_or("").to_string();
        let key = HSTRING::from(format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\BitBucket\\Volume\\{{{guid}}}"
        ));
        let read = |v| {
            let (mut d, mut n) = (0u32, 4u32);
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                v,
                RRF_RT_REG_DWORD,
                None,
                Some(&mut d as *mut _ as _),
                Some(&mut n),
            )
            .is_ok()
            .then_some(d)
        };
        if read(w!("NukeOnDelete")) == Some(1) {
            return false;
        }
        let max = match read(w!("MaxCapacity")) {
            Some(mb) => mb as i64 * 1_048_576,
            None => {
                let mut total = 0u64;
                let _ = GetDiskFreeSpaceExW(&root, None, Some(&mut total), None);
                (total / 20) as i64
            }
        };
        size < max
    }
}

pub struct Outcome {
    pub done: usize,
    pub size: i64,
    pub failed: Vec<String>,
}

fn discard(p: &Path, permanent: bool) -> Result<()> {
    if permanent {
        std::fs::remove_file(p)?;
    } else {
        trash::delete(p)?;
    }
    Ok(())
}
/// Removes `d` and its parents while they are empty, stopping at `root`.
pub fn clear_empty(mut d: PathBuf, root: &Path) {
    while d.starts_with(root) && d != root {
        if std::fs::remove_dir(&d).is_err() || !d.pop() {
            break;
        }
    }
}

/// The scenes saved from these videos, with their sizes. Not the ones that another copy of the same episode still stands for.
pub fn scenes(db: &Db, e: &Entry, files: &[MediaFile]) -> Vec<(PathBuf, i64)> {
    use crate::player::label;
    let stay: Vec<_> = db
        .files(e.id)
        .unwrap_or_default()
        .into_iter()
        .filter(|x| !files.iter().any(|f| f.id == x.id))
        .map(|x| (x.path().parent().map(Path::to_path_buf), label(&x)))
        .collect();
    let all: std::collections::BTreeSet<_> = files
        .iter()
        .filter(|f| !stay.contains(&(f.path().parent().map(Path::to_path_buf), label(f))))
        .flat_map(|f| crate::player::scenes::beside(&f.path(), &e.title, &label(f)))
        .collect();
    all.into_iter()
        .filter_map(|p| {
            let n = std::fs::metadata(&p).ok()?.len() as i64;
            Some((p, n))
        })
        .collect()
}
/// Deletes the scenes of videos that are gone. Gives their paths, and where the Recycle Bin has them.
fn delete_scenes(
    all: Vec<(PathBuf, i64)>,
    permanent: bool,
    out: &mut Outcome,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut gone, mut bin) = (vec![], vec![]);
    for (p, size) in all {
        let at = real_folder(&p).join(p.file_name().unwrap_or_default());
        let r = discard(&p, permanent);
        if p.exists() {
            out.failed.push(format!(
                "{}: {}",
                p.display(),
                r.err()
                    .map_or_else(|| "it is still there".into(), |x| x.to_string())
            ));
            continue;
        }
        out.size += size;
        gone.push(p);
        bin.push(at);
    }
    (gone, bin)
}

/// Recycles (or, only when the person agreed to it, permanently deletes) the given library files.
pub fn delete(
    db: &Db,
    e: &Entry,
    files: &[MediaFile],
    what: &str,
    permanent: bool,
    tidy: bool,
) -> Result<Outcome> {
    if files.is_empty() {
        bail!("There are no files to delete.");
    }
    still(db, e.id)?;
    crate::library::lines::let_go();
    let mut out = Outcome {
        done: 0,
        size: 0,
        failed: vec![],
    };
    let (mut gone, mut bin, mut ids, mut dirs) =
        (vec![], Vec::<PathBuf>::new(), vec![], HashSet::new());
    for f in files {
        let p = f.path();
        if !f.online || !p.is_file() {
            out.failed.push(format!("{} was not found", p.display()));
            continue;
        }
        let side = sidecars(&p);
        let folder = real_folder(&p);
        let in_bin = |f: &Path| folder.join(f.file_name().unwrap_or_default());
        let r = discard(&p, permanent);
        // Trust the disk, not the return value.
        if let Err(x) = r {
            if p.exists() {
                out.failed.push(format!("{}: {x}", p.display()));
                continue;
            }
        }
        if p.exists() {
            out.failed.push(format!("{} is still there", p.display()));
            continue;
        }
        gone.push(p.clone());
        bin.push(in_bin(&p));
        ids.push(f.id);
        out.done += 1;
        out.size += f.size;
        for s in side {
            if discard(&s, permanent).is_ok() {
                bin.push(in_bin(&s));
                gone.push(s);
            }
        }
        dirs.insert((
            p.parent().map(Path::to_path_buf).unwrap_or_default(),
            PathBuf::from(&f.root),
        ));
    }
    {
        let c = db.lock();
        for i in &ids {
            c.execute("UPDATE files SET missing=1 WHERE id=?1", [i])?;
        }
    }
    let went: Vec<_> = files
        .iter()
        .filter(|f| ids.contains(&f.id))
        .cloned()
        .collect();
    let (a, b) = delete_scenes(scenes(db, e, &went), permanent, &mut out);
    gone.extend(a);
    bin.extend(b);
    // Remove folders this emptied, never the shelf folder itself.
    for (d, root) in dirs {
        clear_empty(d, &root);
    }
    if out.done > 0 {
        let undo = if permanent {
            String::default()
        } else {
            json!({"op": "restore", "paths": bin}).to_string()
        };
        let list = gone
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        db.log(
            "Deleted",
            &format!(
                "{what}{}",
                if permanent {
                    " (permanently)"
                } else {
                    " (to Recycle Bin)"
                }
            ),
            &list,
            out.size,
            &undo,
        )?;
    }
    if tidy && out.failed.is_empty() {
        match arr::each(db, e, &gone[0], |a, i| a.forget(i)) {
            Ok(n) if !n.is_empty() => {
                db.log(
                    "Removed",
                    &format!("{} from {}", e.title, n.join(" and ")),
                    "The files themselves were handled by Vitrine.",
                    0,
                    "",
                )?;
            }
            Ok(_) => out
                .failed
                .push("Sonarr/Radarr doesn't list this title, so nothing was removed there".into()),
            Err(x) => out.failed.push(format!("Sonarr/Radarr: {x:#}")),
        }
    }
    Ok(out)
}

/// Which Sonarrs and Radarrs manage this title.
pub fn managed(db: &Db, entry: i64, file: &Path) -> Result<Vec<arr::Home>> {
    match db.entry(entry)? {
        Some(e) => arr::homes(db, &e, file, |_, _| Ok(())),
        None => Ok(vec![]),
    }
}
fn still(db: &Db, entry: i64) -> Result<()> {
    if crate::library::moving::busy(db, entry)? {
        bail!("That title is being moved to another drive. Wait for it or cancel the move first.");
    }
    if crate::player::scenes::of(entry) {
        bail!("A scene of this title is being saved. Try again when that's done.");
    }
    Ok(())
}

/// The folder as the Recycle Bin records it, which differs when the path goes through a link or a short name (`RUNNER~1`).
fn real_folder(file: &Path) -> PathBuf {
    let folder = file.parent().unwrap_or(file);
    let Ok(real) = folder.canonicalize() else {
        return folder.to_path_buf();
    };
    let s = real.to_string_lossy();
    if let Some(share) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{share}"))
    } else {
        PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
    }
}

pub fn valid_name(n: &str) -> Result<()> {
    let base = n.split('.').next().unwrap_or("").to_uppercase();
    if n.trim().is_empty() {
        bail!("The name can't be empty.");
    }
    if n.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
        || n.chars().any(|c| c.is_control())
    {
        bail!("A file name can't contain any of  < > : \" / \\ | ? *");
    }
    if n.ends_with(['.', ' ']) {
        bail!("A file name can't end with a dot or a space.");
    }
    if ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) {
        bail!("Windows reserves that name.");
    }
    Ok(())
}

/// Renames the video and the files that share its name. `name` has no extension.
pub fn rename(db: &Db, f: &MediaFile, name: &str) -> Result<()> {
    valid_name(name)?;
    still(db, f.entry_id)?;
    crate::library::lines::let_go();
    let from = f.path();
    if !from.is_file() {
        bail!("The file isn't there right now.");
    }
    let ext = from
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let to = from.with_file_name(format!("{name}.{ext}"));
    if to == from {
        return Ok(());
    }
    let old = from
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let mut moves = vec![(from.clone(), to.clone())];
    for s in sidecars(&from) {
        let n = s
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if let Some(rest) = n.get(old.len()..) {
            let t = s.with_file_name(format!("{name}{rest}"));
            moves.push((s, t));
        }
    }
    do_moves(&moves)?;
    let rel = to.strip_prefix(&f.root)?.to_string_lossy().to_string();
    db.lock().execute(
        "UPDATE files SET rel=?2 WHERE id=?1",
        rusqlite::params![f.id, rel],
    )?;
    db.log(
        "Renamed",
        &format!("{old} to {name}"),
        &from
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        0,
        &json!({"op": "rename", "id": f.id, "moves": moves}).to_string(),
    )?;
    // Sonarr and Radarr may take a while to answer, and nothing here depends on it.
    let (d, entry) = (db.clone(), f.entry_id);
    std::thread::spawn(move || {
        if let Err(e) = managed_rescan(&d, entry, &to) {
            crate::note(&format!("rescan after rename: {e:#}"));
        }
    });
    Ok(())
}
fn managed_rescan(db: &Db, entry: i64, file: &Path) -> Result<()> {
    if let Some(e) = db.entry(entry)? {
        arr::each(db, &e, file, |a, i| a.rescan(i))?;
    }
    Ok(())
}
fn do_moves(m: &[(PathBuf, PathBuf)]) -> Result<()> {
    for (a, b) in m {
        // Changing only letter case is the same file on Windows.
        if b.exists() && a.to_string_lossy().to_lowercase() != b.to_string_lossy().to_lowercase() {
            bail!(
                "\"{}\" already exists.",
                b.file_name().unwrap_or_default().to_string_lossy()
            );
        }
    }
    for (i, (a, b)) in m.iter().enumerate() {
        if let Err(e) = std::fs::rename(a, b) {
            for (x, y) in m[..i].iter().rev() {
                let _ = std::fs::rename(y, x);
            }
            return Err(e).context("Windows refused the rename (is the file open?)");
        }
    }
    Ok(())
}

fn undo_restore(v: &serde_json::Value) -> Result<String> {
    let want: Vec<PathBuf> = serde_json::from_value(v["paths"].clone())?;
    // Newest copy wins if the same path was deleted more than once.
    let mut bin = trash::os_limited::list()?;
    bin.sort_by_key(|i| -i.time_deleted);
    let mut seen = HashSet::new();
    let low = |p: &Path| p.to_string_lossy().to_lowercase();
    let set: HashSet<String> = want.iter().map(|p| low(p)).collect();
    let items: Vec<_> = bin
        .into_iter()
        .filter(|i| {
            let p = low(&i.original_path());
            set.contains(&p) && seen.insert(p) && !i.original_path().exists()
        })
        .collect();
    if items.is_empty() {
        bail!("The files are no longer in the Recycle Bin.");
    }
    for i in &items {
        std::fs::create_dir_all(&i.original_parent)?;
    }
    let n = items.len();
    trash::os_limited::restore_all(items)?;
    Ok(if n < want.len() {
        format!(
            "Restored {n} of {} files. The rest are no longer in the Recycle Bin.",
            want.len()
        )
    } else {
        "Files restored.".into()
    })
}
fn undo_rename(db: &Db, v: &serde_json::Value) -> Result<String> {
    let m: Vec<(PathBuf, PathBuf)> = serde_json::from_value(v["moves"].clone())?;
    do_moves(
        &m.iter()
            .rev()
            .map(|(a, b)| (b.clone(), a.clone()))
            .collect::<Vec<_>>(),
    )?;
    if let Some(f) = db.file(v["id"].as_i64().unwrap_or(0))? {
        if let Ok(r) = m[0].0.strip_prefix(&f.root) {
            db.lock().execute(
                "UPDATE files SET rel=?2 WHERE id=?1",
                rusqlite::params![f.id, r.to_string_lossy()],
            )?;
        }
    }
    Ok("Old name restored.".into())
}
fn undo_mark(db: &Db, v: &serde_json::Value) -> Result<String> {
    for r in v["was"].as_array().into_iter().flatten() {
        let c = db.lock();
        c.execute(
            "UPDATE files SET watched=?2,position=?3,played=?4 WHERE id=?1",
            rusqlite::params![r[0].as_i64(), r[1].as_bool(), r[2].as_f64(), r[3].as_f64()],
        )?;
        crate::library::history::keep(&c, r[0].as_i64().unwrap_or(0))?;
    }
    Ok("Watched marks restored.".into())
}

pub fn undo(db: &Db, id: i64) -> Result<String> {
    let row = db
        .logs(100_000)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| anyhow!("That entry is gone."))?;
    if row.undone || row.undo.is_empty() {
        bail!("This can't be undone.");
    }
    let v: serde_json::Value = serde_json::from_str(&row.undo)?;
    let msg = match v["op"].as_str() {
        Some("restore") => undo_restore(&v)?,
        Some("rename") => undo_rename(db, &v)?,
        Some("mark") => undo_mark(db, &v)?,
        Some("match") => crate::library::names::undo(db, &v)?,
        _ => bail!("This can't be undone."),
    };
    db.set_undone(id)?;
    Ok(msg)
}

pub fn mark(db: &Db, title: &str, files: &[MediaFile], watched: bool) -> Result<()> {
    let ids: Vec<i64> = files.iter().map(|f| f.id).collect();
    let was: Vec<_> = files
        .iter()
        .map(|f| json!([f.id, f.watched, f.position, f.played]))
        .collect();
    db.mark(&ids, watched)?;
    db.log(
        "Marked",
        &format!(
            "{title} as {}",
            if watched { "watched" } else { "unwatched" }
        ),
        &format!(
            "{} file{}",
            ids.len(),
            if ids.len() == 1 { "" } else { "s" }
        ),
        0,
        &json!({"op": "mark", "was": was}).to_string(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert!(valid_name("Episode 1").is_ok());
        for b in ["", "a:b", "what?", "dot.", "nul"] {
            assert!(valid_name(b).is_err(), "{b}");
        }
    }
    #[test]
    fn side_files_go_with_the_closest_name() {
        let d = std::env::temp_dir().join(format!("vitrine-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for n in [
            "Dune.mkv",
            "Dune.srt",
            "Dune.eng.srt",
            "Dune-thumb.jpg",
            "Dune.Part.Two.mkv",
            "Dune.Part.Two.srt",
            "Dune.Part.Two.eng.srt",
            "Dune.Part.Two-thumb.jpg",
            "Dune 2.srt",
        ] {
            std::fs::write(d.join(n), n).unwrap();
        }
        let of = |n: &str| {
            let mut v: Vec<_> = sidecars(&d.join(n))
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
                .collect();
            v.sort();
            v
        };
        assert_eq!(
            of("Dune.mkv"),
            ["Dune-thumb.jpg", "Dune.eng.srt", "Dune.srt"]
        );
        assert_eq!(
            of("Dune.Part.Two.mkv"),
            [
                "Dune.Part.Two-thumb.jpg",
                "Dune.Part.Two.eng.srt",
                "Dune.Part.Two.srt"
            ]
        );
        let _ = std::fs::remove_dir_all(d);
    }
    /// Uses throwaway files in the temp folder, including a real trip through the Recycle Bin.
    #[test]
    fn rename_delete_undo() {
        let _turn = crate::library::moving::tests::TURN.lock();
        let d = std::env::temp_dir().join(format!("vitrine-ops-{}", std::process::id()));
        let s = d.join(r"lib\Show (2020)\Season 01");
        std::fs::create_dir_all(&s).unwrap();
        for n in [
            "Show - S01E01 - One.mkv",
            "Show - S01E01 - One.en.srt",
            "Show - S01E01 - One 2.srt",
        ] {
            std::fs::write(s.join(n), n).unwrap();
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        db.add_folder(t, d.join("lib").to_str().unwrap(), 0, "")
            .unwrap();
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        let e = db.entries(None).unwrap().remove(0);
        let f = db.files(e.id).unwrap().remove(0);
        rename(&db, &f, "Show - S01E01 - Uno").unwrap();
        assert!(
            s.join("Show - S01E01 - Uno.mkv").exists()
                && s.join("Show - S01E01 - Uno.en.srt").exists()
                && s.join("Show - S01E01 - One 2.srt").exists()
        );
        undo(&db, db.logs(1).unwrap()[0].id).unwrap();
        assert!(s.join("Show - S01E01 - One.mkv").exists());
        let f = db.files(e.id).unwrap();
        db.mark(&[f[0].id], true).unwrap();
        let o = delete(&db, &e, &f, "Show", false, false).unwrap();
        assert_eq!((o.done, o.failed.len()), (1, 0));
        assert!(
            !s.join("Show - S01E01 - One.mkv").exists()
                && s.join("Show - S01E01 - One 2.srt").exists()
        );
        assert!(db.entries(None).unwrap().is_empty());
        undo(&db, db.logs(1).unwrap()[0].id).unwrap();
        assert!(s.join("Show - S01E01 - One.mkv").exists());
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        assert!(db.files(e.id).unwrap()[0].watched);
        // The scenes saved from an episode go with its last copy, and come back with it. Other scenes stay.
        let (scene, other) = (
            s.join("Show - S1 E1 - 0.12-scene.mkv"),
            s.join("Show - S1 E2 - 0.12-scene.mkv"),
        );
        for p in [&scene, &other, &s.join("Show - S01E01 - One [720p].mkv")] {
            std::fs::write(p, "x").unwrap();
        }
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        let f = db.files(e.id).unwrap();
        assert_eq!(f.len(), 2);
        assert!(scenes(&db, &e, &f[..1]).is_empty());
        delete(&db, &e, &f[..1], "Show", false, false).unwrap();
        assert!(scene.exists());
        assert_eq!(scenes(&db, &e, &f[1..]), [(scene.clone(), 1)]);
        let o = delete(&db, &e, &f[1..], "Show", false, false).unwrap();
        assert_eq!((o.done, o.failed.len()), (1, 0));
        assert!(!scene.exists() && other.exists());
        undo(&db, db.logs(1).unwrap()[0].id).unwrap();
        assert!(scene.exists() && f[1].path().exists());
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}
