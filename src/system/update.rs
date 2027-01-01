//! Vitrine's private mpv (install, update, roll back, reset) and the app's own updates, from SourceForge and GitHub.
use crate::library::db::Db;
use crate::player::mpv::NO_WINDOW;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The mpv build this version of Vitrine was tested with, and its checksum. Only this one is ever downloaded, so nobody can slip in another. To move on, test a newer build and change both.
const MPV: (&str, &str) = (
    "mpv-x86_64-20261108-git-55d3feb45c",
    "465faafbf90527421ccc304870f02e59f3f47d3361a6f526ef95f40f8f2c2459",
);
/// The builds of shinchiro, one of those mpv.io links to. They are kept for years, so an older Vitrine still finds its own.
const MPV_FROM: &str = "https://downloads.sourceforge.net/project/mpv-player-windows/64bit";
/// "owner/name" of the repository that publishes Vitrine itself.
pub const APP_REPO: &str = "lostb053/vitrine";

const FILES: &[(&str, &str)] = &[
    ("mpv.conf", include_str!("../../assets/mpv/mpv.conf")),
    ("input.conf", include_str!("../../assets/mpv/input.conf")),
    (
        "scripts/vitrine.lua",
        include_str!("../../assets/mpv/scripts/vitrine.lua"),
    ),
];
/// The checksum of every version of these files that Vitrine ever came with, oldest first, so that one nobody touched is always recognised. A changed file gets a new line here; a test says which.
const SHIPPED: &[(&str, &[&str])] = &[
    (
        "mpv.conf",
        &[
            "171dad8e7bdf4cb00581e5375eb49cf0a1ab69553612e2e51429280e21140880",
            "8982f0a74a355ca13d94fee9e36012bd4d2623dd3526bee2cf580d0ab75e43f0",
        ],
    ),
    (
        "input.conf",
        &[
            "9270cefd39baff5d64ea69a66f3d9f657609437462cd0721f39df995dce68619",
            "74dc769ed8748120970a5365f7fb315fafd828200386fda058353177f22e1274",
            "c6f2fd2b3b7da9fe5477722a530359d825446086c8dad5b87d06c1d8ac789fd4",
            "1bda4b5e88c9aade51eb5ec650de5b1ab10b18b9013c7fbc7c7ed54ebadfff1c",
            "86d765195cf72420ac9fb572ad2fadb66ffb1c4c93185114ccd829c7ed049f12",
            "cfc5f2ee61717c3e8b17f075291928e1b3cbb3c9b8db2ba257999c65a9ca05af",
        ],
    ),
    (
        "scripts/vitrine.lua",
        &[
            "f2876541ab61d10a11c6447c7e959f30e386c194aa73e676ec391fd03550b788",
            "4321b39b2a87148253468272906b83c7dee031cd6f4d55ca77251bfc2d98f687",
            "d1dc19ffaa94e7c06668d4410662fa7a33131184ad722d663fd6f44587d14e0c",
            "a4af293faa3c93fb21d2d8baf20146b782a03f471a4b372aeed62ef511e256fd",
            "2b3663e68f08509524c28abd0231ba9599c05bad4772fae93ac5d6e4b005f400",
            "b637f699ee7efe1ead3b181a4c4fae73d14e1c5978b496abf04c6911a8e4cc3a",
            "4b8318b1d79fb3a57486c284784d390dba44fd39c3ec42713667ce6d9b2a5675",
            "b88bb2913dac68fbbb3eca197c0a2e2afd0079a3d0298ea3073d4df21ad07b26",
            "64ff100fc218be6ae14ca5975af200365de35596ff12cfd8b619728fed2de5f0",
            "7d8a2b2e7043c202a6962df7581f9c5ced3f6a786692b902ba86ab68e098ec92",
            "33147e7ac2338058dfc46086dc8e85f29eae2ee3faa61888cf05bfad2c28ec49",
            "b3f6c4d73f4d9d6bcd1c1494354f22b0928dadc691a5291b1fd74e253e281887",
            "d48498732bbc051906e9d7dd9a33e39a56d7125311ff9b8b095104acc039753a",
            "0b95f0ff5617391f1bfe1beb16453fd5cbb88b1f70c70f19a2327837db1d826e",
        ],
    ),
];

