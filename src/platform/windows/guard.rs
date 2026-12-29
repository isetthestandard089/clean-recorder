//! Decides what is covered in the video and when a display must keep its last clean picture.
//!
//! Picture and window positions never come from the same moment. So every place is covered at which a window
//! was since shortly before Windows put the picture together, up to now. `Guard` only calculates; `Lookout` at the
//! end asks Windows.

use super::filter::{self, Filter};
use super::places;
use crate::model::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// How far the content of a window can be behind its place while it is moved, and while it is resized: then the
/// app has to draw everything anew.
const BEHIND: Duration = Duration::from_millis(150);
const REDRAW: Duration = Duration::from_millis(170);
/// Places are remembered at least this long: a picture is always a little older than the look at the windows, and
/// a display may not have had one yet.
const KEEP: Duration = Duration::from_secs(1);
/// Animations of Windows, during which the content is not where the window is.
const ANIMATION: Duration = Duration::from_millis(350);
/// Nothing is held back longer than this, except while small pictures of all windows are shown.
const LONGEST: Duration = Duration::from_secs(2);
/// In units of 1/96 inch: a window that jumps farther than this without the mouse may be animated.
const JUMP: f32 = 48.0;
/// Round corners of a window in front do not hide what is behind them.
const CORNER: f32 = 10.0;

type Rect4 = [i32; 4];

/// A window as Windows describes it right now.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Seen {
    pub window: isize,
    /// Ids that areas and places can have for its app; empty if it is not a main window of an allowed app.
    pub ids: Vec<String>,
    pub frame: Rect4,
    pub scale: f32,
    pub state: WindowState,
    /// The user moves or resizes it with the mouse.
    pub held: bool,
    /// Certainly hides everything behind it.
    pub opaque: bool,
}

/// Something to cover on one display, relative to it.
#[derive(Clone, PartialEq, Debug)]
pub struct Patch {
    pub cover: Cover,
    /// Everywhere the area could be in the picture.
    pub rect: Rect4,
    /// What is left of it without the windows in front.
    pub parts: Vec<Rect4>,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug)]
struct Place {
    /// It is there since then, until the next one.
    since: Instant,
    frame: Rect4,
    scale: f32,
    state: WindowState,
}

struct Track {
    ids: Vec<String>,
    places: VecDeque<Place>,
    opaque: bool,
    appeared: Instant,
    gone: Option<Instant>,
    /// Its picture is not reliable until then, and since when that goes on without a break.
    hold: Option<(Instant, Instant)>,
    /// It never comes to rest, so all of it is covered instead.
    whole: bool,
    /// Keeps the picture until it has its place.
    waits: bool,
    /// Windows in front of it, and since when.
    behind: HashMap<isize, Instant>,
}

impl Track {
    fn new(s: &Seen, now: Instant) -> Self {
        let places = [Place { since: now, frame: s.frame, scale: s.scale, state: s.state }].into();
        Self { ids: s.ids.clone(), places, opaque: s.opaque, appeared: now, gone: None, hold: None, whole: false, waits: false, behind: HashMap::new() }
    }

    fn last(&self) -> Place {
        *self.places.back().expect("there is always one")
    }

    fn hold(&mut self, now: Instant) {
        let since = self.hold.filter(|h| h.1 > now).map_or(now, |h| h.0);
        self.hold = Some((since, now + ANIMATION));
    }

    /// The places that can be in a picture of this moment, the oldest first.
    fn places_in(&self, taken: Instant) -> impl Iterator<Item = &Place> {
        self.places.iter().enumerate().filter(move |(i, p)| {
            let Some(next) = self.places.get(i + 1) else { return true };
            let late = if (&p.frame[2..], p.state) == (&next.frame[2..], next.state) { BEHIND } else { REDRAW };
            next.since + late >= taken
        }).map(|(_, p)| p)
    }
}

fn hull(a: Rect4, b: Rect4) -> Rect4 {
    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
    [x, y, (a[0] + a[2]).max(b[0] + b[2]) - x, (a[1] + a[3]).max(b[1] + b[3]) - y]
}

