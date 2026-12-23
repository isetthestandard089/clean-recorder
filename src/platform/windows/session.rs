//! Course of a recording: prepare the desktop, filter windows, record, restore everything.

use super::filter::{self, Filter, Verdict};
use super::opened::Opened;
use super::overlay::Overlay;
use super::stage::{self, Action, Stage};
use super::webcam::LiveWebcam;
use super::{apps, capture, main_window};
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
    webcam: Arc<LiveWebcam>,
    /// Changed settings, until the session has taken them over.
    update: Mutex<Option<SessionConfig>>,
    volumes: Mutex<Option<Volumes>>,
    levels: Arc<Mutex<Option<Levels>>>,
    /// Apps to start, by their place in the list.
    open: Mutex<Vec<usize>>,
}

pub struct Session {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(cfg: SessionConfig, ctx: eframe::egui::Context) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            state: Mutex::new(SessionState::Countdown(3)),
            webcam: Arc::new(LiveWebcam::new(cfg.webcam.clone())),
            update: Mutex::new(None),
            volumes: Mutex::new(None),
            levels: Arc::default(),
            open: Mutex::default(),
        });
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&cfg, &s, &ctx)))
                .unwrap_or_else(|_| Err("The recording stopped because of an internal error.".into()));
            s.webcam.close();
            show_main_window();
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
    /// Only the volumes. Much less work than `update`, a moving slider calls it with every picture.
    pub fn set_volumes(&mut self, v: Volumes) {
        *self.shared.volumes.lock().unwrap() = Some(v);
    }
    /// How loud everything is; `None` as long as nothing is recorded.
    pub fn levels(&self) -> Option<Levels> {
        self.shared.levels.lock().unwrap().clone()
    }
    /// Starts an app in the video, like a double-click on its icon.
    pub fn open_app(&mut self, app: usize) {
        self.shared.open.lock().unwrap().push(app);
    }
    /// Changes a running session. File, display, size, frames per second, quality and volumes stay as they are.
    pub fn update(&mut self, cfg: SessionConfig) {
        *self.shared.update.lock().unwrap() = Some(cfg);
    }
    /// The webcam as it is now. It also changes by dragging and with the shortcut.
    pub fn webcam(&self) -> Webcam {
        self.shared.webcam.get()
    }
    pub fn set_webcam(&mut self, w: Webcam) {
        self.shared.webcam.change(|x| *x = w);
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

/// Hides the control window or shows it again. It stays reachable without the Windows taskbar.
fn toggle_main_window() {
    let h = main_window();
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, keep);
        } else {
            let _ = ShowWindowAsync(h, SW_SHOWMINNOACTIVE);
        }
    }
}