pub struct Paths {
    pub data: PathBuf,
}
impl Paths {
    pub fn new() -> Self {
        let data = std::env::var_os("VITRINE_DATA").map_or_else(
            || {
                let near = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.join("data")));
                // A "data" folder next to the program makes it portable.
                near.filter(|d| d.is_dir()).unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                        .join("Vitrine")
                })
            },
            PathBuf::from,
        );
        Self { data }
    }
    pub fn db(&self) -> PathBuf {
        self.data.join("vitrine.db")
    }
    pub fn art(&self) -> PathBuf {
        self.data.join("art")
    }
    pub fn config(&self) -> PathBuf {
        self.data.join("mpv-config")
    }
    pub fn mpv(&self) -> PathBuf {
        self.data.join("mpv")
    }
    pub fn cache(&self) -> PathBuf {
        self.data.join("cache")
    }
    pub fn backups(&self) -> PathBuf {
        self.data.join("backups")
    }
    pub fn screen(&self) -> PathBuf {
        self.data.join("screen.json")
    }
    pub fn lines(&self) -> PathBuf {
        self.data.join("lines.db")
    }
    pub fn errors(&self) -> PathBuf {
        self.data.join("errors.log")
    }
}
/// The same file with Windows' line endings is still the same file.
fn text_hash(b: &[u8]) -> String {
    hash(String::from_utf8_lossy(b).replace("\r\n", "\n").as_bytes())
}
fn hash(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

fn untouched(db: &Db, n: &str, there: &[u8]) -> bool {
    let (raw, text) = (hash(there), text_hash(there));
    let was = db.get(&format!("shipped.{n}"));
    raw == was
        || text == was
        || SHIPPED
            .iter()
            .any(|(x, v)| *x == n && v.contains(&text.as_str()))
}
/// Player files that Vitrine has a newer version of, but the person edited.
pub fn held(db: &Db, p: &Paths) -> Vec<&'static str> {
    FILES
        .iter()
        .filter(|(n, body)| {
            let was = db.get(&format!("shipped.{n}"));
            was != hash(body.as_bytes())
                && was != text_hash(body.as_bytes())
                && std::fs::read(p.config().join(n)).is_ok_and(|b| !untouched(db, n, &b))
        })
        .map(|x| x.0)
        .collect()
}
/// Writes missing config files, and refreshes ones the person has not edited. With "player_force" on, edited ones are refreshed too, and a copy of them is kept.
pub fn ensure_config(db: &Db, p: &Paths) -> Result<()> {
    let held = if db.on("player_force") {
        held(db, p)
    } else {
        vec![]
    };
    if !held.is_empty() {
        let to = p.backups().join(format!(
            "player-files-{}",
            jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S")
        ));
        for n in &held {
            let t = to.join(n);
            std::fs::create_dir_all(t.parent().unwrap())?;
            std::fs::copy(p.config().join(n), t)?;
        }
        db.log(
            "Updated",
            &format!("Player files: {}", held.join(", ")),
            &format!("Your edited versions are in {}", to.display()),
            0,
            "",
        )?;
    }
    for (n, body) in FILES {
        let f = p.config().join(n);
        std::fs::create_dir_all(f.parent().unwrap())?;
        let there = match std::fs::read(&f) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(|| format!("reading {n}")),
        };
        if there
            .as_ref()
            .is_none_or(|b| held.contains(n) || untouched(db, n, b))
        {
            if there.as_deref() != Some(body.as_bytes()) {
                std::fs::write(&f, body)?;
            }
            db.put(&format!("shipped.{n}"), &text_hash(body.as_bytes()))?;
        }
    }
    write_managed(db, p)
}
/// Backs the whole folder up, then starts over.
pub fn reset_config(db: &Db, p: &Paths) -> Result<PathBuf> {
    let to = p.backups().join(format!(
        "mpv-config-{}",
        jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S")
    ));
    std::fs::create_dir_all(p.backups())?;
    if p.config().exists() {
        std::fs::rename(p.config(), &to).context("Close the player first, then try again")?;
    }
    {
        let c = db.lock();
        c.execute("DELETE FROM settings WHERE k LIKE 'mpv.%'", [])?;
    }
    ensure_config(db, p)?;
    db.log(
        "Reset",
        "Player files back to defaults",
        &format!("Previous files are in {}", to.display()),
        0,
        "",
    )?;
    Ok(to)
}

