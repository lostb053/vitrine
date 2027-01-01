//! Sonarr and Radarr: any number of each. They know exactly which title a folder holds.
//!
//! The first of each kind keeps the settings it always had (`sonarr_url`, `radarr_key`), so an older Vitrine still finds them.
//! Further ones are listed in `arrs` and have settings of the same form (`sonarr2_url`).
use crate::library::db::{Db, Entry};
use crate::online::meta::{Ep, HTTP, Meta, names, s, year};
use anyhow::{Context, Result};
use rusqlite::params;
use serde_json::{Value, json};
use std::path::Path;

pub struct Arr {
    pub id: String,
    pub name: String,
    pub sonarr: bool,
    url: String,
    key: String,
}

fn extra(db: &Db) -> Vec<String> {
    db.get("arrs")
        .split(',')
        .map(str::trim)
        .filter(|s| s.starts_with("sonarr") || s.starts_with("radarr"))
        .map(Into::into)
        .collect()
}
/// Everything that has a place in Settings, set up or not, Sonarr first.
pub fn ids(db: &Db) -> Vec<String> {
    let mut v = vec!["sonarr".to_string(), "radarr".into()];
    v.extend(extra(db));
    v.sort_by_key(|i| !i.starts_with("sonarr"));
    v
}
pub fn usual_name(id: &str) -> String {
    let (k, n) = id.split_at(6);
    format!(
        "{}{}",
        if k == "sonarr" { "Sonarr" } else { "Radarr" },
        if n.is_empty() {
            String::default()
        } else {
            format!(" {n}")
        }
    )
}
pub fn name(db: &Db, id: &str) -> String {
    let n = db.get(&format!("{id}_name"));
    if n.is_empty() { usual_name(id) } else { n }
}
/// Whether a setting is one of the keys, so a new one is worth looking titles up for.
pub fn is_key(k: &str) -> bool {
    (k.starts_with("sonarr") || k.starts_with("radarr")) && k.ends_with("_key")
}

/// Whether a key sent to this address can be read on the way: no encryption, and not this PC, the network at home or a private network such as Tailscale's.
pub fn exposed(url: &str) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    let Some(u) = url
        .trim()
        .parse::<ureq::http::Uri>()
        .ok()
        .filter(|u| u.scheme_str() == Some("http"))
    else {
        return false;
    };
    let h = u
        .host()
        .unwrap_or("")
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_lowercase();
    let four = |a: Ipv4Addr| {
        a.is_loopback()
            || a.is_private()
            || a.is_link_local()
            || (a.octets()[0] == 100 && (64..128).contains(&a.octets()[1]))
    };
    !match h.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => four(a),
        Ok(IpAddr::V6(a)) => {
            a.is_loopback()
                || a.is_unique_local()
                || a.is_unicast_link_local()
                || a.to_ipv4_mapped().is_some_and(four)
        }
        // A name without a dot only works at home, and so do these endings.
        Err(_) => {
            !h.contains('.')
                || [
                    ".localhost",
                    ".local",
                    ".lan",
                    ".home",
                    ".home.arpa",
                    ".internal",
                    ".localdomain",
                    ".fritz.box",
                    ".ts.net",
                ]
                .iter()
                .any(|e| h.ends_with(e))
        }
    }
}

/// Makes room for one more and returns its id.
pub fn add(db: &Db, kind: &str) -> Result<String> {
    let mut v = extra(db);
    let id = (2..)
        .map(|n| format!("{kind}{n}"))
        .find(|i| !v.contains(i))
        .unwrap_or_default();
    v.push(id.clone());
    db.put("arrs", &v.join(","))?;
    Ok(id)
}
/// Takes one out of Settings. Its titles keep their details.
pub fn remove(db: &Db, id: &str) -> Result<()> {
    let mut v = extra(db);
    v.retain(|i| i != id);
    db.put("arrs", &v.join(","))?;
    let c = db.lock();
    for k in ["url", "key", "name"] {
        c.execute("DELETE FROM settings WHERE k=?1", [format!("{id}_{k}")])?;
    }
    c.execute("UPDATE entries SET arr='',arr_item=0 WHERE arr=?1", [id])?;
    Ok(())
}
/// The ones with an address and a key.
pub fn all(db: &Db) -> Vec<Arr> {
    ids(db).iter().filter_map(|i| Arr::new(db, i)).collect()
}

