//! Debug builds only: lets a test script press buttons and take pictures of the window.
use super::*;

/// Debug builds only: lets a test script press buttons and take pictures of the window.
#[cfg(debug_assertions)]
pub(super) fn drive() {
    std::thread::spawn(|| {
        for l in std::io::stdin().lines().map_while(Result::ok) {
            let a: Vec<String> = l.splitn(3, ' ').map(String::from).collect();
            let g = move |i: usize| a.get(i).cloned().unwrap_or_default();
            let n = g(1).parse::<i32>().unwrap_or(0);
            if g(0) == "sleep" {
                std::thread::sleep(Duration::from_millis(n as u64));
                continue;
            }
            if g(0) == "mpv" {
                let (t, r) = std::sync::mpsc::channel();
                later(move |u| {
                    let _ = t.send(u.player.clone());
                });
                if let Ok(Some(p)) = r.recv() {
                    println!(
                        "mpv {} -> {:?}",
                        &l[4..],
                        serde_json::from_str(&l[4..]).map(|c| p.mpv().cmd(c))
                    );
                } else {
                    println!("mpv: no player");
                }
                continue;
            }
            let app = std::sync::mpsc::channel();
            later(move |u| {
                let _ = app.0.send(u.app.as_weak());
            });
            let Ok(w) = app.1.recv() else { continue };
            let _ = w.upgrade_in_event_loop(move |x| {
                if !drive_input(&x, &g, &l) && !drive_view(&x, &g, n, &l) && !drive_act(&x, &g, n) {
                    println!("? {l}");
                }
            });
        }
    });
}

/// Films the window: raw pictures into one file, and how many a second came out in another.
#[cfg(debug_assertions)]
pub(super) fn film(x: &App, to: String) {
    thread_local! { static REC: RefCell<Option<(Timer, std::time::Instant, Rc<std::cell::Cell<u32>>, String)>> = const { RefCell::new(None) }; }
    if to.is_empty() {
        REC.with(|r| {
            if let Some((_, t, n, p)) = r.borrow_mut().take() {
                let _ = std::fs::write(
                    format!("{p}.fps"),
                    format!("{:.3}", f64::from(n.get()) / t.elapsed().as_secs_f64()),
                );
            }
        });
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<slint::SharedPixelBuffer<slint::Rgba8Pixel>>();
    let p = to.clone();
    std::thread::spawn(move || {
        if let Ok(mut f) = std::fs::File::create(p) {
            while let Ok(b) = rx.recv() {
                let _ = std::io::Write::write_all(&mut f, b.as_bytes());
            }
        }
    });
    let (n, w, t) = (
        Rc::new(std::cell::Cell::new(0)),
        x.as_weak(),
        Timer::default(),
    );
    let c = n.clone();
    t.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(33),
        move || {
            if let Some(Ok(b)) = w.upgrade().map(|x| x.window().take_snapshot()) {
                c.set(c.get() + 1);
                let _ = tx.send(b);
            }
        },
    );
    REC.with(|r| *r.borrow_mut() = Some((t, std::time::Instant::now(), n, to)));
}

#[cfg(debug_assertions)]
pub(super) fn drive_view(x: &App, g: &dyn Fn(usize) -> String, n: i32, l: &str) -> bool {
    match g(0).as_str() {
        "shot" => match x.window().take_snapshot() {
            Ok(b) => {
                let _ = image::save_buffer(
                    g(1),
                    b.as_bytes(),
                    b.width(),
                    b.height(),
                    image::ColorType::Rgba8,
                );
                println!("shot {}", g(1));
            }
            Err(e) => println!("shot failed {e}"),
        },
        "film" => film(x, g(1)),
        "size" => x.window().set_size(slint::LogicalSize::new(
            n as f32,
            g(2).parse().unwrap_or(800.0),
        )),
        "pos" => x.window().set_position(slint::PhysicalPosition::new(n, 40)),
        "win" => x.invoke_win_act(g(1).into()),
        "deep" => {
            x.set_deep(n == 1);
            x.invoke_deepen();
        }
        "tab" => x.invoke_pick_tab(n),
        "open" => {
            ui(|u| {
                if let Some(i) = u
                    .entries
                    .iter()
                    .find(|e| e.title.starts_with(&l[5..]))
                    .map(|e| e.id)
                {
                    u.open(i);
                }
            });
        }
        "hover" => x.invoke_hover(n),
        "act0" => x.invoke_empty_act(),
        "play" => x.invoke_play(n),
        "play-shelf" => x.invoke_play_shelf(),
        "season" => {
            ui(|u| {
                u.season = n;
                u.show_info();
            });
        }
        "page" => x.set_page(g(1).into()),
        "settings" => {
            x.set_section(n);
            x.invoke_open_settings();
        }
        "log" => x.invoke_open_log(),
        "drives" => x.invoke_open_drives(),
        "week" => x.invoke_open_week(),
        "lines" => x.invoke_open_lines(),
        "view" => x.invoke_set_view(n == 1),
        "have" => x.set_have(n as f32),
        _ => return false,
    }
    true
}