/// What a player setting is until the person changes it.
pub fn mpv_default(k: &str) -> &'static str {
    match k {
        "mpv.quality" => "balanced",
        "mpv.hwdec" => "auto",
        "mpv.deband" => "1",
        "mpv.smooth" => "0",
        "mpv.volmax" => "200",
        "mpv.night" => "0",
        "mpv.alang" => "",
        "mpv.slang" => "eng,en",
        "mpv.subfont" => "Segoe UI Semibold",
        "mpv.subsize" => "40",
        "mpv.subpos" => "100",
        "mpv.subback" => "outline",
        "mpv.subson" => "1",
        "mpv.speed" => "1",
        "mpv.exact" => "0",
        _ => "",
    }
}
pub fn mpv_get(db: &Db, k: &str) -> String {
    let v = db.get(k);
    if v.is_empty() {
        mpv_default(k).into()
    } else if v == "-" {
        String::default()
    } else {
        v
    }
}
pub fn write_managed(db: &Db, p: &Paths) -> Result<()> {
    let g = |k: &str| mpv_get(db, k);
    let on = |k: &str| g(k) == "1";
    let clean = |s: String| s.replace(['\r', '\n', '"'], "");
    let num = |k: &str, lo: f64, hi: f64| {
        g(k).parse::<f64>()
            .unwrap_or_else(|_| mpv_default(k).parse().unwrap())
            .clamp(lo, hi)
    };
    let mut o = String::from(
        "# Written by Vitrine's settings page. Your own changes belong in mpv.conf.\nosc=no\nosd-bar=no\nosd-font=Bahnschrift\nosd-font-size=26\ncursor-autohide=800\n",
    );
    match g("mpv.quality").as_str() {
        "high" => o += "profile=high-quality\n",
        "fast" => o += "profile=fast\n",
        _ => {}
    }
    let decoding = clean(g("mpv.hwdec"));
    let automatic = decoding == "auto";
    o += &format!(
        "hwdec={}\n",
        if automatic {
            "auto-copy-safe"
        } else {
            &decoding
        }
    );
    o += if on("mpv.deband") {
        "deband=yes\ndeband-iterations=1\ndeband-threshold=35\ndeband-range=16\ndeband-grain=5\n"
    } else {
        "deband=no\n"
    };
    if on("mpv.smooth") {
        o += "video-sync=display-resample\ninterpolation=yes\n";
    }
    o += &format!("volume-max={}\n", num("mpv.volmax", 100.0, 400.0));
    if on("mpv.night") {
        o += "af=lavfi=[dynaudnorm=f=250:g=15:p=0.85]\n";
    }
    if !g("mpv.alang").is_empty() {
        o += &format!("alang=\"{}\"\n", clean(g("mpv.alang")));
    }
    if !g("mpv.slang").is_empty() {
        o += &format!("slang=\"{}\"\n", clean(g("mpv.slang")));
    }
    if !on("mpv.subson") {
        o += "sid=no\n";
    }
    o += &format!(
        "sub-font=\"{}\"\nsub-font-size={}\nsub-pos={}\n",
        clean(g("mpv.subfont")),
        num("mpv.subsize", 10.0, 120.0),
        num("mpv.subpos", 0.0, 150.0)
    );
    match g("mpv.subback").as_str() {
        "box" => o += "sub-border-style=background-box\nsub-back-color=\"#A0000000\"\n",
        "shadow" => {
            o += "sub-outline-size=0.8\nsub-shadow-offset=2\nsub-back-color=\"#C0000000\"\n"
        }
        _ => o += "sub-outline-size=2.2\n",
    }
    o += &format!("speed={}\n", num("mpv.speed", 0.25, 4.0));
    if on("mpv.exact") {
        o += "hr-seek=yes\n";
    }
    // Copying every frame is too slow for some PCs at this size. Last, as a profile lasts until the file ends.
    if automatic {
        o += "[direct-4k]\nprofile-cond=width >= 3840 and height >= 2160\nprofile-restore=copy\nhwdec=auto-safe\n";
    }
    std::fs::create_dir_all(p.config())?;
    std::fs::write(p.config().join("vitrine.conf"), o)?;
    Ok(())
}

