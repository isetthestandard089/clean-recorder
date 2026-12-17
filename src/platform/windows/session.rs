//! Course of a recording: prepare the desktop, filter windows, record, restore everything.

use super::filter::{self, Filter, Verdict};
use super::stage::{self, Action, Stage};
use super::webcam::Camera;
use super::{apps, capture};
use crate::model::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

struct Shared {
    stop: AtomicBool,
    pause: AtomicBool,
    state: Mutex<SessionState>,
}

pub struct Session {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(cfg: SessionConfig, ctx: eframe::egui::Context) -> Self {
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), pause: AtomicBool::new(false), state: Mutex::new(SessionState::Countdown(3)) });
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&cfg, &s, &ctx)))
                .unwrap_or_else(|_| Err("The recording stopped because of an internal error.".into()));
            *s.state.lock().unwrap() = SessionState::Done(result);
            ctx.request_repaint();
        });
        Self { shared, thread: Some(thread) }
    }
    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
    /// Pauses the recording or continues it.
    pub fn toggle_pause(&mut self) {
        self.shared.pause.fetch_xor(true, Ordering::Relaxed);
    }
    pub fn state(&self) -> SessionState {
        self.shared.state.lock().unwrap().clone()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---------- Hide and restore the taskbar ----------

fn marker() -> PathBuf {
    Settings::dir().join("recording-active")
}

fn taskbars() -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe {
        if let Ok(h) = FindWindowW(w!("Shell_TrayWnd"), None) {
            out.push(h);
        }
        let mut last = None;
        while let Ok(h) = FindWindowExW(None, last, w!("Shell_SecondaryTrayWnd"), None) {
            out.push(h);
            last = Some(h);
        }
    }
    out
}

fn appbar_state(set: Option<u32>) -> u32 {
    let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    unsafe {
        d.hWnd = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
        match set {
            Some(v) => {
                d.lParam = LPARAM(v as isize);
                SHAppBarMessage(ABM_SETSTATE, &mut d) as u32
            }
            None => SHAppBarMessage(ABM_GETSTATE, &mut d) as u32,
        }
    }
}

/// After a crash: show the taskbar again.
pub fn recover() {
    if let Ok(text) = std::fs::read_to_string(marker()) {
        for h in taskbars() {
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNA);
            }
        }
        if let Ok(state) = text.trim().parse() {
            appbar_state(Some(state));
        }
        let _ = std::fs::remove_file(marker());
    }
}

/// Restores everything on exit, even after errors.
struct Desktop {
    bars: Vec<HWND>,
    state: u32,
    /// Window and whether it was maximized.
    minimized: Vec<(HWND, bool)>,
    hidden: Vec<HWND>,
    touched: HashSet<isize>,
    /// All app windows before the recording, front to back.
    order: Vec<HWND>,
}

impl Desktop {
    fn new(m: &MonitorInfo, own_bar: bool) -> Self {
        let monitor = HMONITOR(m.handle as *mut _);
        let bars: Vec<HWND> =
            taskbars()
                .into_iter()
                .filter(|h| unsafe { IsWindowVisible(*h).as_bool() && MonitorFromWindow(*h, MONITOR_DEFAULTTONEAREST) == monitor })
                .collect();
        let state = appbar_state(None);
        let _ = std::fs::create_dir_all(Settings::dir());
        let _ = std::fs::write(marker(), state.to_string());
        if !own_bar && !bars.is_empty() {
            // Otherwise a strip would stay empty below maximized windows.
            appbar_state(Some(state | ABS_AUTOHIDE));
        }
        let order = filter::app_windows();
        let s = Self { bars, state, minimized: Vec::new(), hidden: Vec::new(), touched: HashSet::new(), order };
        s.hide_bars();
        s
    }

    fn hide_bars(&self) {
        for h in &self.bars {
            unsafe {
                if IsWindowVisible(*h).as_bool() {
                    let _ = ShowWindowAsync(*h, SW_HIDE);
                }
            }
        }
    }

    /// Showing a window does not reliably bring it to the front, so the order is set explicitly.
    fn restore_order(&self) {
        let iconic = |h: HWND| unsafe { IsWindow(Some(h)).as_bool() && IsIconic(h).as_bool() };
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_millis(800) && self.minimized.iter().any(|(h, _)| iconic(*h)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        // HWND_TOP has no effect on windows of other programs. So lift the front window once,
        // then place every other window right behind the one before it.
        let mut previous: Option<HWND> = None;
        for &h in &self.order {
            unsafe {
                let topmost = GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
                if !IsWindow(Some(h)).as_bool() || !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || topmost {
                    continue;
                }
                // Never wait for a window that does not respond.
                if SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 200, None).0 == 0 {
                    continue;
                }
                let place = |after| SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                let placed = match previous {
                    Some(p) => place(p),
                    None => place(HWND_TOPMOST).and_then(|_| place(HWND_NOTOPMOST)),
                };
                if placed.is_ok() {
                    previous = Some(h);
                }
            }
        }
    }

