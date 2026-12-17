//! Maps windows to apps and decides what may be visible in the video.

use crate::model::{AppEntry, WindowMode};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR, s, w};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// May be visible, or belongs to Windows itself.
    Show,
    /// Regular window: minimize.
    Minimize,
    /// Popup without a taskbar button (such as a chat notification): hide.
    Hide,
}

struct Known {
    /// Position in `WindowMode::ALL`; changes while recording.
    mode: AtomicU8,
    folder: bool,
    aumid: String,
    exe: String,
    dir: String,
}

impl Known {
    fn mode(&self) -> WindowMode {
        WindowMode::ALL[self.mode.load(Ordering::Relaxed) as usize]
    }
}

fn index(m: WindowMode) -> u8 {
    WindowMode::ALL.iter().position(|x| *x == m).unwrap_or(0) as u8
}

#[derive(Default)]
struct Learned {
    /// Programs that show up shortly after a launch without Windows linking them to the app.
    exes: HashMap<String, usize>,
    /// Launched app, time, and the windows that already existed then.
    pending: Option<(usize, Instant, HashSet<isize>)>,
    aumids: HashMap<isize, (Instant, String)>,
    processes: HashMap<u32, (Instant, Proc)>,
}

#[derive(Clone, Default)]
struct Proc {
    path: String,
    aumid: String,
}

pub struct Filter {
    apps: Vec<Known>,
    windows_dir: String,
    learned: Mutex<Learned>,
}

const SYSTEM_CLASSES: [&str; 13] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "XamlExplorerHostIslandWindow",
    "Windows.UI.Core.CoreWindow",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "#32768",
    "tooltips_class32",
    "IME",
];

/// Security and system prompts must never disappear.
const SYSTEM_EXES: [&str; 11] = [
    "consent.exe",
    "credentialuibroker.exe",
    "lockapp.exe",
    "logonui.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "textinputhost.exe",
    "pickerhost.exe",
    "smartscreen.exe",
];

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rfind('\\').map_or("", |i| &path[..i])
}

fn class_name(w: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(w, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn pid_of(w: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
    pid
}

fn window_aumid(w: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(w).ok()?;
        let v = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let s = v.to_string();
        (!s.is_empty()).then(|| s.to_lowercase())
    }
}

type ApplicationIdFn = unsafe extern "system" fn(HANDLE, *mut u32, *mut u16) -> i32;

/// `GetApplicationUserModelId`, looked up at runtime so the program also starts without it.
fn application_id_fn() -> Option<ApplicationIdFn> {
    static F: OnceLock<Option<ApplicationIdFn>> = OnceLock::new();
    *F.get_or_init(|| unsafe {
        let p = GetProcAddress(GetModuleHandleW(w!("kernel32.dll")).ok()?, s!("GetApplicationUserModelId"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, ApplicationIdFn>(p))
    })
}

fn query_process(pid: u32) -> Proc {
    let mut out = Proc::default();
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = vec![0u16; 2048];
            let mut n = buf.len() as u32;
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok() {
                out.path = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
            }
            let mut id = [0u16; 256];
            let mut n = id.len() as u32;
            if let Some(f) = application_id_fn()
                && f(h, &mut n, id.as_mut_ptr()) == 0
                && n > 1
            {
                out.aumid = String::from_utf16_lossy(&id[..n as usize - 1]).to_lowercase();
            }
            let _ = CloseHandle(h);
        }
    }
    out
}

fn cloaked(w: HWND) -> bool {
    let mut v = 0u32;
    unsafe { DwmGetWindowAttribute(w, DWMWA_CLOAKED, &mut v as *mut _ as *mut _, 4) }.is_ok() && v != 0
}

pub fn frame_rect(w: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32).is_err() {
            GetWindowRect(w, &mut r).ok()?;
        }
    }
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

unsafe extern "system" fn collect(w: HWND, out: LPARAM) -> BOOL {
    let list = unsafe { &mut *(out.0 as *mut Vec<HWND>) };
    if unsafe { IsWindowVisible(w) }.as_bool() {
        list.push(w);
    }
    BOOL(1)
}

/// All visible windows, topmost first.
pub fn visible_windows() -> Vec<HWND> {
    let mut list = Vec::with_capacity(64);
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list.retain(|w| !cloaked(*w));
    list
}

/// Main windows only, as shown in the taskbar.
pub fn app_windows() -> Vec<HWND> {
    visible_windows().into_iter().filter(|w| is_app_window(*w)).collect()
}

