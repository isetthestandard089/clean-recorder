//! The clean desktop: wallpaper with the selected icons and, if wanted, our own taskbar.

use super::{behind_main, hwnd};
use crate::model::*;
use image::{RgbaImage, imageops};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Once;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Double-click on a desktop icon.
    Launch(usize),
    /// Click in our own taskbar.
    Bar(usize),
}

struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    w: i32,
    h: i32,
    hits: Vec<(RECT, usize)>,
    bar: bool,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

thread_local! {
    static SURFACES: RefCell<HashMap<isize, Surface>> = RefCell::new(HashMap::new());
    static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

pub fn take_actions() -> Vec<Action> {
    ACTIONS.with(|a| std::mem::take(&mut *a.borrow_mut()))
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let is_bar = SURFACES.with(|s| s.try_borrow().ok().and_then(|s| s.get(&(h.0 as isize)).map(|x| x.bar))).unwrap_or(false);
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_WINDOWPOSCHANGING if !is_bar => {
            // The desktop always stays behind all other windows.
            let pos = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
            pos.hwndInsertAfter = HWND_BOTTOM;
            pos.flags &= !SWP_NOZORDER;
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let dc = BeginPaint(h, &mut ps);
                SURFACES.with(|s| {
                    if let Some(s) = s.borrow().get(&(h.0 as isize)) {
                        let _ = BitBlt(dc, 0, 0, s.w, s.h, Some(s.dc), 0, 0, SRCCOPY);
                    }
                });
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK | WM_LBUTTONUP if is_bar == (msg == WM_LBUTTONUP) => {
            let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, (lp.0 >> 16 & 0xFFFF) as i16 as i32);
            let hit = SURFACES.with(|s| {
                s.borrow().get(&(h.0 as isize)).and_then(|s| {
                    s.hits.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|(_, i)| *i)
                })
            });
            if let Some(i) = hit {
                ACTIONS.with(|a| a.borrow_mut().push(if is_bar { Action::Bar(i) } else { Action::Launch(i) }));
            }
            LRESULT(0)
        }
        WM_CLOSE => LRESULT(0),
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// In-memory canvas; `px` holds the pixels as BGRA, top to bottom.
struct Canvas {
    surface: Surface,
    px: *mut u8,
}

impl Canvas {
    fn new(w: i32, h: i32, bar: bool) -> Result<Self, String> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bi = BITMAPINFO {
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
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| format!("Cannot draw the desktop: {}", e.message()))?;
            let old = SelectObject(dc, bmp.into());
            Ok(Self { surface: Surface { dc, bmp, old, w, h, hits: Vec::new(), bar }, px: bits as *mut u8 })
        }
    }

    fn pixels(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.px, (self.surface.w * self.surface.h * 4) as usize) }
    }

    fn fill_image(&mut self, img: &RgbaImage) {
        for (d, s) in self.pixels().chunks_exact_mut(4).zip(img.as_raw().chunks_exact(4)) {
            d.copy_from_slice(&[s[2], s[1], s[0], 255]);
        }
    }

    fn fill(&mut self, rgb: [u8; 3]) {
        for d in self.pixels().chunks_exact_mut(4) {
            d.copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
        }
    }

    fn icon(&mut self, icon: &IconImage, x: i32, y: i32, size: i32) {
        let Some(mut img) = RgbaImage::from_raw(icon.w as u32, icon.h as u32, icon.rgba.clone()) else { return };
        // Scale premultiplied, otherwise dark edges appear.
        for p in img.pixels_mut() {
            for c in 0..3 {
                p.0[c] = (p.0[c] as u32 * p.0[3] as u32 / 255) as u8;
            }
        }
        let img = imageops::resize(&img, size as u32, size as u32, imageops::FilterType::CatmullRom);
        let (w, h) = (self.surface.w, self.surface.h);
        let px = self.pixels();
        for (ix, iy, p) in img.enumerate_pixels() {
            let (tx, ty) = (x + ix as i32, y + iy as i32);
            if tx < 0 || ty < 0 || tx >= w || ty >= h {
                continue;
            }
            let d = &mut px[((ty * w + tx) * 4) as usize..][..4];
            let inv = 255 - p.0[3] as u32;
            for (c, s) in [(0, 2), (1, 1), (2, 0)] {
                d[c] = (p.0[s] as u32 + d[c] as u32 * inv / 255).min(255) as u8;
            }
        }
    }

    fn label(&mut self, text: &str, mut r: RECT, dark: bool, shadow: bool, offset: i32) {
        unsafe {
            let _ = GdiFlush();
            let mut t: Vec<u16> = text.encode_utf16().collect();
            t.extend([0; 4]); // DrawText may append up to four characters.
            let len = t.len() - 4;
            let fmt = DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS | DT_NOPREFIX;
            let (front, back) = if dark { (0x2B2016, 0xFFFFFF) } else { (0xFFFFFF, 0x202020) };
            let dc = self.surface.dc;
            SetBkMode(dc, TRANSPARENT);
            if shadow {
                let mut s = RECT { left: r.left + offset, top: r.top + offset, right: r.right + offset, bottom: r.bottom + offset };
                SetTextColor(dc, COLORREF(back));
                DrawTextW(dc, &mut t[..len], &mut s, fmt);
            }
            SetTextColor(dc, COLORREF(front));
            DrawTextW(dc, &mut t[..len], &mut r, fmt);
            let _ = GdiFlush();
        }
    }
}

