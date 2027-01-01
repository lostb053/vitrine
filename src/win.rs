//! Win32 glue: a black child window that hosts mpv, focus forwarding, dark title bar, kill-on-close job.
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, IsWindowEnabled, ReleaseCapture, SetFocus,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

static HOST: AtomicIsize = AtomicIsize::new(0);
/// Where the video is, as the bits of two numbers from 0 to 1: how far it has shrunk into the bar below the shelf, and how far it has slid out at the bottom.
static FOLD: AtomicU32 = AtomicU32::new(0);
static SLIDE: AtomicU32 = AtomicU32::new(0);
/// The video's place in that bar, in logical pixels: from the left, from the bottom of the window, width and height. `MiniBar` in mini.slint leaves room for it.
const SPOT: [f32; 4] = [14.0, 90.0, 142.0, 80.0];

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

pub fn slint_hwnd(win: &slint::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let h = win.window_handle();
    let raw = h.window_handle().ok()?.as_raw();
    match raw {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        _ => None,
    }
}

unsafe extern "system" fn host_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// Keeps the video host sized to its parent and hands it the keyboard whenever the window regains focus.
unsafe extern "system" fn parent_proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        let r = DefSubclassProc(h, msg, wp, lp);
        let host = HOST.load(Ordering::Relaxed);
        if host != 0 {
            match msg {
                WM_SIZE => place(),
                WM_SETFOCUS => {
                    focus_player();
                }
                _ => {}
            }
        }
        r
    }
}

/// Creates the hidden host once per app window.
pub fn create_host(parent: isize) -> anyhow::Result<isize> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let class = w!("VitrineVideoHost");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(host_proc),
            hInstance: inst.into(),
            lpszClassName: class,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let p = hwnd(parent);
        let style = GetWindowLongPtrW(p, GWL_STYLE);
        SetWindowLongPtrW(p, GWL_STYLE, style | WS_CLIPCHILDREN.0 as isize);
        let mut rc = RECT::default();
        GetClientRect(p, &mut rc)?;
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            WS_CHILD | WS_CLIPCHILDREN,
            0,
            0,
            rc.right.max(1),
            rc.bottom.max(1),
            Some(p),
            None,
            Some(inst.into()),
            None,
        )?;
        HOST.store(h.0 as isize, Ordering::Relaxed);
        let _ = SetWindowSubclass(p, Some(parent_proc), 1, 0);
        Ok(h.0 as isize)
    }
}