pub fn version(exe: &Path) -> Option<String> {
    let o = Command::new(exe)
        .args(["--no-config", "--version"])
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).to_string();
    s.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .filter(|v| v.starts_with('v') || v.contains("git"))
        .map(str::to_string)
}
fn slot(p: &Paths, name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let e = p.mpv().join(name).join("mpv.exe");
    e.is_file().then_some(e)
}

/// The private copy; the first time, it is made from the mpv already on the PC.
pub fn mpv_exe(db: &Db, p: &Paths) -> Result<PathBuf> {
    if let Some(e) = slot(p, &db.get("mpv_slot")) {
        return Ok(e);
    }
    let src = crate::player::probe::find("mpv").ok_or_else(|| {
        anyhow!(
            "mpv isn't installed yet. Open Settings, Updates and backup, and choose Update mpv."
        )
    })?;
    let to = p.mpv().join("copied");
    std::fs::create_dir_all(&to)?;
    std::fs::copy(&src, to.join("mpv.exe"))
        .with_context(|| format!("copying {}", src.display()))?;
    if let Some(d) = src
        .parent()
        .map(|d| d.join("d3dcompiler_43.dll"))
        .filter(|d| d.is_file())
    {
        let _ = std::fs::copy(&d, to.join("d3dcompiler_43.dll"));
    }
    db.put("mpv_slot", "copied")?;
    Ok(to.join("mpv.exe"))
}

fn release(repo: &str) -> Result<Value> {
    ask(&format!("{repo}/releases/latest"))
}
/// Every release of Vitrine, newest first.
pub fn releases() -> Result<Value> {
    ask(&format!("{APP_REPO}/releases?per_page=100"))
}
fn ask(what: &str) -> Result<Value> {
    let api = crate::address("https://api.github.com", "VITRINE_API");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .build()
        .into();
    let mut b = agent
        .get(format!("{api}/repos/{what}"))
        .header("User-Agent", "Vitrine")
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("GitHub did not answer")?;
    Ok(b.body_mut().read_json()?)
}
fn asset<'a>(r: &'a Value, want: &regex::Regex) -> Option<(&'a str, &'a str, &'a str)> {
    r["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"].as_str().is_some_and(|n| want.is_match(n)))
        .map(|a| {
            (
                a["name"].as_str().unwrap_or(""),
                a["browser_download_url"].as_str().unwrap_or(""),
                a["digest"].as_str().unwrap_or(""),
            )
        })
}
/// Downloads and refuses anything whose checksum is absent or different from what GitHub lists.
fn fetch(url: &str, digest: &str, to: &Path) -> Result<()> {
    let want = digest.strip_prefix("sha256:").ok_or_else(|| {
        anyhow!("GitHub lists no checksum for this download, so it was not used.")
    })?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(900)))
        .user_agent("Vitrine")
        .build()
        .into();
    let b = agent
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(400 << 20)
        .read_to_vec()?;
    if !hash(&b).eq_ignore_ascii_case(want) {
        bail!(
            "The download was damaged or isn't the right file (checksum mismatch). Nothing was changed."
        );
    }
    std::fs::create_dir_all(to.parent().unwrap())?;
    std::fs::write(to, b)?;
    Ok(())
}

