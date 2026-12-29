//! The areas on the screen: while setting up they can be seen through, drawn, moved and resized, otherwise only a
//! thin frame shows where they are and the mouse reaches the app below.
//!
//! Windows leaves all of this out of every capture. What is covered in the video is decided in `guard.rs` and drawn
//! in `capture.rs`, also if nothing can be shown here.

use super::guard::{Lookout, Seen};
use super::{behind_main, hwnd};
use crate::model::*;
use crate::theme::Trail;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread::JoinHandle;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

type Rect4 = [i32; 4];

/// Shared by the user interface and the thread that shows the areas.
#[derive(Default)]
pub struct Board {
    pub state: Mutex<AreaBoard>,
    pub commands: Mutex<Vec<AreaCommand>>,
}

/// What the mouse did, in pixels of the desktop.
#[derive(Clone, Copy)]
enum Mouse {
    Down(isize, POINT),
    Move(POINT),
    Up(POINT),
    Lost,
    Right,
}

thread_local! {
    static MOUSE: RefCell<Vec<Mouse>> = const { RefCell::new(Vec::new()) };
}

fn corner_at([_, _, w, h]: Rect4, p: POINT, reach: i32) -> Option<(bool, bool)> {
    let near = |at: i32, length: i32| {
        let reach = reach.min(length / 3).max(3);
        if at < reach { Some(true) } else if at >= length - reach { Some(false) } else { None }
    };
    Some((near(p.x, w)?, near(p.y, h)?))
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let screen = || {
        let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: (lp.0 >> 16 & 0xFFFF) as i16 as i32 };
        let _ = unsafe { ClientToScreen(h, &mut p) };
        p
    };
    let tell = |m: Mouse| MOUSE.with(|l| l.borrow_mut().push(m));
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => unsafe {
            let (mut p, mut r) = (POINT::default(), RECT::default());
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(h, &mut p);
            let _ = GetClientRect(h, &mut r);
            // The surface to draw on says so in its data.
            let shape = if GetWindowLongPtrW(h, GWLP_USERDATA) != 0 {
                IDC_CROSS
            } else {
                match corner_at([0, 0, r.right, r.bottom], p, HANDLE * 2) {
                    None => IDC_SIZEALL,
                    Some((left, top)) if left == top => IDC_SIZENWSE,
                    Some(_) => IDC_SIZENESW,
                }
            };
            SetCursor(LoadCursorW(None, shape).ok());
            return LRESULT(1);
        },
        WM_LBUTTONDOWN => {
            tell(Mouse::Down(h.0 as isize, screen()));
            unsafe { SetCapture(h) };
        }
        WM_MOUSEMOVE => tell(Mouse::Move(screen())),
        WM_LBUTTONUP => {
            tell(Mouse::Up(screen()));
            let _ = unsafe { ReleaseCapture() };
        }
        WM_RBUTTONUP => tell(Mouse::Right),
        WM_CAPTURECHANGED => tell(Mouse::Lost),
        WM_CLOSE => {}
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Half the size of the squares at the corners, in pixels.
const HANDLE: i32 = 6;
/// Edges this close to the edge of the window jump to it, in units of 1/96 inch.
const SNAP: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Look {
    cover: Cover,
    /// Can be changed with the mouse.
    open: bool,
    picked: bool,
}

/// Creates a window that is never in the video. `None` if Windows cannot do that.
fn open_window(ex: WINDOW_EX_STYLE) -> Option<isize> {
    static CLASS: Once = Once::new();
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        CLASS.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: w!("CleanRecorderArea"),
                hbrBackground: CreateSolidBrush(COLORREF(0)),
                ..Default::default()
            });
        });
        let ex = ex | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let h = CreateWindowExW(ex, w!("CleanRecorderArea"), PCWSTR::null(), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None).ok()?;
        if SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE).is_err() {
            let _ = DestroyWindow(h);
            return None;
        }
        Some(h.0 as isize)
    }
}

/// One area on one window.
struct Field {
    window: isize,
    shown: Option<(Rect4, Look)>,
}

