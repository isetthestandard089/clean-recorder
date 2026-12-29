//! Maps windows to apps and decides what may be visible in the video.

use super::notifications::{self, Banners};
use crate::model::{AppEntry, AppSound, WindowMode};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Diagnostics::ToolHelp::*;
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
    id: String,
    name: String,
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

    fn is_explorer(&self) -> bool {
        self.folder || self.aumid == "microsoft.windows.explorer"
    }

    /// The same program can be in the list twice, for example from the desktop and from the start menu.
    /// With two different ids they are web apps of one browser. All folders belong to Explorer.
    fn same_program(&self, other: &Self) -> bool {
        let same_exe = !self.exe.is_empty() && self.exe == other.exe;
        same_exe && (self.aumid.is_empty() || other.aumid.is_empty()) || self.is_explorer() && other.is_explorer()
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
    /// Start time; `None` if Windows does not tell.
    created: Option<u64>,
}

/// A process that is heard in the video together with all its child processes.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub pid: u32,
    pub created: Option<u64>,
    /// `AppEntry::id` of the app it belongs to; names can be the same.
    pub app: String,
    pub name: String,
    /// It runs in the tree of this app and is already heard there: only for a file of its own.
    pub within: Option<String>,
    /// From this position in the video on, in frames, its sound belongs to this app for certain. `None`: the
    /// tree has other apps in it, so nobody can tell whose sound it is.
    pub own_from: Option<u64>,
}

/// Compares a check with the one before and corrects `own_from`. Whenever something changes, the sound since
/// the last check could be from either app. `until`: when the new check began.
pub fn settle(before: &[Program], now: &mut [Program], until: u64) {
    /// Sound of single apps carries a time about 30 ms too late, so a little of the old one still follows.
    const LATE: u64 = super::audio::RATE as u64 / 10;
    for p in now.iter_mut().filter(|p| p.own_from.is_some()) {
        p.own_from = Some(match before.iter().find(|b| *b == p) {
            Some(Program { app, own_from: Some(from), .. }) if *app == p.app => *from,
            Some(_) => until.saturating_add(LATE),
            None => until,
        });
    }
}

/// The same process, whatever app it belongs to: another app is no reason to open it again.
impl PartialEq for Program {
    fn eq(&self, other: &Self) -> bool {
        (self.pid, self.created) == (other.pid, other.created)
    }
}

/// Whose sound a process plays.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Owner {
    App(usize),
    /// Not known by itself: belongs to the app of its parent process.
    Parent,
    /// Must not be heard and passes nothing on to its child processes.
    Nobody,
}

struct Running {
    pid: u32,
    parent: u32,
    created: Option<u64>,
    owner: Owner,
}

#[derive(Default)]
struct Trees {
    /// First process of each tree and its app.
    roots: Vec<(usize, usize)>,
    /// First processes of these trees that also have processes of another allowed app in them.
    shared: Vec<usize>,
    /// Trees inside of those that belong to a single app: first process, its app, app of the tree around it.
    inner: Vec<(usize, usize, usize)>,
    /// What is heard of each allowed app that is running.
    apps: BTreeMap<usize, Heard>,
}

/// The best comes first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Heard {
    Itself,
    /// In the tree of another app.
    With(usize),
    Not,
}

