//! Puts windows where they were when the desktop was set up, remembers where they are meanwhile, and puts
//! windows that were open before back at the end.
//!
//! Nothing here waits for another program: every step is only requested, and the next look a moment later
//! tells what has become of it.

use super::filter::{self, Filter};
use super::hwnd;
use crate::model::*;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// How long a window is corrected: some apps move their window themselves after they have started.
const PATIENCE: Duration = Duration::from_secs(2);
/// A window that does not get any closer, for example because it has a smallest size, is left alone.
const TRIES: u32 = 12;

fn as_array(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right - r.left, r.bottom - r.top]
}

fn window_rect(w: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(w, &mut r) }.ok().map(|_| r)
}

fn style(w: HWND) -> u32 {
    unsafe { GetWindowLongW(w, GWL_STYLE) as u32 }
}

fn iconic(w: HWND) -> bool {
    unsafe { IsIconic(w) }.as_bool()
}

fn zoomed(w: HWND) -> bool {
    unsafe { IsZoomed(w) }.as_bool()
}

/// The user moves or resizes the window with the mouse right now.
pub fn held(w: HWND) -> bool {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe {
        let thread = GetWindowThreadProcessId(w, None);
        GetGUIThreadInfo(thread, &mut info).is_ok() && info.flags.0 & GUI_INMOVESIZE.0 != 0 && info.hwndMoveSize == w
    }
}

/// How a window looks. Browsers in full screen can be maximized at the same time.
pub fn state_of(w: HWND, frame: [i32; 4], displays: &[MonitorInfo]) -> WindowState {
    let whole = |m: &MonitorInfo| frame == [m.x, m.y, m.w, m.h];
    if style(w) & WS_CAPTION.0 != WS_CAPTION.0 && displays.iter().any(whole) {
        WindowState::FullScreen
    } else if zoomed(w) {
        WindowState::Maximized
    } else {
        WindowState::Normal
    }
}

/// Where a window is; `None` if it is minimized or on none of the displays.
fn place_of(w: HWND, displays: &[MonitorInfo]) -> Option<WindowPlace> {
    if iconic(w) {
        return None;
    }
    let rect = as_array(filter::frame_rect(w)?);
    let state = match zoomed(w) {
        true => WindowState::Maximized,
        false => state_of(w, rect, displays),
    };
    WindowPlace::of(rect, state, displays)
}

/// One step towards a place. Returns whether the window is there.
fn step(w: HWND, place: &WindowPlace, m: &MonitorInfo) -> bool {
    let here = || unsafe { MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST) } == HMONITOR(m.handle as *mut _);
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    // Full screen comes from the app itself. One that opens with a title bar is maximized instead.
    let fill = match place.state {
        WindowState::Normal => false,
        WindowState::Maximized => true,
        WindowState::FullScreen => style(w) & WS_CAPTION.0 == WS_CAPTION.0,
    };
    unsafe {
        if fill && zoomed(w) && here() {
            return true;
        }
        if iconic(w) || zoomed(w) {
            let _ = ShowWindowAsync(w, if iconic(w) { SW_SHOWNOACTIVATE } else { SW_RESTORE });
            return false;
        }
        let (Some(frame), Some(outer)) = (filter::frame_rect(w), window_rect(w)) else { return false };
        if fill {
            if here() {
                let _ = ShowWindowAsync(w, SW_MAXIMIZE);
            } else {
                let _ = SetWindowPos(w, None, m.x + m.w / 10, m.y + m.h / 10, 0, 0, flags | SWP_NOSIZE);
            }
            return false;
        }
        let [x, y, width, height] = place.on(m);
        if as_array(frame) == [x, y, width, height] {
            return true;
        }
        // Windows adds invisible borders, and they depend on the scale of the display.
        let (left, top) = (frame.left - outer.left, frame.top - outer.top);
        if !here() && WindowPlace::of([x, y, width, height], WindowState::Normal, std::slice::from_ref(m)).is_some() {
            // First only to the other display: the app adapts to its scale and may change its size.
            let _ = SetWindowPos(w, None, m.x.max(x) - left, m.y.max(y) - top, 0, 0, flags | SWP_NOSIZE);
            return false;
        }
        let (more_w, more_h) = (left + outer.right - frame.right, top + outer.bottom - frame.bottom);
        // Without a border to pull, the app decides about its size.
        let fixed = if style(w) & (WS_THICKFRAME.0 | WS_CAPTION.0) == WS_CAPTION.0 { SWP_NOSIZE } else { SET_WINDOW_POS_FLAGS(0) };
        let _ = SetWindowPos(w, None, x - left, y - top, width + more_w, height + more_h, flags | fixed);
        false
    }
}