fn low(p: &str) -> String {
    p.to_lowercase().replace('/', "\\")
}
/// The item whose folder holds this file.
pub fn owner<'a>(list: &'a [Value], file: &Path) -> Option<&'a Value> {
    let f = low(&file.to_string_lossy());
    list.iter().find(|x| {
        x["path"]
            .as_str()
            .is_some_and(|p| f.starts_with(&format!("{}\\", low(p).trim_end_matches('\\'))))
    })
}

/// It answers with a redirect to another machine, which gets neither the key nor the change.
#[derive(Debug)]
pub struct Elsewhere {
    name: String,
    to: String,
}
impl std::fmt::Display for Elsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} answers from another address ({}). If that's right, use it in Settings",
            self.name, self.to
        )
    }
}
impl std::error::Error for Elsewhere {}
type Answer = std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>;

/// Where a redirect leads, as long as it stays on the same machine and doesn't give up encryption: the key and a change go nowhere else.
fn onward(from: &str, to: &str) -> Option<String> {
    let host = |u: &str| {
        u.parse::<ureq::http::Uri>()
            .ok()?
            .host()
            .map(str::to_lowercase)
    };
    let safe = |u: &str| {
        u.get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
    };
    let start = from.find("://")? + 3;
    let end = from[start..].find('/').map_or(from.len(), |i| start + i);
    let url = if to.starts_with('/') && !to.starts_with("//") {
        format!("{}{to}", &from[..end])
    } else {
        to.to_string()
    };
    if host(&url)? != host(from)? || (safe(from) && !safe(&url)) {
        return None;
    }
    // What was asked for has to arrive too, such as which show it is about, or not to move or delete any files.
    Some(match from.split_once('?') {
        Some((_, q)) if !url.contains('?') => format!("{url}?{q}"),
        _ => url,
    })
}