fn is_app_window(w: HWND) -> bool {
    unsafe {
        let ex = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        let owned = GetWindow(w, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        (ex & WS_EX_APPWINDOW.0 != 0 || (!owned && ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0))
            && GetWindowTextLengthW(w) > 0
            && pid_of(w) != GetCurrentProcessId()
            && !SYSTEM_CLASSES.contains(&class_name(w).as_str())
    }
}

impl Filter {
    pub fn new(apps: &[AppEntry]) -> Self {
        let windows_dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()).to_lowercase();
        let known = apps
            .iter()
            .map(|a| {
                let target = a.target.as_deref().unwrap_or("").to_lowercase();
                let exe = if target.ends_with(".exe") { target } else { String::new() };
                let dir = parent(&exe).to_string();
                // Shared folders are no use for matching.
                let generic = dir.starts_with(&windows_dir) || dir.matches('\\').count() < 2;
                Known {
                    mode: AtomicU8::new(index(a.choice.window)),
                    folder: a.is_folder,
                    aumid: if a.on_desktop && a.id.contains('\\') { String::new() } else { a.id.to_lowercase() },
                    exe,
                    dir: if generic { String::new() } else { dir + "\\" },
                }
            })
            .collect();
        Self { apps: known, windows_dir, learned: Mutex::default() }
    }

    /// Takes over changed window settings; the list of apps stays the same.
    pub fn set_modes(&self, apps: &[AppEntry]) {
        for (k, a) in self.apps.iter().zip(apps) {
            k.mode.store(index(a.choice.window), Ordering::Relaxed);
        }
    }

    /// Remembers a launch so that unknown follow-up programs are matched too.
    pub fn note_launch(&self, app: usize) {
        let before = visible_windows().iter().map(|w| w.0 as isize).collect();
        self.learned.lock().unwrap().pending = Some((app, Instant::now(), before));
    }

    /// The query is expensive and runs up to 60 times per second, hence the cache.
    fn aumid(&self, w: HWND) -> String {
        let key = w.0 as isize;
        if let Some((t, s)) = self.learned.lock().unwrap().aumids.get(&key)
            && t.elapsed() < Duration::from_secs(if s.is_empty() { 1 } else { 10 })
        {
            return s.clone();
        }
        let s = window_aumid(w).unwrap_or_default();
        self.learned.lock().unwrap().aumids.insert(key, (Instant::now(), s.clone()));
        s
    }

    fn process(&self, pid: u32) -> Proc {
        let mut l = self.learned.lock().unwrap();
        if let Some((t, p)) = l.processes.get(&pid)
            && t.elapsed() < Duration::from_secs(20)
        {
            return p.clone();
        }
        let p = query_process(pid);
        l.processes.insert(pid, (Instant::now(), p.clone()));
        p
    }

    /// Among several matches, prefers the most permissive one.
    fn best(&self, hit: impl Fn(&Known) -> bool) -> Option<usize> {
        let rank = |m: WindowMode| match m {
            WindowMode::Open => 2,
            WindowMode::Launchable => 1,
            WindowMode::Off => 0,
        };
        (0..self.apps.len()).filter(|&i| hit(&self.apps[i])).max_by_key(|&i| (rank(self.apps[i].mode()), std::cmp::Reverse(i)))
    }

    fn identify(&self, class: &str, aumid: &str, proc: &Proc) -> Option<usize> {
        if class == "CabinetWClass" || class == "ExploreWClass" {
            return self.best(|k| k.folder || k.aumid == "microsoft.windows.explorer");
        }
        for id in [aumid, proc.aumid.as_str()] {
            if !id.is_empty()
                && let Some(i) = self.best(|k| k.aumid == id)
            {
                return Some(i);
            }
        }
        if proc.path.is_empty() {
            return None;
        }
        self.best(|k| k.exe == proc.path)
            .or_else(|| self.learned.lock().unwrap().exes.get(&proc.path).copied())
            .or_else(|| self.best(|k| !k.dir.is_empty() && proc.path.starts_with(&k.dir)))
    }

    pub fn app_of(&self, w: HWND) -> Option<usize> {
        self.identify(&class_name(w), &self.aumid(w), &self.process(pid_of(w)))
    }

    pub fn verdict(&self, w: HWND) -> Verdict {
        let pid = pid_of(w);
        if pid == unsafe { GetCurrentProcessId() } {
            return Verdict::Show;
        }
        let class = class_name(w);
        if SYSTEM_CLASSES.contains(&class.as_str()) || unsafe { IsIconic(w) }.as_bool() || frame_rect(w).is_none() {
            return Verdict::Show;
        }
        let ex = unsafe { GetWindowLongW(w, GWL_EXSTYLE) } as u32;
        if ex & WS_EX_TRANSPARENT.0 != 0 && ex & WS_EX_LAYERED.0 != 0 {
            return Verdict::Show; // Invisible overlays of graphics drivers and the like.
        }
        let proc = self.process(pid);
        if SYSTEM_EXES.contains(&file_name(&proc.path)) {
            return Verdict::Show;
        }
        let aumid = self.aumid(w);
        let main = is_app_window(w);
        if let Some(i) = self.identify(&class, &aumid, &proc) {
            return match (self.apps[i].mode(), main) {
                (WindowMode::Off, true) => Verdict::Minimize,
                (WindowMode::Off, false) if !proc.path.starts_with(&self.windows_dir) => Verdict::Hide,
                _ => Verdict::Show,
            };
        }
        // Unknown program shortly after a launch from within the video: belongs to it.
        {
            let mut l = self.learned.lock().unwrap();
            if let Some((app, t, before)) = &l.pending
                && t.elapsed() < Duration::from_secs(20)
                && !before.contains(&(w.0 as isize))
                && !proc.path.is_empty()
                && self.apps[*app].mode() != WindowMode::Off
            {
                let app = *app;
                l.exes.insert(proc.path.clone(), app);
                return Verdict::Show;
            }
        }
        match main {
            true => Verdict::Minimize,
            false if proc.path.is_empty() || proc.path.starts_with(&self.windows_dir) => Verdict::Show,
            false => Verdict::Hide,
        }
    }

    /// Title of the first window on the display that must not be in the video.
    pub fn offender(&self, area: &RECT) -> Option<String> {
        visible_windows().into_iter().find_map(|w| {
            if self.verdict(w) == Verdict::Show {
                return None;
            }
            let r = frame_rect(w)?;
            let overlap = r.left < area.right && r.right > area.left && r.top < area.bottom && r.bottom > area.top;
            overlap.then(|| window_title(w))
        })
    }
}