/// A window on its way to its place.
struct Moving {
    window: isize,
    place: WindowPlace,
    since: Instant,
    /// Steps since it was there the last time, and where it was before the last one.
    tries: u32,
    from: Option<RECT>,
    /// It was there at least once.
    arrived: bool,
}

/// One main window of an app.
struct Slot {
    window: isize,
    /// Where it was put, as measured afterwards.
    put: Option<WindowPlace>,
    /// Where it was last visible, if that is somewhere else.
    seen: Option<WindowPlace>,
}

/// Gives every main window its place, once. After that the user can move it freely.
pub struct Keeper {
    places: Places,
    /// By app, in the order in which the windows were opened.
    slots: HashMap<usize, Vec<Slot>>,
    moving: Vec<Moving>,
    /// Windows the recording has just minimized: not yet on the screen, even if it looks like that for a moment.
    leaving: HashSet<isize>,
}

impl Keeper {
    pub fn new(places: Places) -> Self {
        Self { places, slots: HashMap::new(), moving: Vec::new(), leaving: HashSet::new() }
    }

    /// The window is being minimized. It gets its place when it comes back.
    pub fn leaves(&mut self, w: HWND) {
        self.leaving.insert(w.0 as isize);
    }

    fn knows(&self, w: HWND) -> bool {
        self.slots.values().flatten().any(|s| s.window == w.0 as isize)
    }

    /// Which of the windows of its app it is. The place of a closed window is free again, so the real window
    /// follows a splash screen.
    fn slot(&mut self, app: usize, w: HWND) -> usize {
        let alive = |s: &Slot| unsafe { IsWindow(Some(hwnd(s.window))).as_bool() && IsWindowVisible(hwnd(s.window)).as_bool() };
        let sizable = |w: HWND| style(w) & WS_THICKFRAME.0 != 0;
        let list = self.slots.entry(app).or_default();
        // A splash screen may still be there when the real window opens.
        let free = |s: &Slot| !alive(s) || sizable(w) && !sizable(hwnd(s.window));
        let new = Slot { window: w.0 as isize, put: None, seen: None };
        match list.iter().position(free) {
            Some(i) => {
                let old = std::mem::replace(&mut list[i], new);
                self.moving.retain(|m| m.window != old.window);
                i
            }
            None => {
                list.push(new);
                list.len() - 1
            }
        }
    }

    /// A main window that gets into the video. Returns whether it has a place on one of the displays;
    /// otherwise it opens like without one.
    pub fn show(&mut self, w: HWND, app: usize, filter: &Filter, displays: &[MonitorInfo]) -> bool {
        let key = w.0 as isize;
        self.leaving.remove(&key);
        if self.knows(w) {
            return self.moving.iter().any(|m| m.window == key);
        }
        let n = self.slot(app, w);
        let place = filter.ids(app).find_map(|id| self.places.get(id)).and_then(|l| l.get(n));
        let Some(place) = place.filter(|p| displays.iter().any(|m| m.id == p.display)).cloned() else { return false };
        self.moving.push(Moving { window: key, place, since: Instant::now(), tries: 0, from: None, arrived: false });
        true
    }