/// Everywhere an area could be on a window that was at these places. An app draws later than its window changes: what
/// it has drawn for one size, or for the scale of one display, can be visible at the place of another.
fn reach(a: &Area, places: &[Place], displays: &[MonitorInfo]) -> Option<Rect4> {
    let mut scales: Vec<f32> = places.iter().map(|p| p.scale).collect();
    if places.len() > 1 {
        let touched = |m: &&MonitorInfo| places.iter().any(|p| common(p.frame, [m.x, m.y, m.w, m.h]).is_some());
        scales.extend(displays.iter().filter(touched).map(|m| m.scale));
    }
    scales.sort_by(f32::total_cmp);
    scales.dedup();
    let states = [WindowState::Normal, WindowState::Maximized, WindowState::FullScreen].into_iter().filter(|s| places.iter().any(|p| p.state == *s));
    // The edges move evenly with place and size, so the ends are enough.
    let ends = |i: usize| {
        let list = || places.iter().map(move |p| p.frame[i]);
        [list().min(), list().max()].into_iter().flatten()
    };
    let mut all = None;
    for scale in scales {
        for (x, y) in ends(0).flat_map(|x| ends(1).map(move |y| (x, y))) {
            for (w, h) in ends(2).flat_map(|w| ends(3).map(move |h| (w, h))) {
                all = all.into_iter().chain(states.clone().filter_map(|s| a.in_state([x, y, w, h], scale, s))).reduce(hull);
            }
        }
    }
    // Apps round differently than we do, above all on a display with another scale.
    let spare = places.iter().map(|p| p.scale.ceil() as i32).max()?;
    all.map(|[x, y, w, h]| [x - spare, y - spare, w + 2 * spare, h + 2 * spare])
}

fn common(a: Rect4, b: Rect4) -> Option<Rect4> {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (w, h) = ((a[0] + a[2]).min(b[0] + b[2]) - x, (a[1] + a[3]).min(b[1] + b[3]) - y);
    (w > 0 && h > 0).then_some([x, y, w, h])
}

/// `list` without everything in `hole`.
fn without(list: Vec<Rect4>, hole: Rect4) -> Vec<Rect4> {
    let mut out = Vec::new();
    for r in list {
        let Some([x, y, w, h]) = common(r, hole) else {
            out.push(r);
            continue;
        };
        let (right, bottom) = (r[0] + r[2], r[1] + r[3]);
        let around = [[r[0], r[1], r[2], y - r[1]], [r[0], y + h, r[2], bottom - y - h], [r[0], y, x - r[0], h], [x + w, y, right - x - w, h]];
        out.extend(around.into_iter().filter(|r| r[2] > 0 && r[3] > 0));
    }
    out
}

/// What a window certainly hides: all of it except the corners.
fn solid_parts([x, y, w, h]: Rect4, scale: f32) -> [Rect4; 2] {
    let c = (CORNER * scale).ceil() as i32;
    [[x + c, y + 1, w - 2 * c, h - 2], [x + 1, y + c, w - 2, h - 2 * c]]
}

#[derive(Default)]
pub struct Guard {
    areas: Vec<Area>,
    /// Counts how often they have changed.
    version: u64,
    /// Ids of apps with a saved place.
    placed: HashSet<String>,
    displays: Vec<MonitorInfo>,
    tracks: HashMap<isize, Track>,
    /// Small pictures of all windows are visible, or were a moment ago.
    switching: Option<Instant>,
    /// Oldest picture that is still in use, for each display.
    taken: HashMap<String, Instant>,
}

impl Guard {
    pub fn new(areas: Vec<Area>, placed: impl Iterator<Item = String>) -> Self {
        Self { areas, placed: placed.collect(), ..Default::default() }
    }

    pub fn set_areas(&mut self, areas: Vec<Area>) {
        self.version += (self.areas != areas) as u64;
        self.areas = areas;
    }

    pub fn set_displays(&mut self, displays: Vec<MonitorInfo>) {
        self.displays = displays;
    }

    fn has_area(&self, ids: &[String]) -> bool {
        self.areas.iter().any(|a| a.app().is_some_and(|id| ids.iter().any(|i| i == id)))
    }