/// The windows on one display.
struct Screen {
    /// The display they were made for.
    monitor: MonitorInfo,
    desktop: isize,
    bar: Option<isize>,
}

pub struct Stage {
    /// In the order of `SessionConfig::displays`; `None` if the display is not connected.
    screens: Vec<Option<Screen>>,
}

impl Stage {
    /// `bar_heights`: for our own taskbar on each display.
    pub fn create(cfg: &SessionConfig, bar_heights: &[i32]) -> Result<Self, String> {
        static CLASS: Once = Once::new();
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map_err(|e| e.message())?.into();
        CLASS.call_once(|| unsafe {
            RegisterClassW(&WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: w!("CleanRecorderStage"),
                ..Default::default()
            });
        });
        let mut stage = Self { screens: cfg.displays.iter().map(|_| None).collect() };
        stage.update(cfg, bar_heights)?;
        Ok(stage)
    }

    /// Takes over changed wallpaper, icons, taskbar and displays. The desktop windows stay if their display
    /// is the same, so nothing flickers.
    pub fn update(&mut self, cfg: &SessionConfig, bar_heights: &[i32]) -> Result<(), String> {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map_err(|e| e.message())?.into();
        // Without the display that had the icons, they move to the next one.
        let icons = cfg.connected().next().map(|(i, _)| i);
        for (i, ((screen, d), &height)) in self.screens.iter_mut().zip(&cfg.displays).zip(bar_heights).enumerate() {
            let m = &d.monitor;
            // Windows moves windows of a display that is gone to another one, there they must not stay.
            if screen.as_ref().is_some_and(|s| d.gone || s.monitor != *m) {
                *screen = None;
            }
            if d.gone {
                continue;
            }
            let surface = desktop_surface(cfg, d, icons == Some(i), if cfg.taskbar { height } else { 0 })?;
            let screen = match screen {
                Some(s) => {
                    replace(s.desktop, surface);
                    s
                }
                None => {
                    let desktop = open(instance, surface, m.x, m.y, WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, HWND_BOTTOM)?;
                    screen.insert(Screen { monitor: m.clone(), desktop, bar: None })
                }
            };
            match screen.bar {
                Some(h) if cfg.taskbar => replace(h, bar_surface(cfg, m, height)?),
                Some(h) => {
                    close(h);
                    screen.bar = None;
                }
                None if cfg.taskbar => {
                    let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
                    screen.bar = Some(open(instance, bar_surface(cfg, m, height)?, m.x, m.y + m.h - height, ex, behind_main())?);
                }
                None => {}
            }
        }
        Ok(())
    }
}