    fn remove(&mut self, w: HWND, v: Verdict) {
        let first = self.touched.insert(w.0 as isize);
        unsafe {
            match v {
                Verdict::Minimize => {
                    if first {
                        self.minimized.push((w, IsZoomed(w).as_bool()));
                    }
                    let _ = ShowWindowAsync(w, SW_SHOWMINNOACTIVE);
                }
                Verdict::Hide => {
                    if first {
                        self.hidden.push(w);
                    }
                    let _ = ShowWindowAsync(w, SW_HIDE);
                }
                Verdict::Show => {}
            }
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            for h in &self.bars {
                let _ = ShowWindowAsync(*h, SW_SHOWNA);
            }
            if appbar_state(None) != self.state {
                appbar_state(Some(self.state));
            }
            for h in &self.hidden {
                if IsWindow(Some(*h)).as_bool() {
                    let _ = ShowWindowAsync(*h, SW_SHOWNA);
                }
            }
            for (h, maximized) in self.minimized.iter().rev() {
                if IsWindow(Some(*h)).as_bool() && IsIconic(*h).as_bool() {
                    let _ = ShowWindowAsync(*h, if *maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNOACTIVATE });
                }
            }
        }
        self.restore_order();
        let _ = std::fs::remove_file(marker());
    }
}

struct HotKeys {
    /// Another program already uses one of the shortcuts.
    taken: Option<&'static str>,
}
impl HotKeys {
    const STOP: i32 = 1;
    const PAUSE: i32 = 2;
    fn new() -> Self {
        let mut taken = None;
        for (id, key, name) in [(Self::PAUSE, VK_F8, PAUSE_HOTKEY), (Self::STOP, VK_F9, STOP_HOTKEY)] {
            if unsafe { RegisterHotKey(None, id, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, key.0 as u32) }.is_err() {
                taken = Some(name);
            }
        }
        Self { taken }
    }
}
impl Drop for HotKeys {
    fn drop(&mut self) {
        for id in [Self::STOP, Self::PAUSE] {
            unsafe {
                let _ = UnregisterHotKey(None, id);
            }
        }
    }
}

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn overlaps(r: &RECT, a: &RECT) -> bool {
    r.left < a.right && r.right > a.left && r.top < a.bottom && r.bottom > a.top
}