impl Field {
    fn new() -> Option<Self> {
        Some(Self { window: open_window(WINDOW_EX_STYLE(0))?, shown: None })
    }

    /// Colors multiplied with the opacity, from top to bottom.
    fn paint(w: i32, h: i32, look: Look, bits: &mut [u32]) {
        const LIGHT: u32 = 0xFFFF_FFFF;
        const DARK: u32 = 0xFF20_2428;
        const RED: u32 = 0xFFE5_3935;
        let ground = match (look.open, look.cover) {
            (false, _) => 0,
            (true, Cover::Blur) => 0x7360_686F,
            (true, Cover::Solid) => 0xB31E_2329,
        };
        bits.fill(ground);
        // Two colors, so that one of them is visible on any ground.
        let lines = [if look.picked { RED } else { DARK }, if look.picked { RED } else { LIGHT }];
        for (i, color) in (0..).zip(lines) {
            for x in i..w - i {
                for y in [i, h - 1 - i] {
                    bits[(y.max(0) * w + x) as usize] = color;
                }
            }
            for y in i..h - i {
                for x in [i, w - 1 - i] {
                    bits[(y * w + x.max(0)) as usize] = color;
                }
            }
        }
        if look.open {
            let s = (2 * HANDLE).min(w / 3).min(h / 3);
            for (left, top) in [(0, 0), (w - s, 0), (0, h - s), (w - s, h - s)] {
                for (x, y) in (0..s).flat_map(|x| (0..s).map(move |y| (x, y))) {
                    let edge = x == 0 || y == 0 || x == s - 1 || y == s - 1;
                    bits[((top + y) * w + left + x) as usize] = if edge { lines[0] } else { LIGHT };
                }
            }
        }
    }