/// Windows records a process only together with its whole tree. Finds the largest trees in which every
/// process may be heard. If an allowed app has started a hidden one, only the other branches are left.
fn audible_trees(list: &[Running], allowed: impl Fn(usize) -> bool) -> Trees {
    let index: HashMap<u32, usize> = list.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let parent = |i: usize| index.get(&list[i].parent).copied().filter(|&p| p != i);
    // Process ids are reused: a parent that started later is a stranger.
    let real_parent = |i: usize| {
        parent(i).filter(|&p| !matches!((list[p].created, list[i].created), (Some(p), Some(c)) if p > c))
    };
    let app = |mut i: usize| {
        for _ in 0..list.len() {
            match list[i].owner {
                Owner::App(a) => return Some(a).filter(|a| allowed(*a)),
                Owner::Nobody => return None,
                Owner::Parent => i = real_parent(i)?,
            }
        }
        None
    };
    let apps: Vec<Option<usize>> = (0..list.len()).map(app).collect();
    // Strangers count here as well, because Windows might take them for child processes.
    let mut mixed = vec![false; list.len()];
    for i in (0..list.len()).filter(|&i| apps[i].is_none()) {
        let mut next = parent(i);
        while let Some(p) = next.filter(|&p| !mixed[p]) {
            mixed[p] = true;
            next = parent(p);
        }
    }
    let clean = |i: usize| apps[i].filter(|_| !mixed[i]);
    let above = |i: usize| parent(i).filter(|&p| clean(p).is_some());
    // Processes with another allowed app somewhere below them.
    let mut shared = vec![false; list.len()];
    for i in (0..list.len()).filter(|&i| clean(i).is_some()) {
        let mut next = above(i);
        for _ in 0..list.len() {
            let Some(p) = next else { break };
            shared[p] |= apps[p] != apps[i];
            next = above(p);
        }
    }
    let mut out = Trees::default();
    for (i, app) in (0..list.len()).filter_map(|i| Some((i, apps[i]?))) {
        let heard = if clean(i).is_none() {
            Heard::Not
        } else {
            let mut root = i;
            // Reused process ids can form a circle.
            for _ in 0..list.len() {
                root = above(root).unwrap_or(root);
            }
            if let (Some(p), Some(around)) = (above(i), clean(root))
                && apps[p] != apps[i]
                && !shared[i]
            {
                out.inner.push((i, app, around));
            }
            match clean(root) {
                Some(other) if other != app => Heard::With(other),
                _ => Heard::Itself,
            }
        };
        let best = out.apps.entry(app).or_insert(heard);
        *best = heard.min(*best);
        if clean(i).is_some() && above(i).is_none() {
            out.roots.push((i, app));
            if shared[i] {
                out.shared.push(i);
            }
        }
    }
    out
}

