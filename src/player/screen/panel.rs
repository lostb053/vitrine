//! The screens themselves, as Windows knows them.
use super::Look;
use anyhow::{Result, bail};
use std::time::Duration;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LUID};
use windows::Win32::Graphics::Gdi::*;
use windows::core::PCWSTR;

pub trait Panel {
    fn look(&self, name: &str) -> Result<Look>;
    /// The rates it has at the size and depth it's set to.
    fn rates(&self, name: &str) -> Result<Vec<u32>>;
    /// The rate Windows remembers for it.
    fn usual(&self, name: &str) -> Option<u32>;
    /// Changes the rate for the moment. What Windows remembers stays as it is.
    fn rate(&self, name: &str, hz: u32) -> Result<()>;
    fn hdr(&self, name: &str, on: bool) -> Result<()>;
    /// How long it stays black after a change.
    fn settles(&self) -> Duration {
        Duration::from_millis(1500)
    }
}
#[cfg(not(debug_assertions))]
pub fn panel() -> Real {
    Real
}
#[cfg(debug_assertions)]
pub fn panel() -> Box<dyn Panel> {
    std::env::var_os(PRETEND).map_or_else(
        || Box::new(Real) as Box<dyn Panel>,
        |p| Box::new(Pretend(p.into())),
    )
}
/// Debug builds can be given a file that stands in for the screen.
#[cfg(debug_assertions)]
const PRETEND: &str = "VITRINE_SCREEN";
#[cfg(debug_assertions)]
struct Pretend(std::path::PathBuf);
#[cfg(debug_assertions)]
impl Pretend {
    fn note(&self, l: &Look) -> Result<()> {
        std::fs::write(&self.0, serde_json::to_string(l)?)?;
        let log = self.0.with_extension("log");
        let had = std::fs::read_to_string(&log).unwrap_or_default();
        std::fs::write(log, format!("{had}{} Hz, HDR {:?}\n", l.hz, l.hdr))?;
        Ok(())
    }
}
#[cfg(debug_assertions)]
impl Panel for Pretend {
    fn look(&self, name: &str) -> Result<Look> {
        let l: Look = serde_json::from_str(&std::fs::read_to_string(&self.0)?)?;
        Ok(Look {
            name: name.into(),
            ..l
        })
    }
    fn rates(&self, _: &str) -> Result<Vec<u32>> {
        Ok(vec![23, 24, 25, 50, 59, 60, 119, 120])
    }
    fn usual(&self, _: &str) -> Option<u32> {
        Some(60)
    }
    fn rate(&self, name: &str, hz: u32) -> Result<()> {
        let l = self.look(name)?;
        self.note(&Look { hz, ..l })
    }
    fn hdr(&self, name: &str, on: bool) -> Result<()> {
        let l = self.look(name)?;
        self.note(&Look { hdr: Some(on), ..l })
    }
}
#[cfg(debug_assertions)]
impl Panel for Box<dyn Panel> {
    fn look(&self, n: &str) -> Result<Look> {
        (**self).look(n)
    }
    fn rates(&self, n: &str) -> Result<Vec<u32>> {
        (**self).rates(n)
    }
    fn usual(&self, n: &str) -> Option<u32> {
        (**self).usual(n)
    }
    fn rate(&self, n: &str, hz: u32) -> Result<()> {
        (**self).rate(n, hz)
    }
    fn hdr(&self, n: &str, on: bool) -> Result<()> {
        (**self).hdr(n, on)
    }
    fn settles(&self) -> Duration {
        (**self).settles()
    }
}

