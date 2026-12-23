//! Remembers which windows a recording has opened, and closes them at the end.
//!
//! Only windows are closed, never processes, and only like with the X: an app that asks whether to save
//! stays open.

use super::filter::{self, Filter};
use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::*;

/// How long new windows of an app count as opened by its launch.
const ARRIVAL: Duration = Duration::from_secs(20);
/// How long to wait at the end for the window of an app that was started right before.
const LATE: Duration = Duration::from_secs(10);
/// How long an app gets to close its windows.
const PATIENCE: Duration = Duration::from_secs(3);

struct Launch {
    app: usize,
    at: Instant,
    /// The same as Windows counts the start of processes.
    time: u64,
    /// Main windows of all programs at that time.
    before: HashSet<isize>,
    /// The app had no window yet, so everything it shows from now on was opened by the recording.
    first: bool,
    /// Otherwise only the one new window of this launch.
    window: Option<isize>,
}

pub struct Opened {
    /// All windows before the recording. Also the invisible ones: an app in the notification area shows
    /// its window again instead of opening a new one.
    existed: HashSet<isize>,
    launches: Vec<Launch>,
}

fn keys(list: Vec<HWND>) -> HashSet<isize> {
    list.into_iter().map(|w| w.0 as isize).collect()
}

/// Now, in steps of 100 ns since 1601.
fn file_time() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (since.as_nanos() / 100) as u64 + 116_444_736_000_000_000
}

fn is_there(w: HWND) -> bool {
    unsafe { IsWindow(Some(w)).as_bool() && IsWindowVisible(w).as_bool() }
}

impl Opened {
    /// Right before the recording changes anything.
    pub fn new() -> Self {
        Self { existed: keys(filter::all_windows()), launches: Vec::new() }
    }

    /// Call right before an app is started.
    pub fn launch(&mut self, app: usize, filter: &Filter) {
        let windows = filter::app_windows();
        let first = !windows.iter().any(|w| filter.belongs(*w, app));
        self.launches.push(Launch { app, at: Instant::now(), time: file_time(), before: keys(windows), first, window: None });
    }

    /// The app could not be started.
    pub fn failed(&mut self) {
        self.launches.pop();
    }

    /// New windows of apps that were started a moment ago.
    pub fn arrived(&mut self, filter: &Filter) -> Vec<HWND> {
        let mut out = Vec::new();
        if self.launches.iter().all(|l| l.at.elapsed() >= ARRIVAL) {
            return out;
        }
        for w in filter::app_windows() {
            let key = w.0 as isize;
            let taken = self.launches.iter().any(|l| l.window == Some(key));
            let mut new = self.launches.iter_mut().filter(|l| l.at.elapsed() < ARRIVAL && !l.before.contains(&key) && filter.belongs(w, l.app)).peekable();
            if new.peek().is_none() {
                continue;
            }
            out.push(w);
            // A splash screen is followed by the real window.
            let free = |l: &&mut Launch| !l.first && l.window.is_none_or(|w| !is_there(super::hwnd(w)));
            if !taken
                && !self.existed.contains(&key)
                && let Some(l) = new.find(free)
            {
                l.window = Some(key);
            }
        }
        out
    }

    /// What this launch has opened and is still there.
    fn windows(&self, l: &Launch, filter: &Filter) -> Vec<HWND> {
        let ours = |w: &HWND| {
            let key = w.0 as isize;
            !self.existed.contains(&key) && (l.first || l.window == Some(key)) && filter.opened_by(*w, l.app, l.time)
        };
        filter::app_windows().into_iter().filter(ours).collect()
    }

    /// Closes everything the recording has opened. `wait` passes a moment and must keep the thread responsive.
    /// Returns the windows that stay, mostly with a question.
    pub fn close(mut self, filter: &Filter, mut wait: impl FnMut()) -> Vec<HWND> {
        let mut done = HashSet::new();
        let mut asked: Vec<(HWND, Instant)> = Vec::new();
        let mut stay = Vec::new();
        loop {
            self.arrived(filter);
            // A window that appears after its app was asked to close can be the question whether to save.
            // Closing that as well could lose something.
            let mut now = Vec::new();
            for l in self.launches.iter().filter(|l| !done.contains(&l.app)) {
                let windows = self.windows(l, filter);
                if !windows.is_empty() {
                    now.push((l.app, windows));
                }
            }
            for (app, windows) in now {
                done.insert(app);
                for w in windows {
                    if asked.iter().any(|a| a.0 == w) || stay.contains(&w) {
                        continue;
                    }
                    // A window with an open dialog cannot be closed with the X either.
                    let sent = unsafe {
                        IsWindowEnabled(w).as_bool() && PostMessageW(Some(w), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)).is_ok()
                    };
                    if sent {
                        asked.push((w, Instant::now()));
                    } else {
                        stay.push(w);
                    }
                }
            }
            let closing = asked.iter().any(|(w, at)| at.elapsed() < PATIENCE && is_there(*w) && unsafe { IsWindowEnabled(*w) }.as_bool());
            let late = self.launches.iter().any(|l| l.first && !done.contains(&l.app) && l.at.elapsed() < LATE);
            if !closing && !late {
                break;
            }
            wait();
        }
        stay.extend(asked.into_iter().map(|a| a.0));
        stay.retain(|w| is_there(*w));
        stay
    }

    pub fn is_empty(&self) -> bool {
        self.launches.is_empty()
    }
}