impl Arr {
    pub fn new(db: &Db, id: &str) -> Option<Self> {
        let (url, key) = (db.get(&format!("{id}_url")), db.get(&format!("{id}_key")));
        (!url.is_empty() && !key.is_empty()).then(|| Self {
            id: id.into(),
            name: name(db, id),
            sonarr: id.starts_with("sonarr"),
            url: url.trim_end_matches('/').into(),
            key,
        })
    }
    fn get(&self, p: &str) -> Result<Value> {
        let r = self
            .ask(p, |u| {
                HTTP.get(u)
                    .config()
                    .max_redirects(0)
                    .build()
                    .header("X-Api-Key", &self.key)
                    .call()
            })
            .and_then(|mut r| Ok(r.body_mut().read_json()?));
        r.map_err(|e| {
            if e.is::<Elsewhere>() {
                e
            } else {
                e.context(format!("{} did not answer", self.name))
            }
        })
    }
    fn change(&self, p: &str, send: impl Fn(&str) -> Answer) -> Result<()> {
        self.ask(p, send).map(|_| ())
    }
    /// Sends a request. With a URL base set there (such as `/sonarr`), an address without it is answered with a redirect. The HTTP library would follow one to any machine, with the key, and only for reading.
    fn ask(
        &self,
        p: &str,
        send: impl Fn(&str) -> Answer,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let mut url = format!("{}/api/v3/{p}", self.url);
        for _ in 0..4 {
            let r = send(&url)?;
            if !r.status().is_redirection() {
                return Ok(r);
            }
            let to = r
                .headers()
                .get("location")
                .and_then(|l| l.to_str().ok())
                .unwrap_or("");
            url = onward(&url, to).ok_or_else(|| Elsewhere {
                name: self.name.clone(),
                to: to.into(),
            })?;
        }
        anyhow::bail!("{} keeps pointing to another address", self.name)
    }
    pub fn test(&self) -> Result<String> {
        Ok(s(&self.get("system/status")?["version"]))
    }
    pub fn list(&self) -> Result<Vec<Value>> {
        Ok(self
            .get(if self.sonarr { "series" } else { "movie" })?
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
    /// This title here: by its folder, or by the number noted earlier if the folder has moved since.
    fn item<'a>(&self, list: &'a [Value], e: &Entry, file: &Path) -> Option<&'a Value> {
        owner(list, file).or_else(|| {
            (e.arr == self.id && e.arr_item > 0)
                .then(|| {
                    list.iter()
                        .find(|v| v["id"].as_i64() == Some(e.arr_item) && self.alike(v, e))
                })
                .flatten()
        })
    }
    fn alike(&self, v: &Value, e: &Entry) -> bool {
        let id = if self.sonarr {
            e.tvdb.is_some() && v["tvdbId"].as_i64() == e.tvdb
        } else {
            e.tmdb.is_some() && v["tmdbId"].as_i64() == e.tmdb
        };
        id || crate::library::parse::key(v["title"].as_str().unwrap_or(""))
            == crate::library::parse::key(&e.title)
    }
    pub fn episodes(&self, id: &str) -> Result<Vec<Ep>> {
        Ok(self
            .get(&format!("episode?seriesId={id}"))?
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| Ep {
                season: e["seasonNumber"].as_i64().unwrap_or(0) as i32,
                episode: e["episodeNumber"].as_i64().unwrap_or(0) as i32,
                title: s(&e["title"]),
                plot: s(&e["overview"]),
                aired: s(&e["airDate"]),
                at: crate::online::meta::moment(&e["airDateUtc"]),
            })
            .collect())
    }
    pub fn meta(&self, v: &Value) -> Result<Meta> {
        let img = |t: &str| {
            v["images"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|i| i["coverType"] == t)
                .map(|i| s(&i["remoteUrl"]))
                .unwrap_or_default()
        };
        let r = &v["ratings"];
        let id = v["id"].to_string();
        Ok(Meta {
            provider: if self.sonarr { "Sonarr" } else { "Radarr" }.into(),
            title: s(&v["title"]),
            year: year(&v["year"]),
            plot: s(&v["overview"]),
            genres: names(&v["genres"], "", 4),
            status: s(&v["status"]),
            rating: r["value"]
                .as_f64()
                .or(r["tmdb"]["value"].as_f64())
                .or(r["imdb"]["value"].as_f64())
                .filter(|x| *x > 0.0),
            poster: img("poster"),
            backdrop: img("fanart"),
            tvdb: v["tvdbId"].as_i64(),
            tmdb: v["tmdbId"].as_i64().filter(|x| *x > 0),
            imdb: s(&v["imdbId"]),
            episodes: if self.sonarr {
                self.episodes(&id)?
            } else {
                vec![]
            },
            id,
            ..Default::default()
        })
    }
    /// Removes the title from Sonarr/Radarr without touching files; Vitrine has already recycled them.
    pub fn forget(&self, id: i64) -> Result<()> {
        self.change(
            &format!(
                "{}/{id}?deleteFiles=false",
                if self.sonarr { "series" } else { "movie" }
            ),
            |u| {
                HTTP.delete(u)
                    .config()
                    .max_redirects(0)
                    .build()
                    .header("X-Api-Key", &self.key)
                    .call()
            },
        )
    }
    /// Tells it that a title's folder is somewhere else now. The files are there already, so it must not move any itself.
    pub fn repath(&self, id: i64, from: &str, to: &str) -> Result<()> {
        let p = format!("{}/{id}", if self.sonarr { "series" } else { "movie" });
        let mut v = self.get(&p)?;
        let has = s(&v["path"]);
        let bare = |p: &str| low(p).trim_end_matches('\\').to_string();
        if bare(&has) != bare(to) {
            if bare(&has) != bare(from) {
                anyhow::bail!("{} has it in {has} by now", self.name);
            }
            v["path"] = to.into();
            let body = v.to_string();
            self.change(&format!("{p}?moveFiles=false"), |u| {
                HTTP.put(u)
                    .config()
                    .max_redirects(0)
                    .build()
                    .header("X-Api-Key", &self.key)
                    .header("Content-Type", "application/json")
                    .send(body.as_str())
            })
            .with_context(|| format!("{} did not accept it", self.name))?;
            let now = s(&self.get(&p)?["path"]);
            if bare(&now) != bare(to) {
                anyhow::bail!("{} still has it in {now}", self.name);
            }
        }
        self.rescan(id)
    }
    pub fn rescan(&self, id: i64) -> Result<()> {
        let command: Value = if self.sonarr {
            json!({"name": "RescanSeries", "seriesId": id})
        } else {
            json!({"name": "RescanMovie", "movieId": id})
        };
        let body = command.to_string();
        self.change("command", |u| {
            HTTP.post(u)
                .config()
                .max_redirects(0)
                .build()
                .header("X-Api-Key", &self.key)
                .header("Content-Type", "application/json")
                .send(body.as_str())
        })
    }
}