    /// Call it all the time: looks for new windows and brings each a step closer to its place.
    pub fn update(&mut self, filter: &Filter, displays: &[MonitorInfo], on_stage: impl Fn(HWND) -> bool) {
        // Those at the back were opened first, as far as anybody can tell.
        for w in filter::app_windows().into_iter().rev() {
            if iconic(w) {
                self.leaving.remove(&(w.0 as isize));
            } else if !self.knows(w)
                && !self.leaving.contains(&(w.0 as isize))
                && let Some(app) = filter.allowed_app(w)
                && on_stage(w)
            {
                self.show(w, app, filter, displays);
            }
        }
        self.moving.retain_mut(|m| {
            let w = hwnd(m.window);
            // Never against the user.
            if m.since.elapsed() > PATIENCE || m.tries > TRIES || held(w) || !unsafe { IsWindow(Some(w)) }.as_bool() {
                return false;
            }
            let Some(d) = displays.iter().find(|d| d.id == m.place.display) else { return false };
            if step(w, &m.place, d) {
                m.tries = 0;
                m.arrived = true;
            } else {
                let now = window_rect(w);
                m.tries = if now == m.from { m.tries + 1 } else { 0 };
                m.from = now;
            }
            true
        });
        for s in self.slots.values_mut().flatten() {
            let w = hwnd(s.window);
            let moving = self.moving.iter().any(|m| m.window == s.window);
            if !unsafe { IsWindowVisible(w) }.as_bool() {
                continue;
            }
            let Some(now) = place_of(w, displays) else { continue };
            if moving {
                s.put = Some(now);
                s.seen = None;
            } else {
                // Once moved, even back: it is what the user wants.
                s.seen = (s.seen.is_some() || s.put.as_ref() != Some(&now)).then_some(now);
            }
        }
    }

    /// Windows that have their place, or never get one.
    pub fn settled(&self) -> HashSet<isize> {
        let on_the_way = |w: isize| self.moving.iter().any(|m| m.window == w && !m.arrived);
        self.slots.values().flatten().map(|s| s.window).filter(|w| !on_the_way(*w)).collect()
    }

    /// Where the windows are, for the next recording. Those that were not touched are `None`.
    pub fn seen(&self, apps: &[AppEntry]) -> SeenPlaces {
        let list = |l: &Vec<Slot>| l.iter().map(|s| s.seen.clone()).collect();
        self.slots.iter().map(|(app, l)| (apps[*app].id.clone(), list(l))).collect()
    }
}

/// Where a window was before the recording, to put it back afterwards, even after a crash.
#[derive(Clone, PartialEq, Debug)]
pub struct Home {
    window: isize,
    /// Process and its start: the number of a closed window can belong to another one later.
    process: (u32, u64),
    /// As in `WINDOWPLACEMENT`, and the window as it really was.
    show: u32,
    normal: [i32; 4],
    outer: [i32; 4],
}

impl Home {
    pub fn of(w: HWND) -> Option<Self> {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { GetWindowPlacement(w, &mut p) }.ok()?;
        let edges = |r: RECT| [r.left, r.top, r.right, r.bottom];
        Some(Self { window: w.0 as isize, process: filter::identity(w)?, show: p.showCmd, normal: edges(p.rcNormalPosition), outer: edges(window_rect(w)?) })
    }

    /// Whether there is nothing to do any more.
    fn is_there(&self) -> bool {
        // Closed, or it belongs to another program now.
        let Some(now) = Self::of(hwnd(self.window)).filter(|n| n.process == self.process) else { return true };
        let minimized = SW_SHOWMINIMIZED.0 as u32;
        now.show == self.show && now.normal == self.normal && (self.show == minimized || now.outer == self.outer)
    }