/// Process id and parent process id of everything that is running.
fn running_processes() -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(400);
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut e).is_ok();
        while more {
            if e.th32ProcessID != 0 {
                out.push((e.th32ProcessID, e.th32ParentProcessID));
            }
            more = Process32NextW(snapshot, &mut e).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

pub struct Filter {
    /// Only checks, but allows everything.
    #[cfg(test)]
    pub allow_all: bool,
    apps: Vec<Known>,
    windows_dir: String,
    learned: Mutex<Learned>,
    /// Banners of notifications must not be in the video.
    hide_banners: AtomicBool,
    /// Only there once it is needed.
    banners: Mutex<Option<Banners>>,
}

/// Why a display must not be recorded right now.
#[derive(Clone, PartialEq, Debug)]
pub enum Offender {
    /// A window that is not allowed, with its title.
    Window(String),
    /// A notification of Windows.
    Banner,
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

pub fn class_name(w: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(w, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn pid_of(w: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
    pid
}

/// The process of a window and when it was started.
pub fn identity(w: HWND) -> Option<(u32, u64)> {
    let pid = pid_of(w);
    Some((pid, query_process(pid).created?))
}

pub fn is_own(w: HWND) -> bool {
    pid_of(w) == unsafe { GetCurrentProcessId() }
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
            let mut t = [FILETIME::default(); 4];
            let [created, exit, kernel, user] = &mut t;
            if GetProcessTimes(h, created, exit, kernel, user).is_ok() {
                out.created = Some((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64);
            }
            let _ = CloseHandle(h);
        }
    }
    out
}

pub fn cloaked(w: HWND) -> bool {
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
    unsafe { &mut *(out.0 as *mut Vec<HWND>) }.push(w);
    BOOL(1)
}

/// All windows, also invisible ones, topmost first.
pub fn all_windows() -> Vec<HWND> {
    let mut list = Vec::with_capacity(512);
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// All visible windows, topmost first.
pub fn visible_windows() -> Vec<HWND> {
    let mut list = all_windows();
    list.retain(|w| unsafe { IsWindowVisible(*w) }.as_bool() && !cloaked(*w));
    list
}

/// Main windows only, as shown in the taskbar.
pub fn app_windows() -> Vec<HWND> {
    visible_windows().into_iter().filter(|w| is_app_window(*w)).collect()
}

fn is_app_window(w: HWND) -> bool {
    is_main(w) && !is_own(w) && unsafe { GetWindowTextLengthW(w) } > 0
}

/// The same for a window that may not have its title yet.
pub fn is_main(w: HWND) -> bool {
    unsafe {
        let ex = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        let owned = GetWindow(w, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        (ex & WS_EX_APPWINDOW.0 != 0 || (!owned && ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0))
            && !SYSTEM_CLASSES.contains(&class_name(w).as_str())
    }
}

pub fn see_through(w: HWND) -> bool {
    let ex = unsafe { GetWindowLongW(w, GWL_EXSTYLE) } as u32;
    ex & WS_EX_TRANSPARENT.0 != 0 && ex & WS_EX_LAYERED.0 != 0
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
                    id: a.id.clone(),
                    name: a.name.clone(),
                    mode: AtomicU8::new(index(a.choice.window)),
                    folder: a.is_folder,
                    aumid: if a.on_desktop && a.id.contains('\\') { String::new() } else { a.id.to_lowercase() },
                    exe,
                    dir: if generic { String::new() } else { dir + "\\" },
                }
            })
            .collect();
        Self {
            #[cfg(test)]
            allow_all: false,
            apps: known,
            windows_dir,
            learned: Mutex::default(),
            hide_banners: AtomicBool::new(false),
            banners: Mutex::default(),
        }
    }

    /// Takes over changed window settings; the list of apps stays the same.
    pub fn set_modes(&self, apps: &[AppEntry]) {
        for (k, a) in self.apps.iter().zip(apps) {
            k.mode.store(index(a.choice.window), Ordering::Relaxed);
        }
    }

    pub fn set_hide_banners(&self, on: bool) {
        self.hide_banners.store(on, Ordering::Relaxed);
    }

    /// Where a banner is visible right now. Its window belongs to `SYSTEM_CLASSES` and `SYSTEM_EXES`, and
    /// `verdict` never sees it, so nothing else of Windows is affected.
    fn banner_rects(&self) -> Vec<RECT> {
        if !self.hide_banners.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let of_shell = |w: &HWND| file_name(&self.process(pid_of(*w)).path) == "shellexperiencehost.exe";
        let visible = |w: &HWND| unsafe { IsWindowVisible(*w) }.as_bool() && !cloaked(*w) && frame_rect(*w).is_some();
        let list: Vec<HWND> = notifications::core_windows().into_iter().filter(visible).filter(of_shell).collect();
        let mut banners = self.banners.lock().unwrap();
        let banners = banners.get_or_insert_with(Banners::new);
        banners.forget_closed();
        list.into_iter().filter(|w| banners.is_banner(*w)).filter_map(frame_rect).collect()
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
            return self.best(Known::is_explorer);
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

    /// The app of a window, unless it is hidden.
    pub fn allowed_app(&self, w: HWND) -> Option<usize> {
        self.app_of(w).filter(|i| self.apps[*i].mode() != WindowMode::Off)
    }

    /// `AppEntry::id` of this entry of the list and of others for the same program, its own first.
    pub fn ids(&self, app: usize) -> impl Iterator<Item = &str> {
        let own = &self.apps[app];
        std::iter::once(own).chain(self.apps.iter().filter(move |k| k.id != own.id && k.same_program(own))).map(|k| k.id.as_str())
    }

    /// Whether a window belongs to this entry of the list or to another one for the same program.
    pub fn belongs(&self, w: HWND, app: usize) -> bool {
        self.app_of(w).is_some_and(|i| i == app || self.apps[i].same_program(&self.apps[app]))
    }

    /// The same, for closing the window. An unknown program counts only if it was started after the app
    /// (`time`): a window of a program that already ran could have appeared by chance.
    pub fn opened_by(&self, w: HWND, app: usize, time: u64) -> bool {
        let proc = self.process(pid_of(w));
        let guessed = self.learned.lock().unwrap().exes.contains_key(&proc.path);
        self.belongs(w, app) && (!guessed || proc.created.is_some_and(|c| c >= time))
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
        if see_through(w) {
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

    /// `windows`: app of each main window of this process, `None` for a window that is not allowed.
    fn owner(&self, proc: &Proc, windows: &[Option<usize>]) -> Owner {
        // Nearly every program is a child process of Explorer.
        if proc.path == format!("{}\\explorer.exe", self.windows_dir) {
            return Owner::Nobody;
        }
        if let Some(i) = self.identify("", "", proc) {
            return Owner::App(i);
        }
        if SYSTEM_EXES.contains(&file_name(&proc.path)) {
            return Owner::Parent;
        }
        let hidden = |w: &&Option<usize>| w.is_none_or(|i| self.apps[i].mode() == WindowMode::Off);
        match windows.iter().find(hidden).or(windows.first()) {
            Some(Some(i)) => Owner::App(*i),
            Some(None) => Owner::Nobody,
            None => Owner::Parent,
        }
    }

    /// The processes to record so that only apps that are not hidden are heard.
    pub fn audible(&self) -> Vec<Program> {
        self.listen().0
    }

    /// The same, and what is heard of each of these apps, by id. Programs with `Program::within` are part of
    /// another one.
    pub fn listen(&self) -> (Vec<Program>, BTreeMap<String, AppSound>) {
        let running = running_processes();
        {
            // The id of a process that has ended can be used by another one right away.
            let pids: HashSet<u32> = running.iter().map(|r| r.0).collect();
            self.learned.lock().unwrap().processes.retain(|pid, _| pids.contains(pid));
        }
        let mut windows: HashMap<u32, Vec<Option<usize>>> = HashMap::new();
        for w in app_windows().into_iter().filter(|w| !see_through(*w)) {
            windows.entry(pid_of(w)).or_default().push(self.app_of(w));
        }
        let own = unsafe { GetCurrentProcessId() };
        let list: Vec<Running> = running
            .into_iter()
            .map(|(pid, parent)| {
                let proc = self.process(pid);
                let windows = windows.get(&pid).map_or(&[][..], |w| w);
                let owner = if pid == own { Owner::Nobody } else { self.owner(&proc, windows) };
                Running { pid, parent, created: proc.created, owner }
            })
            .collect();
        let allowed = |i: usize| self.apps[i].mode() != WindowMode::Off;
        let trees = audible_trees(&list, allowed);
        let state = |i: usize| match trees.apps.get(&i) {
            Some(Heard::Itself) => AppSound::Running,
            Some(Heard::With(other)) => AppSound::With(self.apps[*other].name.clone()),
            Some(Heard::Not) => AppSound::Blocked,
            None => {
                // The same program can be in the list twice, but its processes count only for one entry.
                let same = |k: &usize| *k != i && !self.apps[i].exe.is_empty() && self.apps[*k].exe == self.apps[i].exe;
                trees.apps.keys().copied().find(same).map_or(AppSound::NotRunning, |k| AppSound::With(self.apps[k].name.clone()))
            }
        };
        let states = (0..self.apps.len()).filter(|&i| allowed(i)).map(|i| (self.apps[i].id.clone(), state(i))).collect();
        let program = |i: usize, app: usize, around: Option<usize>, own: bool| {
            let Known { id, name, .. } = &self.apps[app];
            let within = around.map(|a| self.apps[a].id.clone());
            Program { pid: list[i].pid, created: list[i].created, app: id.clone(), name: name.clone(), within, own_from: own.then_some(0) }
        };
        let whole = trees.roots.iter().map(|&(i, app)| program(i, app, None, !trees.shared.contains(&i)));
        let programs = whole.chain(trees.inner.iter().map(|&(i, app, around)| program(i, app, Some(around), true))).collect();
        (programs, states)
    }

    /// For each of these displays the first thing that must not be in the video.
    pub fn offenders(&self, areas: &[RECT]) -> Vec<Option<Offender>> {
        let mut out = vec![None; areas.len()];
        let overlaps = |r: &RECT, a: &RECT| r.left < a.right && r.right > a.left && r.top < a.bottom && r.bottom > a.top;
        for w in visible_windows() {
            if self.verdict(w) == Verdict::Show {
                continue;
            }
            let Some(r) = frame_rect(w) else { continue };
            #[cfg(test)]
            if self.allow_all {
                continue;
            }
            for (found, a) in out.iter_mut().zip(areas) {
                if found.is_none() && overlaps(&r, a) {
                    *found = Some(Offender::Window(window_title(w)));
                }
            }
        }
        for r in self.banner_rects() {
            for (found, _) in out.iter_mut().zip(areas).filter(|(f, a)| f.is_none() && overlaps(&r, a)) {
                *found = Some(Offender::Banner);
            }
        }
        out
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
            choice: Choice { window: m, ..Default::default() },
            ..Default::default()
        }
    }
    /// Shows a notification of Windows for a moment: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn banners_are_found() {
        const SEND: &str = r#"
            [void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
            [void][Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom, ContentType = WindowsRuntime]
            $app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
            $x = New-Object Windows.Data.Xml.Dom.XmlDocument
            $x.LoadXml("<toast><visual><binding template='ToastGeneric'><text>Clean Recorder test</text></binding></visual><audio silent='true'/></toast>")
            $t = New-Object Windows.UI.Notifications.ToastNotification $x
            $n = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app)
            $n.Show($t); Start-Sleep -Seconds 2; $n.Hide($t)
            [Windows.UI.Notifications.ToastNotificationManager]::History.Clear($app)"#;
        crate::platform::windows::display::use_real_pixels();
        let area = [RECT { left: -20000, top: -20000, right: 20000, bottom: 20000 }];
        let banner = |f: &Filter| f.offenders(&area) == [Some(Offender::Banner)];
        // Windows of the user are not the point here.
        let all = |hide: bool| {
            let mut f = Filter::new(&[]);
            f.allow_all = true;
            f.set_hide_banners(hide);
            f
        };
        let (on, off) = (all(true), all(false));
        assert!(!banner(&on), "there is a notification already");
        let mut helper = std::process::Command::new("powershell").args(["-NoProfile", "-Command", SEND]).spawn().unwrap();
        let begin = Instant::now();
        let (mut seen, mut slowest) = (0, Duration::ZERO);
        while begin.elapsed() < Duration::from_secs(15) && !(seen > 0 && helper.try_wait().unwrap().is_some()) {
            let t = Instant::now();
            seen += banner(&on) as u32;
            slowest = slowest.max(t.elapsed());
            assert!(!banner(&off));
            std::thread::sleep(Duration::from_millis(5));
        }
        helper.wait().unwrap();
        println!("seen {seen} times, the slowest check took {slowest:?}");
        assert!(seen > 20, "seen {seen} times");
        std::thread::sleep(Duration::from_secs(1));
        assert!(!banner(&on), "the notification is still found");
    }

    #[test]
    fn one_program_can_be_in_the_list_twice() {
        let folder = |id: &str| AppEntry { is_folder: true, on_desktop: true, ..app(id, "", WindowMode::Open) };
        let exe = "C:\\Program Files\\Web\\web.exe";
        let desktop = AppEntry { on_desktop: true, ..app("C:\\Users\\x\\Desktop\\Web.lnk", exe, WindowMode::Open) };
        let list = [
            desktop,
            app("web", exe, WindowMode::Open),
            app("web.mail", exe, WindowMode::Open),
            app("other", "C:\\Program Files\\Other\\other.exe", WindowMode::Open),
            app("Microsoft.Windows.Explorer", "", WindowMode::Open),
            folder("C:\\Holiday"),
            app("store app", "", WindowMode::Open),
            app("another store app", "", WindowMode::Open),
        ];
        let f = Filter::new(&list);
        let same: Vec<(usize, usize)> = (0..list.len())
            .flat_map(|a| (a + 1..list.len()).map(move |b| (a, b)))
            .filter(|&(a, b)| f.apps[a].same_program(&f.apps[b]))
            .collect();
        assert_eq!(same, [(0, 1), (0, 2), (4, 5)]);
    }

    fn proc(path: &str) -> Proc {
        Proc { path: path.to_lowercase(), ..Default::default() }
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

    /// Process id, parent process id and owner; the start time follows the process id.
    fn trees(list: &[(u32, u32, Owner)], allowed: &[usize]) -> Vec<(u32, usize)> {
        let list = running(list);
        audible_trees(&list, |a| allowed.contains(&a)).roots.into_iter().map(|(i, a)| (list[i].pid, a)).collect()
    }

    fn running(list: &[(u32, u32, Owner)]) -> Vec<Running> {
        list.iter().map(|&(pid, parent, owner)| Running { pid, parent, created: Some(pid as u64), owner }).collect()
    }

    #[test]
    fn every_app_knows_how_it_is_heard() {
        let heard = |list: &[(u32, u32, Owner)], allowed: &[usize]| {
            audible_trees(&running(list), |a| allowed.contains(&a)).apps.into_iter().collect::<Vec<_>>()
        };
        // App 0 has started app 1, app 2 runs by itself.
        let list = [(20, 10, App(0)), (21, 20, App(1)), (22, 21, Parent), (30, 10, App(2))];
        assert_eq!(heard(&list, &[0, 1, 2]), [(0, Heard::Itself), (1, Heard::With(0)), (2, Heard::Itself)]);
        // Hidden: app 0 is silent as well, because Windows cannot leave app 1 out.
        assert_eq!(heard(&list, &[0, 2]), [(0, Heard::Not), (2, Heard::Itself)]);
        assert_eq!(heard(&list, &[1]), [(1, Heard::Itself)]);
        // With a second process of its own, the volume of app 1 has an effect.
        let list = [(20, 10, App(0)), (21, 20, App(1)), (30, 10, App(1))];
        assert_eq!(heard(&list, &[0, 1]), [(0, Heard::Itself), (1, Heard::Itself)]);
    }

    #[test]
    fn apps_that_do_not_run_are_listed() {
        let missing = |id: &str, m| app(id, "C:\\Program Files\\Missing\\a\\missing.exe", m);
        let f = Filter::new(&[missing("a", WindowMode::Open), missing("b", WindowMode::Launchable), missing("c", WindowMode::Off)]);
        let (programs, apps) = f.listen();
        assert!(programs.is_empty());
        assert_eq!(apps.into_iter().collect::<Vec<_>>(), [("a".to_string(), AppSound::NotRunning), ("b".to_string(), AppSound::NotRunning)]);
    }

    use Owner::{App, Nobody, Parent};

    #[test]
    fn child_processes_are_heard_with_their_app() {
        // Explorer, a browser with two tabs, a second app with a helper of a helper, a service.
        let list = [
            (10, 4, Nobody),
            (20, 10, App(0)),
            (21, 20, App(0)),
            (22, 20, Parent),
            (30, 10, App(1)),
            (31, 30, Parent),
            (32, 31, Parent),
            (40, 10, Parent),
        ];
        assert_eq!(trees(&list, &[0, 1]), [(20, 0), (30, 1)]);
        assert_eq!(trees(&list, &[1]), [(30, 1)]);
        assert!(trees(&list, &[]).is_empty());
    }

    #[test]
    fn hidden_child_processes_are_never_heard() {
        // The allowed app 0 has started the hidden app 1; its other branches stay.
        let list = [(20, 10, App(0)), (21, 20, Parent), (22, 21, Parent), (23, 20, Parent), (24, 23, App(1)), (25, 24, Parent)];
        assert_eq!(trees(&list, &[0]), [(21, 0)]);
        // Once it is allowed, one recording is enough for everything.
        assert_eq!(trees(&list, &[0, 1]), [(20, 0)]);
        // An allowed app that was started by a hidden one.
        assert_eq!(trees(&list, &[1]), [(24, 1)]);
        // A window that is not allowed silences its process.
        assert_eq!(trees(&[(20, 10, App(0)), (21, 20, Nobody), (22, 21, Parent)], &[0]), []);
    }

    #[test]
    fn apps_inside_of_others_are_found_for_their_own_files() {
        // First process of each tree and whether it has other apps in it, then the trees inside.
        let found = |list: &[(u32, u32, Owner)], allowed: &[usize]| {
            let list = running(list);
            let t = audible_trees(&list, |a| allowed.contains(&a));
            let roots: Vec<_> = t.roots.iter().map(|(i, _)| (list[*i].pid, t.shared.contains(i))).collect();
            (roots, t.inner.iter().map(|&(i, app, around)| (list[i].pid, app, around)).collect::<Vec<_>>())
        };
        // A launcher with a helper, and its game with a helper; another app by itself.
        let list = [(20, 10, App(0)), (21, 20, Parent), (22, 20, App(1)), (23, 22, Parent), (30, 10, App(2)), (31, 30, Parent)];
        assert_eq!(found(&list, &[0, 1, 2]), (vec![(20, true), (30, false)], vec![(22, 1, 0)]));
        // Hidden: nothing of the game is left, not even for a file.
        assert_eq!(found(&list, &[0, 2]), (vec![(21, false), (30, false)], vec![]));
        assert_eq!(found(&list, &[1]), (vec![(22, false)], vec![]));
        // The game starts a third app: only the innermost one is alone in its tree.
        let list = [(20, 10, App(0)), (21, 20, App(1)), (22, 21, App(2)), (23, 21, App(1))];
        assert_eq!(found(&list, &[0, 1, 2]), (vec![(20, true)], vec![(22, 2, 0)]));
        // Reused process ids can form a circle.
        found(&[(30, 20, App(1)), (20, 30, App(0)), (40, 20, App(1))], &[0, 1]);
    }

    #[test]
    fn sound_belongs_to_an_app_only_while_nothing_changes() {
        let program = |pid, app: &str, own| Program { pid, created: Some(1), app: app.into(), own_from: own, ..Default::default() };
        let after = |before: &[Program], now: Program, until| {
            let mut now = [now];
            settle(before, &mut now, until);
            now[0].own_from
        };
        assert_eq!(after(&[], program(5, "a", Some(0)), 1000), Some(1000));
        assert_eq!(after(&[program(5, "a", Some(1000))], program(5, "a", Some(0)), 9000), Some(1000));
        // The launcher starts a game, which ends later.
        assert_eq!(after(&[program(5, "a", Some(1000))], program(5, "a", None), 9000), None);
        assert_eq!(after(&[program(5, "a", None)], program(5, "a", Some(0)), 9000), Some(13_800));
        // The process turns out to belong to another app.
        assert_eq!(after(&[program(5, "a", Some(1000))], program(5, "b", Some(0)), 9000), Some(13_800));
        assert_eq!(after(&[program(5, "a", None)], program(5, "a", Some(0)), u64::MAX), Some(u64::MAX));
    }

    #[test]
    fn reused_process_ids_are_no_relatives() {
        // 20 started long before 30, which has the id of its former parent process.
        assert_eq!(trees(&[(30, 1, App(0)), (20, 30, Parent)], &[0]), []);
        assert_eq!(trees(&[(30, 1, App(0)), (40, 30, Parent)], &[0]), [(30, 0)]);
        // Such ids can even form a circle.
        assert_eq!(trees(&[(30, 20, Parent), (20, 30, App(0)), (40, 40, App(0))], &[0]), [(40, 0)]);
    }

    #[test]
    fn owner_follows_the_window_filter() {
        let mut apps = [
            app("Browser", "C:\\Program Files\\Browser\\browser.exe", WindowMode::Launchable),
            app("Microsoft.Windows.Explorer", "C:\\Windows\\explorer.exe", WindowMode::Open),
            app("Store.App!App", "", WindowMode::Off),
        ];
        let f = Filter::new(&apps);
        let windows = f.windows_dir.clone();
        assert_eq!(f.owner(&proc("C:\\Program Files\\Browser\\browser.exe"), &[None]), App(0));
        assert_eq!(f.owner(&proc(&format!("{windows}\\explorer.exe")), &[Some(1)]), Nobody);
        // Unknown programs: their windows decide, otherwise their parent process.
        let other = proc("C:\\Tools\\Other\\other.exe");
        assert_eq!(f.owner(&other, &[]), Parent);
        assert_eq!(f.owner(&other, &[Some(0)]), App(0));
        assert_eq!(f.owner(&other, &[Some(0), Some(2)]), App(2));
        assert_eq!(f.owner(&other, &[Some(0), None]), Nobody);
        // Follows changes in the control window.
        apps[2].choice.window = WindowMode::Open;
        f.set_modes(&apps);
        assert_eq!(f.owner(&other, &[Some(0), Some(2)]), App(0));
    }

    #[test]
    fn running_processes_are_found() {
        let own = std::process::id();
        assert!(running_processes().iter().any(|p| p.0 == own));
        assert!(query_process(own).created.is_some());
        // Nothing is allowed, so nothing is heard.
        assert!(Filter::new(&[]).audible().is_empty());
    }
}
