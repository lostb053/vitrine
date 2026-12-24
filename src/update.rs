//! Vitrine's private mpv (install, update, roll back, reset) and the app's own updates, both from GitHub releases.
use crate::db::Db;
use crate::mpv::NO_WINDOW;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const MPV_REPO: &str = "zhongfly/mpv-winbuild";
/// "owner/name" of the repository that publishes Vitrine itself.
pub const APP_REPO: &str = "lostb053/vitrine";

const FILES: &[(&str, &str)] = &[("mpv.conf", include_str!("../assets/mpv/mpv.conf")), ("input.conf", include_str!("../assets/mpv/input.conf")), ("scripts/vitrine.lua", include_str!("../assets/mpv/scripts/vitrine.lua"))];

pub struct Paths { pub data: PathBuf }
impl Paths {
    pub fn new() -> Self {
        let data = std::env::var_os("VITRINE_DATA").map_or_else(|| {
            let near = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("data")));
            // A "data" folder next to the program makes it portable.
            near.filter(|d| d.is_dir()).unwrap_or_else(|| PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Vitrine"))
        }, PathBuf::from);
        Self { data }
    }
    pub fn db(&self) -> PathBuf { self.data.join("vitrine.db") }
    pub fn art(&self) -> PathBuf { self.data.join("art") }
    pub fn config(&self) -> PathBuf { self.data.join("mpv-config") }
    pub fn mpv(&self) -> PathBuf { self.data.join("mpv") }
    pub fn cache(&self) -> PathBuf { self.data.join("cache") }
    pub fn backups(&self) -> PathBuf { self.data.join("backups") }
    pub fn screen(&self) -> PathBuf { self.data.join("screen.json") }
    pub fn lines(&self) -> PathBuf { self.data.join("lines.db") }
    pub fn errors(&self) -> PathBuf { self.data.join("errors.log") }
}
fn hash(b: &[u8]) -> String { Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect() }

/// Writes missing config files, and refreshes ones the person has not edited.
pub fn ensure_config(db: &Db, p: &Paths) -> Result<()> {
    for (n, body) in FILES {
        let f = p.config().join(n); let k = format!("shipped.{n}");
        std::fs::create_dir_all(f.parent().unwrap())?;
        let untouched = std::fs::read(&f).ok().is_none_or(|b| hash(&b) == db.get(&k));
        if untouched { std::fs::write(&f, body)?; db.put(&k, &hash(body.as_bytes()))?; }
    }
    write_managed(db, p)
}
/// Backs the whole folder up, then starts over.
pub fn reset_config(db: &Db, p: &Paths) -> Result<PathBuf> {
    let to = p.backups().join(format!("mpv-config-{}", jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S")));
    std::fs::create_dir_all(p.backups())?;
    if p.config().exists() { std::fs::rename(p.config(), &to).context("Close the player first, then try again")?; }
    { let c = db.lock(); c.execute("DELETE FROM settings WHERE k LIKE 'mpv.%'", [])?; }
    ensure_config(db, p)?;
    db.log("Reset", "Player config back to defaults", &format!("Previous files are in {}", to.display()), 0, "")?;
    Ok(to)
}

/// (setting key, default, how each value is written to vitrine.conf)
pub fn mpv_default(k: &str) -> &'static str {
    match k { "mpv.quality" => "balanced", "mpv.hwdec" => "auto-copy-safe", "mpv.deband" => "1", "mpv.smooth" => "0", "mpv.volmax" => "200", "mpv.night" => "0", "mpv.alang" => "", "mpv.slang" => "eng,en", "mpv.subfont" => "Segoe UI Semibold", "mpv.subsize" => "40", "mpv.subpos" => "100", "mpv.subback" => "outline", "mpv.subson" => "1", "mpv.speed" => "1", "mpv.exact" => "0", _ => "" }
}
pub fn mpv_get(db: &Db, k: &str) -> String { let v = db.get(k); if v.is_empty() { mpv_default(k).into() } else if v == "-" { String::default() } else { v } }
pub fn write_managed(db: &Db, p: &Paths) -> Result<()> {
    let g = |k: &str| mpv_get(db, k); let on = |k: &str| g(k) == "1";
    let clean = |s: String| s.replace(['\r', '\n', '"'], "");
    let num = |k: &str, lo: f64, hi: f64| g(k).parse::<f64>().unwrap_or_else(|_| mpv_default(k).parse().unwrap()).clamp(lo, hi);
    let mut o = String::from("# Written by Vitrine's settings page. Your own changes belong in mpv.conf.\nosc=no\nosd-bar=no\nosd-font=Bahnschrift\nosd-font-size=26\ncursor-autohide=800\n");
    match g("mpv.quality").as_str() { "high" => o += "profile=high-quality\n", "fast" => o += "profile=fast\n", _ => {} }
    o += &format!("hwdec={}\n", clean(g("mpv.hwdec")));
    o += if on("mpv.deband") { "deband=yes\ndeband-iterations=1\ndeband-threshold=35\ndeband-range=16\ndeband-grain=5\n" } else { "deband=no\n" };
    if on("mpv.smooth") { o += "video-sync=display-resample\ninterpolation=yes\n"; }
    o += &format!("volume-max={}\n", num("mpv.volmax", 100.0, 400.0));
    if on("mpv.night") { o += "af=lavfi=[dynaudnorm=f=250:g=15:p=0.85]\n"; }
    if !g("mpv.alang").is_empty() { o += &format!("alang=\"{}\"\n", clean(g("mpv.alang"))); }
    if !g("mpv.slang").is_empty() { o += &format!("slang=\"{}\"\n", clean(g("mpv.slang"))); }
    if !on("mpv.subson") { o += "sid=no\n"; }
    o += &format!("sub-font=\"{}\"\nsub-font-size={}\nsub-pos={}\n", clean(g("mpv.subfont")), num("mpv.subsize", 10.0, 120.0), num("mpv.subpos", 0.0, 150.0));
    match g("mpv.subback").as_str() { "box" => o += "sub-border-style=background-box\nsub-back-color=\"#A0000000\"\n", "shadow" => o += "sub-outline-size=0.8\nsub-shadow-offset=2\nsub-back-color=\"#C0000000\"\n", _ => o += "sub-outline-size=2.2\n" }
    o += &format!("speed={}\n", num("mpv.speed", 0.25, 4.0));
    if on("mpv.exact") { o += "hr-seek=yes\n"; }
    std::fs::create_dir_all(p.config())?;
    std::fs::write(p.config().join("vitrine.conf"), o)?;
    Ok(())
}

pub fn version(exe: &Path) -> Option<String> {
    let o = Command::new(exe).args(["--no-config", "--version"]).creation_flags(NO_WINDOW).output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout).to_string();
    s.lines().next().and_then(|l| l.split_whitespace().nth(1)).filter(|v| v.starts_with('v') || v.contains("git")).map(str::to_string)
}
fn slot(p: &Paths, name: &str) -> Option<PathBuf> { if name.is_empty() { return None; } let e = p.mpv().join(name).join("mpv.exe"); e.is_file().then_some(e) }