    fn show(&mut self, rect: Rect4, look: Look) {
        let [x, y, w, height] = [rect[0], rect[1], rect[2].max(1), rect[3].max(1)];
        let h = hwnd(self.window);
        if self.shown == Some((rect, look)) {
            return;
        }
        let same = self.shown.is_some_and(|(r, l)| l == look && r[2..] == rect[2..]);
        unsafe {
            if same {
                let _ = SetWindowPos(h, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                self.shown = Some((rect, look));
                return;
            }
            // Clicks go through to the app, unless it can be changed.
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            let want = if look.open { ex & !WS_EX_TRANSPARENT.0 } else { ex | WS_EX_TRANSPARENT.0 };
            if want != ex {
                SetWindowLongW(h, GWL_EXSTYLE, want as i32);
            }
            let dc = CreateCompatibleDC(None);
            let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -height, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(Some(dc), &BITMAPINFO { bmiHeader: head, ..Default::default() }, DIB_RGB_COLORS, &mut bits, None, 0) {
                let old = SelectObject(dc, bmp.into());
                Self::paint(w, height, look, std::slice::from_raw_parts_mut(bits as *mut u32, (w * height) as usize));
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
                let (at, size, from) = (POINT { x, y }, SIZE { cx: w, cy: height }, POINT::default());
                let _ = UpdateLayeredWindow(h, None, Some(&at), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteDC(dc);
            if self.shown.is_none() {
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        }
        self.shown = Some((rect, look));
    }

    /// Directly in front of its window and behind everything that is in front of that one.
    fn stay_above(&self, below: isize) {
        unsafe {
            let mut above = GetWindow(hwnd(below), GW_HWNDPREV).ok();
            // Several areas on one window are all in front of it.
            while let Some(w) = above {
                if w == hwnd(self.window) {
                    return;
                }
                if super::filter::class_name(w) != "CleanRecorderArea" {
                    break;
                }
                above = GetWindow(w, GW_HWNDPREV).ok();
            }
            let topmost = |w: HWND| GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            let after = match above {
                Some(w) if topmost(w) == topmost(hwnd(below)) => w,
                _ if topmost(hwnd(below)) => HWND_TOPMOST,
                _ => HWND_NOTOPMOST,
            };
            let _ = SetWindowPos(hwnd(self.window), Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

impl Drop for Field {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(hwnd(self.window)) };
    }
}

/// Covers the displays while an area is being drawn, so that the mouse does nothing else.
struct Paper {
    windows: Vec<isize>,
    escape: bool,
}

const ESCAPE: i32 = 77;

impl Paper {
    fn new(displays: &[MonitorInfo]) -> Self {
        let windows = displays.iter().filter_map(|m| {
            let w = open_window(WS_EX_TOPMOST)?;
            unsafe {
                SetWindowLongPtrW(hwnd(w), GWLP_USERDATA, 1);
                let _ = SetLayeredWindowAttributes(hwnd(w), COLORREF(0), 70, LWA_ALPHA);
                let _ = SetWindowPos(hwnd(w), Some(behind_main()), m.x, m.y, m.w, m.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            Some(w)
        });
        // Only as long as something is being drawn, all other programs get their Esc.
        Self { windows: windows.collect(), escape: unsafe { RegisterHotKey(None, ESCAPE, MOD_NOREPEAT, VK_ESCAPE.0 as u32) }.is_ok() }
    }
}

impl Drop for Paper {
    fn drop(&mut self) {
        unsafe {
            self.windows.iter().for_each(|w| drop(DestroyWindow(hwnd(*w))));
            if self.escape {
                let _ = UnregisterHotKey(None, ESCAPE);
            }
        }
    }
}

/// The mouse holds something.
enum Hold {
    /// Draws a new area from here.
    New(POINT),
    Old { area: usize, below: isize, corner: Option<(bool, bool)>, mouse: POINT, rect: Rect4, before: Area },
}

/// Only the frame on the screen glides. What is covered in the video is the place of the area itself, at once.
struct Gliding {
    area: usize,
    trail: Trail,
    /// Where the mouse has it, while it holds it.
    free: Option<Rect4>,
    /// Where the frame was last.
    at: Rect4,
    moved: Instant,
}

impl Gliding {
    fn edges([x, y, w, h]: Rect4) -> [f32; 4] {
        [x, y, x + w, y + h].map(|v| v as f32)
    }

    /// `real`: the place of the area.
    fn step(&mut self, real: Rect4) -> Rect4 {
        let since = self.moved.elapsed().as_secs_f32().min(0.1);
        self.moved = Instant::now();
        let drawn = match self.free {
            Some(free) => self.trail.drag(since, Self::edges(free), Self::edges(real), [false; 4]),
            None => self.trail.rest(since, Self::edges(real), false),
        };
        let [l, t, r, b] = drawn.map(|v| v.round() as i32);
        self.at = [l, t, (r - l).max(1), (b - t).max(1)];
        self.at
    }
}

/// Between two corners, not beyond the display.
fn between(a: POINT, b: POINT, m: &MonitorInfo) -> Rect4 {
    let x = |v: i32| v.clamp(m.x, m.x + m.w);
    let y = |v: i32| v.clamp(m.y, m.y + m.h);
    let (l, r, t, b) = (x(a.x.min(b.x)), x(a.x.max(b.x)), y(a.y.min(b.y)), y(a.y.max(b.y)));
    [l, t, r - l, b - t]
}

/// Moved by the mouse, or one corner of it.
fn dragged([x, y, w, h]: Rect4, corner: Option<(bool, bool)>, (dx, dy): (i32, i32), least: i32) -> Rect4 {
    let side = |from: i32, length: i32, near: Option<bool>, by: i32| match near {
        None => (from + by, length),
        Some(true) => {
            let by = by.min(length - least);
            (from + by, length - by)
        }
        Some(false) => (from, (length + by).max(least)),
    };
    let ((x, w), (y, h)) = (side(x, w, corner.map(|c| c.0), dx), side(y, h, corner.map(|c| c.1), dy));
    [x, y, w, h]
}

/// Edges very close to those of the window end there.
fn snapped(rect: Rect4, frame: Rect4, scale: f32) -> Rect4 {
    let reach = (SNAP * scale) as i32;
    let side = |i: usize| {
        let (from, to) = (rect[i], rect[i] + rect[i + 2]);
        let (first, last) = (frame[i], frame[i] + frame[i + 2]);
        let from = if (from - first).abs() <= reach { first } else { from };
        let to = if (to - last).abs() <= reach { last } else { to };
        if to > from { (from, to - from) } else { (rect[i], rect[i + 2]) }
    };
    let ((x, w), (y, h)) = (side(0), side(1));
    [x, y, w, h]
}

/// The area for a place on the screen: on the window with most of it, otherwise on the display.
fn area_at(cover: Cover, rect: Rect4, windows: &[Seen], displays: &[MonitorInfo], snap: bool) -> Option<Area> {
    let apps: Vec<&Seen> = windows.iter().filter(|s| !s.ids.is_empty()).collect();
    match window_below(rect, &apps.iter().map(|s| s.frame).collect::<Vec<_>>()) {
        Some(i) => {
            let s = apps[i];
            let rect = if snap { snapped(rect, s.frame, s.scale) } else { rect };
            Some(Area::on_app(cover, &s.ids[0], rect, s.frame, s.scale).drawn_on(s.state))
        }
        None => Area::on_display(cover, rect, displays),
    }
}

struct Easel {
    board: Arc<Board>,
    watch: Arc<Lookout>,
    displays: Vec<MonitorInfo>,
    fields: HashMap<(usize, isize), Field>,
    paper: Option<Paper>,
    /// The new area while it is being drawn.
    draft: Option<Field>,
    hold: Option<Hold>,
    /// Frame of the area that was dragged last, until it has reached its place.
    gliding: Option<Gliding>,
    /// "Animation effects" are off in Windows.
    still: bool,
    /// What the guard knows.
    told: Vec<Area>,
}

impl Easel {
    /// Places of an area on the screen, each with the window below it.
    fn places(&self, a: &Area, windows: &[Seen]) -> Vec<(isize, Rect4)> {
        if let Some(id) = a.app() {
            let mine = windows.iter().filter(|s| s.ids.iter().any(|i| i == id));
            return mine.filter_map(|s| Some((s.window, a.in_state(s.frame, s.scale, s.state)?))).collect();
        }
        let Some(rect) = a.on_desktop(&self.displays) else { return Vec::new() };
        stage_below(rect).map(|w| (w, rect)).into_iter().collect()
    }

    fn command(&mut self, c: AreaCommand, state: &mut AreaBoard, windows: &[Seen]) {
        let known = |i: usize| i < state.areas.len();
        match c {
            AreaCommand::Draw(cover) => (state.drawing, state.picked) = (Some(cover), None),
            AreaCommand::Cancel => state.drawing = None,
            AreaCommand::Edit(on) => state.editing = on,
            AreaCommand::Pick(i) => state.picked = i.filter(|i| known(*i)),
            AreaCommand::Cover(i, cover) if known(i) => state.areas[i].cover = cover,
            AreaCommand::Remove(i) if known(i) => {
                state.areas.remove(i);
                state.picked = None;
                (self.hold, self.gliding) = (None, None);
                // They are numbered.
                self.fields.clear();
            }
            AreaCommand::Middle(cover) => {
                let front = windows.iter().find(|s| !s.ids.is_empty()).map(|s| s.frame);
                let Some([x, y, w, h]) = front.or(self.displays.first().map(|m| [m.x, m.y, m.w, m.h])) else { return };
                if let Some(a) = area_at(cover, [x + w / 3, y + h / 3, w / 3, h / 6], windows, &self.displays, false) {
                    state.areas.push(a);
                    state.picked = Some(state.areas.len() - 1);
                }
            }
            AreaCommand::Move(i, by) if known(i) => {
                let Some(&(below, rect)) = self.places(&state.areas[i], windows).first() else { return };
                let rect = [rect[0] + by[0], rect[1] + by[1], (rect[2] + by[2]).max(Area::SMALLEST), (rect[3] + by[3]).max(Area::SMALLEST)];
                self.put(&mut state.areas[i], rect, below, windows);
            }
            _ => {}
        }
    }

    /// Gives an area another place without changing what it belongs to.
    fn put(&self, a: &mut Area, rect: Rect4, below: isize, windows: &[Seen]) {
        let new = match a.app() {
            Some(id) => windows.iter().find(|s| s.window == below).map(|s| Area::on_app(a.cover, id, rect, s.frame, s.scale).drawn_on(s.state)),
            None => Area::on_display(a.cover, rect, &self.displays),
        };
        if let Some(new) = new {
            *a = new;
        }
    }

    fn mouse(&mut self, m: Mouse, state: &mut AreaBoard, windows: &[Seen]) {
        let display = |p: POINT| self.displays.iter().find(|m| (m.x..m.x + m.w).contains(&p.x) && (m.y..m.y + m.h).contains(&p.y));
        match m {
            Mouse::Right => state.drawing = None,
            Mouse::Down(_, p) if state.drawing.is_some() => self.hold = Some(Hold::New(p)),
            Mouse::Down(w, p) => {
                let Some((&(area, below), f)) = self.fields.iter().find(|(_, f)| f.window == w) else { return };
                let (Some((rect, _)), Some(before)) = (f.shown, state.areas.get(area)) else { return };
                let corner = corner_at(rect, POINT { x: p.x - rect[0], y: p.y - rect[1] }, HANDLE * 2);
                self.hold = Some(Hold::Old { area, below, corner, mouse: p, rect, before: before.clone() });
                self.gliding = (!self.still).then(|| Gliding { area, trail: Trail::default(), free: Some(rect), at: rect, moved: Instant::now() });
                state.picked = Some(area);
            }
            Mouse::Move(p) | Mouse::Up(p) => {
                let done = matches!(m, Mouse::Up(_));
                match &self.hold {
                    Some(Hold::New(from)) => {
                        let Some(m) = display(*from) else { return };
                        let rect = between(*from, p, m);
                        let large = rect[2].min(rect[3]) >= Area::SMALLEST;
                        let cover = state.drawing.unwrap_or_default();
                        if !done {
                            if large {
                                if self.draft.is_none() {
                                    self.draft = Field::new();
                                }
                                if let Some(f) = &mut self.draft {
                                    f.show(rect, Look { cover, open: true, picked: true });
                                    let _ = unsafe { SetWindowPos(hwnd(f.window), Some(behind_main()), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
                                }
                            }
                            return;
                        }
                        self.hold = None;
                        self.draft = None;
                        // A click without moving the mouse is not an area yet.
                        if large && let Some(a) = area_at(cover, rect, windows, &self.displays, true) {
                            state.areas.push(a);
                            (state.drawing, state.picked) = (None, Some(state.areas.len() - 1));
                        }
                    }
                    Some(Hold::Old { area, below, corner, mouse, rect, before }) => {
                        let (area, below, before) = (*area, *below, before.clone());
                        let moved = p.x != mouse.x || p.y != mouse.y;
                        if let Some(g) = &mut self.gliding {
                            g.free = (!done).then(|| dragged(*rect, *corner, (p.x - mouse.x, p.y - mouse.y), 1));
                        }
                        let rect = dragged(*rect, *corner, (p.x - mouse.x, p.y - mouse.y), Area::SMALLEST);
                        let resized = corner.is_some();
                        if done {
                            self.hold = None;
                        }
                        let Some(a) = state.areas.get_mut(area) else { return };
                        if !moved {
                            *a = before;
                        } else if done {
                            // Now it may be on another window. Beside all displays it stays where it was.
                            *a = area_at(a.cover, rect, windows, &self.displays, resized).unwrap_or(before);
                        } else {
                            self.put(a, rect, below, windows);
                        }
                    }
                    None => {}
                }
            }
            Mouse::Lost => {
                if let Some(g) = &mut self.gliding {
                    g.free = None;
                }
                if let Some(Hold::Old { area, before, .. }) = self.hold.take()
                    && let Some(a) = state.areas.get_mut(area)
                {
                    *a = before;
                }
                self.draft = None;
            }
        }
    }

    /// Everything once. Returns whether the user interface has something new to show.
    fn step(&mut self, escape: bool) -> bool {
        let windows = self.watch.seen();
        self.displays = self.watch.displays();
        let mut state = self.board.state.lock().unwrap().clone();
        let before = state.clone();
        let commands = std::mem::take(&mut *self.board.commands.lock().unwrap());
        for c in commands {
            self.command(c, &mut state, &windows);
        }
        let mouse = MOUSE.with(|m| std::mem::take(&mut *m.borrow_mut()));
        for m in mouse {
            self.mouse(m, &mut state, &windows);
        }
        if escape {
            state.drawing = None;
        }
        if state.areas != self.told {
            self.told = state.areas.clone();
            let areas = self.told.clone();
            self.watch.change(|g| g.set_areas(areas));
        }
        if state.drawing.is_some() && self.paper.is_none() {
            let paper = Paper::new(&self.displays);
            if paper.windows.is_empty() {
                (state.drawing, state.invisible) = (None, true);
            }
            self.paper = Some(paper);
        } else if state.drawing.is_none() && self.paper.take().is_some() {
            self.draft = None;
            if matches!(self.hold, Some(Hold::New(_))) {
                self.hold = None;
            }
        }
        let mut wanted = Vec::new();
        for (i, a) in state.areas.iter().enumerate() {
            let look = Look { cover: a.cover, open: state.editing && state.drawing.is_none(), picked: state.picked == Some(i) && state.editing };
            wanted.extend(self.places(a, &windows).into_iter().map(|(below, rect)| ((i, below), rect, look)));
        }
        self.fields.retain(|k, _| wanted.iter().any(|w| w.0 == *k));
        if let Some(g) = &mut self.gliding {
            // An app with several windows shows its area on each of them; the closest one is meant.
            let way = |r: &Rect4| (0..2).map(|i| ((2 * r[i] + r[i + 2]) - (2 * g.at[i] + g.at[i + 2])).abs()).sum::<i32>();
            match wanted.iter_mut().filter(|w| w.0.0 == g.area).min_by_key(|w| way(&w.1)) {
                Some((_, rect, _)) => *rect = g.step(*rect),
                None => self.gliding = None,
            }
        }
        if self.gliding.as_ref().is_some_and(|g| g.free.is_none() && !g.trail.moving()) {
            self.gliding = None;
        }
        for (key, rect, look) in wanted {
            if !state.invisible && !self.fields.contains_key(&key) {
                match Field::new() {
                    Some(f) => drop(self.fields.insert(key, f)),
                    // The video is covered all the same.
                    None => state.invisible = true,
                }
            }
            if let Some(f) = self.fields.get_mut(&key) {
                f.show(rect, look);
                f.stay_above(key.1);
            }
        }
        let new = state != before;
        *self.board.state.lock().unwrap() = state;
        new
    }
}

/// Our own desktop below this place.
fn stage_below([x, y, w, h]: Rect4) -> Option<isize> {
    let (cx, cy) = (x + w / 2, y + h / 2);
    let mut found = None;
    unsafe {
        while let Ok(w) = FindWindowExW(None, found, w!("CleanRecorderStage"), PCWSTR::null()) {
            let mut r = RECT::default();
            let topmost = GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            if !topmost && GetWindowRect(w, &mut r).is_ok() && (r.left..r.right).contains(&cx) && (r.top..r.bottom).contains(&cy) {
                return Some(w.0 as isize);
            }
            found = Some(w);
        }
    }
    None
}

/// Shows the areas until it is dropped.
pub struct Areas {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Areas {
    pub fn start(board: Arc<Board>, watch: Arc<Lookout>, ctx: eframe::egui::Context) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::spawn(move || {
            super::display::use_real_pixels();
            let told = board.state.lock().unwrap().areas.clone();
            let mut easel = Easel { board, watch, displays: Vec::new(), fields: HashMap::new(), paper: None, draft: None, hold: None, gliding: None, still: !super::animations(), told };
            loop {
                let end = s.load(Ordering::Relaxed);
                let mut escape = false;
                let mut msg = MSG::default();
                unsafe {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        escape |= msg.message == WM_HOTKEY && msg.wParam.0 == ESCAPE as usize;
                        DispatchMessageW(&msg);
                    }
                }
                if easel.step(escape) {
                    ctx.request_repaint();
                }
                if end {
                    break;
                }
                unsafe { MsgWaitForMultipleObjects(None, false, 8, QS_ALLINPUT) };
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Areas {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: i32) -> MonitorInfo {
        MonitorInfo { id: format!("d{x}"), x, w: 1920, h: 1080, scale: 1.0, ..Default::default() }
    }

    #[test]
    fn corners_and_edges_follow_the_mouse() {
        let r = [100, 100, 200, 50];
        assert_eq!(dragged(r, None, (-150, 7), 12), [-50, 107, 200, 50]);
        assert_eq!(dragged(r, Some((true, true)), (10, 20), 12), [110, 120, 190, 30]);
        assert_eq!(dragged(r, Some((false, true)), (10, -20), 12), [100, 80, 210, 70]);
        // Never smaller than this, and the other corner stays.
        assert_eq!(dragged(r, Some((true, false)), (500, -500), 12), [288, 100, 12, 12]);
        assert_eq!(between(POINT { x: 50, y: 60 }, POINT { x: -30, y: 2000 }, &display(0)), [0, 60, 50, 1020]);
        assert_eq!(corner_at([0, 0, 200, 50], POINT { x: 195, y: 3 }, 12), Some((false, true)));
        assert_eq!(corner_at([0, 0, 200, 50], POINT { x: 100, y: 3 }, 12), None);
    }

    #[test]
    fn a_frame_glides_back_to_its_area() {
        let real = [100, 100, 16, 16];
        let mut g = Gliding { area: 0, trail: Trail::default(), free: Some(real), at: real, moved: Instant::now() };
        assert_eq!(g.step(real), real);
        // Moved without any limit: exactly below the mouse.
        for by in [3, 90, -40] {
            let real = dragged(real, None, (by, 0), Area::SMALLEST);
            g.free = Some(real);
            assert_eq!(g.step(real), real);
        }
        g.free = None;
        // Thrown or not, it ends exactly on the area.
        let start = Instant::now();
        while (g.trail.moving() || g.at != real) && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(4));
            g.step(real);
        }
        assert_eq!(g.at, real);
    }

    #[test]
    fn a_new_area_finds_its_window() {
        let window = |n, id: &str, frame| Seen { window: n, ids: vec![id.into()], frame, scale: 1.5, ..Default::default() };
        // Something that is no app is in front.
        let other = Seen { frame: [0, 0, 1920, 1080], ..Default::default() };
        let list = [other, window(1, "a", [100, 100, 500, 400]), window(2, "b", [0, 0, 1000, 900])];
        // Nearly over the whole width: exactly over the whole width.
        let a = area_at(Cover::Blur, [108, 150, 485, 40], &list, &[display(0)], true).unwrap();
        assert_eq!((a.app(), a.in_window([100, 100, 500, 400], 1.5)), (Some("a"), Some([100, 150, 500, 40])));
        let b = area_at(Cover::Solid, [700, 150, 100, 40], &list, &[display(0)], true).unwrap();
        assert_eq!(b.app(), Some("b"));
        let free = area_at(Cover::Solid, [1200, 150, 100, 40], &list, &[display(0)], true).unwrap();
        assert_eq!(free.on_desktop(&[display(0)]), Some([1200, 150, 100, 40]));
        assert_eq!(area_at(Cover::Solid, [5000, 150, 100, 40], &list, &[display(0)], true), None);
    }

    #[test]
    fn the_smallest_area_can_be_painted() {
        for (w, h) in [(1, 1), (2, 1), (1, 9), (12, 12), (500, 3)] {
            for open in [true, false] {
                let mut bits = vec![0; (w * h) as usize];
                Field::paint(w, h, Look { cover: Cover::Blur, open, picked: open }, &mut bits);
            }
        }
    }
}