fn bring_to(w: HWND, area: &RECT) {
    unsafe {
        let maximized = IsZoomed(w).as_bool();
        if maximized || IsIconic(w).as_bool() {
            let _ = ShowWindow(w, SW_RESTORE);
        }
        let Some(r) = filter::frame_rect(w) else { return };
        if !overlaps(&r, area) {
            let (aw, ah) = (area.right - area.left, area.bottom - area.top);
            let (ww, wh) = ((r.right - r.left).min(aw * 9 / 10), (r.bottom - r.top).min(ah * 9 / 10));
            let _ = SetWindowPos(
                w,
                None,
                area.left + (aw - ww) / 2,
                area.top + (ah - wh) / 2,
                ww,
                wh,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
        if maximized {
            let _ = ShowWindow(w, SW_MAXIMIZE);
        }
    }
}

struct Recorder {
    control: Arc<capture::Control>,
    progress: Arc<Mutex<capture::Progress>>,
    thread: JoinHandle<Result<(), String>>,
}

fn run(cfg: &SessionConfig, shared: &Shared, ctx: &eframe::egui::Context) -> Result<Option<PathBuf>, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let _com = Com;
    let m = &cfg.monitor;
    let area = RECT { left: m.x, top: m.y, right: m.x + m.w, bottom: m.y + m.h };
    let filter = Arc::new(Filter::new(&cfg.apps));

    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(HMONITOR(m.handle as *mut _), &mut mi) };
    let gap = mi.rcMonitor.bottom - mi.rcWork.bottom;
    let bar_height = if gap > 20 { gap } else { (48.0 * m.scale) as i32 };

    let mut desk = Desktop::new(m, cfg.taskbar);
    let _stage = Stage::create(cfg, bar_height)?;
    let hotkeys = HotKeys::new();
    // Starting a webcam takes a moment, so use the countdown for it.
    let camera = match &cfg.webcam {
        Some(w) if cfg.output.is_some() => Some(Arc::new(Camera::open(w.device.as_ref().ok_or("No webcam chosen.")?))),
        _ => None,
    };

    // Initial state: only "Open" stays, everything else on this display disappears.
    let mut present = HashSet::new();
    let mut strays = Vec::new();
    for w in filter::app_windows() {
        let app = filter.app_of(w);
        if let Some(i) = app
            && cfg.apps[i].choice.window == WindowMode::Open
        {
            present.insert(i);
            strays.push(w);
        } else if filter::frame_rect(w).is_some_and(|r| overlaps(&r, &area)) && !unsafe { IsIconic(w) }.as_bool() {
            desk.remove(w, Verdict::Minimize);
        }
    }
    for w in strays.into_iter().rev() {
        bring_to(w, &area);
    }
    // Shown after the countdown, hence the later time.
    let mut note = hotkeys.taken.map(|k| (format!("Another program uses {k}"), Instant::now() + Duration::from_secs(3)));
    let mut launched: Vec<(usize, Instant, HashSet<isize>)> = Vec::new();
    let existing = || filter::app_windows().iter().map(|w| w.0 as isize).collect::<HashSet<_>>();
    for (i, a) in cfg.apps.iter().enumerate() {
        if a.choice.window == WindowMode::Open && !present.contains(&i) {
            filter.note_launch(i);
            launched.push((i, Instant::now(), existing()));
            if let Err(e) = apps::launch(a) {
                note = Some((e, Instant::now()));
            }
        }
    }

    let begin = Instant::now();
    let countdown = Duration::from_secs(3);
    let mut recorder: Option<Recorder> = None;

    let result = loop {
        let mut msg = MSG::default();
        unsafe {
            MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_HOTKEY {
                    match msg.wParam.0 as i32 {
                        HotKeys::PAUSE if cfg.output.is_some() && begin.elapsed() >= countdown => {
                            shared.pause.fetch_xor(true, Ordering::Relaxed);
                        }
                        HotKeys::STOP => shared.stop.store(true, Ordering::Relaxed),
                        _ => {}
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        for action in stage::take_actions() {
            let (Action::Launch(i) | Action::Bar(i)) = action;
            let a = &cfg.apps[i];
            if a.choice.window == WindowMode::Off {
                note = Some((format!("{} is set to “Hidden”", a.name), Instant::now()));
                continue;
            }
            let open = filter::app_windows().into_iter().find(|w| filter.app_of(*w) == Some(i));
            if let (Action::Bar(_), Some(w)) = (action, open) {
                unsafe {
                    if GetForegroundWindow() == w {
                        let _ = ShowWindowAsync(w, SW_MINIMIZE);
                    } else {
                        bring_to(w, &area);
                        let _ = SetForegroundWindow(w);
                    }
                }
                continue;
            }
            filter.note_launch(i);
            launched.push((i, Instant::now(), existing()));
            if let Err(e) = apps::launch(a) {
                note = Some((e, Instant::now()));
            }
        }

        // Remove unwanted windows right away.
        for w in filter::visible_windows() {
            let v = filter.verdict(w);
            if v != Verdict::Show && filter::frame_rect(w).is_some_and(|r| overlaps(&r, &area)) {
                desk.remove(w, v);
            }
        }
        desk.hide_bars();

        // Move newly opened windows to the recorded display.
        launched.retain(|l| l.1.elapsed() < Duration::from_secs(20));
        if !launched.is_empty() {
            for w in filter::app_windows() {
                let key = w.0 as isize;
                if launched.iter().any(|l| !l.2.contains(&key) && filter.app_of(w) == Some(l.0))
                    && filter::frame_rect(w).is_some_and(|r| !overlaps(&r, &area))
                    && !unsafe { IsIconic(w) }.as_bool()
                {
                    bring_to(w, &area);
                }
            }
        }

        if note.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(6)) {
            note = None;
        }
        let stop = shared.stop.load(Ordering::Relaxed);
        let t = begin.elapsed();
        if t < countdown {
            if stop {
                break Ok(None);
            }
            let left = 3 - t.as_secs() as u32;
            set_state(shared, ctx, SessionState::Countdown(left));
            continue;
        }
        let Some(output) = &cfg.output else {
            if stop {
                break Ok(None);
            }
            let seconds = (t - countdown).as_secs();
            set_state(shared, ctx, SessionState::Running { seconds, paused: false, note: note.as_ref().map(|n| n.0.clone()) });
            continue;
        };
        let rec = recorder.get_or_insert_with(|| {
            let control = Arc::new(capture::Control::default());
            let progress = Arc::new(Mutex::new(capture::Progress::default()));
            let (c, f, s, p, path) = (cfg.clone(), filter.clone(), control.clone(), progress.clone(), output.clone());
            let cam = camera.clone();
            let thread = std::thread::spawn(move || capture::record(&c, &path, &f, cam.as_deref(), &s, &p));
            Recorder { control, progress, thread }
        });
        rec.control.pause.store(shared.pause.load(Ordering::Relaxed), Ordering::Relaxed);
        if stop || rec.thread.is_finished() {
            rec.control.stop.store(true, Ordering::Relaxed);
            set_state(shared, ctx, SessionState::Finishing);
            let rec = recorder.take().expect("is running");
            // Keep processing messages while the file is being written.
            while !rec.thread.is_finished() {
                unsafe {
                    MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                }
            }
            break match rec.thread.join() {
                Ok(Ok(())) => Ok(Some(output.clone())),
                Ok(Err(e)) => Err(e),
                Err(_) => Err("The recording stopped because of an internal error.".into()),
            };
        }
        let p = rec.progress.lock().unwrap().clone();
        set_state(
            shared,
            ctx,
            SessionState::Running { seconds: p.seconds, paused: p.paused, note: p.note.or(note.as_ref().map(|n| n.0.clone())) },
        );
    };
    result
}

fn set_state(shared: &Shared, ctx: &eframe::egui::Context, s: SessionState) {
    let mut cur = shared.state.lock().unwrap();
    if *cur != s {
        *cur = s;
        ctx.request_repaint();
    }
}