/// The private copy; the first time, it is made from the mpv already on the PC.
pub fn mpv_exe(db: &Db, p: &Paths) -> Result<PathBuf> {
    if let Some(e) = slot(p, &db.get("mpv_slot")) { return Ok(e); }
    let src = crate::probe::find("mpv").ok_or_else(|| anyhow!("mpv isn't installed yet. Open Settings, Updates and choose Update mpv."))?;
    let to = p.mpv().join("copied"); std::fs::create_dir_all(&to)?;
    std::fs::copy(&src, to.join("mpv.exe")).with_context(|| format!("copying {}", src.display()))?;
    if let Some(d) = src.parent().map(|d| d.join("d3dcompiler_43.dll")).filter(|d| d.is_file()) { let _ = std::fs::copy(&d, to.join("d3dcompiler_43.dll")); }
    db.put("mpv_slot", "copied")?;
    Ok(to.join("mpv.exe"))
}

fn release(repo: &str) -> Result<Value> { ask(&format!("{repo}/releases/latest")) }
/// Every release of Vitrine, newest first.
pub fn releases() -> Result<Value> { ask(&format!("{APP_REPO}/releases?per_page=100")) }
fn ask(what: &str) -> Result<Value> {
    let api = crate::address("https://api.github.com", "VITRINE_API");
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into();
    let mut b = agent.get(format!("{api}/repos/{what}")).header("User-Agent", "Vitrine").header("Accept", "application/vnd.github+json").call().context("GitHub did not answer")?;
    Ok(b.body_mut().read_json()?)
}
fn asset<'a>(r: &'a Value, want: &regex::Regex) -> Option<(&'a str, &'a str, &'a str)> {
    r["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(|n| want.is_match(n))).map(|a| (a["name"].as_str().unwrap_or(""), a["browser_download_url"].as_str().unwrap_or(""), a["digest"].as_str().unwrap_or("")))
}
/// Downloads and refuses anything whose checksum is absent or different from what GitHub lists.
fn fetch(url: &str, digest: &str, to: &Path) -> Result<()> {
    let want = digest.strip_prefix("sha256:").ok_or_else(|| anyhow!("GitHub lists no checksum for this download, so it was not used."))?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(900))).user_agent("Vitrine").build().into();
    let b = agent.get(url).call()?.body_mut().with_config().limit(400 << 20).read_to_vec()?;
    if !hash(&b).eq_ignore_ascii_case(want) { bail!("The download was damaged (checksum mismatch). Nothing was changed."); }
    std::fs::create_dir_all(to.parent().unwrap())?; std::fs::write(to, b)?; Ok(())
}