/// The day a build was made, as in `mpv-x86_64-20261108-git-55d3feb45c`. Nothing for a copy of somebody's own mpv.
fn built(name: &str) -> u32 {
    name.split('-')
        .find(|p| p.len() == 8)
        .and_then(|p| p.parse().ok())
        .unwrap_or(0)
}
/// Whether the copy in use is older than the build this Vitrine was tested with. A newer one, from when Vitrine took whatever came out last, stays.
pub fn mpv_behind(db: &Db) -> bool {
    built(&db.get("mpv_slot")) < built(MPV.0)
}
/// Gets the build this Vitrine was tested with, if it is newer than the one in use.
pub fn mpv_update(db: &Db, p: &Paths) -> Result<String> {
    let (name, old) = (MPV.0.to_string(), db.get("mpv_slot"));
    if !mpv_behind(db) {
        return Ok("mpv is already up to date.".into());
    }
    let arc = p.cache().join(format!("{name}.7z"));
    fetch(
        &format!("{MPV_FROM}/{name}.7z"),
        &format!("sha256:{}", MPV.1),
        &arc,
    )?;
    let to = p.mpv().join(&name);
    std::fs::create_dir_all(&to)?;
    let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32")
        .join("tar.exe");
    let o = Command::new(tar)
        .arg("-xf")
        .arg(&arc)
        .arg("-C")
        .arg(&to)
        .creation_flags(NO_WINDOW)
        .output()?;
    let _ = std::fs::remove_file(&arc);
    if !o.status.success() {
        let _ = std::fs::remove_dir_all(&to);
        bail!(
            "Could not unpack mpv: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    let v = match version(&to.join("mpv.exe")) {
        Some(v) => v,
        None => {
            let _ = std::fs::remove_dir_all(&to);
            bail!("The new mpv would not start, so the old one was kept.")
        }
    };
    db.put("mpv_prev", &old)?;
    db.put("mpv_slot", &name)?;
    // Keep the current and the previous build only.
    for d in std::fs::read_dir(p.mpv())?.flatten() {
        let n = d.file_name().to_string_lossy().to_string();
        if n != name && n != old {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
    db.log(
        "Updated",
        &format!("mpv to {v}"),
        &format!("Previous build kept for rollback: {old}"),
        0,
        "",
    )?;
    Ok(format!("mpv updated to {v}."))
}
pub fn mpv_rollback(db: &Db, p: &Paths) -> Result<String> {
    let (cur, prev) = (db.get("mpv_slot"), db.get("mpv_prev"));
    let e =
        slot(p, &prev).ok_or_else(|| anyhow!("There is no earlier mpv build to go back to."))?;
    db.put("mpv_slot", &prev)?;
    db.put("mpv_prev", &cur)?;
    let v = version(&e).unwrap_or(prev);
    db.log("Updated", &format!("mpv rolled back to {v}"), "", 0, "")?;
    Ok(format!("mpv is back to {v}."))
}

/// A newer Vitrine, as GitHub listed it when the person was asked.
pub struct Update {
    pub version: String,
    name: String,
    url: String,
    digest: String,
}
pub fn app_check() -> Result<Option<Update>> {
    let r: Value = match release(APP_REPO) {
        Err(e) if matches!(e.downcast_ref(), Some(ureq::Error::StatusCode(404))) => {
            return Err(anyhow!("No version of Vitrine has been published yet."));
        }
        r => r?,
    };
    let version = r["tag_name"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string();
    if !newer(&version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let installer = regex::Regex::new(r"(?i)^vitrine-setup[\w.-]*\.exe$")?;
    let (n, url, digest) = asset(&r, &installer).ok_or_else(|| {
        anyhow!("Vitrine {version} is out, but its installer isn't there yet. Try again later.")
    })?;
    Ok(Some(Update {
        name: n.into(),
        url: url.into(),
        digest: digest.into(),
        version,
    }))
}
pub fn newer(a: &str, b: &str) -> bool {
    let p = |s: &str| {
        s.split('.')
            .map(|x| x.parse::<u32>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    p(a) > p(b)
}
/// Downloads the installer, unless it's here already, and verifies it. Starts nothing.
pub fn app_download(p: &Paths, u: &Update) -> Result<()> {
    // Without an uninstaller beside it this copy was unpacked or built by hand, and the installer would put a second one elsewhere.
    if !std::env::current_exe()?
        .with_file_name("unins000.exe")
        .is_file()
    {
        bail!(
            "This copy wasn't put here by the installer. Download the new one from github.com/{APP_REPO}/releases."
        );
    }
    let to = p.cache().join(&u.name);
    if verified(&to, &u.digest) {
        Ok(())
    } else {
        fetch(&u.url, &u.digest, &to)
    }
}
fn verified(f: &Path, digest: &str) -> bool {
    digest
        .strip_prefix("sha256:")
        .is_some_and(|w| std::fs::read(f).is_ok_and(|b| hash(&b).eq_ignore_ascii_case(w)))
}
/// Starts the installer; the caller then closes the app, and the installer opens the new one.
pub fn app_start(p: &Paths, u: &Update) -> Result<()> {
    // It may have waited here for hours, so it's checked once more.
    let to = p.cache().join(&u.name);
    if !verified(&to, &u.digest) {
        let _ = std::fs::remove_file(&to);
        bail!("The download was damaged. Check for updates again.");
    }
    Command::new(&to)
        .args(["/SILENT", "/CLOSEAPPLICATIONS", "/UPDATE=1"])
        .spawn()
        .context("The installer did not start")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_automatic_decoding_changes_with_the_picture() {
        let d = std::env::temp_dir().join(format!("vitrine-decoding-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Paths { data: d.clone() };
        let db = Db::open(&p.db()).unwrap();
        let written = |v: &str| {
            db.put("mpv.hwdec", v).unwrap();
            write_managed(&db, &p).unwrap();
            let t = std::fs::read_to_string(p.config().join("vitrine.conf")).unwrap();
            t.lines()
                .filter_map(|l| l.strip_prefix("hwdec="))
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(written(""), ["auto-copy-safe", "auto-safe"]);
        assert_eq!(written("auto"), ["auto-copy-safe", "auto-safe"]);
        for v in ["no", "auto-copy-safe", "auto-safe"] {
            assert_eq!(written(v), [v]);
        }
        // What the settings write is the only place that says it.
        assert!(!FILES[0].1.contains("hwdec"));
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn every_shipped_file_is_known() {
        for (n, body) in FILES {
            let h = text_hash(body.as_bytes());
            assert!(
                SHIPPED
                    .iter()
                    .any(|(x, v)| x == n && v.last() == Some(&h.as_str())),
                "add {h} to SHIPPED for {n}"
            );
        }
    }
    #[test]
    fn player_files_stay_up_to_date() {
        let d = std::env::temp_dir().join(format!("vitrine-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Paths { data: d.clone() };
        let db = Db::open(&p.db()).unwrap();
        let f = p.config().join("input.conf");
        let read = || std::fs::read_to_string(&f).unwrap();
        let now = FILES[1].1;
        ensure_config(&db, &p).unwrap();
        assert_eq!(read(), now);
        assert!(held(&db, &p).is_empty());
        // An edit of today's version stays, and nothing is held back.
        std::fs::write(&f, "mine").unwrap();
        ensure_config(&db, &p).unwrap();
        assert_eq!(read(), "mine");
        assert!(held(&db, &p).is_empty());
        // Then Vitrine brings a newer one.
        db.put("shipped.input.conf", "older").unwrap();
        ensure_config(&db, &p).unwrap();
        assert_eq!(read(), "mine");
        assert_eq!(held(&db, &p), ["input.conf"]);
        db.put("player_force", "1").unwrap();
        ensure_config(&db, &p).unwrap();
        assert_eq!(read(), now);
        assert!(held(&db, &p).is_empty());
        let kept = std::fs::read_dir(p.backups())
            .unwrap()
            .flatten()
            .map(|e| e.path().join("input.conf"))
            .find(|f| f.is_file())
            .unwrap();
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "mine");
        // Untouched, only with the other line endings and with no note of who wrote it.
        db.put("player_force", "0").unwrap();
        std::fs::write(&f, now.replace("\r\n", "\n").replace('\n', "\r\n")).unwrap();
        db.put("shipped.input.conf", "").unwrap();
        assert!(held(&db, &p).is_empty());
        ensure_config(&db, &p).unwrap();
        assert_eq!(read(), now);
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn mpv_only_moves_forward() {
        assert_eq!(
            (
                built(MPV.0),
                built("copied"),
                built(""),
                built("mpv-x86_64-20270101-git-0a1b2c3d4e")
            ),
            (20_261_108, 0, 0, 20_270_101)
        );
        assert!(MPV.1.len() == 64 && MPV.1.bytes().all(|b| b.is_ascii_hexdigit()));
        let d = std::env::temp_dir().join(format!("vitrine-mpv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Paths { data: d.clone() };
        let db = Db::open(&p.db()).unwrap();
        assert!(mpv_behind(&db));
        for (n, behind) in [
            ("copied", true),
            ("mpv-x86_64-20260101-git-0a1b2c3d4e", true),
            (MPV.0, false),
            ("mpv-x86_64-20270101-git-0a1b2c3d4e", false),
        ] {
            db.put("mpv_slot", n).unwrap();
            assert_eq!(mpv_behind(&db), behind, "{n}");
        }
        assert_eq!(mpv_update(&db, &p).unwrap(), "mpv is already up to date.");
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn versions() {
        assert!(newer("0.10.0", "0.9.9") && !newer("1.0.0", "1.0.0") && !newer("", "0.1.0"));
    }
}