/// A title as one Sonarr or Radarr has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Home {
    pub arr: String,
    pub name: String,
    pub item: i64,
    pub path: String,
}
/// Does something with a title in every Sonarr and Radarr that manages it, and returns their names. One that doesn't answer is only a problem if no other knows the title.
pub fn each(
    db: &Db,
    e: &Entry,
    file: &Path,
    f: impl Fn(&Arr, i64) -> Result<()>,
) -> Result<Vec<String>> {
    Ok(homes(db, e, file, f)?.into_iter().map(|h| h.name).collect())
}
pub fn homes(
    db: &Db,
    e: &Entry,
    file: &Path,
    f: impl Fn(&Arr, i64) -> Result<()>,
) -> Result<Vec<Home>> {
    let (mut done, mut silent): (Vec<Home>, _) = (vec![], None);
    for a in all(db) {
        let list = match a.list() {
            Ok(l) => l,
            Err(x) => {
                crate::note(&format!("{x:#}"));
                silent.get_or_insert(x);
                continue;
            }
        };
        if let Some((id, v)) = a
            .item(&list, e, file)
            .and_then(|v| Some((v["id"].as_i64()?, v)))
        {
            f(&a, id)?;
            done.push(Home {
                arr: a.id.clone(),
                name: a.name.clone(),
                item: id,
                path: s(&v["path"]),
            });
        }
    }
    match silent {
        Some(x) if done.is_empty() || e.arr_silent(&done) => Err(x),
        _ => Ok(done),
    }
}
impl Entry {
    /// The one that is noted as managing this title is not among those that answered.
    fn arr_silent(&self, done: &[Home]) -> bool {
        !self.arr.is_empty() && !done.iter().any(|h| h.arr == self.arr)
    }
}