#[cfg(debug_assertions)]
pub(super) fn key_named(n: &str) -> SharedString {
    use slint::platform::Key;
    match n {
        "ctrl" => Key::Control.into(),
        "shift" => Key::Shift.into(),
        "del" => Key::Delete.into(),
        "tab" => Key::Tab.into(),
        "enter" => Key::Return.into(),
        "left" => Key::LeftArrow.into(),
        "right" => Key::RightArrow.into(),
        "esc" => Key::Escape.into(),
        "space" => " ".into(),
        "above" => Key::UpArrow.into(),
        "below" => Key::DownArrow.into(),
        "next" => Key::PageDown.into(),
        "menu" => Key::Menu.into(),
        k => k.into(),
    }
}

#[cfg(debug_assertions)]
pub(super) fn drive_input(x: &App, g: &dyn Fn(usize) -> String, l: &str) -> bool {
    match g(0).as_str() {
        "click" | "rclick" => {
            let p: Vec<f32> = l
                .split(' ')
                .skip(1)
                .filter_map(|v| v.parse().ok())
                .collect();
            let position = slint::LogicalPosition::new(p[0], p[1]);
            let button = if g(0) == "click" {
                slint::platform::PointerEventButton::Left
            } else {
                slint::platform::PointerEventButton::Right
            };
            let w = x.window();
            for e in [
                slint::platform::WindowEvent::PointerMoved { position },
                slint::platform::WindowEvent::PointerPressed { position, button },
                slint::platform::WindowEvent::PointerReleased { position, button },
            ] {
                w.dispatch_event(e);
            }
        }
        // "press x y", "move x y" and "release x y" drag things about, step by step.
        "press" | "move" | "release" => {
            let p: Vec<f32> = l
                .split(' ')
                .skip(1)
                .filter_map(|v| v.parse().ok())
                .collect();
            let position = slint::LogicalPosition::new(p[0], p[1]);
            let button = slint::platform::PointerEventButton::Left;
            x.window().dispatch_event(match g(0).as_str() {
                "press" => slint::platform::WindowEvent::PointerPressed { position, button },
                "move" => slint::platform::WindowEvent::PointerMoved { position },
                _ => slint::platform::WindowEvent::PointerReleased { position, button },
            });
        }
        "down" | "up" => {
            let text: SharedString = key_named(&g(1));
            x.window().dispatch_event(if g(0) == "down" {
                slint::platform::WindowEvent::KeyPressed { text }
            } else {
                slint::platform::WindowEvent::KeyReleased { text }
            });
        }
        _ => return false,
    }
    true
}

#[cfg(debug_assertions)]
pub(super) fn drive_act(x: &App, g: &dyn Fn(usize) -> String, n: i32) -> bool {
    match g(0).as_str() {
        "carry" => {
            let way = g(2);
            let (f, t) = way.split_once(' ').unwrap_or_default();
            ui(|u| {
                let all = crate::library::disks::all(&u.cx.db).unwrap_or_default();
                let of = |l: &str| {
                    all.iter()
                        .find(|d| d.disk.letter.starts_with(l))
                        .map(|d| d.disk.id.clone())
                        .unwrap_or_default()
                };
                u.ask_move(i64::from(n), &of(f), &of(t));
            });
        }
        "sort" => x.invoke_set_sort(n),
        "search" => {
            x.set_query(g(1).into());
            x.invoke_searched(g(1).into());
        }
        "key" => {
            x.invoke_key(g(1).into());
        }
        "set" => x.invoke_change(g(1).into(), g(2).into()),
        "act" => x.invoke_act(format!("{} {}", g(1), g(2)).trim_end().into()),
        "fix" => x.invoke_fix_match(),
        "delete" => x.invoke_remove_entry(),
        "accept" => x.invoke_dlg_accept(),
        "choose" => x.invoke_dlg_choose(n),
        "cancel" => {
            x.invoke_dlg_cancel();
            x.set_dialog("".into());
            x.invoke_focus_shelf();
        }
        "undo" => x.invoke_undo(n),
        "say" => println!(
            "{} | page {} | toast {} | status {} | plate {} {} | total {}",
            g(1),
            x.get_page(),
            x.get_toast(),
            x.get_status(),
            x.get_plate_title(),
            x.get_plate_line(),
            x.get_total()
        ),
        "files" => {
            ui(|u| {
                for f in u.files_of(None) {
                    println!(
                        "{} {} pos {:.0} played {:.0} watched {}",
                        f.id,
                        player::label(&f),
                        f.position,
                        f.played,
                        f.watched
                    );
                }
            });
        }
        "quit" => {
            ui(|u| {
                if let Some(p) = u.player.take() {
                    p.close();
                }
            });
            let _ = slint::quit_event_loop();
        }
        _ => return false,
    }
    true
}
