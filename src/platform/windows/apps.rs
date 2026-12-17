//! Reads all installed apps (Start menu and Store) and the items on the desktop.

use crate::model::{AppEntry, IconImage};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemServices::SFGAO_FOLDER;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub enum AppEvent {
    List(Vec<AppEntry>),
    Icon(usize, IconImage),
    Finished,
}

pub fn load_apps(extra: Vec<PathBuf>, ctx: eframe::egui::Context) -> Receiver<AppEvent> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        run(&extra, &tx, &ctx);
        let _ = tx.send(AppEvent::Finished);
        ctx.request_repaint();
        unsafe { CoUninitialize() };
    });
    rx
}

fn run(extra: &[PathBuf], tx: &Sender<AppEvent>, ctx: &eframe::egui::Context) {
    let mut entries: Vec<(AppEntry, IShellItem)> = Vec::new();
    if let Ok(list) = folder_items(&FOLDERID_AppsFolder) {
        for item in list {
            if let Some(e) = describe(&item, false)
                && is_application(&e)
            {
                entries.push((e, item));
            }
        }
    }
    let mut by_key: HashMap<(String, String), usize> = HashMap::new();
    for (i, (e, _)) in entries.iter().enumerate() {
        if let Some(t) = &e.target {
            by_key.insert((e.name.to_lowercase(), t.to_lowercase()), i);
        }
    }
    if let Ok(list) = desktop_items() {
        for item in list {
            let Some(e) = describe(&item, true) else { continue };
            // Do not list shortcuts to known apps twice.
            let key = e.target.as_ref().map(|t| (e.name.to_lowercase(), t.to_lowercase()));
            if let Some(&i) = key.as_ref().and_then(|k| by_key.get(k)) {
                entries[i].0.on_desktop = true;
            } else {
                entries.push((e, item));
            }
        }
    }
    for p in extra {
        let path = HSTRING::from(p.as_os_str());
        if let Ok(item) = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&path, None) } {
            let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let full = p.to_string_lossy().into_owned();
            entries.push((AppEntry { id: full.clone(), name, target: Some(full), ..Default::default() }, item));
        }
    }
    let mut seen = HashSet::new();
    entries.retain(|(e, _)| seen.insert(e.id.clone()));
    entries.sort_by_cached_key(|(e, _)| sort_key(&e.name));

    let _ = tx.send(AppEvent::List(entries.iter().map(|(e, _)| e.clone()).collect()));
    ctx.request_repaint();
    for (i, (_, item)) in entries.iter().enumerate() {
        if let Some(img) = icon_of(item)
            && tx.send(AppEvent::Icon(i, img)).is_err()
        {
            return;
        }
        if i % 12 == 0 {
            ctx.request_repaint();
        }
    }
}

fn sort_key(name: &str) -> String {
    name.to_lowercase().replace('ä', "a").replace('ö', "o").replace('ü', "u").replace('ß', "ss")
}

fn folder_items(id: &GUID) -> Result<Vec<IShellItem>> {
    items_of(&unsafe { SHGetKnownFolderItem::<IShellItem>(id, KF_FLAG_DONT_VERIFY, None) }?)
}

/// Personal and shared desktop including Recycle Bin and "This PC".
fn desktop_items() -> Result<Vec<IShellItem>> {
    // An empty ID list stands for the desktop root.
    let root = Common::ITEMIDLIST::default();
    match unsafe { SHCreateItemFromIDList::<IShellItem>(&root) }.and_then(|r| items_of(&r)) {
        Ok(v) if !v.is_empty() => Ok(v),
        _ => folder_items(&FOLDERID_Desktop),
    }
}