    /// `windows`: everything visible, front to back. `switcher`: Alt+Tab or the like is open. `settled`: the
    /// window has its place or never gets one.
    pub fn look(&mut self, now: Instant, windows: &[Seen], switcher: bool, settled: impl Fn(isize) -> bool) {
        if switcher {
            self.switching = Some(now);
        }
        for s in windows {
            let guarded = self.has_area(&s.ids);
            let waits = guarded || s.ids.iter().any(|id| self.placed.contains(id));
            let t = self.tracks.entry(s.window).or_insert_with(|| Track { waits, ..Track::new(s, now) });
            // Back again: from the taskbar, from another virtual desktop. Its old places still count. Or it turns
            // out only now which app it belongs to.
            if t.gone.take().is_some() || t.ids.is_empty() && !s.ids.is_empty() {
                (t.appeared, t.waits) = (now, waits);
            }
            if !s.ids.is_empty() {
                t.ids.clone_from(&s.ids);
            }
            t.opaque = s.opaque;
            let last = t.last();
            if (last.frame, last.scale, last.state) != (s.frame, s.scale, s.state) {
                let far = (0..2).any(|i| (last.frame[i] - s.frame[i]).abs() as f32 > JUMP * s.scale);
                if last.state != s.state || !s.held && (far || last.frame[2..] != s.frame[2..]) {
                    t.hold(now);
                }
                t.places.push_back(Place { since: now, frame: s.frame, scale: s.scale, state: s.state });
            }
            if t.waits && (now >= t.appeared + LONGEST || now >= t.appeared + ANIMATION && settled(s.window)) {
                t.waits = false;
            }
            let restless = t.hold.is_some_and(|(since, until)| until > now && now >= since + LONGEST);
            t.whole = restless || t.whole && t.hold.is_some_and(|h| h.1 > now);
        }
        let there: HashSet<isize> = windows.iter().map(|s| s.window).collect();
        for (_, t) in self.tracks.iter_mut().filter(|(w, t)| t.gone.is_none() && !there.contains(w)) {
            t.gone = Some(now);
            t.waits = false;
            t.hold(now);
        }
        for (i, s) in windows.iter().enumerate() {
            let t = self.tracks.get_mut(&s.window).expect("was just added");
            let front: HashSet<isize> = windows[..i].iter().map(|f| f.window).collect();
            t.behind.retain(|w, _| front.contains(w));
            for w in front {
                t.behind.entry(w).or_insert(now);
            }
        }
        // Whatever no picture can show any more.
        let oldest = self.taken.values().copied().min().unwrap_or(now).min(now);
        self.tracks.retain(|_, t| t.gone.is_none_or(|g| g + KEEP >= oldest));
        for t in self.tracks.values_mut() {
            while t.places.len() > 1 && t.places[1].since + KEEP < oldest {
                t.places.pop_front();
            }
            // Nobody has fetched a picture for long: one large place instead of many small ones.
            while t.places.len() > 600 {
                let (a, b) = (t.places[0], t.places[1]);
                t.places[1] = Place { since: a.since, frame: hull(a.frame, b.frame), scale: b.scale, state: b.state };
                t.places.pop_front();
            }
        }
    }

    /// Whether this display must keep its last clean picture. `area`: the display on the desktop.
    pub fn holds(&self, area: Rect4, now: Instant) -> bool {
        if self.switching.is_some_and(|t| now < t + ANIMATION) {
            return true;
        }
        self.tracks.values().any(|t| {
            let moves = self.has_area(&t.ids) && !t.whole && t.hold.is_some_and(|h| h.1 > now);
            (moves || t.waits) && t.places_in(now).any(|p| common(p.frame, area).is_some())
        })
    }

