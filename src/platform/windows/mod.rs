//! Windows part: installed apps, clean desktop, window filter, recording.

mod apps;
mod audio;
mod capture;
mod clock;
mod filter;
mod opened;
mod overlay;
mod session;
mod soundcheck;
mod stage;
mod thumbs;
mod webcam;

pub use apps::{AppEvent, load_apps};
pub use audio::audio_devices;
pub use session::Session;
pub use soundcheck::SoundCheck;
pub use thumbs::Thumbnails;
pub use webcam::{Camera, webcams};

use crate::model::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, w};

static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);

pub(crate) fn hwnd(v: isize) -> HWND {
    HWND(v as *mut _)
}

pub(crate) fn main_window() -> HWND {
    hwnd(MAIN_WINDOW.load(Ordering::Relaxed))
}

/// Where topmost windows of a recording belong: behind the control window, its buttons must be reachable.
pub(crate) fn behind_main() -> HWND {
    let main = main_window();
    let topmost = unsafe { GetWindowLongW(main, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 && !IsIconic(main).as_bool() };
    if topmost { main } else { HWND_TOPMOST }
}

/// Runs before anything else: repairs the desktop if the last recording crashed.
pub fn startup() {
    session::recover();
}

pub fn attach(cc: &eframe::CreationContext<'_>) {
    if let Ok(h) = cc.window_handle()
        && let RawWindowHandle::Win32(w) = h.as_raw()
    {
        MAIN_WINDOW.store(w.hwnd.get(), Ordering::Relaxed);
    }
}

/// Hides our own window from every screen capture.
pub fn exclude_from_capture(on: bool) {
    unsafe {
        let _ = SetWindowDisplayAffinity(main_window(), if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
        // No animation when the window is hidden or shown during a recording.
        let off = BOOL::from(on);
        let _ = DwmSetWindowAttribute(main_window(), DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const _ as *const _, 4);
    }
}

/// Whether "Animation effects" is on in the Windows settings.
pub fn animations() -> bool {
    let mut on = BOOL(1);
    let r = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    r.is_err() || on.as_bool()
}

pub fn show_file(path: &std::path::Path) {
    let args = HSTRING::from(format!("/select,\"{}\"", path.display()));
    unsafe {
        ShellExecuteW(None, PCWSTR::null(), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
    }
}

unsafe extern "system" fn on_monitor(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    let list = unsafe { &mut *(out.0 as *mut Vec<(bool, MonitorInfo)>) };
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if unsafe { GetMonitorInfoW(m, &mut mi) }.as_bool() {
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        let r = mi.rcMonitor;
        list.push((
            mi.dwFlags & MONITORINFOF_PRIMARY != 0,
            MonitorInfo {
                handle: m.0 as isize,
                name: String::new(),
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
                scale: dx as f32 / 96.0,
            },
        ));
    }
    BOOL(1)
}

pub fn monitors() -> Vec<MonitorInfo> {
    let mut list: Vec<(bool, MonitorInfo)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(on_monitor), LPARAM(&mut list as *mut _ as isize));
    }
    // Primary display first, then left to right.
    list.sort_by_key(|(primary, m)| (!*primary, m.x, m.y));
    list.into_iter()
        .enumerate()
        .map(|(i, (_, mut m))| {
            m.name = format!("Display {}", i + 1);
            m
        })
        .collect()
}

/// Windows that are already open for apps set to `WindowMode::Open`. Order: back to front.
pub fn live_windows(apps: &[AppEntry], m: &MonitorInfo) -> Vec<LiveWindow> {
    if !apps.iter().any(|a| a.choice.window == WindowMode::Open) {
        return Vec::new();
    }
    let f = filter::Filter::new(apps);
    let mut out: Vec<LiveWindow> = filter::app_windows()
        .into_iter()
        .filter_map(|w| {
            let app = f.app_of(w)?;
            if apps[app].choice.window != WindowMode::Open || unsafe { IsIconic(w) }.as_bool() {
                return None;
            }
            let r = filter::frame_rect(w)?;
            let (mw, mh) = (m.w as f32, m.h as f32);
            let (fw, fh) = ((r.right - r.left) as f32 / mw, (r.bottom - r.top) as f32 / mh);
            let (mut x, mut y) = ((r.left - m.x) as f32 / mw, (r.top - m.y) as f32 / mh);
            let on_monitor = x < 1.0 && y < 1.0 && x + fw > 0.0 && y + fh > 0.0;
            if !on_monitor {
                // On another display; it is moved over when the recording starts.
                (x, y) = ((1.0 - fw) / 2.0, (1.0 - fh) / 2.0);
            }
            Some(LiveWindow { hwnd: w.0 as isize, app, rect: [x, y, fw, fh] })
        })
        .collect();
    out.reverse();
    out
}