fn items_of(folder: &IShellItem) -> Result<Vec<IShellItem>> {
    unsafe {
        let en: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut out = Vec::new();
        loop {
            let mut one = [None];
            let mut got = 0u32;
            if en.Next(&mut one, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            out.extend(one.into_iter().flatten());
        }
        Ok(out)
    }
}

fn take(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = unsafe { p.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s.filter(|s| !s.is_empty())
}

fn describe(item: &IShellItem, desktop: bool) -> Option<AppEntry> {
    unsafe {
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(take)?;
        let absolute = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok().and_then(take);
        let id = if desktop {
            absolute.clone()?
        } else {
            // In the "Applications" folder this is the AppUserModelID.
            item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok().and_then(take)?
        };
        let target = item
            .cast::<IShellItem2>()
            .ok()
            .and_then(|i| i.GetString(&PKEY_Link_TargetParsingPath).ok())
            .and_then(take)
            .or_else(|| absolute.filter(|a| a.to_lowercase().ends_with(".exe")));
        let is_folder = desktop
            && !id.to_lowercase().ends_with(".zip")
            && item.GetAttributes(SFGAO_FOLDER).is_ok_and(|a| a.0 & SFGAO_FOLDER.0 != 0);
        Some(AppEntry { id, name, target, on_desktop: desktop, is_folder, ..Default::default() })
    }
}

/// Filters web links, manuals and uninstallers (English and German names) out of the Start menu.
fn is_application(e: &AppEntry) -> bool {
    let (id, name) = (e.id.to_lowercase(), e.name.to_lowercase());
    let target = e.target.as_deref().unwrap_or("").to_lowercase();
    const DOCS: [&str; 11] = [".url", ".htm", ".html", ".txt", ".chm", ".pdf", ".rtf", ".md", ".hlp", ".ini", ".log"];
    !(id.starts_with("http:")
        || id.starts_with("https:")
        || DOCS.iter().any(|x| id.ends_with(x) || target.ends_with(x))
        || name.starts_with("uninstall")
        || name.starts_with("deinstall")
        || name.ends_with("deinstallieren")
        || name.ends_with("uninstall"))
}

fn icon_of(item: &IShellItem) -> Option<IconImage> {
    large_icon(item).or_else(|| small_icon(item))
}

/// Fallback if Windows does not provide a large image.
fn small_icon(item: &IShellItem) -> Option<IconImage> {
    unsafe {
        let pidl = SHGetIDListFromObject(item).ok()?;
        let mut info = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(pidl as *const u16),
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON,
        );
        CoTaskMemFree(Some(pidl as *const _));
        if ok == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let mut parts = ICONINFO::default();
        let img = GetIconInfo(info.hIcon, &mut parts).ok().and_then(|_| {
            let img = bitmap_to_rgba(parts.hbmColor, false);
            let _ = DeleteObject(parts.hbmColor.into());
            let _ = DeleteObject(parts.hbmMask.into());
            img
        });
        let _ = DestroyIcon(info.hIcon);
        img
    }
}

fn large_icon(item: &IShellItem) -> Option<IconImage> {
    unsafe {
        let f: IShellItemImageFactory = item.cast().ok()?;
        let bmp = f.GetImage(SIZE { cx: 96, cy: 96 }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let img = bitmap_to_rgba(bmp, true);
        let _ = DeleteObject(bmp.into());
        img
    }
}

unsafe fn bitmap_to_rgba(bmp: HBITMAP, premultiplied: bool) -> Option<IconImage> {
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        if w <= 0 || h <= 0 || w > 1024 || h > 1024 {
            return None;
        }
        let mut bi = BITMAPINFO {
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
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines == 0 {
            return None;
        }
        if px.iter().all(|b| *b == 0) {
            return None;
        }
        let no_alpha = px.chunks_exact(4).all(|p| p[3] == 0);
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
            let a = p[3] as u32;
            if no_alpha {
                p[3] = 255;
            } else if premultiplied && a > 0 && a < 255 {
                // Windows returns premultiplied colors.
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Some(IconImage { w: w as usize, h: h as usize, rgba: px })
    }
}

/// Starts an app or opens a desktop item.
pub fn launch(e: &AppEntry) -> std::result::Result<(), String> {
    let is_path = e.id.contains(":\\") || e.id.starts_with("::") || e.id.starts_with("\\\\");
    let file = if e.id.starts_with("::") {
        format!("shell:{}", e.id)
    } else if is_path {
        e.id.clone()
    } else {
        format!("shell:AppsFolder\\{}", e.id)
    };
    let file = HSTRING::from(file);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        ShellExecuteExW(&mut info).map_err(|err| format!("Cannot start {}: {}", e.name, err.message()))
    }
}
