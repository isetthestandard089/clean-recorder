//! The webcam on the screen while recording. Drag it to move it, also to another display of the recording,
//! drag a corner to resize it.
//!
//! Windows leaves this window out of every capture. The webcam in the video comes from `Composer`
//! in `capture.rs`, which uses the same place and outline.

use super::webcam::{CameraFrame, LiveWebcam};
use super::{behind_main, hwnd};
use crate::model::{Webcam, WebcamGrab, WebcamSpot, spot_at};
use crate::theme::Trail;
use std::cell::RefCell;
use std::sync::{Arc, Once};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// A corner as (left, top).
type Corner = (bool, bool);

struct Grab {
    mouse: POINT,
    /// Mouse movement since then.
    by: (i32, i32),
    from: WebcamGrab,
}

struct View {
    /// The displays of the recording.
    spots: Vec<WebcamSpot>,
    webcam: Arc<LiveWebcam>,
    frame: Option<CameraFrame>,
    grab: Option<Grab>,
    hover: bool,
}

impl View {
    fn aspect(&self) -> Option<f32> {
        self.frame.as_ref().map(|f| f.w as f32 / f.h as f32)
    }

    /// The display it is on. `None` if that one was unplugged: the webcam stays in the video there.
    fn spot(&self) -> Option<&WebcamSpot> {
        let home = self.webcam.get().home(self.spots.iter().map(|s| s.id.as_str()));
        self.spots.get(home).filter(|s| s.connected)
    }

    fn rect(&self) -> Option<[i32; 4]> {
        let webcam = self.webcam.get();
        Some(self.spot()?.place.rect(&webcam, self.aspect()?)).filter(|_| webcam.on)
    }

    /// Size of the corners in pixels.
    fn handle(&self) -> i32 {
        (10.0 * self.spot().map_or(1.0, |s| s.scale)).round() as i32
    }

    /// Which corner is at this point of the window?
    fn corner(&self, p: POINT) -> Option<Corner> {
        let [_, _, w, h] = self.rect()?;
        let outline = self.webcam.get().outline;
        let reach = (self.handle() * 2).min(w / 3).min(h / 3) as f32;
        let near = |corner: &Corner| {
            let (x, y) = outline.handle(w as f32, h as f32, *corner);
            (p.x as f32 + 0.5 - x).abs() < reach && (p.y as f32 + 0.5 - y).abs() < reach
        };
        [(true, true), (false, true), (true, false), (false, false)].into_iter().find(near)
    }

    /// The window as it should look: colors multiplied with the opacity, from top to bottom. What is not
    /// covered by the outline is empty, there the mouse reaches whatever is behind.
    fn paint(&self, w: i32, h: i32, bits: &mut [u32]) {
        let webcam = self.webcam.get();
        let (wf, hf) = (w as f32, h as f32);
        let active = self.hover || self.grab.is_some();
        const OPAQUE: u32 = 0xFF00_0000;
        const WHITE: u32 = 0xFFFF_FFFF;
        // Only the corners need a closer look, unless the edge is drawn as well.
        let r = webcam.outline.radius(wf, hf).ceil() as i32 + 1;
        for (y, line) in (0..h).zip(bits.chunks_exact_mut(w as usize)) {
            if webcam.mirror {
                line.reverse();
            }
            let straight = y >= r && y < h - r;
            for (x, px) in (0..w).zip(line) {
                let plain = straight || x >= r && x < w - r;
                let at_edge = active && (x < r + 2 || y < r + 2 || x >= w - r - 2 || y >= h - r - 2);
                if plain && !at_edge {
                    *px |= OPAQUE;
                    continue;
                }
                let cover = |edge| webcam.outline.coverage(wf, hf, x as f32 + 0.5, y as f32 + 0.5, edge);
                if at_edge && cover(1.5) < 0.5 {
                    *px = WHITE;
                }
                let a = (cover(0.0) * 255.0).round() as u32;
                let part = |shift: u32| ((*px >> shift & 0xFF) * a + 127) / 255 << shift;
                *px = a << 24 | part(16) | part(8) | part(0);
            }
        }
        if !active {
            return;
        }
        let s = self.handle();
        for corner in [(true, true), (false, true), (true, false), (false, false)] {
            let (x, y) = webcam.outline.handle(wf, hf, corner);
            let left = (x as i32 - s / 2).clamp(0, (w - s).max(0));
            let top = (y as i32 - s / 2).clamp(0, (h - s).max(0));
            for y in top..(top + s).min(h) {
                for x in left..(left + s).min(w) {
                    let edge = x == left || y == top || x == left + s - 1 || y == top + s - 1;
                    bits[(y * w + x) as usize] = if edge { OPAQUE } else { WHITE };
                }
            }
        }
    }