    /// What to cover in a picture of a display that Windows has put together at `taken`.
    pub fn patches(&mut self, id: &str, area: Rect4, taken: Instant) -> Vec<Patch> {
        self.taken.insert(id.to_string(), taken);
        let inside = |[x, y, w, h]: Rect4| [x - area[0], y - area[1], w, h];
        // Certainly in front of something, all the time since then.
        let hides = |w: &isize, since: Instant| {
            let t = self.tracks.get(w)?;
            let p = t.last();
            let still = t.opaque && t.gone.is_none() && !t.waits && t.hold.is_none_or(|h| h.1 + BEHIND < taken) && p.since.max(since) + BEHIND < taken;
            still.then(|| solid_parts(p.frame, p.scale))
        };
        let rest = |rect: Rect4, holes: Vec<Rect4>| holes.into_iter().fold(vec![rect], without);
        let mut out = Vec::new();
        for a in &self.areas {
            let Some(id) = a.app() else {
                let Some(rect) = a.on_desktop(&self.displays).and_then(|r| common(r, area)) else { continue };
                let holes = self.tracks.iter().filter_map(|(w, t)| hides(w, t.appeared)).flatten().collect();
                let scale = self.displays.iter().find(|m| [m.x, m.y, m.w, m.h] == area).map_or(1.0, |m| m.scale);
                out.push(Patch { cover: a.cover, rect: inside(rect), parts: rest(rect, holes).into_iter().map(inside).collect(), scale });
                continue;
            };
            for t in self.tracks.values().filter(|t| t.ids.iter().any(|i| i == id)) {
                if t.gone.is_some_and(|g| g + REDRAW < taken) {
                    continue;
                }
                let list: Vec<Place> = t.places_in(taken).copied().collect();
                let everywhere = if t.whole { list.iter().map(|p| p.frame).reduce(hull) } else { reach(a, &list, &self.displays) };
                let Some(rect) = everywhere.and_then(|r| common(r, area)) else { continue };
                let rests = t.gone.is_none() && t.last().since + REDRAW < taken;
                let holes = if rests { t.behind.iter().filter_map(|(w, since)| hides(w, *since)).flatten().collect() } else { Vec::new() };
                out.push(Patch { cover: a.cover, rect: inside(rect), parts: rest(rect, holes).into_iter().map(inside).collect(), scale: t.last().scale });
            }
        }
        out.retain(|p| !p.parts.is_empty());
        out.sort_by_key(|p| (p.rect, p.cover == Cover::Solid));
        out
    }

    pub fn is_needed(&self) -> bool {
        !self.areas.is_empty() || !self.placed.is_empty()
    }
}

// ---------- What Windows says ----------

/// Whether Alt+Tab, the task view or the choice after snapping a window is open. They show small pictures of all
/// windows, also of hidden ones, and the task view the real desktop.
///
/// `EnumWindows` leaves them out, like the banners of notifications. The last one is there a moment before the task
/// view.
fn is_switching() -> bool {
    let classes = [w!("XamlExplorerHostIslandWindow"), w!("MultitaskingViewFrame"), w!("TaskSwitcherWnd"), w!("ForegroundStaging")];
    let visible = |class: PCWSTR| {
        let mut last = None;
        while let Ok(w) = unsafe { FindWindowExW(None, last, class, PCWSTR::null()) } {
            let shown = unsafe { IsWindowVisible(w) }.as_bool() && !filter::cloaked(w) && filter::frame_rect(w).is_some();
            // The bar at the top while a window is dragged has the same class, but the mouse goes through it.
            if shown && !filter::see_through(w) {
                return true;
            }
            last = Some(w);
        }
        false
    };
    classes.into_iter().any(visible) || filter::class_name(unsafe { GetForegroundWindow() }) == "ForegroundStaging"
}

fn hides_everything(w: HWND) -> bool {
    unsafe {
        let ex = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        let mut affinity = 0;
        // Not in the picture itself.
        let captured = GetWindowDisplayAffinity(w, &mut affinity).is_ok() && affinity == WDA_NONE.0;
        let (mut backdrop, size) = (0i32, size_of::<i32>() as u32);
        let _ = DwmGetWindowAttribute(w, DWMWA_SYSTEMBACKDROP_TYPE, &mut backdrop as *mut _ as *mut _, size);
        let region = CreateRectRgn(0, 0, 0, 0);
        let shaped = GetWindowRgn(w, region) != RGN_ERROR;
        let _ = DeleteObject(region.into());
        let see_through = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOREDIRECTIONBITMAP.0;
        captured && ex & see_through == 0 && backdrop != DWMSBT_TRANSIENTWINDOW.0 && !shaped
    }
}

/// Everything visible, front to back.
fn look_around(filter: &Filter, guard: &Guard) -> Vec<Seen> {
    let mut list = Vec::new();
    for w in filter::visible_windows() {
        if filter::is_own(w) || unsafe { IsIconic(w) }.as_bool() {
            continue;
        }
        let Some(r) = filter::frame_rect(w) else { continue };
        let main = filter::is_main(w);
        let app = if main { filter.allowed_app(w) } else { None };
        let ids: Vec<String> = app.map(|a| filter.ids(a).map(String::from).collect()).unwrap_or_default();
        let frame = rect4(&r);
        let mut dpi = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut dpi.0, &mut dpi.1) };
        list.push(Seen {
            window: w.0 as isize,
            held: guard.has_area(&ids) && places::held(w),
            state: places::state_of(w, frame, &guard.displays),
            frame,
            scale: dpi.0 as f32 / 96.0,
            opaque: app.is_some() && hides_everything(w),
            ids,
        });
    }
    list
}

