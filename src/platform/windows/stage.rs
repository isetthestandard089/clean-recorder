//! The clean desktop: wallpaper with the selected icons and, if wanted, our own taskbar.

use super::hwnd;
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

pub struct Stage {
    pub desktop: isize,
    pub bar: Option<isize>,
}

impl Stage {
    pub fn create(cfg: &SessionConfig, bar_height: i32) -> Result<Self, String> {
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
        let m = &cfg.monitor;
        let reserved = if cfg.taskbar { bar_height } else { 0 };
        let desktop = open(instance, desktop_surface(cfg, reserved)?, m.x, m.y, WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, HWND_BOTTOM)?;
        let mut stage = Self { desktop, bar: None };
        if cfg.taskbar {
            let y = m.y + m.h - bar_height;
            let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            stage.bar = Some(open(instance, bar_surface(cfg, bar_height)?, m.x, y, ex, HWND_TOPMOST)?);
        }
        Ok(stage)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        for h in [Some(self.desktop), self.bar].into_iter().flatten() {
            unsafe {
                let _ = DestroyWindow(hwnd(h));
            }
            SURFACES.with(|s| s.borrow_mut().remove(&h));
        }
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

fn desktop_surface(cfg: &SessionConfig, reserved: i32) -> Result<Surface, String> {
    let m = &cfg.monitor;
    let mut c = Canvas::new(m.w, m.h, false)?;
    c.fill_image(&cfg.wallpaper);
    let shown: Vec<usize> = (0..cfg.apps.len()).filter(|&i| cfg.apps[i].choice.icon).collect();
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

fn bar_surface(cfg: &SessionConfig, height: i32) -> Result<Surface, String> {
    let m = &cfg.monitor;
    let mut c = Canvas::new(m.w, height, true)?;
    c.fill([0xF3, 0xF5, 0xF7]);
    let line = (m.w * 4) as usize;
    for d in c.pixels()[..line].chunks_exact_mut(4) {
        d[..3].copy_from_slice(&[0xD6, 0xD1, 0xCC]);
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
