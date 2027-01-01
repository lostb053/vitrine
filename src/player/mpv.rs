//! Runs mpv as a child process and talks to it over its JSON pipe.
//!
//! Two connections are used on purpose: a Windows pipe handle opened for blocking I/O cannot be
//! written while a read is pending, so one connection only listens and the other does request/reply.
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub enum Event {
    Prop(String, Value),
    Message(Vec<String>),
    StartFile,
    FileLoaded,
    /// A picture is on screen, at the start or after a jump.
    Shown,
    EndFile(String),
    Gone,
}

struct Rpc {
    w: File,
    r: BufReader<File>,
    id: u64,
}

#[derive(Clone)]
pub struct Mpv {
    rpc: Arc<Mutex<Rpc>>,
    child: Arc<Mutex<Child>>,
}

fn connect(pipe: &str, child: &mut Child, wait: Duration) -> Result<File> {
    let t = Instant::now();
    loop {
        match OpenOptions::new().read(true).write(true).open(pipe) {
            Ok(f) => return Ok(f),
            Err(e) => {
                if let Some(s) = child.try_wait()? {
                    bail!("mpv closed while starting ({s})");
                }
                if t.elapsed() > wait {
                    return Err(e).context("mpv did not open its control pipe");
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    }
}

const OBSERVED: &[&str] = &[
    "path",
    "time-pos",
    "duration",
    "pause",
    "eof-reached",
    "fullscreen",
    "playlist-pos",
    "speed",
    "idle-active",
];

impl Mpv {
    pub fn start(
        exe: &Path,
        config: &Path,
        wid: Option<isize>,
        extra: &[String],
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Result<Self> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!(r"\\.\pipe\vitrine-{}-{n}", std::process::id());
        let mut cmd = Command::new(exe);
        cmd.arg(format!("--config-dir={}", config.display()))
            .arg(format!("--input-ipc-server={name}"))
            .args([
                "--idle=yes",
                "--force-window=yes",
                "--keep-open=no",
                "--pause=no",
                "--border=no",
                "--terminal=no",
            ]);
        if let Some(w) = wid {
            cmd.arg(format!("--wid={w}"));
        }
        cmd.args(extra).creation_flags(NO_WINDOW);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("could not start {}", exe.display()))?;
        crate::system::win::adopt(&child);

        let ev = connect(&name, &mut child, Duration::from_secs(10))?;
        let mut evw = ev.try_clone()?;
        for (i, p) in OBSERVED.iter().enumerate() {
            writeln!(
                evw,
                "{}",
                json!({"command": ["observe_property", i + 1, p]})
            )?;
        }
        let rpcf = connect(&name, &mut child, Duration::from_secs(3))?;
        let mut rpc = Rpc {
            w: rpcf.try_clone()?,
            r: BufReader::new(rpcf),
            id: 0,
        };
        rpc.call(json!(["disable_event", "all"]))?;

        std::thread::Builder::new()
            .name("mpv-events".into())
            .spawn(move || {
                let mut r = BufReader::new(ev);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match r.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        _ => {}
                    }
                    let Ok(v) = serde_json::from_slice::<Value>(&buf) else {
                        continue;
                    };
                    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
                    match v["event"].as_str() {
                        Some("property-change") => {
                            on_event(Event::Prop(s("name"), v["data"].clone()))
                        }
                        Some("client-message") => on_event(Event::Message(
                            v["args"]
                                .as_array()
                                .map(|a| {
                                    a.iter()
                                        .map(|x| x.as_str().unwrap_or("").to_string())
                                        .collect()
                                })
                                .unwrap_or_default(),
                        )),
                        Some("start-file") => on_event(Event::StartFile),
                        Some("file-loaded") => on_event(Event::FileLoaded),
                        Some("playback-restart") => on_event(Event::Shown),
                        Some("end-file") => on_event(Event::EndFile(s("reason"))),
                        _ => {}
                    }
                }
                on_event(Event::Gone);
            })?;
        Ok(Self {
            rpc: Arc::new(Mutex::new(rpc)),
            child: Arc::new(Mutex::new(child)),
        })
    }

    pub fn cmd(&self, c: Value) -> Result<Value> {
        self.rpc.lock().call(c)
    }
    pub fn set(&self, p: &str, v: Value) -> Result<()> {
        self.cmd(json!(["set_property", p, v])).map(|_| ())
    }
    pub fn get(&self, p: &str) -> Result<Value> {
        self.cmd(json!(["get_property", p]))
    }

    /// Asks mpv to leave, then insists.
    pub fn quit(&self) {
        let _ = self.cmd(json!(["quit"]));
        let mut c = self.child.lock();
        for _ in 0..60 {
            if matches!(c.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl Rpc {
    fn call(&mut self, c: Value) -> Result<Value> {
        self.id += 1;
        let mut line = json!({"command": c, "request_id": self.id}).to_string();
        line.push('\n');
        self.w.write_all(line.as_bytes())?;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if self.r.read_until(b'\n', &mut buf)? == 0 {
                bail!("mpv closed");
            }
            let Ok(v) = serde_json::from_slice::<Value>(&buf) else {
                continue;
            };
            if v["request_id"].as_u64() == Some(self.id) && v.get("event").is_none() {
                return match v["error"].as_str() {
                    Some("success") => Ok(v["data"].clone()),
                    e => Err(anyhow!("mpv: {}", e.unwrap_or("unknown error"))),
                };
            }
        }
    }
}