fn rect4(r: &RECT) -> Rect4 {
    [r.left, r.top, r.right - r.left, r.bottom - r.top]
}

/// Looks at the windows all the time, much more often than pictures are recorded: a window can be moved a long way
/// between two of them.
pub struct Lookout {
    guard: Mutex<Guard>,
    filter: Arc<Filter>,
    /// Windows that have their place, see `Keeper`.
    settled: Mutex<HashSet<isize>>,
    /// What the last look has found.
    last: Mutex<Vec<Seen>>,
    stop: AtomicBool,
}

impl Lookout {
    pub fn new(filter: Arc<Filter>, areas: Vec<Area>, placed: impl Iterator<Item = String>, displays: Vec<MonitorInfo>) -> Arc<Self> {
        let mut guard = Guard::new(areas, placed);
        guard.set_displays(displays);
        Arc::new(Self { guard: Mutex::new(guard), filter, settled: Mutex::default(), last: Mutex::default(), stop: AtomicBool::new(false) })
    }

    pub fn change(&self, f: impl FnOnce(&mut Guard)) {
        f(&mut self.guard.lock().unwrap());
    }

    pub fn set_settled(&self, list: HashSet<isize>) {
        *self.settled.lock().unwrap() = list;
    }

    /// Every window as the last look has found it, front to back.
    pub fn seen(&self) -> Vec<Seen> {
        self.last.lock().unwrap().clone()
    }

    pub fn displays(&self) -> Vec<MonitorInfo> {
        self.guard.lock().unwrap().displays.clone()
    }

    fn is_needed(&self) -> bool {
        self.guard.lock().unwrap().is_needed()
    }

    /// After a picture was fetched and before it is used.
    pub fn check(&self) {
        if self.is_needed() {
            self.look();
        } else if is_switching() {
            self.change(|g| g.switching = Some(Instant::now()));
        }
    }

    /// One look at everything.
    fn look(&self) {
        let mut guard = self.guard.lock().unwrap();
        let (list, switcher) = (look_around(&self.filter, &guard), is_switching());
        let settled = self.settled.lock().unwrap();
        guard.look(Instant::now(), &list, switcher, |w| settled.contains(&w));
        drop((guard, settled));
        *self.last.lock().unwrap() = list;
    }

    /// Whether this display must keep its last clean picture.
    pub fn holds(&self, area: &RECT) -> bool {
        self.guard.lock().unwrap().holds(rect4(area), Instant::now())
    }

    /// What to cover in a picture of a display that Windows has put together at `taken`, and the version of the
    /// areas.
    pub fn patches(&self, id: &str, area: &RECT, taken: Instant) -> (Vec<Patch>, u64) {
        let mut guard = self.guard.lock().unwrap();
        (guard.patches(id, rect4(area), taken), guard.version)
    }
}

/// Runs a `Lookout` until it is dropped.
pub struct Watching(Arc<Lookout>, Option<JoinHandle<()>>);