    fn step(&self) {
        let w = hwnd(self.window);
        let rect = |[left, top, right, bottom]: [i32; 4]| RECT { left, top, right, bottom };
        let normal = self.show == SW_SHOWNORMAL.0 as u32;
        let now = Self::of(w);
        unsafe {
            if normal && now.is_some_and(|n| n.show == self.show && n.outer != self.outer) {
                // Exact, also for windows Windows has snapped to an edge.
                let r = rect(self.outer);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
                let _ = SetWindowPos(w, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
                return;
            }
            let show = match SHOW_WINDOW_CMD(self.show as i32) {
                SW_SHOWMINIMIZED => SW_SHOWMINNOACTIVE,
                SW_SHOWMAXIMIZED => SW_SHOWMAXIMIZED,
                _ => SW_SHOWNOACTIVATE,
            };
            let p = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                flags: WPF_ASYNCWINDOWPLACEMENT,
                showCmd: show.0 as u32,
                rcNormalPosition: rect(self.normal),
                ..Default::default()
            };
            let _ = SetWindowPlacement(w, &p);
        }
    }

    pub fn to_text(&self) -> String {
        let numbers = [self.window as i64, self.process.0 as i64, self.process.1 as i64, self.show as i64];
        let rects = self.normal.iter().chain(&self.outer).map(|v| *v as i64);
        format!("window {}", numbers.into_iter().chain(rects).map(|v| v.to_string()).collect::<Vec<_>>().join(" "))
    }

    pub fn from_text(line: &str) -> Option<Self> {
        let v: Vec<i64> = line.trim().strip_prefix("window ")?.split(' ').map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let rect = |v: &[i64]| [v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32];
        (v.len() == 12).then(|| Self { window: v[0] as isize, process: (v[1] as u32, v[2] as u64), show: v[3] as u32, normal: rect(&v[4..8]), outer: rect(&v[8..]) })
    }
}

