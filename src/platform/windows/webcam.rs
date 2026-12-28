//! Webcam picture (Media Foundation).

use crate::model::{Device, Webcam};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::core::{GUID, Interface, PWSTR, Result};

/// One picture, BGRA from top to bottom. The fourth byte has no meaning.
#[derive(Clone)]
pub struct CameraFrame {
    pub w: usize,
    pub h: usize,
    pub bgra: Arc<Vec<u8>>,
    /// Counts up, so a new picture is recognizable.
    pub number: u64,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    frame: Mutex<Option<CameraFrame>>,
    error: Mutex<Option<String>>,
}

/// A running webcam. Opening happens in the background.
pub struct Camera {
    shared: Arc<Shared>,
    done: Mutex<Receiver<()>>,
}

impl Camera {
    pub fn open(device: &Device) -> Self {
        let shared = Arc::new(Shared::default());
        let (tx, done) = channel();
        let (s, d) = (shared.clone(), device.clone());
        std::thread::spawn(move || {
            #[cfg(feature = "check")]
            if let Some(path) = std::env::var_os("CLEAN_RECORDER_PICTURE") {
                test_picture(&path, &s);
                let _ = tx.send(());
                return;
            }
            let r = with_media_foundation(|| unsafe { run(&d, &s) });
            if let Err(e) = r {
                let reason = e.message();
                *s.error.lock().unwrap() = Some(match e.code() {
                    E_ACCESSDENIED => format!(
                        "Windows does not allow access to “{}”. Turn on access for desktop apps in Settings under Privacy & security, Camera.",
                        d.name
                    ),
                    MF_E_NOT_FOUND => format!("“{}” is not connected.", d.name),
                    MF_E_HW_MFT_FAILED_START_STREAMING | MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED | MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED => {
                        format!("“{}” is in use. Close other programs that use it, then switch the webcam off and on.", d.name)
                    }
                    _ if reason.is_empty() => format!("Cannot use “{}” (error {:08X}). Another program may be using it.", d.name, e.code().0),
                    _ => format!("Cannot use “{}”: {reason}", d.name),
                });
            }
            let _ = tx.send(());
        });
        Self { shared, done: Mutex::new(done) }
    }

    /// The newest picture; `None` while the webcam is still starting.
    pub fn frame(&self) -> Option<CameraFrame> {
        self.shared.frame.lock().unwrap().clone()
    }

    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // The next user needs the webcam, so wait until it is free. A stuck driver must not block us.
        if let Ok(done) = self.done.lock() {
            let _ = done.recv_timeout(Duration::from_secs(3));
        }
    }
}

/// The webcam of a running recording, shared by the screen, the video and the control window.
pub struct LiveWebcam {
    settings: Mutex<Webcam>,
    camera: Mutex<Option<(String, Arc<Camera>)>>,
}

impl LiveWebcam {
    pub fn new(settings: Webcam) -> Self {
        Self { settings: Mutex::new(settings), camera: Mutex::new(None) }
    }

    /// Current place and size; `on` is off while the webcam is hidden.
    pub fn get(&self) -> Webcam {
        self.settings.lock().unwrap().clone()
    }

    pub fn change(&self, f: impl FnOnce(&mut Webcam)) {
        f(&mut self.settings.lock().unwrap());
    }

    /// Opens the chosen webcam as soon as it is shown. While hidden it stays open, so it is back immediately.
    pub fn sync(&self) {
        let w = self.get();
        let mut camera = self.camera.lock().unwrap();
        let wrong = camera.as_ref().is_some_and(|(id, c)| match w.on {
            true => w.device.as_ref().is_none_or(|d| d.id != *id),
            // Switching off and on tries again.
            false => c.error().is_some(),
        });
        if wrong && let Some(old) = camera.take() {
            // Closing may take a while.
            std::thread::spawn(move || drop(old));
        }
        if w.on
            && camera.is_none()
            && let Some(d) = &w.device
        {
            *camera = Some((d.id.clone(), Arc::new(Camera::open(d))));
        }
    }

    fn camera(&self) -> Option<Arc<Camera>> {
        self.camera.lock().unwrap().as_ref().map(|c| c.1.clone())
    }

    pub fn error(&self) -> Option<String> {
        self.camera()?.error()
    }

    /// The newest picture; `None` after an error.
    pub fn frame(&self) -> Option<CameraFrame> {
        let c = self.camera()?;
        c.frame().filter(|_| c.error().is_none())
    }

    pub fn close(&self) {
        let camera = self.camera.lock().unwrap().take();
        drop(camera);
    }
}

fn with_media_foundation<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let r = MFStartup(MF_VERSION, MFSTARTUP_FULL).and_then(|_| {
            let r = f();
            let _ = MFShutdown();
            r
        });
        CoUninitialize();
        r
    }
}

/// A picture from a file instead of a webcam, 30 times per second.
#[cfg(feature = "check")]
fn test_picture(path: &std::ffi::OsStr, shared: &Shared) {
    let img = image::open(path).expect("test picture").to_rgba8();
    let bgra: Arc<Vec<u8>> = Arc::new(img.pixels().flat_map(|p| [p.0[2], p.0[1], p.0[0], 255]).collect());
    for number in 1.. {
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let (w, h) = (img.width() as usize, img.height() as usize);
        *shared.frame.lock().unwrap() = Some(CameraFrame { w, h, bgra: bgra.clone(), number });
        std::thread::sleep(Duration::from_millis(33));
    }
}