impl Watching {
    pub fn start(watch: Arc<Lookout>) -> Self {
        let w = watch.clone();
        let thread = std::thread::spawn(move || {
            super::display::use_real_pixels();
            while !w.stop.load(Ordering::Relaxed) {
                w.look();
                // Without areas and places only the user interface wants to know.
                std::thread::sleep(Duration::from_millis(if w.is_needed() { 6 } else { 50 }));
            }
        });
        Self(watch, Some(thread))
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.1.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: Rect4 = [0, 0, 1920, 1080];

    fn seen(window: isize, id: &str, frame: Rect4) -> Seen {
        Seen { window, ids: vec![id.into()], frame, scale: 1.0, opaque: true, ..Default::default() }
    }

    /// Steps of one millisecond since the beginning.
    struct Scene {
        begin: Instant,
        guard: Guard,
        settled: bool,
    }
    impl Scene {
        /// "app" has an area at its top left corner that covers 100, 50 with 200 x 40, one pixel to spare included.
        fn new() -> Self {
            let a = Area::on_app(Cover::Solid, "app", [101, 51, 198, 38], [0, 0, 1000, 700], 1.0);
            let mut guard = Guard::new(vec![a], ["placed".to_string()].into_iter());
            guard.set_displays(vec![MonitorInfo { id: "d".into(), w: 1920, h: 1080, scale: 1.0, ..Default::default() }]);
            Self { begin: Instant::now(), guard, settled: true }
        }
        fn at(&self, ms: u64) -> Instant {
            self.begin + Duration::from_millis(ms)
        }
        fn look(&mut self, ms: u64, list: &[Seen]) {
            let settled = self.settled;
            self.guard.look(self.at(ms), list, false, |_| settled);
        }
        fn holds(&self, ms: u64) -> bool {
            self.guard.holds(DISPLAY, self.at(ms))
        }
        fn rects(&mut self, taken: u64) -> Vec<Rect4> {
            let taken = self.at(taken);
            self.guard.patches("d", DISPLAY, taken).into_iter().map(|p| p.rect).collect()
        }
        fn parts(&mut self, taken: u64) -> Vec<Rect4> {
            let taken = self.at(taken);
            self.guard.patches("d", DISPLAY, taken).into_iter().flat_map(|p| p.parts).collect()
        }
    }

    #[test]
    fn a_new_window_waits_for_its_place() {
        for id in ["app", "placed"] {
            let mut s = Scene::new();
            s.settled = false;
            s.look(0, &[seen(1, id, [10, 10, 1000, 700])]);
            assert!(s.holds(0) && s.holds(1500), "{id}");
            s.look(1000, &[seen(1, id, [10, 10, 1000, 700])]);
            assert!(s.holds(1000), "{id}");
            s.settled = true;
            s.look(1100, &[seen(1, id, [10, 10, 1000, 700])]);
            assert!(!s.holds(1100), "{id}");
            // It never gets there: after two seconds it is shown where it is, but covered.
            let mut s = Scene::new();
            s.settled = false;
            s.look(0, &[seen(1, id, [10, 10, 1000, 700])]);
            s.look(1990, &[seen(1, id, [10, 10, 1000, 700])]);
            assert!(s.holds(1990));
            s.look(2001, &[seen(1, id, [10, 10, 1000, 700])]);
            assert!(!s.holds(2001));
            assert_eq!(s.rects(2001).len(), (id == "app") as usize);
        }
        // Other windows, and other displays, are not affected.
        let mut s = Scene::new();
        s.settled = false;
        s.look(0, &[seen(1, "other", [10, 10, 1000, 700]), seen(2, "app", [-1500, 0, 1000, 700])]);
        assert!(!s.holds(0) && s.guard.holds([-1920, 0, 1920, 1080], s.at(0)));
    }

    #[test]
    fn a_window_is_recognized_a_moment_later() {
        let mut s = Scene::new();
        s.look(0, &[Seen { ids: Vec::new(), ..seen(1, "", [0, 0, 1000, 700]) }]);
        assert!(!s.holds(0));
        s.look(20, &[seen(1, "app", [0, 0, 1000, 700])]);
        assert!(s.holds(20) && s.rects(20).len() == 1);
        // It stays covered, even if Windows does not say for a moment what it is.
        s.look(900, &[seen(1, "app", [0, 0, 1000, 700])]);
        s.look(910, &[Seen { ids: Vec::new(), ..seen(1, "", [0, 0, 1000, 700]) }]);
        assert_eq!(s.rects(910).len(), 1);
    }

    #[test]
    fn a_dragged_window_is_covered_everywhere_it_was() {
        let mut s = Scene::new();
        s.look(0, &[seen(1, "app", [0, 0, 1000, 700])]);
        for i in 0..=50u64 {
            s.look(1000 + i * 6, &[Seen { held: true, ..seen(1, "app", [i as i32 * 10, i as i32 * 4, 1000, 700]) }]);
        }
        // An older picture has older places in it.
        let [x, _, w, _] = s.rects(1250)[0];
        assert!(x <= 100 + 167 && x > 100 + 137 && x + w == 100 + 500 + 200, "{x} {w}");
        // Released at 1300. The picture is from 1300 as well: everything since 1150.
        assert!(!s.holds(1300));
        let [x, y, w, h] = s.rects(1300)[0];
        assert!(x <= 100 + 250 && x > 100 + 220 && x + w == 100 + 500 + 200, "{x} {w}");
        assert!(y <= 50 + 100 && y + h == 50 + 200 + 40, "{y} {h}");
        assert_eq!(s.rects(1451)[0], [600, 250, 200, 40]);
    }

    #[test]
    fn late_drawing_is_covered() {
        let displays = [(0, 1.0), (-2560, 1.5)].map(|(x, scale)| MonitorInfo { id: format!("d{x}"), x, w: 2560, h: 1080, scale, ..Default::default() });
        // At the bottom left.
        let a = Area::on_app(Cover::Solid, "app", [0, 640, 50, 50], [0, 0, 1000, 700], 1.0);
        let at = |frame, scale| Place { since: Instant::now(), frame, scale, state: WindowState::Normal };
        let covers = |places: &[Place], r: Rect4| common(reach(&a, places, &displays).unwrap(), r) == Some(r);
        // Resized at the top left: what was drawn for the old size is already at the new place, and the other way round.
        let places = [at([0, 0, 1000, 700], 1.0), at([100, 60, 900, 640], 1.0)];
        assert!(covers(&places, [100, 60 + 640, 50, 50]) && covers(&places, [0, 580, 50, 50]));
        // Mostly on the main display, but still drawn for the other one.
        let places = [at([-600, 0, 1500, 1050], 1.5), at([-400, 0, 1500, 1050], 1.0)];
        assert!(covers(&places, [-400, 1050 - 90, 75, 75]) && covers(&places, [-400, 1050 - 60, 50, 50]));
        let places = [at([-300, 0, 1000, 700], 1.0), at([-200, 0, 1000, 700], 1.0)];
        assert!(covers(&places, [-200, 700 - 90, 75, 75]));
        // At rest at its place, with a pixel to spare.
        assert_eq!(reach(&a, &places[1..], &displays), Some([-201, 639, 52, 52]));
    }

    #[test]
    fn a_resized_window_stays_covered_until_it_is_drawn_again() {
        let mut s = Scene::new();
        s.look(0, &[seen(1, "app", [0, 0, 1000, 700])]);
        s.look(1000, &[Seen { held: true, ..seen(1, "app", [200, 100, 800, 600]) }]);
        // Longer than after moving alone.
        for old in [[100, 50, 200, 40], [300, 150, 200, 40]] {
            assert_eq!(common(s.rects(1160)[0], old), Some(old));
        }
        assert_eq!(s.rects(1180), [[300, 150, 200, 40]]);
    }

    #[test]
    fn a_picture_from_before_the_window_closed_stays_covered() {
        let mut s = Scene::new();
        s.look(0, &[seen(1, "app", [0, 0, 1000, 700])]);
        s.rects(900);
        s.look(1000, &[]);
        assert!(s.holds(1000) && s.holds(1340) && !s.holds(1360));
        // Nothing new was drawn for a long time: the old picture still shows the window.
        s.look(9000, &[]);
        assert_eq!(s.rects(990), [[100, 50, 200, 40]]);
        assert_eq!(s.rects(2100), [] as [Rect4; 0]);
        s.look(9001, &[]);
        assert!(s.guard.tracks.is_empty());
        // Open again: like new.
        s.look(9100, &[seen(1, "app", [0, 0, 1000, 700])]);
        assert!(s.holds(9100));
    }

    #[test]
    fn animations_hold_the_picture() {
        let steady = |s: &mut Scene| {
            s.look(0, &[seen(1, "app", [100, 100, 1000, 700])]);
            s.look(1000, &[seen(1, "app", [100, 100, 1000, 700])]);
            assert!(!s.holds(1000));
        };
        // Maximized, snapped to the left, moved by a shortcut.
        for to in [Seen { state: WindowState::Maximized, ..seen(1, "app", DISPLAY) }, seen(1, "app", [0, 0, 960, 1080]), seen(1, "app", [500, 100, 1000, 700])] {
            let mut s = Scene::new();
            steady(&mut s);
            s.look(1010, std::slice::from_ref(&to));
            assert!(s.holds(1010) && s.holds(1350) && !s.holds(1370), "{to:?}");
        }
        // Minimized and back.
        let mut s = Scene::new();
        steady(&mut s);
        s.look(1010, &[]);
        assert!(s.holds(1010) && !s.holds(1370));
        s.look(3000, &[seen(1, "app", [100, 100, 1000, 700])]);
        assert!(s.holds(3000));
        s.look(3360, &[seen(1, "app", [100, 100, 1000, 700])]);
        assert!(!s.holds(3360));
        // With the mouse nothing is animated. Without an area nothing has to be held back.
        let mut s = Scene::new();
        steady(&mut s);
        s.look(1010, &[Seen { held: true, ..seen(1, "app", [500, 100, 900, 700]) }, seen(2, "other", [0, 0, 500, 500])]);
        s.look(1020, &[Seen { held: true, ..seen(1, "app", [500, 100, 900, 700]) }, seen(2, "other", [0, 0, 900, 500])]);
        assert!(!s.holds(1020));
    }

    #[test]
    fn a_window_that_never_rests_is_covered_completely() {
        let mut s = Scene::new();
        s.look(0, &[seen(1, "app", [0, 0, 1000, 700])]);
        for i in 0..300i32 {
            s.look(1000 + i as u64 * 10, &[seen(1, "app", [0, 0, 800 + i % 7, 700])]);
            assert_eq!(s.holds(1000 + i as u64 * 10), i > 0 && i < 200 || i == 0, "{i}");
        }
        assert_eq!(s.rects(3990)[0][3], 700);
        s.look(4400, &[seen(1, "app", [0, 0, 1000, 700])]);
        s.look(5000, &[seen(1, "app", [0, 0, 1000, 700])]);
        assert_eq!((s.holds(5000), s.rects(5000)), (false, vec![[100, 50, 200, 40]]));
    }

    #[test]
    fn only_certain_windows_in_front_stay_free() {
        let (app, front) = (seen(1, "app", [0, 0, 1000, 700]), seen(2, "other", [150, 0, 500, 500]));
        let mut s = Scene::new();
        s.look(0, &[front.clone(), app.clone()]);
        assert_eq!(s.parts(100), [[100, 50, 200, 40]]);
        // Left of the window in front, with its edge.
        assert_eq!(s.parts(1000), [[100, 50, 51, 40]]);
        // Behind it instead, not certain, moved a moment ago, not in front for long.
        s.look(1010, &[app.clone(), front.clone()]);
        assert_eq!(s.parts(2000), [[100, 50, 200, 40]]);
        s.look(2010, &[front.clone(), app.clone()]);
        assert_eq!((s.parts(2100), s.parts(2200)), (vec![[100, 50, 200, 40]], vec![[100, 50, 51, 40]]));
        s.look(2210, &[Seen { opaque: false, ..front.clone() }, app.clone()]);
        assert_eq!(s.parts(3000), [[100, 50, 200, 40]]);
        s.look(3010, &[Seen { frame: [160, 0, 500, 500], held: true, ..front }, app]);
        assert_eq!((s.parts(3100), s.parts(3200)), (vec![[100, 50, 200, 40]], vec![[100, 50, 61, 40]]));
    }

    #[test]
    fn small_pictures_of_windows_hold_every_display() {
        let mut s = Scene::new();
        let now = s.at(0);
        s.guard.look(now, &[], true, |_| true);
        assert!(s.holds(0) && s.holds(340) && !s.holds(360));
        // Hidden windows are among them, so this counts without any area too.
        s.guard.set_areas(Vec::new());
        assert!(s.holds(0));
    }

    #[test]
    fn areas_change_at_once_and_belong_to_one_display() {
        let mut s = Scene::new();
        s.look(0, &[seen(1, "app", [1800, 0, 1000, 700])]);
        assert_eq!(s.rects(5000), [[1900, 50, 20, 40]]);
        let desk = Area::on_display(Cover::Blur, [30, 40, 50, 60], &s.guard.displays).unwrap();
        s.guard.set_areas(vec![desk]);
        assert_eq!(s.rects(5000), [[30, 40, 50, 60]]);
        s.guard.set_areas(Vec::new());
        assert!(s.rects(5000).is_empty());
    }

    #[test]
    fn holes_are_cut_out_exactly() {
        let count = |list: &[Rect4], x: i32, y: i32| list.iter().filter(|r| (r[0]..r[0] + r[2]).contains(&x) && (r[1]..r[1] + r[3]).contains(&y)).count();
        let holes = [[10, 10, 20, 20], [25, 5, 50, 12], [-5, 35, 20, 20]];
        let left = holes.into_iter().fold(vec![[0, 0, 40, 40]], without);
        for (x, y) in (-6..80).flat_map(|x| (-6..60).map(move |y| (x, y))) {
            let want = (0..40).contains(&x) && (0..40).contains(&y) && count(&holes, x, y) == 0;
            assert_eq!(count(&left, x, y), want as usize, "{x} {y}");
        }
    }
}
