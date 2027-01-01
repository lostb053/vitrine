//! Questions to the services that know titles: no faster than each allows, and it always says whether an answer came at all.
use crate::online::meta::HTTP;
use anyhow::{Result, anyhow};
use serde_json::Value;
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use ureq::Body;
use ureq::http::Response;

/// How many questions a service takes in how much time. AniList says 90 a minute, and has allowed only 30 for a long time.
fn allowed(host: &str) -> (usize, Duration) {
    match host {
        "graphql.anilist.co" => (28, Duration::from_secs(60)),
        "api.tvmaze.com" => (18, Duration::from_secs(10)),
        _ => (30, Duration::from_secs(1)),
    }
}
/// Kept free of what runs in the background, for when somebody picks a match and waits for it.
const SPARE: usize = 6;

#[derive(Default)]
struct Host {
    asked: VecDeque<Instant>,
    /** It said to come back then. */
    shut: Option<Instant>,
    /** It couldn't be reached, so the background leaves it alone until then. */
    away: Option<Instant>,
}
static HOSTS: parking_lot::Mutex<Option<HashMap<String, Host>>> = parking_lot::Mutex::new(None);
fn with<R>(host: &str, f: impl FnOnce(&mut Host) -> R) -> R {
    f(HOSTS
        .lock()
        .get_or_insert_default()
        .entry(host.into())
        .or_default())
}

thread_local! { static WAITED_FOR: Cell<bool> = const { Cell::new(false) }; }
/// Somebody is waiting for what is asked in here, so it goes first and gives up sooner.
pub fn first<R>(f: impl FnOnce() -> R) -> R {
    let was = WAITED_FOR.replace(true);
    let r = f();
    WAITED_FOR.set(was);
    r
}

