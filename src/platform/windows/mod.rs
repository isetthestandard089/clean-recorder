//! Windows part: installed apps, clean desktop, window filter, recording.

mod app_files;
mod apps;
mod audio;
mod capture;
mod clock;
mod display;
mod filter;
mod notifications;
mod opened;
mod overlay;
mod session;
mod shortcuts;
mod soundcheck;
mod stage;
mod thumbs;
mod webcam;

pub use apps::{AppEvent, load_apps};
pub use audio::audio_devices;
pub use capture::{graphics_cards, try_writing};
pub use display::monitors;
pub use session::Session;
pub use shortcuts::{KeyReader, event_loop, key_name, shortcut_free, types_character};
pub use soundcheck::SoundCheck;
pub use thumbs::Thumbnails;
pub use webcam::{Camera, webcams};

use crate::model::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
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

/// Windows that are already open for apps set to `WindowMode::Open`. Order: back to front.
pub fn live_windows(apps: &[AppEntry], displays: &[MonitorInfo]) -> Vec<LiveWindow> {
    if displays.is_empty() || !apps.iter().any(|a| a.choice.window == WindowMode::Open) {
        return Vec::new();
    }
    let f = filter::Filter::new(apps);
    let mut out = Vec::new();
    for w in filter::app_windows().into_iter().rev() {
        let Some(app) = f.app_of(w) else { continue };
        if apps[app].choice.window != WindowMode::Open || unsafe { IsIconic(w) }.as_bool() {
            continue;
        }
        let Some(r) = filter::frame_rect(w) else { continue };
        let relative = |m: &MonitorInfo| {
            let (mw, mh) = (m.w as f32, m.h as f32);
            [(r.left - m.x) as f32 / mw, (r.top - m.y) as f32 / mh, (r.right - r.left) as f32 / mw, (r.bottom - r.top) as f32 / mh]
        };
        let before = out.len();
        for (display, m) in displays.iter().enumerate() {
            let rect @ [x, y, fw, fh] = relative(m);
            if x < 1.0 && y < 1.0 && x + fw > 0.0 && y + fh > 0.0 {
                out.push(LiveWindow { hwnd: w.0 as isize, app, display, rect });
            }
        }
        if out.len() == before {
            // On another display; it is moved over when the recording starts.
            let [_, _, fw, fh] = relative(&displays[0]);
            out.push(LiveWindow { hwnd: w.0 as isize, app, display: 0, rect: [(1.0 - fw) / 2.0, (1.0 - fh) / 2.0, fw, fh] });
        }
    }
    out
}
