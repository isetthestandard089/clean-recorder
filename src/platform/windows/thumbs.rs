//! Live thumbnails of open windows in the preview, straight from the Desktop Window Manager.

use super::{hwnd, main_window};
use crate::model::LiveWindow;
use eframe::egui::Rect;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;

#[derive(Default)]
pub struct Thumbnails {
    items: Vec<(isize, Option<isize>)>,
}

impl Thumbnails {
    /// `displays`: for each display its whole area and the part of it that is in the video.
    pub fn update(&mut self, windows: &[LiveWindow], displays: &[(Rect, Rect)], ppp: f32) -> bool {
        // Thumbnails registered later are on top, so the order matters too.
        if !self.items.iter().map(|i| i.0).eq(windows.iter().map(|w| w.hwnd)) {
            self.clear();
            for w in windows {
                // `None` for a window that was just closed, so the list stays in step.
                let t = unsafe { DwmRegisterThumbnail(main_window(), hwnd(w.hwnd)) }.ok();
                self.items.push((w.hwnd, t));
            }
        }
        // A window on two displays is in the list twice.
        for (w, (_, id)) in windows.iter().zip(&self.items) {
            let (Some(id), Some(&(area, visible))) = (id, displays.get(w.display)) else { continue };
            let size = unsafe { DwmQueryThumbnailSourceSize(*id) }.unwrap_or_default();
            // Crop at the edge of the preview.
            let clip = |p: f32, l: f32, from: f32, to: f32| ((from - p) / l).clamp(0.0, 1.0)..((to - p) / l).clamp(0.0, 1.0);
            let part = |v: f32, start: f32, length: f32| ((v - start) / length).clamp(0.0, 1.0);
            let [x, y, ww, wh] = w.rect;
            let xs = clip(x, ww, part(visible.left(), area.left(), area.width()), part(visible.right(), area.left(), area.width()));
            let ys = clip(y, wh, part(visible.top(), area.top(), area.height()), part(visible.bottom(), area.top(), area.height()));
            let (x0, x1, y0, y1) = (xs.start, xs.end, ys.start, ys.end);
            let px = |f: f32| ((area.left() + area.width() * (x + ww * f)) * ppp).round() as i32;
            let py = |f: f32| ((area.top() + area.height() * (y + wh * f)) * ppp).round() as i32;
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: RECT { left: px(x0), top: py(y0), right: px(x1), bottom: py(y1) },
                rcSource: RECT {
                    left: (size.cx as f32 * x0) as i32,
                    top: (size.cy as f32 * y0) as i32,
                    right: (size.cx as f32 * x1) as i32,
                    bottom: (size.cy as f32 * y1) as i32,
                },
                opacity: 255,
                fVisible: (x1 > x0 && y1 > y0).into(),
                ..Default::default()
            };
            let _ = unsafe { DwmUpdateThumbnailProperties(*id, &props) };
        }
        true
    }

    pub fn clear(&mut self) {
        for id in self.items.drain(..).filter_map(|i| i.1) {
            let _ = unsafe { DwmUnregisterThumbnail(id) };
        }
    }
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        self.clear();
    }
}
