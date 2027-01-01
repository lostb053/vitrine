#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod arr;
mod cabinet;
mod changelog;
mod db;
mod details;
mod disks;
mod hands;
mod history;
mod lines;
mod lists;
mod meta;
mod moving;
mod mpv;
mod names;
mod next;
mod ops;
mod order;
mod parse;
mod player;
mod probe;
mod ribbon;
mod run;
mod scan;
mod scenes;
mod screen;
mod secret;
mod settings;
mod stings;
mod track;
mod ui;
mod update;
mod web;
mod week;
mod win;
mod worker;
slint::include_modules!();

use std::io::Write;
use std::sync::OnceLock;

static ERRORS: OnceLock<std::path::PathBuf> = OnceLock::new();
/// Technical log, separate from the activity log.
pub fn note(m: &str) {
    #[cfg(debug_assertions)]
    eprintln!("note: {m}");
    if let Some(p) = ERRORS.get() {
        if std::fs::metadata(p).is_ok_and(|m| m.len() > 2_000_000) {
            let _ = std::fs::rename(p, p.with_extension("old.log"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
        {
            let _ = writeln!(
                f,
                "{} {m}",
                jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S")
            );
        }
    }
}

/// An online service's address. Debug builds can be pointed at a stand-in for testing.
pub fn address(usual: &str, stand_in: &str) -> String {
    std::env::var(stand_in)
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .unwrap_or_else(|| usual.into())
}

fn main() -> anyhow::Result<()> {
    let paths = update::Paths::new();
    std::fs::create_dir_all(&paths.data)?;
    let _ = ERRORS.set(paths.errors());
    std::panic::set_hook(Box::new(|i| note(&format!("crash: {i}"))));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == screen::MINDER) {
        return screen::mind(&args[1..])
            .inspect_err(|e| note(&format!("putting the screen back: {e:#}")));
    }
    if std::env::var_os("VITRINE_DATA").is_none() && win::already_running() {
        return Ok(());
    }
    let r = ui::run(paths);
    if let Err(e) = &r {
        note(&format!("fatal: {e:#}"));
        rfd::MessageDialog::new()
            .set_title("Vitrine")
            .set_description(format!("Vitrine could not start.\n\n{e:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
    r
}