/// Left, top, width and height of the video in a window of this size, in real pixels.
fn spot((w, h): (i32, i32), scale: f32, fold: f32, slide: f32) -> [i32; 4] {
    let (w, h) = (w as f32, h as f32);
    let [left, up, wide, tall] = SPOT.map(|v| v * scale);
    let go = |from: f32, to: f32| from + (to - from) * fold;
    [
        go(0.0, left),
        go(0.0, h - up) + h * slide,
        go(w, wide),
        go(h, tall),
    ]
    .map(|v| v.round() as i32)
}
/// Puts the video where it belongs in the window as it is now.
fn place() {
    let h = HOST.load(Ordering::Relaxed);
    if h == 0 {
        return;
    }
    unsafe {
        let p = GetParent(hwnd(h)).unwrap_or_default();
        let mut rc = RECT::default();
        // A minimised window has no size.
        if GetClientRect(p, &mut rc).is_err() || rc.right <= 0 || rc.bottom <= 0 {
            return;
        }
        let (fold, slide) = lies();
        let [x, y, w, t] = spot(
            (rc.right, rc.bottom),
            GetDpiForWindow(p) as f32 / 96.0,
            fold,
            slide,
        );
        let _ = SetWindowPos(
            hwnd(h),
            None,
            x,
            y,
            w.max(1),
            t.max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}
/// How far the video has shrunk, and how far it has slid away.
pub fn lies() -> (f32, f32) {
    (
        f32::from_bits(FOLD.load(Ordering::Relaxed)),
        f32::from_bits(SLIDE.load(Ordering::Relaxed)),
    )
}
pub fn lay((fold, slide): (f32, f32)) {
    FOLD.store(fold.to_bits(), Ordering::Relaxed);
    SLIDE.store(slide.to_bits(), Ordering::Relaxed);
    place();
}
pub fn show_host(show: bool) {
    let h = HOST.load(Ordering::Relaxed);
    if h == 0 {
        return;
    }
    unsafe {
        if show {
            place();
            let _ = SetWindowPos(
                hwnd(h),
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        } else {
            let _ = ShowWindow(hwnd(h), SW_HIDE);
        }
    }
}
/// Whether the video takes the mouse and the keys. Without them, both go to the shelf behind it.
pub fn listens(on: bool) {
    let h = HOST.load(Ordering::Relaxed);
    if h == 0 {
        return;
    }
    unsafe {
        let _ = EnableWindow(hwnd(h), on);
        if !on {
            let _ = SetFocus(GetParent(hwnd(h)).ok());
        }
    }
}

unsafe extern "system" fn first_child(h: HWND, lp: LPARAM) -> BOOL {
    unsafe {
        *(lp.0 as *mut isize) = h.0 as isize;
    }
    BOOL(0)
}

/// mpv's own window inside the host, once it exists.
pub fn mpv_window() -> Option<isize> {
    let h = HOST.load(Ordering::Relaxed);
    if h == 0 {
        return None;
    }
    let mut out = 0isize;
    unsafe {
        let _ = EnumChildWindows(
            Some(hwnd(h)),
            Some(first_child),
            LPARAM(&mut out as *mut _ as isize),
        );
    }
    (out != 0).then_some(out)
}

/// Gives mpv the real keyboard focus so input.conf and scripts behave exactly as in standalone mpv.
pub fn focus_player() -> bool {
    let h = HOST.load(Ordering::Relaxed);
    unsafe {
        if h == 0 || !IsWindowVisible(hwnd(h)).as_bool() || !IsWindowEnabled(hwnd(h)).as_bool() {
            return false;
        }
        match mpv_window() {
            Some(m) => {
                // mpv disables its window when embedded and expects the host to forward input; let it take input itself.
                if !IsWindowEnabled(hwnd(m)).as_bool() {
                    let _ = EnableWindow(hwnd(m), true);
                }
                let _ = SetFocus(Some(hwnd(m)));
                GetFocus() == hwnd(m)
            }
            None => false,
        }
    }
}

/// Width of the invisible edge Windows uses for resizing.
unsafe fn edge(h: HWND) -> i32 {
    unsafe {
        let d = GetDpiForWindow(h);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d)
    }
}

/// True for an ordinary window; full screen has no frame to change.
unsafe fn framed(h: HWND) -> bool {
    unsafe { GetWindowLongPtrW(h, GWL_STYLE) & WS_CAPTION.0 as isize == WS_CAPTION.0 as isize }
}

/// Gives the title bar's space to the app but keeps the real frame, so shadow, snapping and resizing still work.
unsafe extern "system" fn frame_proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 && framed(h) => {
                let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let top = p.rgrc[0].top;
                let r = DefSubclassProc(h, msg, wp, lp);
                p.rgrc[0].top = if IsZoomed(h).as_bool() {
                    top + edge(h)
                } else {
                    top
                };
                r
            }
            WM_NCHITTEST => {
                let r = DefSubclassProc(h, msg, wp, lp);
                if r.0 != HTCLIENT as isize || !framed(h) || IsZoomed(h).as_bool() {
                    return r;
                }
                let (x, y) = (
                    (lp.0 & 0xffff) as i16 as i32,
                    ((lp.0 >> 16) & 0xffff) as i16 as i32,
                );
                let mut rc = RECT::default();
                let _ = GetWindowRect(h, &mut rc);
                let e = edge(h);
                if y >= rc.top + e {
                    return r;
                }
                LRESULT(if x < rc.left + e * 2 {
                    HTTOPLEFT
                } else if x >= rc.right - e * 2 {
                    HTTOPRIGHT
                } else {
                    HTTOP
                } as isize)
            }
            WM_EXITSIZEMOVE => {
                // Moving the window swallows the button's release; hand it back to whoever saw the press.
                let host = hwnd(HOST.load(Ordering::Relaxed));
                let to = mpv_window()
                    .filter(|_| IsWindowVisible(host).as_bool() && IsWindowEnabled(host).as_bool())
                    .map_or(h, hwnd);
                let _ = PostMessageW(Some(to), WM_LBUTTONUP, WPARAM(0), LPARAM(0));
                DefSubclassProc(h, msg, wp, lp)
            }
            _ => DefSubclassProc(h, msg, wp, lp),
        }
    }
}