/// At the end. A minimized window is not redrawn, so it would never notice that the recording is over.
fn show_main_window() {
    let h = main_window();
    let begin = Instant::now();
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        while IsIconic(h).as_bool() && begin.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(10));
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
        let order = filter::app_windows();
        let s = Self { bars, state, minimized: Vec::new(), hidden: Vec::new(), touched: HashSet::new(), order };
        if !own_bar {
            s.reserve_bar(false);
        }
        s.hide_bars();
        s
    }

    /// Without our own taskbar, a strip would stay empty below maximized windows.
    fn reserve_bar(&self, on: bool) {
        if !self.bars.is_empty() {
            appbar_state(Some(if on { self.state } else { self.state | ABS_AUTOHIDE }));
        }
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
    const WEBCAM: i32 = 3;
    const WINDOW: i32 = 4;
    const ALL: [(i32, VIRTUAL_KEY, &str); 4] = [
        (Self::WINDOW, VK_F6, WINDOW_HOTKEY),
        (Self::WEBCAM, VK_F7, WEBCAM_HOTKEY),
        (Self::PAUSE, VK_F8, PAUSE_HOTKEY),
        (Self::STOP, VK_F9, STOP_HOTKEY),
    ];
    fn new() -> Self {
        let mut taken = None;
        for (id, key, name) in Self::ALL {
            if unsafe { RegisterHotKey(None, id, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, key.0 as u32) }.is_err() {
                taken = Some(name);
            }
        }
        Self { taken }
    }
}
impl Drop for HotKeys {
    fn drop(&mut self) {
        for (id, ..) in Self::ALL {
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

type Note = Option<(String, Instant)>;

fn launch(cfg: &SessionConfig, i: usize, filter: &Filter, opened: &mut Opened, note: &mut Note) {
    filter.note_launch(i);
    opened.launch(i, filter);
    if let Err(e) = apps::launch(&cfg.apps[i]) {
        opened.failed();
        *note = Some((e, Instant::now()));
    }
}

/// Waits a moment and processes the messages of our own windows.
fn wait() {
    let mut msg = MSG::default();
    unsafe {
        MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

/// Windows may refuse to bring a window of another program to the front, this way always works.
fn raise(w: HWND) {
    unsafe {
        let topmost = GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        for after in [HWND_TOPMOST, HWND_NOTOPMOST].into_iter().filter(|_| !topmost) {
            let _ = SetWindowPos(w, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
    }
}

fn run(cfg: &SessionConfig, shared: &Shared, ctx: &eframe::egui::Context) -> Result<Option<PathBuf>, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let _com = Com;
    let mut cfg = cfg.clone();
    let m = &cfg.monitor.clone();
    let area = RECT { left: m.x, top: m.y, right: m.x + m.w, bottom: m.y + m.h };
    let filter = Arc::new(Filter::new(&cfg.apps));

    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(HMONITOR(m.handle as *mut _), &mut mi) };
    let gap = mi.rcMonitor.bottom - mi.rcWork.bottom;
    let bar_height = if gap > 20 { gap } else { (48.0 * m.scale) as i32 };

    let mut opened = Opened::new();
    let mut desk = Desktop::new(m, cfg.taskbar);
    let mut stage = Stage::create(&cfg, bar_height)?;
    let hotkeys = HotKeys::new();
    // Starting a webcam takes a moment, so use the countdown for it.
    shared.webcam.sync();
    let mut overlay = Overlay::open(WebcamPlace::new(m, &cfg.layout, cfg.out_size), shared.webcam.clone(), m.scale);

    // Initial state: only `WindowMode::Open` stays, everything else on this display disappears.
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
    let mut note: Note = hotkeys.taken.map(|k| (format!("Another program uses {k}"), Instant::now() + Duration::from_secs(3)));
    for i in 0..cfg.apps.len() {
        if cfg.apps[i].choice.window == WindowMode::Open && !present.contains(&i) {
            launch(&cfg, i, &filter, &mut opened, &mut note);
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
                        HotKeys::WEBCAM if shared.webcam.get().device.is_none() => {
                            note = Some(("Choose a webcam first".into(), Instant::now()));
                        }
                        HotKeys::WEBCAM => shared.webcam.change(|w| w.on = !w.on),
                        HotKeys::WINDOW => toggle_main_window(),
                        HotKeys::STOP => shared.stop.store(true, Ordering::Relaxed),
                        _ => {}
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let update = shared.update.lock().unwrap().take();
        if let Some(new) = update {
            let old = std::mem::replace(&mut cfg, new);
            cfg.output = old.output.clone();
            cfg.sound.volumes = old.sound.volumes.clone();
            // First the filter: a window that was just removed must not get into the next frame.
            filter.set_modes(&cfg.apps);
            if let Some(r) = &recorder {
                *r.control.update.lock().unwrap() = Some(cfg.clone());
            }
            if cfg.taskbar != old.taskbar {
                desk.reserve_bar(cfg.taskbar);
            }
            // Not the volume: the desktop looks the same.
            let choices = |c: &SessionConfig| c.apps.iter().map(|a| a.choice.window).collect::<Vec<_>>();
            let (before, after) = (choices(&old), choices(&cfg));
            if cfg.taskbar != old.taskbar || before != after || !Arc::ptr_eq(&cfg.wallpaper, &old.wallpaper) {
                if let Err(e) = stage.update(&cfg, bar_height) {
                    note = Some((e, Instant::now()));
                }
                if let Some(o) = &overlay {
                    o.raise();
                }
            }
            for i in (0..after.len()).filter(|&i| after[i] == WindowMode::Open && before[i] != WindowMode::Open) {
                let open: Vec<HWND> = filter::app_windows().into_iter().filter(|w| filter.app_of(*w) == Some(i)).collect();
                for &w in open.iter().rev() {
                    bring_to(w, &area);
                }
                match open.first() {
                    Some(&w) => unsafe {
                        let _ = SetForegroundWindow(w);
                    },
                    None => launch(&cfg, i, &filter, &mut opened, &mut note),
                }
            }
        }

        if let Some(v) = shared.volumes.lock().unwrap().take() {
            cfg.sound.volumes = v.clone();
            if let Some(r) = &recorder {
                *r.control.volumes.lock().unwrap() = Some(v);
            }
        }

        shared.webcam.sync();
        if let Some(o) = &mut overlay {
            o.update(shared.webcam.frame());
        }

        let open = std::mem::take(&mut *shared.open.lock().unwrap());
        for action in stage::take_actions().into_iter().chain(open.into_iter().map(Action::Launch)) {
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
            launch(&cfg, i, &filter, &mut opened, &mut note);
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
        for w in opened.arrived(&filter) {
            if filter::frame_rect(w).is_some_and(|r| !overlaps(&r, &area)) && !unsafe { IsIconic(w) }.as_bool() {
                bring_to(w, &area);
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
            let note = note.as_ref().map(|n| n.0.clone()).or_else(|| shared.webcam.error().filter(|_| shared.webcam.get().on));
            set_state(shared, ctx, SessionState::Running { seconds, paused: false, note });
            continue;
        };
        let rec = recorder.get_or_insert_with(|| {
            let control = Arc::new(capture::Control { levels: shared.levels.clone(), ..Default::default() });
            let progress = Arc::new(Mutex::new(capture::Progress::default()));
            let (c, f, s, p, path) = (cfg.clone(), filter.clone(), control.clone(), progress.clone(), output.clone());
            let webcam = shared.webcam.clone();
            let thread = std::thread::spawn(move || capture::record(&c, &path, &f, &webcam, &s, &p));
            Recorder { control, progress, thread }
        });
        rec.control.pause.store(shared.pause.load(Ordering::Relaxed), Ordering::Relaxed);
        if stop || rec.thread.is_finished() {
            rec.control.stop.store(true, Ordering::Relaxed);
            drop(overlay.take());
            set_state(shared, ctx, SessionState::Finishing);
            let rec = recorder.take().expect("is running");
            // Keep processing messages while the file is being written.
            while !rec.thread.is_finished() {
                wait();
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
            SessionState::Running {
                seconds: p.seconds,
                paused: p.paused,
                note: p.note.or(note.as_ref().map(|n| n.0.clone())).or(p.hint),
            },
        );
    };

    // The video is complete, so none of this is in it. Our own desktop still covers the rest.
    if !opened.is_empty() {
        set_state(shared, ctx, SessionState::Finishing);
    }
    let stay = opened.close(&filter, wait);
    drop(overlay);
    drop(hotkeys);
    drop(stage);
    drop(desk);
    // The question of an app must not be behind the other windows.
    stay.into_iter().rev().for_each(raise);
    result
}

fn set_state(shared: &Shared, ctx: &eframe::egui::Context, s: SessionState) {
    let mut cur = shared.state.lock().unwrap();
    if *cur != s {
        *cur = s;
        ctx.request_repaint();
    }
}