pub fn window_title(w: HWND) -> String {
    let mut buf = [0u16; 200];
    let n = unsafe { GetWindowTextW(w, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Choice;

    fn app(id: &str, target: &str, m: WindowMode) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: id.into(),
            target: (!target.is_empty()).then(|| target.into()),
            choice: Choice { icon: false, window: m },
            ..Default::default()
        }
    }
    fn proc(path: &str) -> Proc {
        Proc { path: path.to_lowercase(), aumid: String::new() }
    }

    #[test]
    fn office_programs_stay_separate() {
        let f = Filter::new(&[
            app("Word", "C:\\Program Files\\Office\\root\\WINWORD.EXE", WindowMode::Open),
            app("Excel", "C:\\Program Files\\Office\\root\\EXCEL.EXE", WindowMode::Off),
        ]);
        assert_eq!(f.identify("X", "", &proc("C:\\Program Files\\Office\\root\\EXCEL.EXE")), Some(1));
        assert_eq!(f.identify("X", "", &proc("C:\\Program Files\\Office\\root\\WINWORD.EXE")), Some(0));
    }

    #[test]
    fn updater_style_apps_match_by_folder() {
        let f = Filter::new(&[app("Chat", "C:\\Users\\a\\AppData\\Local\\Chat\\Update.exe", WindowMode::Launchable)]);
        assert_eq!(f.identify("X", "", &proc("C:\\Users\\a\\AppData\\Local\\Chat\\app-1.2\\Chat.exe")), Some(0));
        assert_eq!(f.identify("X", "", &proc("C:\\Users\\a\\AppData\\Local\\ChatTwo\\x.exe")), None);
    }

    #[test]
    fn windows_folder_is_no_match_criterion() {
        let f = Filter::new(&[app("Calculator", "C:\\Windows\\System32\\calc.exe", WindowMode::Open)]);
        assert_eq!(f.identify("X", "", &proc("C:\\Windows\\System32\\taskmgr.exe")), None);
    }

    #[test]
    fn store_apps_match_by_id() {
        let f = Filter::new(&[app("Contoso.App_abc!App", "", WindowMode::Open)]);
        assert_eq!(f.identify("ApplicationFrameWindow", "contoso.app_abc!app", &Proc::default()), Some(0));
    }

    #[test]
    fn modes_change_while_recording() {
        let path = "C:\\Program Files\\Tool\\a\\tool.exe";
        let mut apps = [app("First", path, WindowMode::Off), app("Second", path, WindowMode::Launchable)];
        let f = Filter::new(&apps);
        assert_eq!(f.identify("X", "", &proc(path)), Some(1));
        (apps[0].choice.window, apps[1].choice.window) = (WindowMode::Open, WindowMode::Off);
        f.set_modes(&apps);
        assert_eq!(f.identify("X", "", &proc(path)), Some(0));
        assert!(f.apps[0].mode() == WindowMode::Open && f.apps[1].mode() == WindowMode::Off);
    }

    #[test]
    fn explorer_windows() {
        let f = Filter::new(&[app("Microsoft.Windows.Explorer", "", WindowMode::Open)]);
        assert_eq!(f.identify("CabinetWClass", "", &proc("C:\\Windows\\explorer.exe")), Some(0));
    }
}