/// Lists fetched once per matching run.
#[derive(Default)]
pub struct Session {
    lists: Vec<(Arr, Vec<Value>)>,
}
impl Session {
    pub fn new(db: &Db) -> Self {
        Self {
            lists: all(db)
                .into_iter()
                .filter_map(|a| match a.list() {
                    Ok(l) => Some((a, l)),
                    Err(e) => {
                        crate::note(&format!("{e:#}"));
                        None
                    }
                })
                .collect(),
        }
    }
    /// Who manages the title this file belongs to. If several do, the one noted before.
    pub fn owner(&self, e: &Entry, file: &Path) -> Option<(&Arr, &Value)> {
        let mut v: Vec<(&Arr, &Value)> = self
            .lists
            .iter()
            .filter_map(|(a, l)| Some((a, owner(l, file)?)))
            .collect();
        v.sort_by_key(|x| x.0.id != e.arr);
        v.into_iter().next()
    }
    /// The title in the Sonarr it was matched with, even if its folder has moved. Says so if that one isn't answering.
    pub fn known(&self, db: &Db, e: &Entry) -> Result<Option<(&Arr, &Value)>> {
        let file = db
            .files(e.id)?
            .first()
            .map(|f| f.path())
            .unwrap_or_default();
        if let Some(x) = self
            .lists
            .iter()
            .filter(|(a, _)| a.sonarr)
            .find_map(|(a, l)| Some((a, a.item(l, e, &file)?)))
        {
            return Ok(Some(x));
        }
        if self.lists.iter().filter(|(a, _)| a.sonarr).count()
            < all(db).iter().filter(|a| a.sonarr).count()
        {
            anyhow::bail!("Sonarr did not answer");
        }
        Ok(None)
    }
    /// Notes for every title which Sonarr or Radarr manages it, as their numbers overlap.
    pub fn note(&self, db: &Db) -> Result<()> {
        if self.lists.is_empty() {
            return Ok(());
        }
        for e in db.entries(None)? {
            let Some(f) = db.files(e.id)?.into_iter().next() else {
                continue;
            };
            let Some((a, v)) = self.owner(&e, &f.path()) else {
                continue;
            };
            let id = v["id"].as_i64().unwrap_or(0);
            if e.arr != a.id || e.arr_item != id {
                db.lock().execute(
                    "UPDATE entries SET arr=?2,arr_item=?3 WHERE id=?1",
                    params![e.id, a.id, id],
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};
    /// Reads a whole request. Closing a connection with some of it unread would break it off before the answer arrives.
    fn asked_for(c: &mut std::net::TcpStream) -> String {
        let mut b = [0u8; 4096];
        let mut r = String::default();
        loop {
            let n = c.read(&mut b).unwrap();
            r += &String::from_utf8_lossy(&b[..n]);
            if n == 0 {
                return r;
            }
            if let Some((h, body)) = r.split_once("\r\n\r\n") {
                let len = h
                    .to_lowercase()
                    .split_once("content-length: ")
                    .and_then(|x| x.1.lines().next()?.parse::<usize>().ok())
                    .unwrap_or(0);
                if body.len() >= len {
                    return r;
                }
            }
        }
    }
    /// A stand-in for one Sonarr that manages one show, and writes down what it is asked to change. `deaf`: it accepts nothing new.
    pub fn stand_in(
        id: i64,
        title: &'static str,
        path: &str,
        deaf: bool,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        stand_in_at("", id, title, path, deaf)
    }
    /// The same with a URL base. Like the real one it answers an address without the base with a redirect to the one with it.
    pub fn stand_in_at(
        base: &'static str,
        id: i64,
        title: &'static str,
        path: &str,
        deaf: bool,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        let mut show = json!({"id": id, "title": title, "path": path, "monitored": true, "tags": [4, 9], "seasons": [{"seasonNumber": 1, "monitored": false}]});
        std::thread::spawn(move || {
            for c in l.incoming() {
                let mut c = c.unwrap();
                let r = asked_for(&mut c);
                let line = r.lines().next().unwrap_or("").to_string();
                let asked = line.split(' ').nth(1).unwrap_or("");
                if !asked.starts_with(base) {
                    let _ = c.write_all(format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {base}{asked}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
                    continue;
                }
                let sent = r
                    .split_once("\r\n\r\n")
                    .map(|x| x.1.to_string())
                    .unwrap_or_default();
                if !line.starts_with("GET") {
                    g.lock().unwrap().push(format!("{line}|{sent}"));
                }
                assert!(r.to_lowercase().contains("x-api-key: k"), "{r}");
                if !sent.is_empty() {
                    assert!(r.to_lowercase().contains("content-type: application/json"));
                }
                let no = deaf && line.starts_with("PUT");
                if line.starts_with("PUT") && !no {
                    show = serde_json::from_str(&sent).unwrap();
                }
                let body = if line.contains("/series ") {
                    json!([show]).to_string()
                } else if line.contains(&format!("/series/{id}")) {
                    show.to_string()
                } else {
                    "[]".into()
                };
                let _ = c.write_all(format!("HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", if no { "400 Bad Request" } else { "200 OK" }, body.len()).as_bytes());
            }
        });
        (url, got)
    }
    #[test]
    fn knows_where_a_key_could_be_read() {
        for u in [
            "http://sonarr.example.com",
            "http://example.com:8989/sonarr",
            "http://8.8.8.8:8989",
            "HTTP://172.32.0.1",
            "http://[2001:db8::1]:8989",
        ] {
            assert!(exposed(u), "{u}");
        }
        for u in [
            "https://sonarr.example.com",
            "http://localhost:8989",
            "http://192.168.0.4:8989",
            "http://10.1.2.3",
            "http://172.20.0.2",
            "http://127.0.0.1",
            "http://100.100.1.2:7878",
            "http://[::1]:8989",
            "http://[fd12::1]",
            "http://nas:8989",
            "http://nas.local/sonarr",
            "http://nas.fritz.box",
            "",
            "nas:8989",
        ] {
            assert!(!exposed(u), "{u}");
        }
    }
    #[test]
    fn owner_is_the_exact_folder() {
        let l = vec![
            json!({"id":1,"path":"D:\\Shows\\Far"}),
            json!({"id":2,"path":"D:\\Shows\\Far Coast"}),
        ];
        assert_eq!(
            owner(&l, Path::new(r"d:\shows\Far Coast\Season 01\a.mkv")).unwrap()["id"],
            2
        );
    }
    /// The address in Settings lacks the URL base: reading always worked, but no change ever arrived.
    #[test]
    fn changes_arrive_despite_a_url_base() {
        let (url, got) = stand_in_at("/sonarr", 7, "Harbour", r"D:\TV\Harbour", false);
        let a = Arr {
            id: "sonarr".into(),
            name: "Sonarr".into(),
            sonarr: true,
            url,
            key: "k".into(),
        };
        a.test().unwrap();
        assert!(a.episodes("7").unwrap().is_empty());
        a.repath(7, r"D:\TV\Harbour", r"E:\TV\Harbour").unwrap();
        assert_eq!(a.list().unwrap()[0]["path"], r"E:\TV\Harbour");
        a.forget(7).unwrap();
        let g = got.lock().unwrap().clone();
        assert_eq!(g.len(), 3, "{g:?}");
        assert!(
            g[0].starts_with("PUT /sonarr/api/v3/series/7?moveFiles=false HTTP")
                && g[0].contains(r#""tags":[4,9]"#)
        );
        assert!(
            g[1].starts_with("POST /sonarr/api/v3/command HTTP")
                && g[1].contains(r#""seriesId":7"#)
        );
        assert!(g[2].starts_with("DELETE /sonarr/api/v3/series/7?deleteFiles=false HTTP"));
    }
    /// Neither reading nor a change takes the key to another machine.
    #[test]
    fn the_key_stays_on_the_same_machine() {
        let other = std::net::TcpListener::bind("127.0.0.2:0").unwrap();
        other.set_nonblocking(true).unwrap();
        let to = format!("http://{}", other.local_addr().unwrap());
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming() {
                let mut c = c.unwrap();
                asked_for(&mut c);
                let _ = c.write_all(format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {to}/api/v3/series\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
            }
        });
        let a = Arr {
            id: "sonarr".into(),
            name: "Sonarr".into(),
            sonarr: true,
            url,
            key: "k".into(),
        };
        for e in [
            a.test().unwrap_err(),
            a.list().unwrap_err(),
            a.episodes("7").unwrap_err(),
            a.rescan(7).unwrap_err(),
            a.forget(7).unwrap_err(),
        ] {
            assert!(e.is::<Elsewhere>(), "{e:#}");
            assert!(
                e.to_string()
                    .starts_with("Sonarr answers from another address (http://127.0.0.2:")
            );
        }
        assert!(
            other.accept().is_err(),
            "something was sent to the other machine"
        );
    }
    #[test]
    fn a_change_stays_on_the_same_machine() {
        let from = "http://pc:8989/api/v3/series/7?moveFiles=false";
        let ok = |to: &str, is: &str| assert_eq!(onward(from, to).as_deref(), Some(is));
        ok(
            "/sonarr/api/v3/series/7?moveFiles=false",
            "http://pc:8989/sonarr/api/v3/series/7?moveFiles=false",
        );
        ok(
            "/sonarr/api/v3/series/7",
            "http://pc:8989/sonarr/api/v3/series/7?moveFiles=false",
        );
        ok(
            "https://PC/api/v3/series/7",
            "https://PC/api/v3/series/7?moveFiles=false",
        );
        for to in [
            "",
            "http://elsewhere:8989/api/v3/series/7",
            "//elsewhere/api",
            "http://pc.elsewhere/api",
        ] {
            assert!(onward(from, to).is_none(), "{to}");
        }
        let from = "https://pc/api/v3/episode?seriesId=7";
        assert_eq!(
            onward(from, "/sonarr/api/v3/episode").as_deref(),
            Some("https://pc/sonarr/api/v3/episode?seriesId=7")
        );
        assert!(onward(from, "http://pc/api/v3/episode").is_none());
    }
    #[test]
    fn older_settings_carry_over_and_more_can_be_added() {
        let d = std::env::temp_dir().join(format!("vitrine-arrs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = Db::open(&d.join("v.db")).unwrap();
        db.put("sonarr_key", "old").unwrap();
        let v = all(&db);
        assert_eq!(
            (
                v.len(),
                v[0].name.as_str(),
                v[0].url.as_str(),
                v[0].key.as_str()
            ),
            (1, "Sonarr", "http://localhost:8989", "old")
        );
        assert_eq!(
            (
                add(&db, "sonarr").unwrap(),
                add(&db, "radarr").unwrap(),
                add(&db, "sonarr").unwrap()
            ),
            ("sonarr2".into(), "radarr2".into(), "sonarr3".into())
        );
        db.put("sonarr3_url", "http://localhost:9").unwrap();
        db.put("sonarr3_key", "x").unwrap();
        db.put("sonarr3_name", "Anime").unwrap();
        assert_eq!(
            ids(&db),
            ["sonarr", "sonarr2", "sonarr3", "radarr", "radarr2"]
        );
        assert_eq!(
            all(&db).iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
            ["Sonarr", "Anime"]
        );
        remove(&db, "sonarr2").unwrap();
        assert_eq!(add(&db, "sonarr").unwrap(), "sonarr2");
        remove(&db, "sonarr3").unwrap();
        assert_eq!(
            (all(&db).len(), db.get("sonarr3_key")),
            (1, String::default())
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
    /// Two Sonarrs that both have a number 7: each title's rescan and removal reach the one that has it, also after the folder moved.
    #[test]
    fn the_right_one_is_reached() {
        let d = std::env::temp_dir().join(format!("vitrine-two-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let lib = d.join("TV");
        for t in ["Harbour", "Lantern"] {
            std::fs::create_dir_all(lib.join(t)).unwrap();
            std::fs::write(lib.join(t).join(format!("{t} - S01E01.mkv")), t).unwrap();
        }
        let db = Db::open(&d.join("v.db")).unwrap();
        let t = db.add_tab("TV", "shows").unwrap();
        db.add_folder(t, lib.to_str().unwrap(), 0, "").unwrap();
        crate::library::scan::scan(&db, None, |_| {}).unwrap();
        let (one, a) = stand_in(7, "Harbour", lib.join("Harbour").to_str().unwrap(), false);
        let (two, b) = stand_in(7, "Lantern", lib.join("Lantern").to_str().unwrap(), false);
        db.put("sonarr_url", &one).unwrap();
        db.put("sonarr_key", "k").unwrap();
        let id = add(&db, "sonarr").unwrap();
        db.put(&format!("{id}_url"), &two).unwrap();
        db.put(&format!("{id}_key"), "k").unwrap();
        Session::new(&db).note(&db).unwrap();
        let find = |t: &str| {
            db.entries(None)
                .unwrap()
                .into_iter()
                .find(|e| e.title == t)
                .unwrap()
        };
        let (h, l) = (find("Harbour"), find("Lantern"));
        assert_eq!(
            (h.arr.as_str(), h.arr_item, l.arr.as_str(), l.arr_item),
            ("sonarr", 7, "sonarr2", 7)
        );
        assert_eq!(
            each(&db, &l, &lib.join(r"Lantern\x.mkv"), |a, i| a.rescan(i)).unwrap(),
            ["Sonarr 2"]
        );
        assert!(a.lock().unwrap().is_empty());
        assert!(
            b.lock().unwrap()[0].contains(r#""seriesId":7"#)
                && b.lock().unwrap()[0].contains("RescanSeries")
        );
        // Its path there is out of date, but the number and the name still fit.
        assert_eq!(
            each(&db, &h, Path::new(r"G:\TV\Harbour\x.mkv"), |a, i| a
                .forget(i))
            .unwrap(),
            ["Sonarr"]
        );
        assert!(a.lock().unwrap()[0].starts_with("DELETE /api/v3/series/7?deleteFiles=false"));
        assert_eq!(b.lock().unwrap().len(), 1);
        assert!(
            each(
                &db,
                &Entry {
                    title: "Other".into(),
                    ..Default::default()
                },
                Path::new(r"G:\x.mkv"),
                |_, _| Ok(())
            )
            .unwrap()
            .is_empty()
        );
        // The one that manages it is off, so this is not "nobody manages it".
        db.put("sonarr_url", "http://127.0.0.1:9").unwrap();
        assert!(each(&db, &h, Path::new(r"G:\TV\Harbour\x.mkv"), |_, _| Ok(())).is_err());
        assert_eq!(
            each(&db, &l, &lib.join(r"Lantern\x.mkv"), |_, _| Ok(())).unwrap(),
            ["Sonarr 2"]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(d);
    }
}