/// Puts windows back that are somewhere else now. Those that were not moved are not touched.
pub fn put_back(homes: &[Home]) {
    let begin = Instant::now();
    let mut left: Vec<&Home> = homes.iter().filter(|h| !h.is_there()).collect();
    while !left.is_empty() && begin.elapsed() < Duration::from_millis(1500) {
        left.iter().for_each(|h| h.step());
        std::thread::sleep(Duration::from_millis(40));
        left.retain(|h| !h.is_there());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homes_survive_a_crash() {
        let h = Home { window: 0x50a3c, process: (4711, 134_000_000_000_000_000), show: 3, normal: [-2500, -20, -1700, 600], outer: [-2568, -8, 8, 1448] };
        assert_eq!(Home::from_text(&h.to_text()), Some(h));
        // The other lines of the note, and damaged ones.
        for line in ["2", "0 0 1920 1080 0 0 1920 1032", "window 1 2 3", "window 1 2 3 4 5 6 7 8 9 10 11 x", "quiet Microsoft.QuietHoursProfile.Unrestricted"] {
            assert_eq!(Home::from_text(line), None, "{line}");
        }
    }

    use std::process::{Child, Command, Stdio};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::core::w;

    unsafe extern "system" fn plain(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, msg, wp, lp) }
    }

    /// Not a test: the other program of the test below. "splash" shows a small window without borders first,
    /// "restless" moves its window itself after it has started.
    #[test]
    #[ignore]
    fn helper_shows_a_window_to_place() {
        let Ok(kind) = std::env::var("CLEAN_RECORDER_PLACE") else { return };
        super::super::display::use_real_pixels();
        unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(plain), hInstance: GetModuleHandleW(None).unwrap().into(), lpszClassName: w!("CleanRecorderPlace"), ..Default::default() };
            RegisterClassW(&class);
            let show = |style, x, y, w, h| {
                let h = CreateWindowExW(WS_EX_APPWINDOW, class.lpszClassName, w!("Test"), style, x, y, w, h, None, None, Some(class.hInstance), None).unwrap();
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                h
            };
            let pass = |time: Duration| {
                let begin = Instant::now();
                let mut msg = MSG::default();
                while begin.elapsed() < time {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            if kind == "splash" {
                let h = show(WS_POPUP, 300, 300, 260, 160);
                pass(Duration::from_millis(500));
                DestroyWindow(h).unwrap();
            }
            let h = show(WS_OVERLAPPEDWINDOW, 90, 70, 640, 420);
            if kind == "restless" {
                for i in 1..4 {
                    pass(Duration::from_millis(250));
                    SetWindowPos(h, None, 60 * i, 50 * i, 500, 400, SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
                }
            }
            pass(Duration::from_secs(30));
        }
    }

    /// Ends the program when dropped, so that nothing stays after a failed test.
    struct Program(Child);
    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Shows small windows for a few seconds on every display: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn windows_get_their_place_on_every_display() {
        super::super::display::use_real_pixels();
        let displays = super::super::monitors();
        let mut runs = Vec::new();
        for m in &displays {
            for state in [WindowState::Normal, WindowState::Maximized] {
                runs.push((m, state, "plain"));
            }
        }
        runs.push((&displays[0], WindowState::Normal, "splash"));
        runs.push((displays.last().unwrap(), WindowState::Normal, "restless"));
        for (i, (m, state, kind)) in runs.into_iter().enumerate() {
            let what = format!("{} at {}, {state:?}, {kind}", m.name, m.scale);
            let exe = std::env::temp_dir().join("clean-recorder-test").join(format!("place{i}")).join("window.exe");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            let choice = Choice { window: WindowMode::Open, ..Default::default() };
            let apps = [AppEntry { id: "app".into(), name: "App".into(), target: Some(exe.display().to_string()), choice, ..Default::default() }];
            let filter = Filter::new(&apps);
            let place = WindowPlace { display: m.id.clone(), rect: [m.w / 5 + 1, m.h / 6 + 1, 777, 555], size: [m.w, m.h], scale: m.scale, state };
            let mut keeper = Keeper::new([("app".to_string(), vec![place.clone()])].into());
            let mut c = Command::new(&exe);
            c.args(["--ignored", "--exact", "platform::windows::places::tests::helper_shows_a_window_to_place"]);
            let _program = Program(c.env("CLEAN_RECORDER_PLACE", kind).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap());
            let window = || filter::app_windows().into_iter().find(|w| filter.app_of(*w) == Some(0));
            let pass = |keeper: &mut Keeper, time: u64| {
                let begin = Instant::now();
                while begin.elapsed() < Duration::from_millis(time) {
                    keeper.update(&filter, &displays, |_| true);
                    std::thread::sleep(Duration::from_millis(30));
                }
            };
            let begin = Instant::now();
            while window().is_none() {
                assert!(begin.elapsed() < Duration::from_secs(10), "{what}: no window");
                std::thread::sleep(Duration::from_millis(10));
            }
            let home = Home::of(window().unwrap());
            pass(&mut keeper, if kind == "plain" { 700 } else { 1700 });
            let w = window().unwrap();
            let there = place_of(w, &displays).unwrap();
            assert_eq!((&there.display, there.state), (&m.id, state), "{what}");
            if state == WindowState::Normal {
                assert_eq!(there.rect, place.rect, "{what}");
            }
            // Not touched, so the saved place counts.
            assert_eq!(keeper.seen(&apps)["app"], [None], "{what}");
            if kind == "plain" {
                pass(&mut keeper, 1500);
                if state == WindowState::Normal {
                    // From now on it can be moved freely, and that is remembered.
                    unsafe { SetWindowPos(w, None, m.x + 200, m.y + 150, 500, 400, SWP_NOZORDER | SWP_NOACTIVATE) }.unwrap();
                    pass(&mut keeper, 300);
                    let now = place_of(w, &displays).unwrap();
                    assert_ne!(now.rect, place.rect);
                    assert_eq!(keeper.seen(&apps)["app"], [Some(now)], "{what}");
                }
                let home = home.unwrap();
                assert!(!home.is_there());
                put_back(std::slice::from_ref(&home));
                assert!(home.is_there(), "{what}: {:?} instead of {home:?}", Home::of(w));
            }
        }
    }

    #[test]
    fn a_window_that_is_gone_is_left_alone() {
        let h = Home { window: 0x7fff_fff0, process: (1, 1), show: 1, normal: [0; 4], outer: [0; 4] };
        assert!(h.is_there());
    }
}
