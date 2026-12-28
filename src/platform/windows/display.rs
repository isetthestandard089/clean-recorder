//! The connected displays, each with an id that stays the same.

use crate::model::MonitorInfo;
use std::collections::HashMap;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;

fn text(raw: &[u16]) -> String {
    String::from_utf16_lossy(raw.split(|c| *c == 0).next().unwrap_or_default())
}

/// The device path of every display by its name for drawing (such as `\\.\DISPLAY1`). Windows gives out
/// these names anew all the time; the path names the model and the connector and stays the same.
fn device_paths() -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let (mut paths, mut modes) = (Vec::new(), Vec::new());
    // Between the two calls a display may be plugged in, then the lists are too short.
    for _ in 0..3 {
        let (mut n, mut k) = (0, 0);
        unsafe {
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut k) != ERROR_SUCCESS {
                return out;
            }
            paths.resize(n as usize, DISPLAYCONFIG_PATH_INFO::default());
            modes.resize(k as usize, DISPLAYCONFIG_MODE_INFO::default());
            match QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut n, paths.as_mut_ptr(), &mut k, modes.as_mut_ptr(), None) {
                ERROR_SUCCESS => {
                    paths.truncate(n as usize);
                    break;
                }
                _ => paths.clear(),
            }
        }
    }
    for p in &paths {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        source.header.size = size_of_val(&source) as u32;
        (source.header.adapterId, source.header.id) = (p.sourceInfo.adapterId, p.sourceInfo.id);
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        target.header.size = size_of_val(&target) as u32;
        (target.header.adapterId, target.header.id) = (p.targetInfo.adapterId, p.targetInfo.id);
        let found = unsafe {
            DisplayConfigGetDeviceInfo(&mut source.header) == 0 && DisplayConfigGetDeviceInfo(&mut target.header) == 0
        };
        let (name, path) = (text(&source.viewGdiDeviceName), text(&target.monitorDevicePath));
        if !found || path.is_empty() {
            continue;
        }
        // Displays that show the same picture share a name. Always take the same one of them.
        out.entry(name).and_modify(|old| *old = path.clone().min(old.clone())).or_insert(path);
    }
    out
}

unsafe extern "system" fn on_monitor(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    unsafe { &mut *(out.0 as *mut Vec<HMONITOR>) }.push(m);
    BOOL(1)
}

pub fn monitors() -> Vec<MonitorInfo> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(on_monitor), LPARAM(&mut handles as *mut _ as isize));
    }
    let ids = device_paths();
    let mut list: Vec<(bool, MonitorInfo)> = handles
        .into_iter()
        .filter_map(|m| {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = size_of_val(&mi) as u32;
            if !unsafe { GetMonitorInfoW(m, &mut mi.monitorInfo) }.as_bool() {
                return None;
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
            let (r, name) = (mi.monitorInfo.rcMonitor, text(&mi.szDevice));
            let info = MonitorInfo {
                handle: m.0 as isize,
                id: ids.get(&name).cloned().unwrap_or(name),
                name: String::new(),
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
                scale: dx as f32 / 96.0,
            };
            Some((mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0, info))
        })
        .collect();
    // Primary display first, then left to right.
    list.sort_by_key(|(primary, m)| (!*primary, m.x, m.y));
    list.into_iter()
        .enumerate()
        .map(|(i, (_, m))| MonitorInfo { name: format!("Display {}", i + 1), ..m })
        .collect()
}

/// From here on this thread uses real pixels, whatever the scale of a display. The threads of the user
/// interface and of a recording do so anyway.
pub fn use_real_pixels() {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Works without a display as well, then there is nothing to check.
    #[test]
    fn every_display_has_its_own_id() {
        let list = monitors();
        for (i, m) in list.iter().enumerate() {
            assert!(!m.id.is_empty() && list[..i].iter().all(|other| other.id != m.id), "{list:?}");
        }
        assert_eq!(list, monitors());
    }
}