/// All connected webcams.
pub fn webcams() -> Vec<Device> {
    #[cfg(feature = "check")]
    if std::env::var_os("CLEAN_RECORDER_PICTURE").is_some() {
        return vec![Device { id: "test".into(), name: "Test picture".into() }];
    }
    std::thread::spawn(|| with_media_foundation(|| Ok(unsafe { list() }?.into_iter().map(|(d, _)| d).collect())).unwrap_or_default())
        .join()
        .unwrap_or_default()
}

unsafe fn list() -> Result<Vec<(Device, IMFActivate)>> {
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or(E_FAIL)?;
        attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let (mut raw, mut count) = (std::ptr::null_mut(), 0u32);
        MFEnumDeviceSources(&attrs, &mut raw, &mut count)?;
        if raw.is_null() {
            return Ok(Vec::new());
        }
        let found: Vec<IMFActivate> = (0..count as usize).filter_map(|i| (*raw.add(i)).take()).collect();
        CoTaskMemFree(Some(raw as *const _));
        let text = |a: &IMFActivate, key: &GUID| -> Option<String> {
            let (mut p, mut n) = (PWSTR::null(), 0u32);
            a.GetAllocatedString(key, &mut p, &mut n).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        };
        Ok(found
            .into_iter()
            .filter_map(|a| {
                let id = text(&a, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)?;
                let name = text(&a, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME).unwrap_or_else(|| "Webcam".into());
                Some((Device { id, name }, a))
            })
            .collect())
    }
}

/// Prefers smooth motion, then a size close to 720p.
fn score(w: u32, h: u32, fps: f32) -> (bool, bool, i64) {
    (fps >= 23.0, h <= 1080 && w <= 1920, -((h as i64 - 720).abs() + (fps as i64 - 30).abs()))
}

unsafe fn run(device: &Device, shared: &Shared) -> Result<()> {
    unsafe {
        let (_, activate) = list()?.into_iter().find(|(d, _)| d.id == device.id).ok_or(MF_E_NOT_FOUND)?;
        let source: IMFMediaSource = activate.ActivateObject()?;
        let r = read(&source, shared);
        let _ = source.Shutdown();
        let _ = activate.ShutdownObject();
        r
    }
}

unsafe fn read(source: &IMFMediaSource, shared: &Shared) -> Result<()> {
    unsafe {
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or(E_FAIL)?;
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromMediaSource(source, &attrs)?;

        let size_of = |t: &IMFMediaType| t.GetUINT64(&MF_MT_FRAME_SIZE).map(|v| ((v >> 32) as u32, v as u32));
        let best = (0..)
            .map_while(|i| reader.GetNativeMediaType(stream, i).ok())
            .filter_map(|t| {
                let (w, h) = size_of(&t).ok()?;
                let rate = t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
                Some((score(w, h, (rate >> 32) as f32 / (rate as u32).max(1) as f32), t))
            })
            .max_by_key(|(s, _)| *s);
        if let Some((_, t)) = best {
            reader.SetCurrentMediaType(stream, None, &t)?;
        }
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(stream, None, &rgb)?;

        let mut number = 0;
        while !shared.stop.load(Ordering::Relaxed) {
            let (mut flags, mut sample) = (0u32, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 {
                return Err(MF_E_NOT_FOUND.into());
            }
            let Some(sample) = sample else { continue };
            // The size may change while running, so ask every time.
            let current = reader.GetCurrentMediaType(stream)?;
            let (w, h) = size_of(&current)?;
            let stride = current.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(w as i32 * 4, |v| v as i32);
            if let Some(bgra) = copy(&sample.ConvertToContiguousBuffer()?, w as usize, h as usize, stride)? {
                number += 1;
                *shared.frame.lock().unwrap() = Some(CameraFrame { w: w as usize, h: h as usize, bgra: Arc::new(bgra), number });
            }
        }
        Ok(())
    }
}

unsafe fn copy(buffer: &IMFMediaBuffer, w: usize, h: usize, stride: i32) -> Result<Option<Vec<u8>>> {
    unsafe {
        let line = w * 4;
        let mut out = Vec::with_capacity(line * h);
        if let Ok(b) = buffer.cast::<IMF2DBuffer>() {
            let (mut first, mut pitch) = (std::ptr::null_mut(), 0i32);
            b.Lock2D(&mut first, &mut pitch)?;
            if pitch.unsigned_abs() as usize >= line {
                for y in 0..h {
                    out.extend_from_slice(std::slice::from_raw_parts(first.offset(y as isize * pitch as isize), line));
                }
            }
            b.Unlock2D()?;
        } else {
            let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            let pitch = stride.unsigned_abs() as usize;
            if pitch >= line && length as usize >= pitch * (h - 1) + line {
                for y in 0..h {
                    // A negative stride means the picture is stored from bottom to top.
                    let row = if stride < 0 { h - 1 - y } else { y };
                    out.extend_from_slice(std::slice::from_raw_parts(data.add(row * pitch), line));
                }
            }
            buffer.Unlock()?;
        }
        Ok((!out.is_empty()).then_some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn picks_a_smooth_mode_near_720p() {
        let modes = [(640, 480, 30.0), (1280, 720, 30.0), (1920, 1080, 5.0), (3840, 2160, 30.0), (1280, 720, 10.0)];
        let best = modes.into_iter().max_by_key(|m| score(m.0, m.1, m.2)).unwrap();
        assert_eq!(best, (1280, 720, 30.0));
        // A slow webcam is better than none.
        assert_eq!([(1920, 1080, 5.0), (1280, 720, 10.0)].into_iter().max_by_key(|m| score(m.0, m.1, m.2)).unwrap().1, 720);
    }
}
