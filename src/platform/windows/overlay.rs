//! The webcam on the screen while recording. Drag it to move it, drag a corner to resize it.
//!
//! Windows leaves this window out of every capture. The webcam in the video comes from `Composer`
//! in `capture.rs`, which uses the same place.

use super::webcam::{CameraFrame, LiveWebcam};
use super::{behind_main, hwnd};
use crate::model::WebcamPlace;
use std::cell::RefCell;
use std::sync::{Arc, Once};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// A corner as (left, top).
type Corner = (bool, bool);

#[derive(Clone, Copy)]
struct Grab {
    mouse: POINT,
    rect: [i32; 4],
    corner: Option<Corner>,
}

struct View {
    place: WebcamPlace,
    webcam: Arc<LiveWebcam>,
    frame: Option<CameraFrame>,
    grab: Option<Grab>,
    hover: bool,
    /// Size of the corners in pixels.
    handle: i32,
}

impl View {
    fn aspect(&self) -> Option<f32> {
        self.frame.as_ref().map(|f| f.w as f32 / f.h as f32)
    }

    fn rect(&self) -> Option<[i32; 4]> {
        let webcam = self.webcam.get();
        Some(self.place.rect(&webcam, self.aspect()?)).filter(|_| webcam.on)
    }

    /// Which corner is at this point of the window?
    fn corner(&self, p: POINT) -> Option<Corner> {
        let [_, _, w, h] = self.rect()?;
        let reach = (self.handle * 2).min(w / 3).min(h / 3);
        let (left, top) = (p.x < reach, p.y < reach);
        ((left || p.x >= w - reach) && (top || p.y >= h - reach)).then_some((left, top))
    }

    fn paint(&self, dc: HDC, w: i32, h: i32) {
        let Some(f) = &self.frame else { return };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: f.w as i32,
                biHeight: -(f.h as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            SetStretchBltMode(dc, HALFTONE);
            let _ = SetBrushOrgEx(dc, 0, 0, None);
            let px = f.bgra.as_ptr() as *const _;
            StretchDIBits(dc, 0, 0, w, h, 0, 0, f.w as i32, f.h as i32, Some(px), &info, DIB_RGB_COLORS, SRCCOPY);
            if !self.hover && self.grab.is_none() {
                return;
            }
            let (white, dark) = (HBRUSH(GetStockObject(WHITE_BRUSH).0), HBRUSH(GetStockObject(BLACK_BRUSH).0));
            let s = self.handle;
            FrameRect(dc, &RECT { left: 0, top: 0, right: w, bottom: h }, white);
            for (x, y) in [(0, 0), (w - s, 0), (0, h - s), (w - s, h - s)] {
                let r = RECT { left: x, top: y, right: x + s, bottom: y + s };
                FillRect(dc, &r, white);
                FrameRect(dc, &r, dark);
            }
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
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let (mut ps, mut r) = (PAINTSTRUCT::default(), RECT::default());
                let dc = BeginPaint(h, &mut ps);
                let _ = GetClientRect(h, &mut r);
                // Draw in memory first, otherwise the corners flicker.
                let memory = CreateCompatibleDC(Some(dc));
                let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
                let old = SelectObject(memory, bmp.into());
                with_view(|v| {
                    v.paint(memory, r.right, r.bottom);
                    Some(())
                });
                let _ = BitBlt(dc, 0, 0, r.right, r.bottom, Some(memory), 0, 0, SRCCOPY);
                SelectObject(memory, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(memory);
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(h, &mut p);
            let corner = with_view(|v| v.grab.map_or_else(|| v.corner(p), |g| g.corner));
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
                v.grab = Some(Grab { mouse, rect: v.rect()?, corner: v.corner(client()) });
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
                let (g, aspect) = (v.grab?, v.aspect()?);
                let by = (mouse.x - g.mouse.x, mouse.y - g.mouse.y);
                v.webcam.change(|w| v.place.drag(w, aspect, g.rect, g.corner, by));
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
    /// Where the window is right now; `None` while it is hidden.
    shown: Option<[i32; 4]>,
}

impl Overlay {
    /// `None` if Windows cannot keep the window out of the video. The webcam is still recorded then.
    pub fn open(place: WebcamPlace, webcam: Arc<LiveWebcam>, scale: f32) -> Option<Self> {
        static CLASS: Once = Once::new();
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            CLASS.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(proc),
                    hInstance: instance,
                    lpszClassName: w!("CleanRecorderWebcam"),
                    ..Default::default()
                });
            });
            let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let h = CreateWindowExW(ex, w!("CleanRecorderWebcam"), PCWSTR::null(), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None).ok()?;
            let overlay = Self { window: h.0 as isize, shown: None };
            // Must never be skipped: otherwise the webcam would be in the video twice.
            SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE).ok()?;
            let handle = (10.0 * scale).round() as i32;
            VIEW.with(|v| *v.borrow_mut() = Some(View { place, webcam, frame: None, grab: None, hover: false, handle }));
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
        let target = with_view(|v| {
            changed = v.hover != hover || v.frame.as_ref().map(|f| f.number) != frame.as_ref().map(|f| f.number);
            v.hover = hover;
            v.frame = frame;
            v.rect()
        });
        unsafe {
            if target != self.shown {
                let first = self.shown.is_none();
                self.shown = target;
                let Some([x, y, w, height]) = target else {
                    let _ = ReleaseCapture();
                    let _ = ShowWindow(h, SW_HIDE);
                    return;
                };
                let order = if first { SWP_SHOWWINDOW } else { SWP_NOZORDER };
                let _ = SetWindowPos(h, Some(behind_main()), x, y, w, height, SWP_NOACTIVATE | order);
            }
            if changed && self.shown.is_some() {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
    }
}

impl Overlay {
    /// After the display was moved or has another size.
    pub fn set_place(&self, place: WebcamPlace) {
        with_view(|v| {
            v.place = place;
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
    use crate::model::{Fit, FrameLayout, MonitorInfo, Webcam};

    #[test]
    #[ignore]
    fn can_be_moved_resized_and_hidden() {
        let m = MonitorInfo { x: 0, y: 0, w: 1280, h: 720, scale: 1.0, ..Default::default() };
        let out = (1280, 720);
        let place = WebcamPlace::new(&m, &FrameLayout::new(out, out, Fit::Whole, 0.5), out);
        let webcam = Arc::new(LiveWebcam::new(Webcam { on: true, x: 0.5, y: 0.5, size: 0.25, ..Default::default() }));
        let mut o = Overlay::open(place, webcam.clone(), 1.0).unwrap();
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
        // Painted in the color of the webcam.
        unsafe {
            let _ = UpdateWindow(h);
            let dc = GetDC(Some(h));
            assert_eq!(GetPixel(dc, 160, 90).0, 0xC800C8);
            ReleaseDC(Some(h), dc);
        }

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
        drop(o);
        assert!(!unsafe { IsWindow(Some(h)) }.as_bool());
    }
}