/// The service didn't answer, so nothing is known: neither that a title exists nor that it doesn't.
#[derive(Debug)]
pub struct Silent(pub String);
impl std::fmt::Display for Silent {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Silent {}
/// Whether this error means "ask again later". A service that says it doesn't have something did answer.
pub fn is_silence(e: &anyhow::Error) -> bool {
    e.chain()
        .any(|x| x.is::<Silent>() || x.is::<std::io::Error>())
        || e.chain().any(|x| {
            x.downcast_ref::<ureq::Error>()
                .is_some_and(|u| !matches!(u, ureq::Error::StatusCode(400 | 401 | 404 | 410 | 422)))
        })
}

/// How long to wait before this service may be asked, or None if it may be asked now.
fn wait(h: &mut Host, limit: (usize, Duration), first: bool, now: Instant) -> Option<Duration> {
    if let Some(t) = h.shut.filter(|t| *t > now) {
        return Some(t - now);
    }
    h.shut = None;
    while h
        .asked
        .front()
        .is_some_and(|t| now.duration_since(*t) >= limit.1)
    {
        h.asked.pop_front();
    }
    let room = if first { limit.0 } else { limit.0 - SPARE };
    if h.asked.len() < room {
        h.asked.push_back(now);
        return None;
    }
    Some(limit.1 - now.duration_since(h.asked[h.asked.len() - room]))
}
fn turn(host: &str) -> Result<()> {
    let first = WAITED_FOR.get();
    let patience = Duration::from_secs(if first { 15 } else { 180 });
    let begun = Instant::now();
    loop {
        let now = Instant::now();
        if !first && with(host, |h| h.away.is_some_and(|t| t > now)) {
            return Err(anyhow!(Silent(format!(
                "{host} can't be reached right now"
            ))));
        }
        let Some(w) = with(host, |h| wait(h, allowed(host), first, now)) else {
            return Ok(());
        };
        if begun.elapsed() + w > patience {
            return Err(anyhow!(Silent(format!(
                "{host} takes no more questions right now"
            ))));
        }
        std::thread::sleep(w + Duration::from_millis(20));
    }
}

/// Sends a question when it's its turn. If the service asks for a pause, it waits as long as it says and asks again.
fn ask(url: &str, send: impl Fn() -> Result<Response<Body>, ureq::Error>) -> Result<Value> {
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    for _ in 0..3 {
        turn(&host)?;
        let mut r = match send() {
            Ok(r) => r,
            Err(e) => {
                with(&host, |h| {
                    h.away = Some(Instant::now() + Duration::from_secs(60))
                });
                return Err(anyhow!(e).context(Silent(format!("{host} did not answer"))));
            }
        };
        with(&host, |h| h.away = None);
        let code = r.status().as_u16();
        if matches!(code, 429 | 503) {
            let pause = r
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(30)
                .clamp(1, 3600);
            with(&host, |h| {
                h.shut = Some(Instant::now() + Duration::from_secs(pause))
            });
            continue;
        }
        if !(200..300).contains(&code) {
            return Err(anyhow!(ureq::Error::StatusCode(code)));
        }
        return r
            .body_mut()
            .read_json()
            .map_err(|e| anyhow!(e).context(Silent(format!("the answer of {host} was cut off"))));
    }
    Err(anyhow!(Silent(format!("{host} asked for a pause"))))
}
pub fn get(url: &str, q: &[(&str, &str)], h: &[(&str, &str)]) -> Result<Value> {
    ask(url, || {
        let mut r = HTTP.get(url);
        for (k, v) in q {
            r = r.query(*k, *v);
        }
        for (k, v) in h {
            r = r.header(*k, *v);
        }
        r.config().http_status_as_error(false).build().call()
    })
}
pub fn post(url: &str, body: &Value) -> Result<Value> {
    ask(url, || {
        HTTP.post(url)
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(body)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    /// A stand-in service that gives these answers in turn.
    fn service(answers: Vec<&'static str>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}/x", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for a in answers {
                let Ok((mut c, _)) = l.accept() else { return };
                let mut b = [0; 4096];
                let _ = c.read(&mut b);
                let (head, body) = a.split_once('|').unwrap();
                let _ = c.write_all(
                    format!(
                        "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        at
    }
    #[test]
    fn a_pause_is_kept_and_then_it_asks_again() {
        let u = service(vec![
            "429 Too Many Requests\r\nRetry-After: 1|",
            "200 OK|{\"ok\":1}",
        ]);
        let t = Instant::now();
        assert_eq!(get(&u, &[], &[]).unwrap()["ok"], 1);
        assert!(t.elapsed() >= Duration::from_secs(1));
    }
    #[test]
    fn silence_is_not_an_answer() {
        let e = get(&service(vec!["404 Not Found|"]), &[], &[]).unwrap_err();
        assert!(!is_silence(&e) && matches!(e.downcast_ref(), Some(ureq::Error::StatusCode(404))));
        assert!(is_silence(
            &get(&service(vec!["500 Oops|"]), &[], &[]).unwrap_err()
        ));
        assert!(is_silence(
            &get(&service(vec!["200 OK|not json"]), &[], &[]).unwrap_err()
        ));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = format!("http://{}/x", l.local_addr().unwrap());
        drop(l);
        assert!(is_silence(&get(&gone, &[], &[]).unwrap_err()));
        let t = Instant::now();
        assert!(
            is_silence(&get(&gone, &[], &[]).unwrap_err())
                && t.elapsed() < Duration::from_millis(500)
        );
    }
    #[test]
    fn no_faster_than_allowed() {
        let (mut h, limit, now) = (
            Host::default(),
            (10, Duration::from_secs(60)),
            Instant::now(),
        );
        for _ in 0..4 {
            assert_eq!(wait(&mut h, limit, false, now), None);
        }
        assert_eq!(wait(&mut h, limit, false, now), Some(limit.1));
        for _ in 0..6 {
            assert_eq!(wait(&mut h, limit, true, now), None);
        }
        assert_eq!(
            wait(&mut h, limit, true, now + Duration::from_secs(20)),
            Some(Duration::from_secs(40))
        );
        assert_eq!(wait(&mut h, limit, false, now + limit.1), None);
    }
}
