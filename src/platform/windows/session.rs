//! Course of a recording: prepare the desktop, filter windows, record, restore everything.

use super::areas::{Areas, Board};
use super::filter::{self, Filter, Verdict};
use super::guard::{Lookout, Watching};
use super::notifications::Quiet;
use super::opened::Opened;
use super::overlay::Overlay;
use super::places::{self, Home, Keeper};
use super::shortcuts::modifiers;
use super::stage::{self, Action, Stage};
use super::webcam::LiveWebcam;
use super::{apps, capture, display, main_window};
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
    areas: Arc<Board>,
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
            areas: Arc::new(Board { state: Mutex::new(AreaBoard { areas: cfg.areas.clone(), ..Default::default() }), ..Default::default() }),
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
    /// The areas as they are now. They also change by dragging.
    pub fn areas(&self) -> AreaBoard {
        self.shared.areas.state.lock().unwrap().clone()
    }
    pub fn area(&mut self, c: AreaCommand) {
        self.shared.areas.commands.lock().unwrap().push(c);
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
    /// Width to height of the camera picture, as soon as there is one.
    pub fn camera_aspect(&self) -> Option<f32> {
        self.shared.webcam.frame().map(|f| f.w as f32 / f.h as f32)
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

/// The part of a display that maximized windows fill.
#[derive(Clone, Copy, PartialEq, Debug)]
struct WorkArea {
    display: RECT,
    work: RECT,
}

impl WorkArea {
    fn of(monitor: HMONITOR) -> Option<Self> {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool().then_some(Self { display: mi.rcMonitor, work: mi.rcWork })
    }

    /// Height of the Windows taskbar, if it takes up room.
    fn bar(&self) -> Option<i32> {
        Some(self.display.bottom - self.work.bottom).filter(|h| *h > 20)
    }

    /// Without the Windows taskbar, but with room for our own one. Other bars at the edges keep theirs.
    fn clean(&self, own_bar: i32) -> Self {
        let free = if self.bar().is_some() { self.display.bottom } else { self.work.bottom };
        Self { work: RECT { bottom: free.min(self.display.bottom - own_bar), ..self.work }, ..*self }
    }

    /// Only for this display, unlike "Automatically hide the taskbar", and only until the next restart.
    /// Does nothing if there is no such display any more.
    fn apply(&self) {
        let now = Self::of(unsafe { MonitorFromRect(&self.display, MONITOR_DEFAULTTONEAREST) });
        if now.is_some_and(|n| n.display == self.display && n.work != self.work) {
            let mut r = self.work;
            unsafe {
                let _ = SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(&mut r as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            }
        }
    }

    fn to_text(self) -> String {
        [self.display, self.work].iter().flat_map(|r| [r.left, r.top, r.right, r.bottom]).map(|v| v.to_string()).collect::<Vec<_>>().join(" ")
    }

    fn from_text(line: &str) -> Option<Self> {
        let v: Vec<i32> = line.split(' ').map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let rect = |v: &[i32]| RECT { left: v[0], top: v[1], right: v[2], bottom: v[3] };
        (v.len() == 8).then(|| Self { display: rect(&v[..4]), work: rect(&v[4..]) })
    }
}

/// After a crash: show the taskbar and notifications again.
pub fn recover() {
    if let Ok(text) = std::fs::read_to_string(marker()) {
        // Runs before the user interface has set this.
        display::use_real_pixels();
        for h in taskbars() {
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNA);
            }
        }
        // Up to version 1.4.0 the taskbar was set to hide automatically.
        let mut lines = text.lines();
        if let Some(state) = lines.next().and_then(|l| l.trim().parse().ok()) {
            appbar_state(Some(state));
        }
        let mut done = true;
        let mut homes = Vec::new();
        for line in lines {
            if let Some(w) = WorkArea::from_text(line) {
                w.apply();
            } else if let Some(q) = Quiet::from_text(line) {
                done = q.restore();
            } else if let Some(h) = Home::from_text(line) {
                homes.push(h);
            }
        }
        places::put_back(&homes);
        // Otherwise the next start tries again.
        if done {
            let _ = std::fs::remove_file(marker());
        }
    }
}

fn handle(m: &MonitorInfo) -> HMONITOR {
    HMONITOR(m.handle as *mut _)
}

/// Restores everything on exit, even after errors.
struct Desktop {
    /// Hidden taskbars of Windows, only on the chosen displays.
    bars: Vec<HWND>,
    /// Work areas from before, and as they should be now.
    areas: Vec<(WorkArea, WorkArea)>,
    /// Window and whether it was maximized.
    minimized: Vec<(HWND, bool)>,
    hidden: Vec<HWND>,
    touched: HashSet<isize>,
    /// All app windows before the recording, front to back.
    order: Vec<HWND>,
    /// Where these windows were.
    homes: Vec<Home>,
    /// "Do not disturb" as it was before, if it is changed.
    quiet: Option<Quiet>,
}

fn show_bar(h: HWND) {
    unsafe {
        let _ = ShowWindowAsync(h, SW_SHOWNA);
    }
}

impl Desktop {
    fn new(cfg: &SessionConfig, bar_heights: &[i32]) -> Self {
        let order = filter::app_windows();
        let homes = order.iter().filter_map(|w| Home::of(*w)).collect();
        let mut s = Self { homes, bars: Vec::new(), areas: Vec::new(), minimized: Vec::new(), hidden: Vec::new(), touched: HashSet::new(), order, quiet: None };
        s.follow(cfg, bar_heights);
        s
    }

    /// Hides the taskbars on the chosen displays and gives maximized windows their room. Also after a
    /// display was plugged in or unplugged: then Windows moves the taskbars, and those that are not on a
    /// chosen display any more come back.
    fn follow(&mut self, cfg: &SessionConfig, bar_heights: &[i32]) {
        let monitors: Vec<(HMONITOR, i32)> =
            cfg.connected().map(|(i, d)| (handle(&d.monitor), if cfg.taskbar { bar_heights[i] } else { 0 })).collect();
        let before = std::mem::take(&mut self.areas);
        for (monitor, own_bar) in &monitors {
            let Some(now) = WorkArea::of(*monitor) else { continue };
            // Anything else than before and than we have set comes from Windows, for example because the
            // taskbar is on this display now.
            let known = before.iter().find(|(old, new)| now == *old || now == *new).map(|(old, _)| *old);
            let old = known.unwrap_or(now);
            self.areas.push((old, old.clean(*own_bar)));
        }
        self.write_marker();

        let chosen = |h: HWND| monitors.iter().any(|m| m.0 == unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) });
        let (stay, back): (Vec<HWND>, Vec<HWND>) = self.bars.iter().partition(|h| chosen(**h));
        back.into_iter().for_each(show_bar);
        self.bars = stay;
        for h in taskbars() {
            if chosen(h) && unsafe { IsWindowVisible(h) }.as_bool() && !self.bars.contains(&h) {
                self.bars.push(h);
            }
        }
        self.keep();
    }

    /// Before anything changes, so that it can be repaired after a crash. Older versions skip lines they do not know.
    fn write_marker(&self) {
        let areas = self.areas.iter().map(|(old, _)| old.to_text());
        let text: Vec<String> = [appbar_state(None).to_string()].into_iter().chain(areas).chain(self.quiet.as_ref().map(Quiet::to_text)).chain(self.homes.iter().map(Home::to_text)).collect();
        let _ = std::fs::create_dir_all(Settings::dir());
        let _ = std::fs::write(marker(), text.join("\n"));
    }

    /// Turns on "Do not disturb", or puts it back.
    fn set_quiet(&mut self, on: bool) {
        if !on {
            if self.quiet.as_ref().is_some_and(Quiet::restore) {
                self.quiet = None;
                self.write_marker();
            }
        } else if self.quiet.is_none() {
            self.quiet = Quiet::needed();
            if let Some(q) = self.quiet.clone() {
                self.write_marker();
                // If this is not allowed, the picture stops while a notification is shown. The old state is
                // kept anyway, in case Windows was only slow.
                q.turn_on();
            }
        }
    }

    /// Windows shows its taskbar again now and then, and takes the room for it when other windows are opened
    /// or closed.
    fn keep(&self) {
        self.hide_bars();
        self.areas.iter().for_each(|(_, new)| new.apply());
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

    fn wait_for_minimized(&self) {
        let iconic = |h: HWND| unsafe { IsWindow(Some(h)).as_bool() && IsIconic(h).as_bool() };
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_millis(800) && self.minimized.iter().any(|(h, _)| iconic(*h)) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Showing a window does not reliably bring it to the front, so the order is set explicitly.
    fn restore_order(&self) {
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
            self.bars.iter().copied().for_each(show_bar);
            self.areas.iter().for_each(|(old, _)| old.apply());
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
        self.wait_for_minimized();
        // After the work areas are back, maximized windows depend on them.
        places::put_back(&self.homes);
        self.restore_order();
        // If Windows did not put it back, the note stays, and the next start tries again.
        if self.quiet.as_ref().is_none_or(Quiet::restore) {
            let _ = std::fs::remove_file(marker());
        }
    }
}

struct HotKeys {
    ids: Vec<i32>,
    /// Another program already uses these.
    taken: Vec<String>,
}
impl HotKeys {
    fn new(list: &[(Command, Shortcut, String)]) -> Self {
        let mut s = Self { ids: Vec::new(), taken: Vec::new() };
        for (command, keys, name) in list {
            let id = *command as i32 + 1;
            match unsafe { RegisterHotKey(None, id, modifiers(keys), keys.key as u32) } {
                Ok(_) => s.ids.push(id),
                Err(_) => s.taken.push(name.clone()),
            }
        }
        s
    }

    fn command(id: usize) -> Option<Command> {
        Command::ALL.into_iter().find(|c| *c as usize + 1 == id)
    }
}
impl Drop for HotKeys {
    fn drop(&mut self) {
        for id in &self.ids {
            unsafe {
                let _ = UnregisterHotKey(None, *id);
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

/// The chosen displays that are connected, the one with the icons first.
fn areas(cfg: &SessionConfig) -> Vec<RECT> {
    cfg.connected().map(|(_, d)| &d.monitor).map(|m| RECT { left: m.x, top: m.y, right: m.x + m.w, bottom: m.y + m.h }).collect()
}

/// Whether a window is visible on one of the chosen displays, at least in part.
fn on_stage(w: HWND, areas: &[RECT]) -> bool {
    filter::frame_rect(w).is_some_and(|r| areas.iter().any(|a| overlaps(&r, a)))
}

/// Shows a window on the chosen displays. It stays where it is if that is one of them.
fn bring_to(w: HWND, areas: &[RECT]) {
    let Some(area) = areas.first() else { return };
    unsafe {
        let maximized = IsZoomed(w).as_bool();
        if maximized || IsIconic(w).as_bool() {
            let _ = ShowWindow(w, SW_RESTORE);
        }
        let Some(r) = filter::frame_rect(w) else { return };
        if !on_stage(w, areas) {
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
    thread: JoinHandle<Result<Option<String>, String>>,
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

fn run(cfg: &SessionConfig, shared: &Shared, ctx: &eframe::egui::Context) -> Result<Saved, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let _com = Com;
    let mut cfg = cfg.clone();
    let mut screens = areas(&cfg);
    let filter = Arc::new(Filter::new(&cfg.apps));
    // As high as the taskbar of Windows on the same display.
    let bar_height = |d: &StageDisplay| WorkArea::of(handle(&d.monitor)).and_then(|w| w.bar()).unwrap_or((48.0 * d.monitor.scale) as i32);
    let bar_heights: Vec<i32> = cfg.displays.iter().map(bar_height).collect();

    let mut opened = Opened::new();
    let mut desk = Desktop::new(&cfg, &bar_heights);
    desk.set_quiet(cfg.hide_notifications);
    filter.set_hide_banners(cfg.hide_notifications);
    let mut stage = Stage::create(&cfg, &bar_heights)?;
    let hotkeys = HotKeys::new(&cfg.shortcuts);
    // Starting a webcam takes a moment, so use the countdown for it.
    shared.webcam.sync();
    let mut overlay = Overlay::open(cfg.webcam_spots(), shared.webcam.clone());

    let mut keeper = Keeper::new(cfg.places.clone());
    let mut connected: Vec<MonitorInfo> = cfg.connected().map(|(_, d)| d.monitor.clone()).collect();
    let watch = Lookout::new(filter.clone(), cfg.areas.clone(), cfg.places.keys().cloned(), connected.clone());
    // Initial state: only `WindowMode::Open` stays, everything else on these displays disappears.
    let mut present = HashSet::new();
    let mut strays = Vec::new();
    for w in filter::app_windows() {
        let app = filter.app_of(w);
        if let Some(i) = app
            && cfg.apps[i].choice.window == WindowMode::Open
        {
            present.insert(i);
            strays.push((w, i));
        } else if on_stage(w, &screens) && !unsafe { IsIconic(w) }.as_bool() {
            desk.remove(w, Verdict::Minimize);
            keeper.leaves(w);
        }
    }
    for (w, app) in strays.into_iter().rev() {
        if !keeper.show(w, app, &filter, &connected) {
            bring_to(w, &screens);
        }
    }
    // Shown after the countdown, hence the later time.
    let mut note: Note = (!hotkeys.taken.is_empty())
        .then(|| (format!("Another program uses {}", hotkeys.taken.join(" and ")), Instant::now() + Duration::from_secs(3)));
    for i in 0..cfg.apps.len() {
        if cfg.apps[i].choice.window == WindowMode::Open && !present.contains(&i) {
            launch(&cfg, i, &filter, &mut opened, &mut note);
        }
    }

    let _watching = Watching::start(watch.clone());
    let fields = Areas::start(shared.areas.clone(), watch.clone(), ctx.clone());
    let begin = Instant::now();
    let countdown = Duration::from_secs(3);
    let mut looked = begin;
    let mut recorder: Option<Recorder> = None;

    let result = loop {
        let mut msg = MSG::default();
        // Only while the webcam window glides to its place it needs more pictures.
        let pause = if overlay.as_ref().is_some_and(Overlay::moving) { 8 } else { 30 };
        unsafe {
            MsgWaitForMultipleObjects(None, false, pause, QS_ALLINPUT);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_HOTKEY {
                    match HotKeys::command(msg.wParam.0) {
                        Some(Command::Pause) if !cfg.output.is_empty() && begin.elapsed() >= countdown => {
                            shared.pause.fetch_xor(true, Ordering::Relaxed);
                        }
                        Some(Command::Webcam) if shared.webcam.get().device.is_none() => {
                            note = Some(("Choose a webcam first".into(), Instant::now()));
                        }
                        Some(Command::Webcam) => shared.webcam.change(|w| w.on = !w.on),
                        Some(Command::Window) => toggle_main_window(),
                        Some(Command::Stop) => shared.stop.store(true, Ordering::Relaxed),
                        _ => {}
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Displays can be unplugged at any time. This takes only a fraction of a millisecond.
        if looked.elapsed() > Duration::from_millis(200) {
            looked = Instant::now();
            let now = display::monitors();
            if !now.is_empty() && cfg.follow(&now) {
                screens = areas(&cfg);
                connected = cfg.connected().map(|(_, d)| d.monitor.clone()).collect();
                watch.change(|g| g.set_displays(connected.clone()));
                desk.follow(&cfg, &bar_heights);
                if let Err(e) = stage.update(&cfg, &bar_heights) {
                    note = Some((e, Instant::now()));
                }
                if let Some(o) = &overlay {
                    o.set_spots(cfg.webcam_spots());
                    o.raise();
                }
                if let Some(d) = cfg.displays.iter().find(|d| d.gone) {
                    note = Some((format!("{} is not connected any more", d.monitor.name), Instant::now()));
                }
            }
        }

        let update = shared.update.lock().unwrap().take();
        if let Some(mut new) = update {
            // The user interface does not know what has happened to the displays meanwhile.
            for (n, old) in new.displays.iter_mut().zip(&cfg.displays) {
                let size = (old.monitor.w as u32, old.monitor.h as u32);
                if n.wallpaper.dimensions() != size {
                    // Keep it as it is, unless the wallpaper is another one.
                    n.wallpaper = Arc::new(crate::wallpaper::cover(&n.wallpaper, size.0, size.1));
                }
                (n.monitor, n.gone) = (old.monitor.clone(), old.gone);
            }
            let old = std::mem::replace(&mut cfg, new);
            cfg.output = old.output.clone();
            cfg.sound.volumes = old.sound.volumes.clone();
            // First the filter: a window that was just removed must not get into the next frame.
            filter.set_modes(&cfg.apps);
            filter.set_hide_banners(cfg.hide_notifications);
            if cfg.hide_notifications != old.hide_notifications {
                desk.set_quiet(cfg.hide_notifications);
            }
            if let Some(r) = &recorder {
                *r.control.update.lock().unwrap() = Some(cfg.clone());
            }
            if cfg.taskbar != old.taskbar {
                desk.follow(&cfg, &bar_heights);
            }
            // Not the volume: the desktop looks the same.
            let choices = |c: &SessionConfig| c.apps.iter().map(|a| a.choice.window).collect::<Vec<_>>();
            let (before, after) = (choices(&old), choices(&cfg));
            // Icons may still be loading when the recording starts.
            let icons = |c: &SessionConfig| c.apps.iter().map(|a| a.selected() && a.icon.is_some()).collect::<Vec<_>>();
            if (cfg.taskbar, cfg.dark_taskbar) != (old.taskbar, old.dark_taskbar) || before != after || icons(&old) != icons(&cfg) || !Arc::ptr_eq(&cfg.displays[0].wallpaper, &old.displays[0].wallpaper) {
                if let Err(e) = stage.update(&cfg, &bar_heights) {
                    note = Some((e, Instant::now()));
                }
                if let Some(o) = &overlay {
                    o.raise();
                }
            }
            for i in (0..after.len()).filter(|&i| after[i] == WindowMode::Open && before[i] != WindowMode::Open) {
                let open: Vec<HWND> = filter::app_windows().into_iter().filter(|w| filter.app_of(*w) == Some(i)).collect();
                for &w in open.iter().rev() {
                    if !keeper.show(w, i, &filter, &connected) {
                        bring_to(w, &screens);
                    }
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
                        if !keeper.show(w, i, &filter, &connected) {
                            bring_to(w, &screens);
                        }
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
            if v != Verdict::Show && on_stage(w, &screens) {
                desk.remove(w, v);
            }
        }
        desk.keep();

        // Move newly opened windows to the chosen displays, unless they are on one of them.
        for w in opened.arrived(&filter) {
            if filter::frame_rect(w).is_some() && !unsafe { IsIconic(w) }.as_bool() {
                let placed = filter.allowed_app(w).is_some_and(|app| keeper.show(w, app, &filter, &connected));
                if !placed && !on_stage(w, &screens) {
                    bring_to(w, &screens);
                }
            }
        }
        keeper.update(&filter, &connected, |w| on_stage(w, &screens));
        watch.set_settled(keeper.settled());

        if note.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(6)) {
            note = None;
        }
        let stop = shared.stop.load(Ordering::Relaxed);
        let t = begin.elapsed();
        // Setting up the desktop begins right away.
        if t < countdown && !cfg.output.is_empty() {
            if stop {
                break Ok(Saved::default());
            }
            let left = 3 - t.as_secs() as u32;
            set_state(shared, ctx, SessionState::Countdown(left));
            continue;
        }
        if cfg.output.is_empty() {
            if stop {
                break Ok(Saved { places: keeper.seen(&cfg.apps), ..Default::default() });
            }
            let seconds = t.as_secs();
            let note = note.as_ref().map(|n| n.0.clone()).or_else(|| shared.webcam.error().filter(|_| shared.webcam.get().on));
            set_state(shared, ctx, SessionState::Running { seconds, paused: false, note });
            continue;
        }
        let rec = recorder.get_or_insert_with(|| {
            let control = Arc::new(capture::Control { levels: shared.levels.clone(), ..Default::default() });
            let progress = Arc::new(Mutex::new(capture::Progress::default()));
            let (c, f, s, p, w) = (cfg.clone(), filter.clone(), control.clone(), progress.clone(), watch.clone());
            let webcam = shared.webcam.clone();
            let thread = std::thread::spawn(move || capture::record(&c, &f, &webcam, &s, &p, &w));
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
                Ok(Ok(note)) => Ok(Saved { files: cfg.output.clone(), note, ..Default::default() }),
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
    drop(fields);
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

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn maximized_windows_leave_room_only_for_our_own_taskbar() {
        // Left of and above the main display.
        let display = rect(-2560, -300, 0, 1140);
        let with_bar = WorkArea { display, work: rect(-2560, -300, 0, 1068) };
        assert_eq!(with_bar.bar(), Some(72));
        assert_eq!(with_bar.clean(0).work, display);
        assert_eq!(with_bar.clean(72), with_bar);
        // No taskbar on this display, and another bar at the left edge.
        let other = WorkArea { display, work: rect(-2500, -300, 0, 1140) };
        assert_eq!((other.bar(), other.clean(0)), (None, other));
        assert_eq!(other.clean(48).work, rect(-2500, -300, 0, 1092));
        // What is written down for a crash can be read again.
        assert_eq!(WorkArea::from_text(&with_bar.to_text()), Some(with_bar));
        assert_eq!((WorkArea::from_text("1 2 3"), WorkArea::from_text("2")), (None, None));
    }

    /// Hides the taskbars of Windows for a moment, on all displays: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn taskbars_come_back() {
        display::use_real_pixels();
        let mut cfg = SessionConfig {
            displays: display::monitors().into_iter().map(|monitor| StageDisplay { monitor, wallpaper: Default::default(), gone: false }).collect(),
            label_dark: false,
            label_shadow: false,
            apps: Vec::new(),
            taskbar: false,
            dark_taskbar: false,
            cursor: false,
            hide_notifications: false,
            sound: SoundConfig::new(&Settings::default(), &[], &[]),
            separate_tracks: false,
            every_app: false,
            webcam: Webcam::default(),
            videos: Settings::default().videos(&display::monitors()),
            fps: 60,
            graphics: None,
            shortcuts: Vec::new(),
            places: Places::new(),
            areas: Vec::new(),
            output: Vec::new(),
        };
        let state = || {
            let areas: Vec<_> = display::monitors().iter().map(|m| WorkArea::of(handle(m)).unwrap()).collect();
            let shown: Vec<_> = taskbars().into_iter().map(|h| (h.0 as isize, unsafe { IsWindowVisible(h) }.as_bool())).collect();
            (areas, shown, appbar_state(None), super::super::notifications::profile())
        };
        let until = |done: &dyn Fn() -> bool| {
            let begin = Instant::now();
            while !done() && begin.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(20));
            }
            done()
        };
        let before = state();
        let heights = vec![50; cfg.displays.len()];

        // One display after the other: the others must not notice.
        for i in 0..cfg.displays.len() {
            let mut one = cfg.clone();
            one.displays = vec![cfg.displays[i].clone()];
            let mut desk = Desktop::new(&one, &heights);
            let clean = |desk: &Desktop, on: bool| {
                desk.keep();
                let areas = state().0;
                let bar = if on { 50 } else { 0 };
                (0..areas.len()).all(|k| areas[k] == if k == i { before.0[k].clean(bar) } else { before.0[k] })
            };
            assert!(until(&|| clean(&desk, false)), "display {i}: {:?}", state());
            // Windows takes the room for its taskbar again, as it does when windows are opened.
            before.0[i].apply();
            assert_eq!(state().0, before.0);
            assert!(until(&|| clean(&desk, false)), "display {i}, again: {:?}", state());
            one.taskbar = true;
            desk.follow(&one, &heights);
            assert!(until(&|| clean(&desk, true)), "display {i} with our own taskbar: {:?}", state());
            let hidden: Vec<isize> = desk.bars.iter().map(|h| h.0 as isize).collect();
            assert!(until(&|| state().1.iter().all(|(h, shown)| *shown != hidden.contains(h))), "{:?}", state());
            drop(desk);
            assert!(until(&|| state() == before), "display {i}: {:?} instead of {before:?}", state());
        }

        // All of them, and a crash instead of a proper end.
        cfg.taskbar = false;
        let mut desk = Desktop::new(&cfg, &heights);
        desk.set_quiet(true);
        std::mem::forget(desk);
        assert!(until(&|| state().1.iter().all(|b| !b.1)));
        assert_ne!(state().3, before.3, "“Do not disturb” was on already");
        recover();
        assert!(until(&|| state() == before), "after a crash: {:?} instead of {before:?}", state());
        assert!(!marker().exists());
    }
}
