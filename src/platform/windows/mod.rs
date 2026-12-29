//! Windows part: installed apps, clean desktop, window filter, recording.

mod app_files;
mod apps;
mod areas;
mod audio;
mod capture;
mod clock;
mod display;
mod filter;
mod guard;
mod notifications;
mod opened;
mod overlay;
mod places;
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
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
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

/// The part of the display our window is on that the taskbar leaves free, the window, and the room it has inside.
fn window_and_room() -> Option<(RECT, RECT, RECT)> {
    let (mut window, mut inside) = (RECT::default(), RECT::default());
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        GetWindowRect(main_window(), &mut window).ok()?;
        GetClientRect(main_window(), &mut inside).ok()?;
        GetMonitorInfoW(MonitorFromWindow(main_window(), MONITOR_DEFAULTTONEAREST), &mut mi).as_bool().then_some(())?;
    }
    Some((mi.rcWork, window, inside))
}

/// How much a window can have inside on this display, in points of Windows.
pub fn room() -> eframe::egui::Vec2 {
    let Some((work, window, inside)) = window_and_room() else { return eframe::egui::Vec2::INFINITY };
    let scale = unsafe { GetDpiForWindow(main_window()) }.max(96) as f32 / 96.0;
    let part = |work: i32, window: i32, inside: i32| (work - (window - inside)) as f32 / scale;
    eframe::egui::vec2(
        part(work.right - work.left, window.right - window.left, inside.right),
        part(work.bottom - work.top, window.bottom - window.top, inside.bottom),
    )
}

/// Moves our window out from behind the taskbar and makes it smaller if it has to be.
pub fn keep_on_screen() {
    let Some((work, window, _)) = window_and_room() else { return };
    if let Some([x, y, w, h]) = inside_of([work.left, work.top, work.right, work.bottom], [window.left, window.top, window.right, window.bottom]) {
        let _ = unsafe { SetWindowPos(main_window(), None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

/// Place and size of a window that sticks out of `work`; both as left, top, right, bottom.
fn inside_of(work: [i32; 4], window: [i32; 4]) -> Option<[i32; 4]> {
    let along = |i: usize| {
        let size = (window[i + 2] - window[i]).min(work[i + 2] - work[i]);
        (window[i].min(work[i + 2] - size).max(work[i]), size)
    };
    let ((x, w), (y, h)) = (along(0), along(1));
    let now = [window[0], window[1], window[2] - window[0], window[3] - window[1]];
    ([x, y, w, h] != now).then_some([x, y, w, h])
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

/// Explorer takes a moment to answer, so this is done in a thread of its own.
fn explore(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(|| {
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        work();
        if com.is_ok() {
            unsafe { CoUninitialize() };
        }
    });
}

pub fn show_file(path: &std::path::Path) {
    let args = HSTRING::from(format!("/select,\"{}\"", path.display()));
    explore(move || unsafe {
        ShellExecuteW(None, PCWSTR::null(), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
    });
}

/// Opens a folder. The one for recordings is there only after the first one, so it is made if necessary.
pub fn open_folder(path: &std::path::Path) {
    let path = path.to_path_buf();
    explore(move || {
        let _ = std::fs::create_dir_all(&path);
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_path()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    });
}

/// The windows as they will be in the video: at their saved place, otherwise where they are now. Order: back to
/// front.
pub fn live_windows(apps: &[AppEntry], displays: &[MonitorInfo], places: &Places) -> Vec<LiveWindow> {
    if displays.is_empty() || !apps.iter().any(AppEntry::selected) {
        return Vec::new();
    }
    let f = filter::Filter::new(apps);
    let mut out = Vec::new();
    let mut open = std::collections::HashMap::new();
    let list = |app: usize| f.ids(app).find_map(|id| places.get(id));
    let saved = |app: usize, n: usize| list(app).and_then(|l| l.get(n)).map(|p| planned(p, displays)).unwrap_or_default();
    for w in filter::app_windows().into_iter().rev() {
        let Some(app) = f.app_of(w) else { continue };
        if apps[app].choice.window != WindowMode::Open {
            continue;
        }
        let n = open.entry(app).or_insert(0usize);
        let at = saved(app, *n);
        *n += 1;
        if !at.is_empty() {
            out.extend(at.into_iter().map(|(display, rect)| LiveWindow { hwnd: w.0 as isize, later: false, app, display, rect }));
            continue;
        }
        if unsafe { IsIconic(w) }.as_bool() {
            continue;
        }
        let Some(r) = filter::frame_rect(w) else { continue };
        let visible = on_displays([r.left, r.top, r.right - r.left, r.bottom - r.top], displays);
        let elsewhere = visible.is_empty();
        out.extend(visible.into_iter().map(|(display, rect)| LiveWindow { hwnd: w.0 as isize, later: false, app, display, rect }));
        if elsewhere {
            // On another display; it is moved over when the recording starts.
            let (fw, fh) = ((r.right - r.left) as f32 / displays[0].w as f32, (r.bottom - r.top) as f32 / displays[0].h as f32);
            out.push(LiveWindow { hwnd: w.0 as isize, later: false, app, display: 0, rect: [(1.0 - fw) / 2.0, (1.0 - fh) / 2.0, fw, fh] });
        }
    }
    out.extend(planned_windows(apps, displays, list, |app| open.get(&app).copied().unwrap_or(0)));
    out
}

#[cfg(test)]
mod tests {
    use super::inside_of;

    #[test]
    fn window_never_starts_behind_the_taskbar() {
        let work = [0, 0, 1920, 1008];
        assert_eq!(inside_of(work, [100, 60, 1500, 980]), None);
        // Too low, too large, and on a display to the left.
        assert_eq!(inside_of(work, [100, 160, 1500, 1080]), Some([100, 88, 1400, 920]));
        assert_eq!(inside_of(work, [-60, -100, 1980, 1280]), Some([0, 0, 1920, 1008]));
        assert_eq!(inside_of([-2560, 0, 0, 1400], [-300, 100, 700, 900]), Some([-1000, 100, 1000, 800]));
    }
}
