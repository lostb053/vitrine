//! Reads technical details with ffprobe.
use crate::library::db::Db;
use crate::player::mpv::NO_WINDOW;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn find(name: &str) -> Option<PathBuf> {
    let exe = format!("{name}.exe");
    let near = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(&exe)));
    near.into_iter()
        .chain(
            std::env::var_os("PATH")
                .iter()
                .flat_map(|p| folders(p))
                .map(|d| d.join(&exe)),
        )
        .chain(
            std::env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .iter()
                .flat_map(|p| {
                    [
                        p.join("ffmpeg").join("bin").join(&exe),
                        p.join(name).join(&exe),
                    ]
                }),
        )
        .find(|p| p.is_file())
}
/// The folders of a search path. One that depends on where Vitrine was started from is left out: anyone may be able to put a program there.
fn folders(path: &std::ffi::OsStr) -> Vec<PathBuf> {
    std::env::split_paths(path)
        .filter(|d| d.is_absolute())
        .collect()
}
pub fn ffprobe(db: &Db) -> Option<PathBuf> {
    let p = PathBuf::from(db.get("ffprobe"));
    if p.is_file() {
        Some(p)
    } else {
        find("ffprobe")
    }
}

/// Returns (seconds, compact description as JSON).
pub fn probe(exe: &Path, file: &Path) -> Result<(f64, String)> {
    let o = Command::new(exe)
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(file)
        .stdin(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()?;
    if !o.status.success() {
        bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(digest(&serde_json::from_slice(&o.stdout)?))
}
fn digest(v: &Value) -> (f64, String) {
    let st = |x: &Value| x.as_str().unwrap_or("").to_string();
    let dur = v["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse().ok())
        .unwrap_or(0.0);
    let (mut video, mut audio, mut subs) = (Value::Null, vec![], vec![]);
    for x in v["streams"].as_array().into_iter().flatten() {
        let t = &x["tags"];
        match x["codec_type"].as_str() {
            Some("video") if video.is_null() && x["disposition"]["attached_pic"] != 1 => {
                let hdr = if x["side_data_list"].as_array().is_some_and(|a| a.iter().any(|d| st(&d["side_data_type"]).starts_with("DOVI"))) { "Dolby Vision" }
                    else { match x["color_transfer"].as_str() { Some("smpte2084") => "HDR10", Some("arib-std-b67") => "HLG", _ => "" } };
                let fps = x["avg_frame_rate"].as_str().and_then(|r| r.split_once('/')).and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|f| f.is_finite()).unwrap_or(0.0);
                video = json!({"codec": st(&x["codec_name"]), "w": x["width"], "h": x["height"], "hdr": hdr, "fps": (fps * 1000.0).round() / 1000.0, "bits": if st(&x["pix_fmt"]).contains("10") { 10 } else { 8 }});
            }
            Some("audio") => audio.push(json!({"codec": st(&x["codec_name"]), "profile": st(&x["profile"]), "ch": st(&x["channel_layout"]), "lang": st(&t["language"]), "title": st(&t["title"])})),
            Some("subtitle") => subs.push(json!({"codec": st(&x["codec_name"]), "lang": st(&t["language"]), "title": st(&t["title"])})),
            _ => {}
        }
    }
    (dur, json!({"video": video, "audio": audio, "subs": subs, "rate": v["format"]["bit_rate"].as_str().and_then(|b| b.parse::<i64>().ok()).unwrap_or(0)}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fixed_folders_are_searched() {
        assert_eq!(
            folders(r"C:\Tools;.;bin;\bin;C:bin;;D:\ffmpeg\bin".as_ref()),
            [PathBuf::from(r"C:\Tools"), PathBuf::from(r"D:\ffmpeg\bin")]
        );
    }
}