    /// Draws the window and moves it to its place, all at once.
    fn show(&self, h: HWND, [x, y, w, height]: [i32; 4]) {
        let Some(f) = &self.frame else { return };
        let info = |w: i32, h: i32| BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let [px, py, pw, ph] = self.webcam.get().part(f.w as u32, f.h as u32).map(|v| v as i32);
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(Some(dc), &info(w, height), DIB_RGB_COLORS, &mut bits, None, 0) {
                let old = SelectObject(dc, bmp.into());
                SetStretchBltMode(dc, HALFTONE);
                let _ = SetBrushOrgEx(dc, 0, 0, None);
                let camera = f.bgra.as_ptr() as *const _;
                StretchDIBits(dc, 0, 0, w, height, px, py, pw, ph, Some(camera), &info(f.w as i32, f.h as i32), DIB_RGB_COLORS, SRCCOPY);
                let _ = GdiFlush();
                self.paint(w, height, std::slice::from_raw_parts_mut(bits as *mut u32, (w * height) as usize));
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
                let (at, size, from) = (POINT { x, y }, SIZE { cx: w, cy: height }, POINT::default());
                let _ = UpdateLayeredWindow(h, None, Some(&at), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteDC(dc);
        }
    }
}

thread_local! {
    /// Never borrowed while calling a function that sends messages to the window.
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
}

fn with_view<T>(f: impl FnOnce(&mut View) -> Option<T>) -> Option<T> {
    VIEW.with(|v| f(v.try_borrow_mut().ok()?.as_mut()?))
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let client = || POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: (lp.0 >> 16 & 0xFFFF) as i16 as i32 };
    let screen = |mut p: POINT| {
        let _ = unsafe { ClientToScreen(h, &mut p) };
        p
    };
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(h, &mut p);
            let corner = with_view(|v| v.grab.as_ref().map_or_else(|| v.corner(p), |g| g.from.corner));
            let shape = match corner {
                None => IDC_SIZEALL,
                Some((left, top)) if left == top => IDC_SIZENWSE,
                Some(_) => IDC_SIZENESW,
            };
            SetCursor(LoadCursorW(None, shape).ok());
            LRESULT(1)
        },
        WM_LBUTTONDOWN => {
            let mouse = screen(client());
            let grabbed = with_view(|v| {
                let from = WebcamGrab { webcam: v.webcam.get(), rect: v.rect()?, corner: v.corner(client()) };
                v.grab = Some(Grab { mouse, by: (0, 0), from });
                Some(())
            });
            if grabbed.is_some() {
                unsafe { SetCapture(h) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mouse = screen(client());
            // `Overlay::update` moves the window right afterwards.
            with_view(|v| {
                let aspect = v.aspect()?;
                let g = v.grab.as_mut()?;
                let by = (mouse.x - g.mouse.x, mouse.y - g.mouse.y);
                g.by = by;
                v.webcam.change(|w| g.from.drag(w, &v.spots, spot_at(&v.spots, (mouse.x, mouse.y)), aspect, by));
                Some(())
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = unsafe { ReleaseCapture() };
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with_view(|v| v.grab.take());
            LRESULT(0)
        }
        WM_CLOSE => LRESULT(0),
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

pub struct Overlay {
    window: isize,
    /// Where the window is right now, and how it looks there; `None` while it is hidden.
    shown: Option<([i32; 4], Webcam)>,
    /// Where this window is drawn while it is dragged and until it has reached its place. The video always uses the
    /// place itself.
    trail: Trail,
    moved: Instant,
    /// "Animation effects" are off in Windows.
    still: bool,
}

/// From x, y, width, height to the edges and back.
fn edges([x, y, w, h]: [f64; 4]) -> [f32; 4] {
    [x, y, x + w, y + h].map(|v| v as f32)
}
fn rounded(e: [f32; 4]) -> [i32; 4] {
    let [l, t, r, b] = e.map(|v| v.round() as i32);
    [l, t, (r - l).max(1), (b - t).max(1)]
}

impl Overlay {
    /// `None` if Windows cannot keep the window out of the video. The webcam is still recorded then.
    pub fn open(spots: Vec<WebcamSpot>, webcam: Arc<LiveWebcam>) -> Option<Self> {
        static CLASS: Once = Once::new();
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            CLASS.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: instance,
                    lpszClassName: w!("CleanRecorderWebcam"),
                    ..Default::default()
                });
            });
            let ex = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let h = CreateWindowExW(ex, w!("CleanRecorderWebcam"), PCWSTR::null(), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None).ok()?;
            let overlay = Self { window: h.0 as isize, shown: None, trail: Trail::default(), moved: Instant::now(), still: !super::animations() };
            // Must never be skipped: otherwise the webcam would be in the video twice.
            SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE).ok()?;
            VIEW.with(|v| *v.borrow_mut() = Some(View { spots, webcam, frame: None, grab: None, hover: false }));
            Some(overlay)
        }
    }

    /// Shows the newest picture at the current place. Without a picture the window disappears.
    pub fn update(&mut self, frame: Option<CameraFrame>) {
        let h = hwnd(self.window);
        let hover = unsafe {
            let mut p = POINT::default();
            GetCursorPos(&mut p).is_ok() && WindowFromPoint(p) == h
        };
        let mut changed = false;
        let mut free = None;
        let target = with_view(|v| {
            changed = v.hover != hover || v.frame.as_ref().map(|f| f.number) != frame.as_ref().map(|f| f.number);
            v.hover = hover;
            v.frame = frame;
            free = v.grab.as_ref().map(|g| g.from.unbound((g.by.0 as f64, g.by.1 as f64)));
            Some((v.rect()?, v.webcam.get()))
        });
        let since = if self.moving() || free.is_some() { self.moved.elapsed().as_secs_f32().min(0.1) } else { 0.016 };
        self.moved = Instant::now();
        if target.is_none() || self.still {
            self.trail = Trail::default();
        }
        let target = target.map(|(place, webcam)| {
            let real = edges(place.map(f64::from));
            let drawn = match free {
                _ if self.still => return (place, webcam),
                Some(free) => self.trail.drag(since, edges(free), real, [false; 4]),
                None => self.trail.rest(since, real, false),
            };
            (rounded(drawn), webcam)
        });
        unsafe {
            let Some((place, _)) = &target else {
                if self.shown.take().is_some() {
                    let _ = ReleaseCapture();
                    let _ = ShowWindow(h, SW_HIDE);
                }
                return;
            };
            if !changed && target == self.shown {
                return;
            }
            with_view(|v| {
                v.show(h, *place);
                Some(())
            });
            if self.shown.is_none() {
                let _ = SetWindowPos(h, Some(behind_main()), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            self.shown = target;
        }
    }
}

impl Overlay {
    /// It needs `update` more often for a moment.
    pub fn moving(&self) -> bool {
        self.trail.moving()
    }

    /// After a display was moved, unplugged or has another size.
    pub fn set_spots(&self, spots: Vec<WebcamSpot>) {
        with_view(|v| {
            v.spots = spots;
            Some(())
        });
    }

    /// Back in front of our own taskbar.
    pub fn raise(&self) {
        unsafe {
            let _ = SetWindowPos(hwnd(self.window), Some(behind_main()), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(hwnd(self.window)) };
        VIEW.with(|v| v.borrow_mut().take());
    }
}

/// This test shows a small window for a moment: `cargo test -- --ignored`
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Fit, FrameLayout, MonitorInfo, Outline, WebcamPlace};

    #[test]
    #[ignore]
    fn can_be_moved_resized_and_hidden() {
        let m = MonitorInfo { x: 0, y: 0, w: 1280, h: 720, scale: 1.0, ..Default::default() };
        let out = (1280, 720);
        // The second one does not have to exist.
        let spot = |id: &str, x: i32| {
            let m = MonitorInfo { x, ..m.clone() };
            let place = WebcamPlace::new(&m, &FrameLayout::new(out, out, Fit::Whole, 0.5), out);
            WebcamSpot { id: id.into(), place, display: [x, 0, 1280, 720], scale: 1.0, connected: true }
        };
        let mut spots = vec![spot("a", 0), spot("b", 1280)];
        let webcam = Arc::new(LiveWebcam::new(Webcam { on: true, x: 0.5, y: 0.5, size: 0.25, ..Default::default() }));
        let mut o = Overlay::open(spots.clone(), webcam.clone()).unwrap();
        o.still = true;
        let h = hwnd(o.window);
        let frame = |number| Some(CameraFrame { w: 640, h: 360, bgra: Arc::new([200, 0, 200, 0].repeat(640 * 360)), number });
        let visible = || unsafe { IsWindowVisible(h) }.as_bool();
        let rect = || unsafe {
            let mut r = RECT::default();
            GetWindowRect(h, &mut r).unwrap();
            [r.left, r.top, r.right - r.left, r.bottom - r.top]
        };
        let send = |msg, x: i32, y: i32| unsafe { SendMessageW(h, msg, None, Some(LPARAM(((y as isize) << 16) | (x as isize & 0xFFFF)))) };

        o.update(None);
        assert!(!visible());
        o.update(frame(1));
        assert!(visible());
        assert_eq!(rect(), [480, 270, 320, 180]);
        let mut affinity = 0;
        unsafe { GetWindowDisplayAffinity(h, &mut affinity) }.unwrap();
        assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0);
        // Only the visible part takes the mouse, in every outline. The handles are part of it.
        let camera = [0xC800C8u32; 320 * 180];
        for (outline, corner_visible) in [(Outline::Circle, false), (Outline::Rounded, false), (Outline::Rectangle, true)] {
            webcam.change(|w| w.set_outline(outline, 16.0 / 9.0, out));
            o.update(frame(1));
            let [x, y, w, height] = rect();
            assert_eq!((x + w / 2, y + height / 2), (640, 360), "{outline:?}");
            let hit = |x, y| unsafe { WindowFromPoint(POINT { x, y }) } == h;
            assert!(hit(640, 360) && hit(x + w / 2, y + 2), "{outline:?}");
            assert_eq!(hit(x + 1, y + 1), corner_visible, "{outline:?}");
            let mut bits = camera[..(w * height) as usize].to_vec();
            with_view(|v| {
                v.hover = false;
                v.paint(w, height, &mut bits);
                Some(())
            });
            assert_eq!(bits[(height / 2 * w + w / 2) as usize], 0xFFC8_00C8);
            assert_eq!(bits[0], if corner_visible { 0xFFC8_00C8 } else { 0 }, "{outline:?}");
            assert_eq!(bits.iter().any(|p| (60..200).contains(&(p >> 24))), !corner_visible, "{outline:?}: soft edge");
        }
        // The mirror turns every line around.
        webcam.change(|w| w.mirror = true);
        let mut bits: Vec<u32> = (0..180).flat_map(|_| 0..320u32).collect();
        with_view(|v| {
            v.paint(320, 180, &mut bits);
            Some(())
        });
        assert_eq!((bits[0], bits[319]), (0xFF00_0000 | 319, 0xFF00_0000));
        webcam.change(|w| w.mirror = false);
        o.update(frame(1));
        assert_eq!(rect(), [480, 270, 320, 180]);

        send(WM_LBUTTONDOWN, 160, 90);
        send(WM_MOUSEMOVE, 60, 40);
        send(WM_LBUTTONUP, 60, 40);
        o.update(frame(2));
        assert_eq!(rect(), [380, 220, 320, 180]);
        // The button is released, so the mouse has no effect any more.
        send(WM_MOUSEMOVE, 0, 0);
        o.update(frame(3));
        assert_eq!(rect(), [380, 220, 320, 180]);

        // Bottom right corner: the top left corner stays.
        send(WM_LBUTTONDOWN, 318, 178);
        send(WM_MOUSEMOVE, 478, 268);
        send(WM_LBUTTONUP, 478, 268);
        o.update(frame(4));
        assert_eq!(rect(), [380, 220, 480, 270]);

        webcam.change(|w| w.on = false);
        o.update(frame(5));
        assert!(!visible());
        webcam.change(|w| w.on = true);
        o.update(frame(6));
        assert!(visible());
        assert_eq!(rect(), [380, 220, 480, 270]);

        // To the other display and, still held, back again.
        send(WM_LBUTTONDOWN, 240, 135);
        send(WM_MOUSEMOVE, 1240, 135);
        o.update(frame(7));
        assert_eq!((rect(), webcam.get().display.as_str()), ([1380, 220, 480, 270], "b"));
        send(WM_MOUSEMOVE, -760, 145);
        o.update(frame(8));
        assert_eq!((rect(), webcam.get().display.as_str()), ([380, 230, 480, 270], "a"));
        send(WM_LBUTTONUP, 240, 135);

        // Its display is unplugged, and comes back.
        spots[0].connected = false;
        o.set_spots(spots.clone());
        o.update(frame(9));
        assert!(!visible());
        spots[0].connected = true;
        o.set_spots(spots);
        o.update(frame(10));
        assert!(visible());

        // With animations: beyond the edge it follows less and less, and glides back. The place in the video is
        // the same at every moment as without them.
        o.still = false;
        o.update(frame(11));
        let [x, y, ..] = rect();
        send(WM_LBUTTONDOWN, 240, 135);
        send(WM_MOUSEMOVE, 240 - x - 200, 135);
        let place = webcam.get();
        assert_eq!((place.x, rect()[0]), (0.0, x));
        for n in 12..40 {
            std::thread::sleep(std::time::Duration::from_millis(8));
            o.update(frame(n));
        }
        assert!((-80..-40).contains(&rect()[0]) && rect()[1] == y, "{:?}", rect());
        assert_eq!(webcam.get(), place);
        send(WM_LBUTTONUP, 0, 0);
        let mut last = rect()[0];
        for n in 40..120 {
            std::thread::sleep(std::time::Duration::from_millis(8));
            o.update(frame(n));
            assert!((last..=0).contains(&rect()[0]), "{last} to {:?}", rect());
            last = rect()[0];
        }
        assert!(last == 0 && !o.moving());
        assert_eq!(webcam.get(), place);
        drop(o);
        assert!(!unsafe { IsWindow(Some(h)) }.as_bool());
    }
}