/// The name of the screen a window is on.
pub fn here(win: isize) -> Option<String> {
    let mut i = MONITORINFOEXW::default();
    i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(HWND(win as _), MONITOR_DEFAULTTONEAREST),
            (&raw mut i).cast(),
        )
    }
    .as_bool()
    .then(|| text(&i.szDevice))
}
fn text(w: &[u16]) -> String {
    let all = w.len();
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(all)])
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct Real;
impl Real {
    fn mode(name: &str, which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
        let n = wide(name);
        let mut m = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        unsafe { EnumDisplaySettingsW(PCWSTR(n.as_ptr()), which, &raw mut m) }
            .as_bool()
            .then_some(m)
    }
    fn now(name: &str) -> Result<DEVMODEW> {
        let Some(m) = Self::mode(name, ENUM_CURRENT_SETTINGS) else {
            bail!("Windows doesn't say how the screen is set")
        };
        Ok(m)
    }
}
/// Same picture, other rate.
fn alike(a: &DEVMODEW, b: &DEVMODEW) -> bool {
    let flags = |m: &DEVMODEW| unsafe { m.Anonymous2.dmDisplayFlags } & DM_INTERLACED;
    let turn = |m: &DEVMODEW| unsafe { m.Anonymous1.Anonymous2.dmDisplayOrientation };
    (a.dmPelsWidth, a.dmPelsHeight, a.dmBitsPerPel)
        == (b.dmPelsWidth, b.dmPelsHeight, b.dmBitsPerPel)
        && flags(a) == flags(b)
        && turn(a) == turn(b)
}
const DM_INTERLACED: u32 = 2;
impl Panel for Real {
    fn look(&self, name: &str) -> Result<Look> {
        Ok(Look {
            name: name.into(),
            hz: Self::now(name)?.dmDisplayFrequency,
            hdr: light(name),
        })
    }
    fn rates(&self, name: &str) -> Result<Vec<u32>> {
        let now = Self::now(name)?;
        let mut v: Vec<u32> = (0..)
            .map_while(|i| Self::mode(name, ENUM_DISPLAY_SETTINGS_MODE(i)))
            .filter(|m| alike(m, &now))
            .map(|m| m.dmDisplayFrequency)
            .filter(|hz| *hz > 1)
            .collect();
        v.sort_unstable();
        v.dedup();
        Ok(v)
    }
    fn usual(&self, name: &str) -> Option<u32> {
        Self::mode(name, ENUM_REGISTRY_SETTINGS)
            .map(|m| m.dmDisplayFrequency)
            .filter(|hz| *hz > 1)
    }
    fn rate(&self, name: &str, hz: u32) -> Result<()> {
        let n = wide(name);
        let n = PCWSTR(n.as_ptr());
        let mut m = Self::now(name)?;
        // Back to what Windows remembers is cleaner than asking for the same thing once more.
        let usual = Self::mode(name, ENUM_REGISTRY_SETTINGS)
            .is_some_and(|r| r.dmDisplayFrequency == hz && alike(&r, &m));
        m.dmDisplayFrequency = hz;
        m.dmFields = DM_DISPLAYFREQUENCY | DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL;
        let r = if usual {
            unsafe { ChangeDisplaySettingsExW(n, None, None, CDS_TYPE(0), None) }
        } else {
            let r =
                unsafe { ChangeDisplaySettingsExW(n, Some(&raw const m), None, CDS_TEST, None) };
            if r != DISP_CHANGE_SUCCESSFUL {
                bail!("The screen can't do {hz} Hz now ({})", r.0);
            }
            unsafe { ChangeDisplaySettingsExW(n, Some(&raw const m), None, CDS_FULLSCREEN, None) }
        };
        if r != DISP_CHANGE_SUCCESSFUL {
            bail!("The screen didn't change to {hz} Hz ({})", r.0);
        }
        Ok(())
    }
    fn hdr(&self, name: &str, on: bool) -> Result<()> {
        let Some(p) = path(name) else {
            bail!("Windows doesn't know this screen")
        };
        let (adapter, id) = (p.targetInfo.adapterId, p.targetInfo.id);
        let mut s = Switch {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_TYPE(16),
                size_of::<Switch>(),
                adapter,
                id,
            ),
            on: u32::from(on),
        };
        if unsafe { DisplayConfigSetDeviceInfo((&raw const s).cast()) } == 0 {
            return Ok(());
        }
        // Before Windows 11 24H2 there was only one switch, for wide colour and HDR together.
        s.header.r#type = DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE;
        let r = unsafe { DisplayConfigSetDeviceInfo((&raw const s).cast()) };
        if r != 0 {
            bail!("Windows didn't switch HDR ({r})");
        }
        Ok(())
    }
}

/// What newer versions of Windows say about a screen's colours, and the switch that is only for HDR. The `windows` crate doesn't have these yet.
#[repr(C)]
#[derive(Default)]
struct Colours {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    encoding: u32,
    bits: u32,
    mode: u32,
}
#[repr(C)]
struct Switch {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    on: u32,
}
const CAN_HDR: u32 = 1 << 4;
const IN_HDR: u32 = 2;
fn header(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    size: usize,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: adapter,
        id,
    }
}
/// Whether HDR is on. None if the screen can't show it.
fn light(name: &str) -> Option<bool> {
    let p = path(name)?;
    let (adapter, id) = (p.targetInfo.adapterId, p.targetInfo.id);
    let mut c = Colours {
        header: header(
            DISPLAYCONFIG_DEVICE_INFO_TYPE(15),
            size_of::<Colours>(),
            adapter,
            id,
        ),
        ..Colours::default()
    };
    if unsafe { DisplayConfigGetDeviceInfo((&raw mut c).cast()) } == 0 {
        return (c.flags & CAN_HDR != 0).then_some(c.mode == IN_HDR);
    }
    let mut o = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: header(
            DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(),
            adapter,
            id,
        ),
        ..Default::default()
    };
    if unsafe { DisplayConfigGetDeviceInfo((&raw mut o).cast()) } != 0 {
        return None;
    }
    let v = unsafe { o.Anonymous.value };
    (v & 1 != 0).then_some(v & 2 != 0)
}
/// The connection that leads to a screen.
fn path(name: &str) -> Option<DISPLAYCONFIG_PATH_INFO> {
    let (mut np, mut nm) = (0, 0);
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &raw mut np, &raw mut nm) }
        != ERROR_SUCCESS
    {
        return None;
    }
    let (mut ps, mut ms) = (
        vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize],
        vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize],
    );
    if unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &raw mut np,
            ps.as_mut_ptr(),
            &raw mut nm,
            ms.as_mut_ptr(),
            None,
        )
    } != ERROR_SUCCESS
    {
        return None;
    }
    ps.truncate(np as usize);
    ps.into_iter().find(|p| {
        let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                p.sourceInfo.adapterId,
                p.sourceInfo.id,
            ),
            ..Default::default()
        };
        let r = unsafe { DisplayConfigGetDeviceInfo((&raw mut s).cast()) };
        r == 0 && text(&s.viewGdiDeviceName) == name
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Only looks; nothing is changed. A machine without a screen has nothing to say, and that's fine.
    #[test]
    fn a_real_screen_can_be_read() {
        let Some(n) = here(0) else { return };
        let Ok(l) = Real.look(&n) else { return };
        let all = Real.rates(&n).unwrap();
        println!("{l:?} {all:?}");
        assert!(all.is_empty() || all.contains(&l.hz) || l.hz <= 1);
    }
}