fn replace(h: isize, s: Surface) {
    SURFACES.with(|m| m.borrow_mut().insert(h, s));
    unsafe {
        let _ = InvalidateRect(Some(hwnd(h)), None, false);
    }
}

fn close(h: isize) {
    unsafe {
        let _ = DestroyWindow(hwnd(h));
    }
    SURFACES.with(|s| s.borrow_mut().remove(&h));
}

impl Drop for Screen {
    fn drop(&mut self) {
        [Some(self.desktop), self.bar].into_iter().flatten().for_each(close);
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.screens.clear();
        take_actions();
    }
}

fn open(instance: HINSTANCE, s: Surface, x: i32, y: i32, ex: WINDOW_EX_STYLE, z: HWND) -> Result<isize, String> {
    unsafe {
        let (sw, sh) = (s.w, s.h);
        let h = CreateWindowExW(ex, w!("CleanRecorderStage"), PCWSTR::null(), WS_POPUP, x, y, sw, sh, None, None, Some(instance), None)
            .map_err(|e| format!("Cannot open the clean desktop: {}", e.message()))?;
        SURFACES.with(|m| m.borrow_mut().insert(h.0 as isize, s));
        let _ = SetWindowPos(h, Some(z), x, y, sw, sh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = UpdateWindow(h);
        Ok(h.0 as isize)
    }
}

fn desktop_surface(cfg: &SessionConfig, display: &StageDisplay, icons: bool, reserved: i32) -> Result<Surface, String> {
    let m = &display.monitor;
    let mut c = Canvas::new(m.w, m.h, false)?;
    c.fill_image(&display.wallpaper);
    let shown: Vec<usize> = (0..cfg.apps.len()).filter(|&i| icons && cfg.apps[i].selected()).collect();
    let s = m.scale;
    let face = HSTRING::from("Segoe UI");
    unsafe {
        let font = CreateFontW(
            -(12.0 * s).round() as i32,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            &face,
        );
        let old = SelectObject(c.surface.dc, font.into());
        for (cell, &i) in icon_cells(shown.len(), m.w as f32, m.h as f32, s, reserved as f32).iter().zip(&shown) {
            let a = &cfg.apps[i];
            let size = cell.icon.round() as i32;
            let (x, y) = ((cell.x + (cell.w - cell.icon) / 2.0).round() as i32, (cell.y + 6.0 * s).round() as i32);
            if let Some(icon) = &a.icon {
                c.icon(icon, x, y, size);
            }
            let top = y + size + (5.0 * s) as i32;
            let r = RECT {
                left: (cell.x + 2.0 * s) as i32,
                top,
                right: (cell.x + cell.w - 2.0 * s) as i32,
                bottom: (top + (34.0 * s) as i32).min((cell.y + cell.h) as i32),
            };
            c.label(&a.name, r, cfg.label_dark, cfg.label_shadow, (1.0 * s).round().max(1.0) as i32);
            c.surface.hits.push((
                RECT { left: cell.x as i32, top: cell.y as i32, right: (cell.x + cell.w) as i32, bottom: (cell.y + cell.h) as i32 },
                i,
            ));
        }
        SelectObject(c.surface.dc, old);
        let _ = DeleteObject(font.into());
    }
    Ok(c.surface)
}

fn bar_surface(cfg: &SessionConfig, m: &MonitorInfo, height: i32) -> Result<Surface, String> {
    let mut c = Canvas::new(m.w, height, true)?;
    // As in `theme::video`; the line at the top is blue, green, red.
    let (ground, edge) = if cfg.dark_taskbar { ([0x1F, 0x22, 0x28], [0x44, 0x3D, 0x39]) } else { ([0xF3, 0xF5, 0xF7], [0xD6, 0xD1, 0xCC]) };
    c.fill(ground);
    let line = (m.w * 4) as usize;
    for d in c.pixels()[..line].chunks_exact_mut(4) {
        d[..3].copy_from_slice(&edge);
    }
    let items = crate::ui::bar_items(&cfg.apps, m.w as f32, m.scale);
    let step = (44.0 * m.scale).round() as i32;
    let size = ((26.0 * m.scale).round() as i32).min(height - 6);
    let mut x = (m.w - step * items.len() as i32) / 2;
    for i in items {
        if let Some(icon) = &cfg.apps[i].icon {
            c.icon(icon, x + (step - size) / 2, (height - size) / 2, size);
        }
        c.surface.hits.push((RECT { left: x, top: 0, right: x + step, bottom: height }, i));
        x += step;
    }
    Ok(c.surface)
}

/// This test shows a small picture behind all windows for a moment: `cargo test -- --ignored`
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn pixel(h: isize, x: i32, y: i32) -> u32 {
        // What the window paints, even if other windows cover it.
        SURFACES.with(|s| unsafe { GetPixel(s.borrow()[&h].dc, x, y).0 })
    }

    fn image((w, h): (u32, u32), c: [u8; 3]) -> Arc<RgbaImage> {
        Arc::new(RgbaImage::from_pixel(w, h, image::Rgba([c[0], c[1], c[2], 255])))
    }

    /// One app with a red icon, and displays at these places.
    fn config(displays: &[(i32, i32, i32, i32)]) -> SessionConfig {
        let icon = IconImage { w: 8, h: 8, rgba: [255, 0, 0, 255].repeat(64) };
        let displays = displays.iter().enumerate().map(|(i, &(x, y, w, h))| StageDisplay {
            monitor: MonitorInfo { id: format!("d{i}"), x, y, w, h, scale: 1.0, ..Default::default() },
            wallpaper: image((w as u32, h as u32), [0, 0, 200]),
            gone: false,
        });
        SessionConfig {
            displays: displays.collect(),
            label_dark: false,
            label_shadow: false,
            apps: vec![AppEntry { id: "a".into(), name: "A".into(), icon: Some(icon), ..Default::default() }],
            taskbar: false,
            dark_taskbar: false,
            cursor: false,
            hide_notifications: false,
            sound: SoundConfig { microphone: None, system_audio: false, sound_from: SoundFrom::default(), volumes: Volumes::default() },
            separate_tracks: false,
            every_app: false,
            webcam: Webcam::default(),
            videos: Vec::new(),
            fps: 60,
            graphics: None,
            shortcuts: Vec::new(),
            places: Default::default(),
            areas: Vec::new(),
            output: Vec::new(),
        }
    }

    fn icon_is_there(desktop: isize) -> bool {
        let cell = icon_cells(1, 400.0, 300.0, 1.0, 0.0)[0];
        pixel(desktop, (cell.x + cell.w / 2.0) as i32, (cell.y + 6.0 + cell.icon / 2.0) as i32) & 0xFF > 200
    }

    fn windows(s: &Stage, i: usize) -> (isize, Option<isize>) {
        s.screens[i].as_ref().map(|s| (s.desktop, s.bar)).unwrap()
    }

    fn exists(h: isize) -> bool {
        unsafe { IsWindow(Some(hwnd(h))) }.as_bool()
    }

    #[test]
    #[ignore]
    fn desktop_changes_while_recording() {
        let mut cfg = config(&[(0, 0, 400, 300)]);
        let mut s = Stage::create(&cfg, &[48]).unwrap();
        let (desktop, bar) = windows(&s, 0);
        assert!(bar.is_none() && !icon_is_there(desktop));
        assert_eq!(pixel(desktop, 390, 290), 0xC80000);

        // App added, other wallpaper, taskbar switched on.
        cfg.apps[0].choice = Choice { window: WindowMode::Open, ..Default::default() };
        cfg.displays[0].wallpaper = image((400, 300), [0, 200, 0]);
        cfg.taskbar = true;
        s.update(&cfg, &[48]).unwrap();
        let (same, bar) = windows(&s, 0);
        assert_eq!((same, pixel(desktop, 390, 290)), (desktop, 0x00C800));
        assert!(icon_is_there(desktop));
        let bar = bar.unwrap();
        assert!(pixel(bar, 200, 24) != pixel(bar, 10, 24));

        // Dark and light again, without a new window.
        for (dark, shade) in [(true, 0x28221F), (false, 0xF7F5F3)] {
            cfg.dark_taskbar = dark;
            s.update(&cfg, &[48]).unwrap();
            assert_eq!(windows(&s, 0).1, Some(bar));
            assert_eq!(pixel(bar, 5, 20), shade, "dark {dark}");
        }
        // App removed: its place in the taskbar is empty. Then without taskbar.
        cfg.apps[0].choice = Choice::default();
        s.update(&cfg, &[48]).unwrap();
        assert!(windows(&s, 0).1 == Some(bar) && pixel(bar, 200, 24) == pixel(bar, 10, 24) && !icon_is_there(desktop));
        cfg.taskbar = false;
        s.update(&cfg, &[48]).unwrap();
        assert!(windows(&s, 0).1.is_none() && !exists(bar));
    }

    /// Windows does not mind that there is no display at these places.
    #[test]
    #[ignore]
    fn every_display_gets_its_own_desktop() {
        let mut cfg = config(&[(0, 0, 400, 300), (-500, -200, 300, 400), (400, 0, 640, 300)]);
        cfg.apps[0].choice = Choice { window: WindowMode::Launchable, ..Default::default() };
        cfg.taskbar = true;
        let heights = [48, 40, 60];
        let mut s = Stage::create(&cfg, &heights).unwrap();
        let place = |h: isize| {
            let mut r = RECT::default();
            unsafe { GetWindowRect(hwnd(h), &mut r).unwrap() };
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        };
        for (i, d) in cfg.displays.iter().enumerate() {
            let (m, (desktop, bar)) = (&d.monitor, windows(&s, i));
            assert_eq!(place(desktop), (m.x, m.y, m.w, m.h));
            assert_eq!(place(bar.unwrap()), (m.x, m.y + m.h - heights[i], m.w, heights[i]));
            // Icons only on the first one, but the taskbar has the app everywhere.
            assert_eq!(icon_is_there(desktop), i == 0);
            assert!(pixel(bar.unwrap(), m.w / 2, heights[i] / 2) != pixel(bar.unwrap(), 10, heights[i] / 2));
        }

        // The first one is unplugged and Windows moves the second one. The third one does not notice.
        let (old, moved, stays) = (windows(&s, 0), windows(&s, 1), windows(&s, 2));
        let mut now: Vec<MonitorInfo> = cfg.displays[1..].iter().map(|d| d.monitor.clone()).collect();
        (now[0].x, now[0].y) = (0, 0);
        assert!(cfg.follow(&now) && !cfg.follow(&now));
        s.update(&cfg, &heights).unwrap();
        assert!(s.screens[0].is_none() && !exists(old.0) && !exists(old.1.unwrap()) && !exists(moved.0));
        assert_eq!(place(windows(&s, 1).0), (0, 0, 300, 400));
        assert_eq!(windows(&s, 2), stays);
        assert!(icon_is_there(windows(&s, 1).0) && !icon_is_there(stays.0));

        // Back again, with another resolution.
        now.push(MonitorInfo { w: 500, ..cfg.displays[0].monitor.clone() });
        assert!(cfg.follow(&now));
        s.update(&cfg, &heights).unwrap();
        let back = windows(&s, 0).0;
        assert!(place(back) == (0, 0, 500, 300) && icon_is_there(back) && pixel(back, 490, 200) == 0xC80000);
        assert!(!icon_is_there(windows(&s, 1).0));
        let all: Vec<isize> = (0..3).flat_map(|i| [Some(windows(&s, i).0), windows(&s, i).1]).flatten().collect();
        drop(s);
        assert!(!all.into_iter().any(exists));
    }
}