/// Name of a newer build, if there is one.
pub fn mpv_check(db: &Db) -> Result<Option<String>> {
    let r = release(MPV_REPO)?; let re = regex::Regex::new(r"^mpv-x86_64-\d{8}-git-[0-9a-f]+\.7z$")?;
    let (n, ..) = asset(&r, &re).ok_or_else(|| anyhow!("The latest mpv release has no Windows build yet."))?;
    let n = n.trim_end_matches(".7z").to_string();
    Ok((n != db.get("mpv_slot")).then_some(n))
}
pub fn mpv_update(db: &Db, p: &Paths) -> Result<String> {
    let r = release(MPV_REPO)?; let re = regex::Regex::new(r"^mpv-x86_64-\d{8}-git-[0-9a-f]+\.7z$")?;
    let (n, url, dig) = asset(&r, &re).ok_or_else(|| anyhow!("The latest mpv release has no Windows build yet."))?;
    let name = n.trim_end_matches(".7z").to_string(); let old = db.get("mpv_slot");
    if name == old { return Ok("mpv is already up to date.".into()); }
    let arc = p.cache().join(n); fetch(url, dig, &arc)?;
    let to = p.mpv().join(&name); std::fs::create_dir_all(&to)?;
    let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join("tar.exe");
    let o = Command::new(tar).arg("-xf").arg(&arc).arg("-C").arg(&to).creation_flags(NO_WINDOW).output()?;
    let _ = std::fs::remove_file(&arc);
    if !o.status.success() { let _ = std::fs::remove_dir_all(&to); bail!("Could not unpack mpv: {}", String::from_utf8_lossy(&o.stderr).trim()); }
    let v = match version(&to.join("mpv.exe")) { Some(v) => v, None => { let _ = std::fs::remove_dir_all(&to); bail!("The new mpv would not start, so the old one was kept.") } };
    db.put("mpv_prev", &old)?; db.put("mpv_slot", &name)?;
    // Keep the current and the previous build only.
    for d in std::fs::read_dir(p.mpv())?.flatten() { let n = d.file_name().to_string_lossy().to_string(); if n != name && n != old { let _ = std::fs::remove_dir_all(d.path()); } }
    db.log("Updated", &format!("mpv to {v}"), &format!("Previous build kept for rollback: {old}"), 0, "")?;
    Ok(format!("mpv updated to {v}."))
}
pub fn mpv_rollback(db: &Db, p: &Paths) -> Result<String> {
    let (cur, prev) = (db.get("mpv_slot"), db.get("mpv_prev"));
    let e = slot(p, &prev).ok_or_else(|| anyhow!("There is no earlier mpv build to go back to."))?;
    db.put("mpv_slot", &prev)?; db.put("mpv_prev", &cur)?;
    let v = version(&e).unwrap_or(prev); db.log("Updated", &format!("mpv rolled back to {v}"), "", 0, "")?;
    Ok(format!("mpv is back to {v}."))
}

/// A newer Vitrine, as GitHub listed it when the person was asked.
pub struct Update { pub version: String, name: String, url: String, digest: String }
pub fn app_check() -> Result<Option<Update>> {
    let r = match release(APP_REPO) { Err(e) if matches!(e.downcast_ref(), Some(ureq::Error::StatusCode(404))) => bail!("No version of Vitrine has been published yet."), r => r? };
    let version = r["tag_name"].as_str().unwrap_or("").trim_start_matches('v').to_string();
    if !newer(&version, env!("CARGO_PKG_VERSION")) { return Ok(None); }
    let (n, url, digest) = asset(&r, &regex::Regex::new(r"(?i)^vitrine-setup[\w.-]*\.exe$")?).ok_or_else(|| anyhow!("Vitrine {version} is out, but its installer isn't there yet. Try again later."))?;
    Ok(Some(Update { name: n.into(), url: url.into(), digest: digest.into(), version }))
}
pub fn newer(a: &str, b: &str) -> bool { let p = |s: &str| s.split('.').map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>(); p(a) > p(b) }
/// Downloads the verified installer and starts it; the caller then closes the app, and the installer opens the new one.
pub fn app_update(p: &Paths, u: &Update) -> Result<()> {
    // Without an uninstaller beside it this copy was unpacked or built by hand, and the installer would put a second one elsewhere.
    if !std::env::current_exe()?.with_file_name("unins000.exe").is_file() { bail!("This copy wasn't put here by the installer. Download the new one from github.com/{APP_REPO}/releases."); }
    let to = p.cache().join(&u.name); fetch(&u.url, &u.digest, &to)?;
    Command::new(&to).args(["/SILENT", "/CLOSEAPPLICATIONS", "/UPDATE=1"]).spawn().context("The installer did not start")?; Ok(())
}

#[cfg(test)]
mod tests { use super::*; #[test] fn versions() { assert!(newer("0.10.0", "0.9.9") && !newer("1.0.0", "1.0.0") && !newer("", "0.1.0")); } }