/// These tests show small windows for a moment: `cargo test -- --ignored`
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use std::process::{Child, Command, Stdio};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    use windows::core::w;

    /// Asks before it closes, like a program with something that is not saved.
    unsafe extern "system" fn asks(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_CLOSE {
            let _ = unsafe { EnableWindow(h, false) };
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(h, msg, wp, lp) }
    }

    unsafe extern "system" fn closes(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, msg, wp, lp) }
    }

    /// Not a test: the other program of the tests below. It ends with its window, or after a while.
    #[test]
    #[ignore]
    fn helper_shows_a_window() {
        let Ok(kind) = std::env::var("CLEAN_RECORDER_WINDOW") else { return };
        let (kind, delay) = kind.split_once(' ').unwrap();
        std::thread::sleep(Duration::from_millis(delay.parse().unwrap()));
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(if kind == "asks" { asks } else { closes }),
                hInstance: GetModuleHandleW(None).unwrap().into(),
                lpszClassName: w!("CleanRecorderTest"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let style = WS_OVERLAPPEDWINDOW;
            let h = CreateWindowExW(WINDOW_EX_STYLE(0), class.lpszClassName, w!("Test"), style, 40, 40, 200, 120, None, None, Some(class.hInstance), None);
            let h = h.unwrap();
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            let begin = Instant::now();
            let mut msg = MSG::default();
            while IsWindow(Some(h)).as_bool() && begin.elapsed() < Duration::from_secs(30) {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Ends the program when dropped, so that nothing stays after a failed test.
    struct Program(Child);
    impl Program {
        fn start(app: &AppEntry, kind: &str) -> Self {
            let mut c = Command::new(app.target.as_ref().unwrap());
            c.args(["--ignored", "--exact", "platform::windows::opened::tests::helper_shows_a_window"]);
            Self(c.env("CLEAN_RECORDER_WINDOW", kind).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap())
        }
        fn runs(&mut self) -> bool {
            self.0.try_wait().unwrap().is_none()
        }
    }
    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn app(name: &str) -> AppEntry {
        let exe = std::env::temp_dir().join("clean-recorder-test").join(name).join("window.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let choice = Choice { window: WindowMode::Open, ..Default::default() };
        AppEntry { id: name.into(), name: name.into(), target: Some(exe.display().to_string()), choice, ..Default::default() }
    }

    fn wait() {
        std::thread::sleep(Duration::from_millis(10));
    }

    fn wait_for(filter: &Filter, app: usize, windows: usize) {
        let begin = Instant::now();
        while filter::app_windows().iter().filter(|w| filter.belongs(**w, app)).count() != windows {
            assert!(begin.elapsed() < Duration::from_secs(10), "app {app} does not have {windows} windows");
            wait();
        }
    }

    #[test]
    #[ignore]
    fn closes_only_what_the_recording_has_opened() {
        let apps = ["new", "running", "asking", "not started here", "slow"].map(app);
        let filter = Filter::new(&apps);
        let start = |i: usize, kind: &str| Program::start(&apps[i], kind);
        let mut before = start(1, "closes 0");
        wait_for(&filter, 1, 1);

        let mut opened = Opened::new();
        let mut launch = |i: usize, kind: &str| {
            opened.launch(i, &filter);
            start(i, kind)
        };
        let mut new = launch(0, "closes 0");
        // Already runs, so only the new window is closed.
        let mut second = launch(1, "closes 0");
        let mut asking = launch(2, "asks 0");
        for (i, n) in [(0, 1), (1, 2), (2, 1)] {
            wait_for(&filter, i, n);
        }
        opened.arrived(&filter);
        // Opened by the user in another way, and another window of an app that is closed completely.
        let mut other = start(3, "closes 0");
        let mut third = start(0, "closes 0");
        wait_for(&filter, 3, 1);
        wait_for(&filter, 0, 2);
        // Its window is not there yet when the recording ends.
        opened.launch(4, &filter);
        let mut slow = start(4, "closes 700");

        let begin = Instant::now();
        let stay = opened.close(&filter, wait);
        println!("Closed in {:?}", begin.elapsed());
        assert!(begin.elapsed() < Duration::from_secs(5));
        assert_eq!(stay.len(), 1);
        assert!(filter.belongs(stay[0], 2));
        // The processes end right after their windows.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!([&mut new, &mut second, &mut third, &mut slow].map(Program::runs), [false; 4]);
        assert_eq!([&mut before, &mut asking, &mut other].map(Program::runs), [true; 3]);
    }
}