/// Removes the title bar.
pub fn frameless(win: isize) {
    unsafe {
        let _ = SetWindowSubclass(hwnd(win), Some(frame_proc), 2, 0);
        let _ = SetWindowPos(
            hwnd(win),
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Lets Windows move the window with the mouse button that is already down.
pub fn drag(win: isize) {
    unsafe {
        if !framed(hwnd(win)) {
            return;
        }
        let _ = ReleaseCapture();
        let _ = PostMessageW(
            Some(hwnd(win)),
            WM_NCLBUTTONDOWN,
            WPARAM(HTCAPTION as usize),
            LPARAM(0),
        );
    }
}

pub fn close(win: isize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd(win)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn dark_titlebar(win: isize) {
    unsafe {
        let on: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd(win), DWMWINDOWATTRIBUTE(20), &on as *const _ as _, 4);
        let color: u32 = 0x00120d0b; // BGR of the app background
        let _ = DwmSetWindowAttribute(
            hwnd(win),
            DWMWINDOWATTRIBUTE(35),
            &color as *const _ as _,
            4,
        );
    }
}

/// Children put in this job die with the app, so a crash can never leave a stray mpv behind.
pub fn adopt(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    static JOB: OnceLock<isize> = OnceLock::new();
    unsafe {
        let job = *JOB.get_or_init(|| {
            let Ok(j) = CreateJobObjectW(None, None) else {
                return 0;
            };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                j,
                JobObjectExtendedLimitInformation,
                &info as *const _ as _,
                std::mem::size_of_val(&info) as u32,
            );
            j.0 as isize
        });
        if job != 0 {
            let _ = AssignProcessToJobObject(HANDLE(job as _), HANDLE(child.as_raw_handle() as _));
        }
    }
}

/// True if another Vitrine is open; brings it forward.
pub fn already_running() -> bool {
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let m = CreateMutexW(None, false, w!("VitrineSingleInstance"));
        let taken = GetLastError() == ERROR_ALREADY_EXISTS;
        std::mem::forget(m);
        if taken {
            if let Ok(h) = FindWindowW(None, w!("Vitrine")) {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
        }
        taken
    }
}

/// Whether Windows itself has "Animation effects" turned on.
pub fn animations() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_video_goes_from_the_whole_window_into_its_spot() {
        let at = |fold, slide| spot((1280, 800), 1.0, fold, slide);
        assert_eq!(at(0.0, 0.0), [0, 0, 1280, 800]);
        assert_eq!(at(1.0, 0.0), [14, 710, 142, 80]);
        assert_eq!(
            at(0.0, 1.0),
            [0, 800, 1280, 800],
            "just out of sight, at its full size"
        );
        assert_eq!(at(0.5, 0.0), [7, 355, 711, 440]);
        assert_eq!(
            spot((1920, 1200), 1.5, 1.0, 0.0),
            [21, 1065, 213, 120],
            "on a screen at 150%"
        );
    }
}
