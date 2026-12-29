//! Records a display and writes it as MP4 (H.264, AAC).
//!
//! The picture runs at a constant frame rate. If a window shows up that must not be in the
//! video, the last clean frame stays until the window is gone.

use super::app_files::AppFiles;
use super::audio::{self, Block, Channel, Input, Mixer, Packet, Recorder};
use super::clock::Clock;
use super::filter::{Filter, Offender, Program, settle};
use super::guard::{Lookout, Patch};
use super::webcam::{CameraFrame, LiveWebcam};
use crate::model::{ALL_SOUND_HINT, AUDIO_BITRATE, AUDIO_TRACKS, AppSound, FrameLayout, LOST_TRACKS_HINT, Cover, Levels, MonitorInfo, Outline, SIDE_FILES_HINT, SessionConfig, SoundConfig, SoundFrom, Trial, Video, VideoLayout, VideoSpec, Volumes, Webcam, audio_folder, side_files};
use image::RgbaImage;
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::cell::Cell;
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Foundation::Metadata::ApiInformation;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::*;

#[derive(Clone, Default, Debug)]
pub struct Progress {
    pub seconds: u64,
    pub paused: bool,
    pub note: Option<String>,
    /// Less important than any note.
    pub hint: Option<String>,
}

type Res<T> = std::result::Result<T, String>;

trait Context<T> {
    fn ctx(self, what: &str) -> Res<T>;
}
impl<T> Context<T> for windows::core::Result<T> {
    fn ctx(self, what: &str) -> Res<T> {
        self.map_err(|e| match e.message() {
            m if m.is_empty() => format!("{what} (error {:08X})", e.code().0),
            m => format!("{what}: {m} (error {:08X})", e.code().0),
        })
    }
}

struct Runtime;
impl Runtime {
    fn new() -> Res<Self> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            timeBeginPeriod(1);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).ctx("Media Foundation is missing. On Windows N editions, install the Media Feature Pack")?;
        }
        Ok(Self)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            timeEndPeriod(1);
            RoUninitialize();
        }
    }
}

fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

/// All graphics cards with their names, the one Windows takes by itself first.
fn adapters() -> Vec<(String, IDXGIAdapter1)> {
    let mut list: Vec<(String, IDXGIAdapter1)> = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return list };
    for adapter in (0..).map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok()) {
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else { continue };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let end = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
        let name = String::from_utf16_lossy(&d.Description[..end]).replace("(TM)", "").replace("(R)", "");
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        // Two of the same kind.
        let same = list.iter().filter(|(n, _)| *n == name || n.starts_with(&format!("{name} ("))).count();
        list.push((if same > 0 { format!("{name} ({})", same + 1) } else { name }, adapter));
    }
    list
}

/// Names of the graphics cards for `Settings::graphics`, the one Windows takes by itself first.
pub fn graphics_cards() -> Vec<String> {
    adapters().into_iter().map(|a| a.0).collect()
}

impl Gpu {
    /// `card`: its name. Without one, or if it is gone, Windows chooses.
    fn new(card: Option<&str>) -> Res<Self> {
        let adapter = card.and_then(|c| adapters().into_iter().find(|a| a.0 == c)).and_then(|a| a.1.cast::<IDXGIAdapter>().ok());
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE },
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ctx("Cannot access the graphics card")?;
        }
        let (device, context) = (device.ok_or("No graphics card found")?, context.ok_or("No graphics card found")?);
        if let Ok(mt) = context.cast::<ID3D11Multithread>().or_else(|_| device.cast()) {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        Ok(Self { device, context })
    }

    fn texture(&self, w: u32, h: u32) -> Res<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            // Nobody shares them, but once Direct2D has drawn something, the video processor of AMD cards goes on
            // showing old pictures of all other textures (measured; neither flushing nor waiting helps).
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
            ..Default::default()
        };
        let mut t = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut t)) }.ctx("Not enough graphics memory")?;
        t.ok_or_else(|| "Not enough graphics memory".into())
    }

    /// Fills a whole texture; four bytes per pixel, without gaps between the lines.
    fn upload(&self, to: &ID3D11Texture2D, w: usize, h: usize, bgra: &[u8]) {
        assert!(bgra.len() >= w * h * 4);
        unsafe { self.context.UpdateSubresource(to, 0, None, bgra.as_ptr() as *const _, w as u32 * 4, 0) };
    }

    /// Copies the top left part of `from` with this size.
    fn place(&self, to: &ID3D11Texture2D, [x, y, w, h]: [u32; 4], from: &ID3D11Texture2D) {
        let part = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
        unsafe { self.context.CopySubresourceRegion(to, 0, x, y, 0, from, 0, Some(&part)) };
    }
}

struct Source {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: (u32, u32),
}

impl Source {
    fn open(gpu: &Gpu, monitor: HMONITOR, cursor: bool) -> Res<Self> {
        let what = "Cannot start screen capture";
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx(what)?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(monitor).ctx(what)?;
            let dxgi: IDXGIDevice = gpu.device.cast().ctx(what)?;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi).and_then(|d| d.cast()).ctx(what)?;
            let size = item.Size().ctx(what)?;
            let pool =
                Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size).ctx(what)?;
            let session = pool.CreateCaptureSession(&item).ctx(what)?;
            let class = h!("Windows.Graphics.Capture.GraphicsCaptureSession");
            if ApiInformation::IsPropertyPresent(class, h!("IsBorderRequired")).unwrap_or(false) {
                if let Ok(op) = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless) {
                    let _ = op.join();
                }
                let _ = session.SetIsBorderRequired(false);
            }
            let source = Self { pool, session, size: (size.Width as u32, size.Height as u32) };
            source.show_cursor(cursor);
            source.session.StartCapture().ctx(what)?;
            Ok(source)
        }
    }

    fn show_cursor(&self, on: bool) {
        let _ = self.session.SetIsCursorCaptureEnabled(on);
    }

    /// The newest frame since the last call, copied to `to`. Returns when Windows has put it together.
    fn latest(&self, gpu: &Gpu, to: &ID3D11Texture2D) -> Res<Option<Instant>> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            newest = Some(f);
        }
        let Some(frame) = newest else { return Ok(None) };
        let what = "Cannot read a frame";
        unsafe {
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface().and_then(|s| s.cast()).ctx(what)?;
            let tex: ID3D11Texture2D = access.GetInterface().ctx(what)?;
            gpu.context.CopyResource(to, &tex);
        }
        // Both clocks count the same way, in steps of 100 ns.
        let (mut now, mut rate) = (0, 1);
        let _ = unsafe { QueryPerformanceCounter(&mut now).and_then(|_| QueryPerformanceFrequency(&mut rate)) };
        let now = (now as i128 * 10_000_000 / rate.max(1) as i128) as i64;
        let age = frame.SystemRelativeTime().map_or(0, |t| now - t.Duration).clamp(0, 50_000_000);
        let taken = Instant::now().checked_sub(Duration::from_nanos(age as u64 * 100)).unwrap_or_else(Instant::now);
        let _ = frame.Close();
        Ok(Some(taken))
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Desktop coordinates of a display; `None` if Windows does not know it by this handle any more.
fn area_of(monitor: HMONITOR) -> Option<RECT> {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool().then_some(mi.rcMonitor)
}

/// A display in the video. Each one holds back its own pictures if something must not be seen.
struct Screen {
    id: String,
    name: String,
    monitor: HMONITOR,
    area: RECT,
    source: Source,
    /// The newest picture, not checked yet.
    latest: ID3D11Texture2D,
    /// The newest picture that was checked, still without the areas on it.
    checked: ID3D11Texture2D,
    /// The same with everything covered. Only this one gets into the video.
    clean: ID3D11Texture2D,
    /// `latest` is newer than `checked`: when Windows has put it together.
    pending: Option<Instant>,
    /// The same for `checked`.
    taken: Option<Instant>,
    veil: Option<Veil>,
    /// What is covered in `clean`; `None` if that has to be done again.
    covered: Option<Vec<Patch>>,
    /// Which version of the areas that was.
    version: u64,
    has_clean: bool,
    /// `clean` is newer than the last composed picture.
    changed: bool,
    blocked_until: Option<Instant>,
    blocked_since: Option<Instant>,
    /// Windows does not list the display since then.
    lost: Option<Instant>,
    /// Unplugged. Its last picture stays until the end, even if it comes back.
    gone: bool,
}

impl Screen {
    /// So the animation of a window that is just minimized is not visible either.
    const GRACE: Duration = Duration::from_millis(350);

    fn open(gpu: &Gpu, m: &MonitorInfo, cursor: bool) -> Res<Self> {
        let monitor = HMONITOR(m.handle as *mut _);
        let source = Source::open(gpu, monitor, cursor)?;
        let (w, h) = source.size;
        Ok(Self {
            id: m.id.clone(),
            name: m.name.clone(),
            monitor,
            area: RECT { left: m.x, top: m.y, right: m.x + m.w, bottom: m.y + m.h },
            latest: gpu.texture(w, h)?,
            checked: gpu.texture(w, h)?,
            clean: gpu.texture(w, h)?,
            source,
            pending: None,
            taken: None,
            veil: None,
            covered: None,
            version: 0,
            has_clean: false,
            changed: true,
            blocked_until: None,
            blocked_since: None,
            lost: None,
            gone: false,
        })
    }

    /// Before the check: where the display is right now. Windows moves the others when one is unplugged, and
    /// with an old place a window could be overlooked. Returns whether the place is certain.
    fn locate(&mut self, now: Instant) -> bool {
        if self.gone {
            return false;
        }
        if self.lost.is_none() && area_of(self.monitor) == Some(self.area) {
            return true;
        }
        match super::monitors().into_iter().find(|m| m.id == self.id) {
            Some(m) => {
                self.monitor = HMONITOR(m.handle as *mut _);
                self.area = RECT { left: m.x, top: m.y, right: m.x + m.w, bottom: m.y + m.h };
                self.lost = None;
                self.hold(now);
                true
            }
            None => {
                // While Windows switches over, a display can be missing for a moment.
                self.gone = self.lost.get_or_insert(now).elapsed() > Duration::from_secs(1);
                false
            }
        }
    }

    fn hold(&mut self, now: Instant) {
        self.blocked_until = Some(now + Self::GRACE);
    }

    /// Takes over the newest picture if it is clean. `offender`: a window on this display that must not be seen.
    /// Returns what to tell about it.
    fn accept(&mut self, gpu: &Gpu, now: Instant, offender: Option<Offender>, several: bool, watch: &Lookout) -> Option<String> {
        let mut note = None;
        if let Some(offender) = offender {
            self.hold(now);
            let since = *self.blocked_since.get_or_insert(now);
            if since.elapsed() > Duration::from_secs(2) {
                let what = if several { &self.name } else { "video" };
                note = Some(match offender {
                    Offender::Banner => format!("A notification is open, {what} is frozen"),
                    Offender::Window(title) if title.is_empty() => format!("A window cannot be hidden, {what} is frozen"),
                    Offender::Window(title) => format!("“{title}” cannot be hidden, {what} is frozen"),
                });
            }
        } else {
            self.blocked_since = None;
        }
        let free = self.blocked_until.is_none_or(|t| now >= t) && !watch.holds(&self.area);
        if free && let Some(taken) = self.pending.take() {
            unsafe { gpu.context.CopyResource(&self.checked, &self.latest) };
            (self.taken, self.covered) = (Some(taken), None);
        }
        // Windows sends a picture only if something has changed. Without a newer one this is still what the display
        // shows, so places from before do not count any more. A little earlier, it may be on its way.
        if self.pending.is_none()
            && let Some(still) = now.checked_sub(Duration::from_millis(30))
        {
            self.taken = self.taken.map(|t| t.max(still));
        }
        let Some(taken) = self.taken else { return note };
        let (patches, version) = watch.patches(&self.id, &self.area, taken);
        // A new area counts at once, even if nothing moves or the picture is held back. Otherwise a held picture
        // stays exactly as it is.
        let again = self.covered.is_none() || (free || version != self.version) && self.covered.as_ref() != Some(&patches);
        if again {
            match self.cover(gpu, &patches) {
                Ok(()) => {
                    (self.covered, self.version) = (Some(patches), version);
                    (self.has_clean, self.changed) = (true, true);
                }
                Err(e) => {
                    // Never uncovered: `clean` is still the picture from before.
                    self.covered = None;
                    let what = if several { &self.name } else { "the video" };
                    note = Some(format!("The blur areas cannot be drawn, {what} is frozen. {e}"));
                }
            }
        }
        note
    }

    /// Makes everything for covering areas and tries it out.
    fn prepare(&mut self, gpu: &Gpu) -> Res<()> {
        let veil = Veil::new(gpu, &self.checked, self.source.size)?;
        for cover in Cover::ALL {
            veil.draw(gpu, &self.checked, &[Patch { cover, rect: [0, 0, 64, 64], parts: vec![[0, 0, 64, 64]], scale: 1.0 }])?;
        }
        self.veil = Some(veil);
        Ok(())
    }

    /// Turns `checked` into `clean`. If anything goes wrong, `clean` is not touched.
    fn cover(&mut self, gpu: &Gpu, patches: &[Patch]) -> Res<()> {
        if patches.is_empty() {
            unsafe { gpu.context.CopyResource(&self.clean, &self.checked) };
            return Ok(());
        }
        if self.veil.is_none() {
            self.veil = Some(Veil::new(gpu, &self.checked, self.source.size)?);
        }
        let drawn = self.veil.as_ref().expect("was just made").draw(gpu, &self.checked, patches);
        match drawn {
            Ok(picture) => unsafe { gpu.context.CopyResource(&self.clean, picture) },
            Err(e) => {
                self.veil = None;
                return Err(e);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Colors {
    /// The encoder's color format.
    Video,
    /// Stays RGB for further composition.
    Rgb,
}

/// Scales on the graphics card and converts the colors.
struct Converter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    en: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
}

impl Converter {
    /// `part`: x, y, width, height of the source that is used.
    fn new(gpu: &Gpu, src: &ID3D11Texture2D, from: (u32, u32), part: [u32; 4], to: (u32, u32), fps: u32, colors: Colors) -> Res<Self> {
        let what = "The graphics card does not support video conversion";
        unsafe {
            let device: ID3D11VideoDevice = gpu.device.cast().ctx(what)?;
            let context: ID3D11VideoContext = gpu.context.cast().ctx(what)?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: from.0,
                InputHeight: from.1,
                OutputFrameRate: rate,
                OutputWidth: to.0,
                OutputHeight: to.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
            };
            let en = device.CreateVideoProcessorEnumerator(&desc).ctx(what)?;
            let processor = device.CreateVideoProcessor(&en, 0).ctx(what)?;
            if let Ok(c1) = context.cast::<ID3D11VideoContext1>() {
                c1.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                let out = match colors {
                    Colors::Video => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    Colors::Rgb => DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                };
                c1.VideoProcessorSetOutputColorSpace1(&processor, out);
            }
            context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // No automatic "enhancements" by the driver.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let vd = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
            };
            let mut input = None;
            device.CreateVideoProcessorInputView(src, &en, &vd, Some(&mut input)).ctx(what)?;
            let s = Self { device, context, en, processor, input: input.ok_or(what)? };
            // Set all areas explicitly: the chosen part to the whole target.
            s.show_part(part);
            s.resize(to);
            Ok(s)
        }
    }

    fn show_part(&self, part: [u32; 4]) {
        let [x, y, w, h] = part.map(|v| v as i32);
        let part = RECT { left: x, top: y, right: x + w, bottom: y + h };
        unsafe { self.context.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&part)) };
    }

    /// Size of the picture in the top left corner of the target.
    fn resize(&self, to: (u32, u32)) {
        let full = RECT { left: 0, top: 0, right: to.0 as i32, bottom: to.1 as i32 };
        unsafe {
            self.context.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&full));
            self.context.VideoProcessorSetOutputTargetRect(&self.processor, true, Some(&full));
        }
    }

    fn run(&self, to: &ID3D11Texture2D, slice: u32) -> Res<()> {
        let what = "Cannot convert a frame";
        unsafe {
            let mut td = D3D11_TEXTURE2D_DESC::default();
            to.GetDesc(&mut td);
            let vd = if td.ArraySize > 1 {
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2DArray: D3D11_TEX2D_ARRAY_VPOV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 },
                    },
                }
            } else {
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
                }
            };
            let mut view = None;
            self.device.CreateVideoProcessorOutputView(to, &self.en, &vd, Some(&mut view)).ctx(what)?;
            let view = view.ok_or(what)?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(self.input.clone())),
                ..Default::default()
            };
            let r = self.context.VideoProcessorBlt(&self.processor, &view, 0, std::slice::from_ref(&stream));
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            r.ctx(what)
        }
    }
}

struct WebcamLayer {
    number: u64,
    size: (usize, usize),
    input: ID3D11Texture2D,
    scaler: Converter,
    /// As large as the video, so the webcam can change its size at any time.
    scaled: ID3D11Texture2D,
    /// For outlines with corners that are not square, and for the mirror. Only there once it is needed.
    brush: Option<Brush>,
    /// The part of the camera picture that is visible.
    part: [u32; 4],
    /// Place in the video: x, y, width, height.
    at: [u32; 4],
}

fn bitmap(context: &ID2D1DeviceContext, t: &ID3D11Texture2D, options: D2D1_BITMAP_OPTIONS) -> Result<ID2D1Bitmap1> {
    unsafe {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        t.GetDesc(&mut d);
        let format = D2D1_PIXEL_FORMAT { format: d.Format, alphaMode: D2D1_ALPHA_MODE_IGNORE };
        let p = D2D1_BITMAP_PROPERTIES1 { pixelFormat: format, dpiX: 96.0, dpiY: 96.0, bitmapOptions: options, ..Default::default() };
        context.CreateBitmapFromDxgiSurface(&t.cast::<IDXGISurface>()?, Some(&p))
    }
}

/// Direct2D on the same graphics card, and `to` as a target for it.
fn drawing(gpu: &Gpu, to: &ID3D11Texture2D) -> Result<(ID2D1DeviceContext, ID2D1Bitmap1)> {
    let dxgi: IDXGIDevice = gpu.device.cast()?;
    let context = unsafe { D2D1CreateDevice(&dxgi, None)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };
    let target = bitmap(&context, to, D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?;
    Ok((context, target))
}

/// Draws a picture with soft edges.
struct Brush {
    context: ID2D1DeviceContext,
    target: ID2D1Bitmap1,
    picture: ID2D1Bitmap1,
}

impl Brush {
    fn new(gpu: &Gpu, to: &ID3D11Texture2D, from: &ID3D11Texture2D) -> Res<Self> {
        let what = "Cannot draw the webcam";
        let (context, target) = drawing(gpu, to).ctx(what)?;
        let picture = bitmap(&context, from, D2D1_BITMAP_OPTIONS_NONE).ctx(what)?;
        unsafe { context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        Ok(Self { context, target, picture })
    }

    /// The top left part of the picture with the size of `at`.
    fn draw(&self, at: [u32; 4], webcam: &Webcam) -> Res<()> {
        let what = "Cannot draw the webcam";
        let [x, y, w, h] = at.map(|v| v as f32);
        unsafe {
            let mut place = D2D1_BRUSH_PROPERTIES { opacity: 1.0, ..Default::default() };
            place.transform.M11 = if webcam.mirror { -1.0 } else { 1.0 };
            place.transform.M22 = 1.0;
            place.transform.M31 = if webcam.mirror { x + w } else { x };
            place.transform.M32 = y;
            // It already has the right size, so every pixel stays as it is.
            let pixels = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            };
            let brush = self.context.CreateBitmapBrush(&self.picture, Some(&pixels), Some(&place)).ctx(what)?;
            let r = webcam.outline.radius(w, h);
            let shape = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r };
            self.context.SetTarget(&self.target);
            self.context.BeginDraw();
            self.context.FillRoundedRectangle(&shape, &brush);
            let drawn = self.context.EndDraw(None, None);
            self.context.SetTarget(None);
            drawn.ctx(what)
        }
    }
}

/// Covers areas so that nobody can bring back what was there.
struct Veil {
    context: ID2D1DeviceContext,
    /// The covered picture, and the same for Direct2D.
    picture: ID3D11Texture2D,
    target: ID2D1Bitmap1,
    /// Makes the spots of color, see `spots.hlsl`.
    shader: ID3D11ComputeShader,
    input: ID3D11Buffer,
    from: ID3D11ShaderResourceView,
    to: ID3D11UnorderedAccessView,
    spots: ID2D1Bitmap1,
}

impl Veil {
    /// One spot of color is at least this large, in units of 1/96 inch. A line of text has about 20.
    const SPOT: f32 = 72.0;
    const SPOTS: (u32, u32) = (8, 5);
    const SOLID: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.169, g: 0.196, b: 0.231, a: 1.0 };

    fn new(gpu: &Gpu, source: &ID3D11Texture2D, (w, h): (u32, u32)) -> Res<Self> {
        let what = "Cannot cover areas";
        let picture = gpu.texture(w, h)?;
        let (context, target) = drawing(gpu, &picture).ctx(what)?;
        let code = include_bytes!("spots.hlsl");
        unsafe {
            let mut compiled = None;
            D3DCompile(code.as_ptr() as *const _, code.len(), None, None, None, s!("main"), s!("cs_5_0"), D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut compiled, None).ctx(what)?;
            let compiled = compiled.ok_or(what)?;
            let compiled = std::slice::from_raw_parts(compiled.GetBufferPointer() as *const u8, compiled.GetBufferSize());
            let mut shader = None;
            gpu.device.CreateComputeShader(compiled, None, Some(&mut shader)).ctx(what)?;
            let size = D3D11_BUFFER_DESC { ByteWidth: 32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            let mut input = None;
            gpu.device.CreateBuffer(&size, None, Some(&mut input)).ctx(what)?;
            let mut from = None;
            gpu.device.CreateShaderResourceView(source, None, Some(&mut from)).ctx(what)?;
            let small = D3D11_TEXTURE2D_DESC {
                Width: Self::SPOTS.0,
                Height: Self::SPOTS.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_UNORDERED_ACCESS.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let (mut texture, mut to) = (None, None);
            gpu.device.CreateTexture2D(&small, None, Some(&mut texture)).ctx(what)?;
            let texture: ID3D11Texture2D = texture.ok_or(what)?;
            gpu.device.CreateUnorderedAccessView(&texture, None, Some(&mut to)).ctx(what)?;
            let spots = bitmap(&context, &texture, D2D1_BITMAP_OPTIONS_NONE).ctx(what)?;
            let (shader, input, from, to) = (shader.ok_or(what)?, input.ok_or(what)?, from.ok_or(what)?, to.ok_or(what)?);
            Ok(Self { context, picture, target, shader, input, from, to, spots })
        }
    }

    /// Fills `spots` with the colors of a part of the picture. Returns how many of them are used.
    fn blend(&self, gpu: &Gpu, p: &Patch) -> (u32, u32) {
        let count = |length: i32, most: u32| ((length as f32 / (Self::SPOT * p.scale)) as u32).clamp(1, most);
        let used = (count(p.rect[2], Self::SPOTS.0), count(p.rect[3], Self::SPOTS.1));
        let [x, y, w, h] = p.rect;
        let input = [x, y, w, h, used.0 as i32, used.1 as i32, 0, 0];
        let c = &gpu.context;
        unsafe {
            c.UpdateSubresource(&self.input, 0, None, input.as_ptr() as *const _, 0, 0);
            c.CSSetShader(&self.shader, None);
            c.CSSetConstantBuffers(0, Some(&[Some(self.input.clone())]));
            c.CSSetShaderResources(0, Some(&[Some(self.from.clone())]));
            c.CSSetUnorderedAccessViews(0, 1, Some(&Some(self.to.clone())), None);
            c.Dispatch(Self::SPOTS.0, Self::SPOTS.1, 1);
            c.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            c.CSSetShaderResources(0, Some(&[None]));
            c.CSSetShader(None, None);
        }
        used
    }

    /// `from`: the texture `new` was called with.
    fn draw(&self, gpu: &Gpu, from: &ID3D11Texture2D, patches: &[Patch]) -> Res<&ID3D11Texture2D> {
        let what = "Cannot cover areas";
        let c = &self.context;
        let rect = |[x, y, w, h]: [i32; 4]| D2D_RECT_F { left: x as f32, top: y as f32, right: (x + w) as f32, bottom: (y + h) as f32 };
        unsafe {
            gpu.context.CopyResource(&self.picture, from);
            let solid = c.CreateSolidColorBrush(&Self::SOLID, None).ctx(what)?;
            c.SetTarget(&self.target);
            c.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            for p in patches {
                // One after the other: all of them use the same spots.
                let used = (p.cover == Cover::Blur).then(|| self.blend(gpu, p));
                c.BeginDraw();
                for part in &p.parts {
                    let part = rect(*part);
                    // Below everything, in case the spots leave something out.
                    c.FillRectangle(&part, &solid);
                    if let Some((w, h)) = used {
                        c.PushAxisAlignedClip(&part, D2D1_ANTIALIAS_MODE_ALIASED);
                        // Spread from the middle of the first to the middle of the last spot.
                        let from = |n: u32| if n > 1 { (0.5, n as f32 - 0.5) } else { (0.25, 0.75) };
                        let ((left, right), (top, bottom)) = (from(w), from(h));
                        let middle = D2D_RECT_F { left, top, right, bottom };
                        c.DrawBitmap(&self.spots, Some(&rect(p.rect)), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, Some(&middle), None);
                        c.PopAxisAlignedClip();
                    }
                }
                c.EndDraw(None, None).ctx(what)?;
            }
            c.SetTarget(None);
        }
        // A graphics card that was reset draws nothing and says so only here.
        unsafe { gpu.device.GetDeviceRemovedReason() }.ctx(what)?;
        Ok(&self.picture)
    }
}

fn upload_image(gpu: &Gpu, to: &ID3D11Texture2D, img: &RgbaImage) {
    let bgra: Vec<u8> = img.pixels().flat_map(|p| [p.0[2], p.0[1], p.0[0], 255]).collect();
    gpu.upload(to, img.width() as usize, img.height() as usize, &bgra);
}

/// One display in the size it has in the video.
struct DisplayLayer {
    scaler: Converter,
    scaled: ID3D11Texture2D,
    at: [u32; 4],
    empty: bool,
}

impl DisplayLayer {
    fn new(gpu: &Gpu, display: &ID3D11Texture2D, size: (u32, u32), place: &FrameLayout, fps: u32) -> Res<Self> {
        let [_, _, w, h] = place.dst;
        let scaler = Converter::new(gpu, display, size, place.src, (w, h), fps, Colors::Rgb)?;
        Ok(Self { scaler, scaled: gpu.texture(w, h)?, at: place.dst, empty: true })
    }
}

/// Puts background, displays and webcam together into one picture.
struct Composer {
    canvas: ID3D11Texture2D,
    background: Option<ID3D11Texture2D>,
    /// In the order of the displays.
    displays: Vec<DisplayLayer>,
    webcam: Option<WebcamLayer>,
    layout: VideoLayout,
    fps: u32,
}

impl Composer {
    /// `displays`: picture and size of each display, in the order of the layout.
    fn new(gpu: &Gpu, displays: &[(&ID3D11Texture2D, (u32, u32))], video: &Video) -> Res<Self> {
        let (out, fps) = (video.layout.out, video.spec.fps);
        let background = match &video.background {
            Some(img) if img.dimensions() == out => {
                let t = gpu.texture(out.0, out.1)?;
                upload_image(gpu, &t, img);
                Some(t)
            }
            _ => None,
        };
        Ok(Self {
            canvas: gpu.texture(out.0, out.1)?,
            background,
            displays: displays
                .iter()
                .zip(&video.layout.places)
                .map(|((picture, size), place)| DisplayLayer::new(gpu, picture, *size, place, fps))
                .collect::<Res<_>>()?,
            webcam: None,
            layout: video.layout.clone(),
            fps,
        })
    }

    /// Another image of the same size.
    fn set_background(&self, gpu: &Gpu, img: &RgbaImage) {
        if let Some(t) = &self.background
            && img.dimensions() == self.layout.out
        {
            upload_image(gpu, t, img);
        }
    }

    /// Turns the finished picture into the encoder's colors.
    fn converter(&self, gpu: &Gpu) -> Res<Converter> {
        let out = self.layout.out;
        Converter::new(gpu, &self.canvas, out, [0, 0, out.0, out.1], out, self.fps, Colors::Video)
    }

    /// `changed`: which displays have a new picture since the last time. `webcam`: with the place of its
    /// display in the layout.
    fn run(&mut self, gpu: &Gpu, changed: &[bool], webcam: Option<(usize, &Webcam, &CameraFrame)>) -> Res<()> {
        let out = self.layout.out;
        if let Some(b) = &self.background {
            unsafe { gpu.context.CopyResource(&self.canvas, b) };
        }
        for (d, changed) in self.displays.iter_mut().zip(changed) {
            if *changed || d.empty {
                d.scaler.run(&d.scaled, 0)?;
                d.empty = false;
            }
        }
        for d in self.layout.order.iter().map(|&i| &self.displays[i]) {
            gpu.place(&self.canvas, d.at, &d.scaled);
        }
        let Some((display, settings, frame)) = webcam else { return Ok(()) };
        let at = self.layout.webcam_rect(display, settings, frame.w as f32 / frame.h as f32);
        if self.webcam.as_ref().is_none_or(|l| l.size != (frame.w, frame.h)) {
            let from = (frame.w as u32, frame.h as u32);
            let input = gpu.texture(from.0, from.1)?;
            self.webcam = Some(WebcamLayer {
                number: 0,
                size: (frame.w, frame.h),
                scaler: Converter::new(gpu, &input, from, [0, 0, from.0, from.1], out, self.fps, Colors::Rgb)?,
                input,
                scaled: gpu.texture(out.0, out.1)?,
                brush: None,
                part: [0, 0, from.0, from.1],
                at: [0; 4],
            });
        }
        if let Some(l) = &mut self.webcam {
            let part = settings.part(frame.w as u32, frame.h as u32);
            let (new, resized) = (l.number != frame.number, l.at[2..] != at[2..] || l.part != part);
            l.at = at;
            if l.part != part {
                l.scaler.show_part(part);
                l.part = part;
            }
            if new {
                gpu.upload(&l.input, frame.w, frame.h, &frame.bgra);
                l.number = frame.number;
            }
            if resized {
                l.scaler.resize((at[2], at[3]));
            }
            if new || resized {
                l.scaler.run(&l.scaled, 0)?;
            }
            if settings.outline == Outline::Rectangle && !settings.mirror {
                gpu.place(&self.canvas, at, &l.scaled);
                return Ok(());
            }
            if l.brush.is_none() {
                l.brush = Some(Brush::new(gpu, &self.canvas, &l.scaled)?);
            }
            if let Some(b) = &l.brush {
                b.draw(at, settings)?;
            }
        }
        Ok(())
    }
}

struct Writer {
    sink: IMFSinkWriter,
    frames: IMFVideoSampleAllocatorEx,
    _manager: IMFDXGIDeviceManager,
    video: u32,
    /// Audio streams in the order of the tracks in the file: everything, microphone, apps.
    audio: Vec<u32>,
    /// Microphone and apps as files of their own, if they cannot be in the video.
    beside: Vec<(IMFSinkWriter, u32)>,
    /// What went wrong with the separate tracks. Never a reason to stop the recording.
    hint: Cell<Option<&'static str>>,
}

/// A file in memory, for trying something out.
fn file_in_memory() -> windows::core::Result<(IStream, IMFByteStream)> {
    unsafe {
        let memory = SHCreateMemStream(None).ok_or(E_OUTOFMEMORY)?;
        let bytes = MFCreateMFByteStreamOnStream(&memory)?;
        Ok((memory, bytes))
    }
}

/// Whether Windows can put several audio tracks into one file. Microsoft documents only one, so this is
/// tried out in memory: a problem at the end of a recording would cost the whole video.
fn can_separate_tracks() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    let attempt = || unsafe {
        let (memory, bytes) = file_in_memory()?;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or(E_FAIL)?;
        attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        let sink = MFCreateSinkWriterFromURL(None, &bytes, &attrs)?;
        let tracks = (0..AUDIO_TRACKS).map(|_| add_audio(&sink)).collect::<windows::core::Result<Vec<u32>>>()?;
        sink.BeginWriting()?;
        for t in tracks {
            write_pcm(&sink, t, 0, &[0; audio::RATE as usize / 5 * audio::BLOCK])?;
        }
        sink.Finalize()?;
        memory.Seek(0, STREAM_SEEK_SET, None)?;
        let mut file = vec![0u8; 1 << 18];
        let mut read = 0;
        memory.Read(file.as_mut_ptr() as *mut _, file.len() as u32, Some(&mut read)).ok()?;
        // Each audio track says once what it is.
        Ok(file[..read as usize].windows(4).filter(|w| w == b"soun").count() == AUDIO_TRACKS)
    };
    *CAN.get_or_init(|| attempt().unwrap_or_else(|_: windows::core::Error| false))
}

/// Tries out how the video can be written. Without the encoder of the graphics card everything gets slower,
/// so it is given up only if it does not work with a single audio track either.
fn first_that_works<T, E>(tracks: usize, mut attempt: impl FnMut(bool, usize) -> std::result::Result<T, E>) -> std::result::Result<T, E> {
    let mut result = attempt(true, tracks);
    let others = [(true, 1), (false, tracks), (false, 1)];
    for (i, (hardware, n)) in others.into_iter().enumerate() {
        if result.is_ok() {
            break;
        }
        // With one track, half of the attempts are the same.
        if tracks > 1 || i == 1 {
            result = attempt(hardware, n);
        }
    }
    result
}

pub fn write_pcm(sink: &IMFSinkWriter, stream: u32, start: u64, pcm: &[u8]) -> windows::core::Result<()> {
    unsafe {
        let buf = MFCreateMemoryBuffer(pcm.len() as u32)?;
        let mut data = std::ptr::null_mut();
        buf.Lock(&mut data, None, None)?;
        std::ptr::copy_nonoverlapping(pcm.as_ptr(), data, pcm.len());
        buf.Unlock()?;
        buf.SetCurrentLength(pcm.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buf)?;
        let t = |f: u64| (f * 10_000_000 / audio::RATE as u64) as i64;
        let end = start + (pcm.len() / audio::BLOCK) as u64;
        sample.SetSampleTime(t(start))?;
        sample.SetSampleDuration(t(end) - t(start))?;
        sink.WriteSample(stream, &sample)
    }
}

/// An audio file with one track, on the same time as the video.
pub fn audio_file(path: &Path) -> windows::core::Result<(IMFSinkWriter, u32)> {
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or(E_FAIL)?;
        attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        let sink = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attrs)?;
        let track = add_audio(&sink)?;
        sink.BeginWriting()?;
        Ok((sink, track))
    }
}

/// Adds an audio track to the file: AAC, fed with the sound of the mixer.
fn add_audio(sink: &IMFSinkWriter) -> windows::core::Result<u32> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio::RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AUDIO_BITRATE / 8)?;
        let id = sink.AddStream(&t)?;
        sink.SetInputMediaType(id, &pcm_type()?, None)?;
        Ok(id)
    }
}

/// The format of the mixer.
fn pcm_type() -> windows::core::Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio::RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, audio::BLOCK as u32)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, audio::RATE * audio::BLOCK as u32)?;
        t.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        Ok(t)
    }
}

impl Writer {
    /// `separate`: with tracks of their own for microphone and apps; `inside`: the file can hold them.
    fn start(gpu: &Gpu, path: &Path, spec: VideoSpec, separate: bool, inside: bool) -> windows::core::Result<Self> {
        let tracks = if separate && inside { AUDIO_TRACKS } else { 1 };
        let mut w = first_that_works(tracks, |hardware, tracks| Self::new(gpu, Some(path), spec, hardware, tracks))?;
        if separate && w.audio.len() < AUDIO_TRACKS {
            let files = side_files(path);
            match files.iter().map(|p| audio_file(p)).collect() {
                Ok(list) => {
                    w.beside = list;
                    w.hint.set(Some(SIDE_FILES_HINT));
                }
                Err(_) => {
                    files.iter().for_each(|p| drop(std::fs::remove_file(p)));
                    w.hint.set(Some(LOST_TRACKS_HINT));
                }
            }
        }
        Ok(w)
    }

    /// `path`: `None` for a file in memory; `tracks`: number of audio tracks.
    fn new(gpu: &Gpu, path: Option<&Path>, spec: VideoSpec, hardware: bool, tracks: usize) -> windows::core::Result<Self> {
        unsafe {
            let (w, h) = spec.size;
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(&gpu.device, token)?;

            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.ok_or(E_FAIL)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware as u32)?;
            // Video and audio come from one thread; throttling would make them block each other.
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
            let sink = match path {
                Some(p) => MFCreateSinkWriterFromURL(&HSTRING::from(p.as_os_str()), None, &attrs)?,
                None => {
                    attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
                    MFCreateSinkWriterFromURL(None, &file_in_memory()?.1, &attrs)?
                }
            };

            let video_type = |sub: &GUID| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(spec.fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(t)
            };
            let out = video_type(&MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, spec.bitrate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let video = sink.AddStream(&out)?;
            let nv12 = video_type(&MFVideoFormat_NV12)?;
            sink.SetInputMediaType(video, &nv12, None)?;

            // Always there, so sound can be switched on while recording.
            let audio = (0..tracks).map(|_| add_audio(&sink)).collect::<windows::core::Result<Vec<u32>>>()?;

            // Pool of frames; if it is empty the encoder cannot keep up and a frame is dropped.
            let make = |flags: i32| -> windows::core::Result<IMFVideoSampleAllocatorEx> {
                let mut raw = std::ptr::null_mut();
                MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw)?;
                let a = IMFVideoSampleAllocatorEx::from_raw(raw);
                a.SetDirectXManager(&manager)?;
                let mut at = None;
                MFCreateAttributes(&mut at, 2)?;
                let at = at.ok_or(E_FAIL)?;
                at.SetUINT32(&MF_SA_D3D11_BINDFLAGS, flags as u32)?;
                at.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0 as u32)?;
                a.InitializeSampleAllocatorEx(4, 16, &at, &nv12)?;
                Ok(a)
            };
            let frames = make(D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0).or_else(|_| make(D3D11_BIND_RENDER_TARGET.0))?;
            sink.BeginWriting()?;
            Ok(Self { sink, frames, _manager: manager, video, audio, beside: Vec::new(), hint: Cell::new(None) })
        }
    }

    /// Room for the next picture; `None` if the encoder cannot keep up.
    fn room(&self) -> Res<Option<IMFSample>> {
        match unsafe { self.frames.AllocateSample() } {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => Ok(None),
            Err(e) => Err(e).ctx("Cannot write the video"),
        }
    }

    fn write_frame_into(&self, sample: IMFSample, conv: &Converter, n: u64, fps: u32) -> Res<()> {
        let what = "Cannot write the video";
        unsafe {
            let buf = sample.GetBufferByIndex(0).ctx(what)?;
            let dx: IMFDXGIBuffer = buf.cast().ctx(what)?;
            let mut raw = std::ptr::null_mut();
            dx.GetResource(&ID3D11Texture2D::IID, &mut raw).ctx(what)?;
            let tex = ID3D11Texture2D::from_raw(raw);
            conv.run(&tex, dx.GetSubresourceIndex().unwrap_or(0))?;
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                let _ = b2.GetContiguousLength().and_then(|l| buf.SetCurrentLength(l));
            }
            let t = |k: u64| (k * 10_000_000 / fps as u64) as i64;
            sample.SetSampleTime(t(n)).ctx(what)?;
            sample.SetSampleDuration(t(n + 1) - t(n)).ctx(what)?;
            self.sink.WriteSample(self.video, &sample).ctx(what)
        }
    }

    fn write_audio(&self, b: &Block) -> Res<()> {
        write_pcm(&self.sink, self.audio[0], b.start, &b.pcm).ctx("Cannot write the audio")?;
        let inside = self.audio[1..].iter().map(|t| (&self.sink, *t));
        let to = inside.chain(self.beside.iter().map(|(sink, t)| (sink, *t)));
        for (pcm, (sink, track)) in b.separate.iter().flatten().zip(to) {
            if self.hint.get() != Some(LOST_TRACKS_HINT) && write_pcm(sink, track, b.start, pcm).is_err() {
                // Go on with the video. The others must not wait for the rest of these tracks.
                self.hint.set(Some(LOST_TRACKS_HINT));
                for t in &self.audio[1..] {
                    let _ = unsafe { self.sink.NotifyEndOfSegment(*t) };
                }
            }
        }
        Ok(())
    }

    /// `path`: the file of the video.
    fn finish(self, path: &Path) -> Res<()> {
        for (sink, _) in &self.beside {
            let _ = unsafe { sink.Finalize() };
        }
        unsafe { self.sink.Finalize() }.ctx("Cannot finish the video file")?;
        let separate = self.audio.len() > 1;
        // Closes the file.
        drop(self);
        if separate {
            // Without it the video is complete as well, only some players choose the wrong track.
            let _ = repeat_first_track(path);
        }
        Ok(())
    }
}

/// Writes picture `n` into all files, or into none if one of them has no room: they must stay equally long
/// and show the same moment at the same time. Returns whether it was written.
fn write_frames<'a>(files: impl Iterator<Item = (&'a Writer, &'a Converter)>, n: u64, fps: u32) -> Res<bool> {
    let mut list = Vec::new();
    for (writer, conv) in files {
        let Some(sample) = writer.room()? else { return Ok(false) };
        list.push((writer, conv, sample));
    }
    for (writer, conv, sample) in list {
        writer.write_frame_into(sample, conv, n, fps)?;
    }
    Ok(true)
}

/// Tries out in memory whether the graphics card can write all these videos at the same time and fast enough.
/// Takes about two seconds.
pub fn try_writing(specs: &[VideoSpec], graphics: Option<&str>) -> Trial {
    match writing_speed(specs, graphics) {
        // A picture left out now and then is better than no recording.
        Ok(speed) if speed >= specs.first().map_or(60, |s| s.fps) as f64 => Trial::Works,
        Ok(_) => Trial::TooSlow,
        // Many cards limit the number of videos.
        Err(_) => Trial::TooMany,
    }
}

/// Pictures per second with all these videos at the same time. Stops early if it is clearly too slow.
fn writing_speed(specs: &[VideoSpec], graphics: Option<&str>) -> Res<f64> {
    const WARM_UP: u64 = 30;
    const FRAMES: u64 = 90;
    const PATIENCE: Duration = Duration::from_secs(8);
    let _rt = Runtime::new()?;
    let gpu = Gpu::new(graphics)?;
    let begin = Instant::now();
    let mut files = Vec::new();
    for spec in specs {
        if begin.elapsed() > PATIENCE {
            return Ok(0.0);
        }
        let (w, h) = spec.size;
        let picture = gpu.texture(w, h)?;
        gpu.upload(&picture, w as usize, h as usize, &like_a_desktop(w as usize, h as usize));
        let conv = Converter::new(&gpu, &picture, (w, h), [0, 0, w, h], (w, h), spec.fps, Colors::Video)?;
        files.push((Writer::new(&gpu, None, *spec, true, 1).ctx("Cannot start the video encoder")?, conv));
    }
    let fps = specs.first().map_or(60, |s| s.fps);
    let per_frame = (audio::RATE / fps) as u64;
    let silence = vec![0; per_frame as usize * audio::BLOCK];
    let limit = Duration::from_secs_f64(FRAMES as f64 / fps as f64 * 1.3);
    let mut warm = None;
    let mut n = 0;
    while n < WARM_UP + FRAMES {
        if n == WARM_UP {
            warm.get_or_insert_with(Instant::now);
        }
        if begin.elapsed() > PATIENCE || warm.is_some_and(|t| t.elapsed() > limit) {
            break;
        }
        if write_frames(files.iter().map(|(w, c)| (w, c)), n, fps)? {
            for (w, _) in &files {
                write_pcm(&w.sink, w.audio[0], n * per_frame, &silence).ctx("Cannot write the audio")?;
            }
            n += 1;
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let speed = warm.map_or(0.0, |t| (n - WARM_UP) as f64 / t.elapsed().as_secs_f64());
    // Some cards report only at the end that there were too many.
    for (w, _) in files {
        unsafe { w.sink.Finalize() }.ctx("Cannot finish the video file")?;
    }
    Ok(speed)
}

/// Mostly plain, with some areas full of detail, so that the encoder has as much to do as with a real display.
fn like_a_desktop(w: usize, h: usize) -> Vec<u8> {
    let detail: Vec<u8> = (0..w + h).flat_map(|i| [(i * 37 % 251) as u8, (i / 7 * 29 % 251) as u8, (i / 31 * 83 % 251) as u8, 255]).collect();
    let plain = [200, 170, 140, 255].repeat(w);
    (0..h).flat_map(|y| if y * 8 / h % 4 == 1 { &detail[y * 4..][..w * 4] } else { &plain[..] }.iter().copied()).collect()
}

/// The boxes in a part of an MP4: name and content. Nothing if the file is damaged.
fn boxes(mut data: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    let mut out = Vec::new();
    while data.len() >= 8 {
        let (mut head, mut size) = (8, u32::from_be_bytes(data[..4].try_into().ok()?) as usize);
        match size {
            0 => size = data.len(),
            1 => (head, size) = (16, u64::from_be_bytes(data.get(8..16)?.try_into().ok()?) as usize),
            _ => {}
        }
        out.push((&data[4..8], data.get(head..size)?));
        data = &data[size..];
    }
    Some(out)
}

/// Windows and its media player play the last audio track of a file, most others the first one. So that
/// both have all the sound, the first one is listed again at the end. The new entry refers to the same
/// sound, so the file hardly grows.
fn repeat_first_track(path: &Path) -> std::io::Result<()> {
    let damaged = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    // Only the index is read, the video can be larger than the memory.
    let (mut at, mut index) = (0, None);
    while at < length {
        let mut head = [0; 16];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut head[..8])?;
        let size = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            1 => {
                file.read_exact(&mut head[8..])?;
                u64::from_be_bytes(head[8..].try_into().map_err(|_| damaged())?)
            }
            n => n as u64,
        };
        // Size 0 means up to the end, then nothing can follow.
        if size < 8 || size > length - at {
            return Err(damaged());
        }
        if &head[4..8] == b"moov" {
            index = Some((at, size));
        }
        at += size;
    }
    let (at, size) = index.filter(|(_, size)| *size < 1 << 30).ok_or_else(damaged)?;
    let mut old = vec![0; size as usize];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut old)?;
    let new = with_first_track_again(&old).ok_or_else(damaged)?;
    // The old index stays valid until the new one is completely written.
    file.seek(SeekFrom::Start(length))?;
    if let Err(e) = file.write_all(&new).and_then(|_| file.sync_data()) {
        let _ = file.set_len(length);
        return Err(e);
    }
    file.seek(SeekFrom::Start(at + 4))?;
    file.write_all(b"free")
}

/// The index of an MP4 (box `moov`) with its first audio track once more after the last track.
fn with_first_track_again(index: &[u8]) -> Option<Vec<u8>> {
    // Only the normal head with 32 bits for the size.
    let content = index.get(8..).filter(|_| index[..4] == (index.len() as u32).to_be_bytes())?;
    let find = |data, name: &[u8]| Some(boxes(data)?.into_iter().find(|b| b.0 == name)?.1);
    let offset = |part: &[u8]| part.as_ptr() as usize - index.as_ptr() as usize;
    let tracks: Vec<&[u8]> = boxes(content)?.into_iter().filter(|b| b.0 == b"trak").map(|b| b.1).collect();
    let first = tracks.iter().find(|t| find(find(t, b"mdia").unwrap_or_default(), b"hdlr").and_then(|h| h.get(8..12)) == Some(b"soun"))?;
    let end = tracks.last().map(|t| offset(t) + t.len())?;
    let mut again = index[offset(first) - 8..offset(first) + first.len()].to_vec();
    if again[..4] != (again.len() as u32).to_be_bytes() {
        return None;
    }
    // Every track has its own number, and the header says which one is free.
    let head = find(content, b"mvhd")?;
    let next = offset(head) + head.len().checked_sub(4)?;
    let id = u32::from_be_bytes(index[next..next + 4].try_into().ok()?);
    let track_head = find(first, b"tkhd")?;
    let id_at = 8 + offset(track_head) - offset(first) + if *track_head.first()? == 1 { 20 } else { 12 };
    again.get_mut(id_at..id_at + 4)?.copy_from_slice(&id.to_be_bytes());
    let mut new = index.to_vec();
    new[next..next + 4].copy_from_slice(&id.checked_add(1)?.to_be_bytes());
    new.splice(end..end, again);
    let size = u32::try_from(new.len()).ok()?;
    new[..4].copy_from_slice(&size.to_be_bytes());
    Some(new)
}

/// Switches for a running recording.
#[derive(Default)]
pub struct Control {
    pub stop: AtomicBool,
    pub pause: AtomicBool,
    /// Changed settings, until the recording has taken them over.
    pub update: Mutex<Option<SessionConfig>>,
    /// Changed volumes, also until they are taken over.
    pub volumes: Mutex<Option<Volumes>>,
    /// How loud everything is; `None` before the first frame.
    pub levels: Arc<Mutex<Option<Levels>>>,
}

enum Sounding {
    Off,
    /// Opening a device takes a moment; the picture must not wait for it.
    Opening(Receiver<Res<Recorder>>),
    On(Recorder),
    Failed(String),
}

/// Result of a check which processes may be heard.
#[derive(Clone)]
struct Check {
    /// Position in the video when the check began, in frames. Sound up to here is confirmed.
    until: u64,
    /// `None`: Windows cannot separate sound by app.
    programs: Option<Vec<Program>>,
    /// What is heard of each app in the video.
    apps: BTreeMap<String, AppSound>,
}

/// Checks again and again in the background which processes may be heard. Ends when dropped.
struct Watch {
    latest: Arc<Mutex<Option<Check>>>,
    _stop: Sender<()>,
}

impl Watch {
    const PAUSE: Duration = Duration::from_millis(200);

    fn start(filter: Arc<Filter>, clock: Arc<Clock>) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let (stop, stopped) = channel();
        let out = latest.clone();
        std::thread::spawn(move || {
            let _com = audio::ComMta::new();
            let separate = audio::can_separate_apps();
            let mut before = Vec::new();
            loop {
                // First the time, then the check: later sound is not confirmed yet.
                let until = frames(&clock);
                let (mut programs, apps) = separate.then(|| filter.listen()).unzip();
                if let Some(now) = &mut programs {
                    settle(&before, now, until);
                    before.clone_from(now);
                }
                *out.lock().unwrap() = Some(Check { until, programs, apps: apps.unwrap_or_default() });
                if !separate || stopped.recv_timeout(Self::PAUSE) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { latest, _stop: stop }
    }
}

/// Current position in the video, in frames of the audio track.
fn frames(clock: &Clock) -> u64 {
    clock.position(Instant::now()).map_or(0, |p| (p * audio::RATE as f64) as u64)
}

/// One sound source of the recording.
struct Track {
    id: usize,
    input: Input,
    state: Sounding,
    /// Sound of an app that no check has confirmed yet.
    held: VecDeque<Packet>,
}

/// All sound sources, mixed to one track and on request also to separate ones. Most players and platforms
/// use only the first track.
pub struct Sound {
    tracks: Vec<Track>,
    next_id: usize,
    pub mixer: Mixer,
    clock: Arc<Clock>,
    filter: Arc<Filter>,
    volumes: Volumes,
    microphone: Option<Input>,
    /// Record everything the PC plays.
    everything: bool,
    /// Record only the apps in the video.
    watch: Option<Watch>,
    check: Option<Check>,
    /// Sources that are just being closed.
    closing: Vec<JoinHandle<()>>,
    /// Gets the sound of every app.
    files: Option<AppFiles>,
}

impl Sound {
    /// Does not wait for the devices; they join as soon as they are ready.
    pub fn new(cfg: &SoundConfig, clock: &Arc<Clock>, filter: &Arc<Filter>) -> Self {
        let mut s = Self {
            tracks: Vec::new(),
            next_id: 0,
            mixer: Mixer::new(),
            clock: clock.clone(),
            filter: filter.clone(),
            volumes: cfg.volumes.clone(),
            microphone: None,
            everything: false,
            watch: None,
            check: None,
            closing: Vec::new(),
            files: None,
        };
        s.change(cfg);
        s
    }

    #[cfg(test)]
    fn open(cfg: &SoundConfig, clock: &Arc<Clock>, filter: &Arc<Filter>) -> Res<Self> {
        Self::open_for(cfg, clock, filter, false)
    }

    /// Before the recording: waits for the devices and reports errors. `files`: every app gets one of its own.
    fn open_for(cfg: &SoundConfig, clock: &Arc<Clock>, filter: &Arc<Filter>, files: bool) -> Res<Self> {
        let mut s = Self::new(cfg, clock, filter);
        s.mixer.files = files;
        let begin = Instant::now();
        loop {
            s.follow();
            s.poll();
            let app = |t: &Track| matches!(t.input, Input::App(_));
            // A single app is no reason to give up or to wait for long.
            if let Some(e) = s.tracks.iter().filter(|t| !app(t)).find_map(|t| t.error()) {
                return Err(e);
            }
            let late = begin.elapsed() > Duration::from_secs(5);
            let opening = s.tracks.iter().any(|t| matches!(t.state, Sounding::Opening(_)) && !(app(t) && late));
            if !opening && (s.watch.is_none() || s.check.is_some() || late) {
                return Ok(s);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Only changes how loud the sources are mixed; none of them is opened again.
    pub fn set_volumes(&mut self, volumes: Volumes) {
        self.volumes = volumes;
    }

    /// Takes over the settings, also while recording. The volumes come through `set_volumes`.
    pub fn change(&mut self, cfg: &SoundConfig) {
        self.microphone = cfg.microphone.clone().map(Input::Microphone);
        self.everything = cfg.system_audio && cfg.sound_from == SoundFrom::All;
        let by_app = cfg.system_audio && cfg.sound_from == SoundFrom::Apps;
        if by_app != self.watch.is_some() {
            self.watch = by_app.then(|| Watch::start(self.filter.clone(), self.clock.clone()));
            self.check = None;
        }
        self.update_tracks(true);
    }

    /// Takes over the latest check: apps that were started or closed.
    fn follow(&mut self) {
        if let Some(w) = &self.watch {
            let latest = w.latest.lock().unwrap().clone();
            self.check = latest;
        }
        self.update_tracks(true);
    }

    fn wanted(&self) -> Vec<Input> {
        let mut out: Vec<Input> = self.microphone.iter().cloned().collect();
        match &self.check {
            Some(Check { programs: Some(list), .. }) => {
                // An app inside of another one is needed only for its own file.
                out.extend(list.iter().filter(|p| p.within.is_none() || self.mixer.files).cloned().map(Input::App))
            }
            Some(Check { programs: None, .. }) => out.push(Input::System),
            None if self.everything => out.push(Input::System),
            None => {}
        }
        out
    }

    /// Opens and closes sources until they match the settings.
    fn update_tracks(&mut self, open: bool) {
        let wanted = self.wanted();
        let mixer = &mut self.mixer;
        for t in self.tracks.extract_if(.., |t| !wanted.contains(&t.input)) {
            mixer.stop(t.id);
            // Closing takes a moment; the picture must not wait for it.
            self.closing.push(std::thread::spawn(move || t.close()));
        }
        self.closing.retain(|t| !t.is_finished());
        for input in wanted.into_iter().filter(|_| open) {
            if let Some(t) = self.tracks.iter_mut().find(|t| t.input == input) {
                // Perhaps the process belongs to another app by now.
                t.input = input;
                continue;
            }
            let (tx, rx) = channel();
            let (clock, i) = (self.clock.clone(), input.clone());
            std::thread::spawn(move || {
                let mut result = Recorder::open(i.clone(), clock.clone());
                // An app that is just starting or closing may need another try.
                for _ in 0..2 {
                    if result.is_ok() || !matches!(i, Input::App(_)) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(400));
                    result = Recorder::open(i.clone(), clock.clone());
                }
                tx.send(result)
            });
            self.tracks.push(Track { id: self.next_id, input, state: Sounding::Opening(rx), held: VecDeque::new() });
            self.next_id += 1;
        }
    }

    /// Fetches devices that are ready by now.
    fn poll(&mut self) {
        for t in &mut self.tracks {
            if let Sounding::Opening(rx) = &t.state {
                match rx.try_recv() {
                    Ok(Ok(r)) => {
                        self.mixer.start(t.id);
                        t.state = Sounding::On(r);
                    }
                    Ok(Err(e)) => t.state = Sounding::Failed(e),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => t.state = Sounding::Failed("Cannot open the audio device.".into()),
                }
            }
        }
    }

    pub fn error(&self) -> Option<String> {
        self.tracks.iter().filter(|t| t.only_for_file().is_none()).find_map(Track::error)
    }

    /// Problems that concern only the files of the apps.
    fn file_hint(&self) -> Option<String> {
        let failed = self.tracks.iter().filter(|t| matches!(t.state, Sounding::Failed(_))).find_map(Track::only_for_file);
        failed.map(|name| format!("Cannot record {name} by itself. Its sound is only in the video.")).or_else(|| self.files.as_ref()?.problem())
    }

    fn hint(&self) -> Option<&'static str> {
        matches!(self.check, Some(Check { programs: None, .. })).then_some(ALL_SOUND_HINT)
    }

    /// The next part of the tracks; with `rest` everything that is left.
    pub fn next(&mut self, rest: bool) -> Option<Block> {
        if !rest {
            self.follow();
            self.poll();
        }
        let confirmed = self.check.as_ref().map_or(0, |c| c.until);
        for t in &mut self.tracks {
            let Sounding::On(r) = &t.state else { continue };
            let channel = match &t.input {
                Input::Microphone(_) => Channel::Microphone,
                Input::System => Channel::Pc,
                Input::App(p) => Channel::App(p.app.clone()),
            };
            let (within, own_from) = match &t.input {
                Input::App(p) => (p.within.clone(), p.own_from),
                _ => (None, Some(0)),
            };
            self.mixer.set_channel(t.id, channel.clone());
            self.mixer.set_within(t.id, within);
            t.held.extend(r.packets.try_iter());
            let until = if matches!(t.input, Input::App(_)) { confirmed } else { u64::MAX };
            while let Some(p) = t.held.pop_front_if(|p| p.end() <= until) {
                self.mixer.add(t.id, &p);
                self.mixer.assign(t.id, own_from.filter(|from| p.start >= *from).map(|_| channel.clone()));
            }
        }
        self.mixer.set_volumes(&self.volumes);
        self.mixer.take(rest, frames(&self.clock))
    }

    /// How loud everything is right now. Sound that no check has confirmed is not part of it.
    pub fn levels(&self) -> Levels {
        // Long enough for the next check to be finished.
        const LATER: u64 = audio::RATE as u64 * 2 / 5;
        let at = frames(&self.clock).saturating_sub(LATER);
        levels_of(&self.mixer, self.check.iter().flat_map(|c| &c.apps), at, self.hint().is_some())
    }

    /// Returns only after every device is closed.
    pub fn close(mut self) {
        self.watch = None;
        for t in self.tracks.drain(..) {
            self.closing.push(std::thread::spawn(move || t.close()));
        }
        for t in self.closing {
            let _ = t.join();
        }
    }

    /// The same sound for every file.
    fn write<'a>(&mut self, mut writers: impl Iterator<Item = &'a Writer>, rest: bool) -> Res<()> {
        let Some(mut p) = self.next(rest) else { return Ok(()) };
        if let Some(f) = &self.files {
            f.write(p.start, p.end(), std::mem::take(&mut p.parts));
        }
        writers.try_for_each(|w| w.write_audio(&p))
    }

    fn finish(&mut self) {
        for t in &mut self.tracks {
            match &mut t.state {
                Sounding::On(r) => r.finish(),
                state => *state = Sounding::Off,
            }
        }
        // One last check confirms the end of the recording.
        if let Some(w) = self.watch.take() {
            self.check = w.latest.lock().unwrap().clone().or(self.check.take());
        }
        if let Some(Check { until, programs: Some(list), .. }) = &mut self.check {
            let mut now = self.filter.audible();
            settle(list, &mut now, u64::MAX);
            (*until, *list) = (u64::MAX, now);
            self.update_tracks(false);
        }
    }
}

/// `at`: position in the track of the mixer.
pub fn levels_of<'a>(mixer: &Mixer, apps: impl Iterator<Item = (&'a String, &'a AppSound)>, at: u64, all_sound: bool) -> Levels {
    let level = |c: Channel| mixer.level(&c, at);
    Levels {
        mix: level(Channel::Mix),
        microphone: level(Channel::Microphone),
        pc: level(Channel::Pc),
        apps: apps.map(|(id, state)| (id.clone(), (state.clone(), level(Channel::App(id.clone()))))).collect(),
        all_sound,
    }
}

impl Track {
    /// Also waits for a device that is still being opened.
    fn close(self) {
        if let Sounding::Opening(rx) = &self.state {
            drop(rx.recv());
        }
    }

    /// Name of the app if it is heard as part of another one already.
    fn only_for_file(&self) -> Option<&str> {
        match &self.input {
            Input::App(p) if p.within.is_some() => Some(&p.name),
            _ => None,
        }
    }

    fn error(&self) -> Option<String> {
        match (&self.state, &self.input) {
            (Sounding::Failed(_), Input::App(p)) => Some(format!("Cannot record the sound of {}", p.name)),
            (Sounding::Failed(e), _) => Some(e.clone()),
            _ => None,
        }
    }
}

/// One file while it is being recorded.
struct Film {
    /// Without it, the only display goes straight to the encoder: no webcam and no border.
    composer: Option<Composer>,
    conv: Converter,
    writer: Writer,
}

impl Film {
    fn compose(gpu: &Gpu, screens: &[Screen], video: &Video) -> Res<(Converter, Composer)> {
        let pictures: Vec<_> = video.displays.iter().map(|&i| (&screens[i].clean, screens[i].source.size)).collect();
        let composer = Composer::new(gpu, &pictures, video)?;
        Ok((composer.converter(gpu)?, composer))
    }

    /// `webcam`: it is switched on and in this video. `separate`: only one file needs the .m4a files next to it.
    fn open(gpu: &Gpu, path: &Path, screens: &[Screen], video: &Video, webcam: bool, separate: bool, inside: bool) -> Res<Self> {
        let (conv, composer) = if video.displays.len() > 1 || webcam || !video.layout.covers() {
            let (conv, composer) = Self::compose(gpu, screens, video)?;
            (conv, Some(composer))
        } else {
            let s = &screens[video.displays[0]];
            (Converter::new(gpu, &s.clean, s.source.size, video.layout.places[0].src, video.layout.out, video.spec.fps, Colors::Video)?, None)
        };
        let writer = Writer::start(gpu, path, video.spec, separate, inside).ctx("Cannot start the video encoder")?;
        Ok(Self { composer, conv, writer })
    }
}

/// "Name.mp4", or all names if there are several.
fn names(paths: &[PathBuf]) -> String {
    match paths {
        [one] => one.display().to_string(),
        _ => paths.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy()).collect::<Vec<_>>().join(", "),
    }
}

/// Records all videos of `cfg` into the files of `cfg.output`. Returns what the user should know about the
/// audio files next to them.
pub fn record(
    cfg: &SessionConfig,
    filter: &Arc<Filter>,
    webcam: &LiveWebcam,
    control: &Control,
    progress: &Mutex<Progress>,
    watch: &Lookout,
) -> Res<Option<String>> {
    let _rt = Runtime::new()?;
    let gpu = Gpu::new(cfg.graphics.as_deref())?;
    let mut screens = cfg.displays.iter().map(|d| Screen::open(&gpu, &d.monitor, cfg.cursor)).collect::<Res<Vec<_>>>()?;
    for s in &mut screens {
        // Before the first picture: this takes a moment, and an area can also be added later. Without any area
        // nothing depends on it yet.
        if let Err(e) = s.prepare(&gpu)
            && !cfg.areas.is_empty()
        {
            return Err(format!("The blur areas cannot be drawn, so nothing was recorded. {e}"));
        }
    }
    let several = screens.len() > 1;
    let mut videos = cfg.videos.clone();
    let clock = Arc::new(Clock::default());
    let mut sound = Sound::open_for(&cfg.sound, &clock, filter, cfg.every_app)?;
    sound.mixer.separate = cfg.separate_tracks;
    let remove = || {
        for p in &cfg.output {
            let _ = std::fs::remove_file(p);
            if cfg.separate_tracks {
                side_files(p).iter().for_each(|p| drop(std::fs::remove_file(p)));
            }
        }
    };
    let inside = cfg.separate_tracks && can_separate_tracks();
    // Which display the webcam is on. It can be dragged to another one at any time.
    let home = {
        let ids: Vec<String> = screens.iter().map(|s| s.id.clone()).collect();
        move |w: &Webcam| w.home(ids.iter().map(|id| id.as_str()))
    };
    let shown = webcam.get();
    let mut films = Vec::new();
    for (i, (video, path)) in cfg.videos.iter().zip(&cfg.output).enumerate() {
        // The sound is the same in every file. If it needs files next to it, once is enough.
        match Film::open(&gpu, path, &screens, video, shown.on && video.place_of(home(&shown)).is_some(), cfg.separate_tracks && (inside || i == 0), inside) {
            Ok(f) => films.push(f),
            Err(e) => {
                drop(films);
                remove();
                return Err(e);
            }
        }
    }

    if cfg.every_app {
        let names = cfg.apps.iter().map(|a| (a.id.clone(), a.name.clone())).collect();
        sound.files = Some(AppFiles::start(audio_folder(&cfg.output), names));
    }

    let opened = Instant::now();
    let mut started = false;
    let mut measured = Instant::now();
    let mut n = 0u64;
    let mut result = Ok(());

    while !control.stop.load(Ordering::Relaxed) {
        if let Some(new) = control.update.lock().unwrap().take() {
            screens.iter().for_each(|s| s.source.show_cursor(new.cursor));
            sound.change(&new.sound);
            for ((film, old), new) in films.iter().zip(&videos).zip(&new.videos) {
                if let (Some(c), Some(img)) = (&film.composer, &new.background)
                    && !old.background.as_ref().is_some_and(|old| Arc::ptr_eq(old, img))
                {
                    c.set_background(&gpu, img);
                }
            }
            videos = new.videos;
        }
        if let Some(v) = control.volumes.lock().unwrap().take() {
            sound.set_volumes(v);
        }
        // Order matters: fetch the frames of all displays first, then check whether they were clean.
        let fetched: Vec<Res<Option<Instant>>> = screens.iter().map(|s| if s.gone { Ok(None) } else { s.source.latest(&gpu, &s.latest) }).collect();
        let now = Instant::now();
        let certain: Vec<bool> = screens.iter_mut().map(|s| s.locate(now)).collect();
        let areas: Vec<RECT> = screens.iter().map(|s| s.area).collect();
        let mut note = None;
        let checked = fetched.into_iter().zip(certain).zip(filter.offenders(&areas));
        watch.check();
        for (s, ((new, certain), offender)) in screens.iter_mut().zip(checked) {
            match new {
                Ok(new) => s.pending = new.or(s.pending),
                // A display that was just unplugged is no reason to stop.
                Err(e) if certain => result = Err(e),
                Err(_) => {}
            }
            if certain {
                note = note.or(s.accept(&gpu, now, offender, several, watch));
            } else if s.gone {
                note = note.or(Some(format!("{} is not connected any more. Its last picture stays in the video.", s.name)));
            }
        }
        if result.is_err() {
            break;
        }
        if !screens.iter().all(|s| s.has_clean) {
            if opened.elapsed() > Duration::from_secs(8) {
                result = Err(note.unwrap_or_else(|| {
                    let name = screens.iter().find(|s| !s.has_clean).filter(|_| several).map_or("this display", |s| &s.name);
                    format!("Windows does not provide a picture of {name}.")
                }));
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let mut picture = None;
        let place = webcam.get();
        if place.on {
            match (webcam.error(), webcam.frame()) {
                (Some(e), _) if !started => {
                    result = Err(e);
                    break;
                }
                // Keep recording without the webcam if it gets unplugged.
                (Some(e), _) => note = note.or(Some(e)),
                (None, Some(f)) => picture = Some((place, f)),
                // Switched on while recording: it appears as soon as it is ready.
                (None, None) if started => {}
                (None, None) if opened.elapsed() > Duration::from_secs(12) => {
                    result = Err("The webcam does not deliver a picture.".into());
                    break;
                }
                (None, None) => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            }
        }
        // While paused, display and filter keep running so that the first frame afterwards is clean.
        let paused = control.pause.load(Ordering::Relaxed);
        if paused {
            clock.pause(now);
        } else {
            clock.run(now);
            started = true;
            let changed: Vec<bool> = screens.iter_mut().map(|s| std::mem::take(&mut s.changed)).collect();
            let drawn = films.iter_mut().zip(&videos).try_for_each(|(film, video)| {
                let picture = picture.as_ref().and_then(|(w, f)| Some((video.place_of(home(w))?, w, f)));
                if picture.is_some() && film.composer.is_none() {
                    let (conv, composer) = Film::compose(&gpu, &screens, video)?;
                    (film.conv, film.composer) = (conv, Some(composer));
                }
                let changed: Vec<bool> = video.displays.iter().map(|&i| changed[i]).collect();
                film.composer.as_mut().map_or(Ok(()), |c| c.run(&gpu, &changed, picture))
            });
            if let Err(e) = drawn.and_then(|_| write_frames(films.iter().map(|f| (&f.writer, &f.conv)), n, cfg.fps)) {
                result = Err(e);
                break;
            }
        }
        if let Err(e) = sound.write(films.iter().map(|f| &f.writer), false) {
            result = Err(e);
            break;
        }
        // The control window does not show them more often.
        if measured.elapsed() > Duration::from_millis(30) {
            measured = Instant::now();
            *control.levels.lock().unwrap() = Some(sound.levels());
        }
        let position = clock.position(Instant::now()).unwrap_or(0.0);
        let writing = films.iter().find_map(|f| f.writer.hint.get());
        let hints: Vec<String> = [sound.hint(), writing].into_iter().flatten().map(String::from).chain(sound.file_hint()).collect();
        let hint = (!hints.is_empty()).then(|| hints.join(" "));
        *progress.lock().unwrap() = Progress { seconds: position as u64, paused, note: note.or_else(|| sound.error()), hint };
        if paused {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        // Constant frame rate: skip missed ticks instead of catching up.
        n = (n + 1).max((position * cfg.fps as f64) as u64);
        if let Some(wait) = clock.due(n as f64 / cfg.fps as f64).and_then(|t| t.checked_duration_since(Instant::now())) {
            std::thread::sleep(wait);
        }
    }

    // Sound ends together with the picture.
    clock.pause(Instant::now());
    sound.finish();
    if started {
        let _ = sound.write(films.iter().map(|f| &f.writer), true);
    }
    drop(screens);
    if !started {
        // Without a single frame there is no usable file.
        if let Some(f) = sound.files.take() {
            f.discard();
        }
        drop(films);
        remove();
        return result.and(Err("The recording was stopped before the first frame arrived.".into()));
    }
    // They are finished in the background meanwhile.
    let mut files = sound.files.take();
    files.iter_mut().for_each(AppFiles::end);
    // Each file is finished, even if there is a problem with another one.
    let done = films.into_iter().zip(&cfg.output).map(|(f, path)| f.writer.finish(path)).fold(Ok(()), |all: Res<()>, one| all.and(one));
    let problem = files.and_then(AppFiles::finish);
    match (result, done) {
        (Err(e), Ok(())) => Err(format!("{e}. What was recorded until then is in {}.", names(&cfg.output))),
        (Err(e), Err(_)) | (Ok(()), Err(e)) => Err(e),
        (Ok(()), Ok(())) => Ok(problem),
    }
}

/// These tests need a graphics card and an audio output: `cargo test -- --ignored`
#[cfg(test)]
mod tests {
    use super::audio::tests::Player;
    use super::*;
    use crate::model::*;

    fn config(format: Format, fit: Fit) -> SessionConfig {
        let display = (1920, 1080);
        let out = format.size().unwrap_or(display);
        SessionConfig {
            displays: vec![StageDisplay { monitor: MonitorInfo { x: 0, y: 0, w: 1920, h: 1080, scale: 1.0, ..Default::default() }, wallpaper: Default::default(), gone: false }],
            label_dark: false,
            label_shadow: false,
            apps: Vec::new(),
            taskbar: false,
            dark_taskbar: false,
            cursor: false,
            hide_notifications: false,
            sound: SoundConfig { microphone: None, system_audio: true, sound_from: SoundFrom::All, volumes: Volumes::default() },
            separate_tracks: false,
            every_app: false,
            webcam: Webcam::default(),
            videos: vec![Video {
                displays: vec![0],
                layout: VideoLayout::single(FrameLayout::new(display, out, fit, 0.0), out),
                background: Some(Arc::new(image::RgbaImage::from_pixel(out.0, out.1, image::Rgba([0, 0, 200, 255])))),
                spec: VideoSpec { size: out, fps: 60, bitrate: 8_000_000 },
            }],
            fps: 60,
            graphics: None,
            shortcuts: Vec::new(),
            places: Default::default(),
            areas: Vec::new(),
            output: Vec::new(),
        }
    }

    fn nothing_covered() -> Arc<Lookout> {
        Lookout::new(Arc::new(Filter::new(&[])), Vec::new(), std::iter::empty(), Vec::new())
    }

    impl Writer {
        fn write_frame(&self, conv: &Converter, n: u64, fps: u32) -> Res<bool> {
            write_frames([(self, conv)].into_iter(), n, fps)
        }
    }

    /// Left half green, right half red.
    fn display(gpu: &Gpu) -> ID3D11Texture2D {
        let t = gpu.texture(1920, 1080).unwrap();
        let px: Vec<u8> = (0..1920 * 1080).flat_map(|i| if i % 1920 < 960 { [0, 200, 0, 255] } else { [0, 0, 200, 255] }).collect();
        gpu.upload(&t, 1920, 1080, &px);
        t
    }

    fn frame(number: u64) -> CameraFrame {
        CameraFrame { w: 1280, h: 720, bgra: Arc::new([200, 0, 200, 0].repeat(1280 * 720)), number }
    }

    /// Color of one pixel as RGB.
    fn pixel(gpu: &Gpu, t: &ID3D11Texture2D, x: u32, y: u32) -> [u8; 3] {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut copy = None;
            gpu.device.CreateTexture2D(&d, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            gpu.context.CopyResource(&copy, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let p = std::slice::from_raw_parts((m.pData as *const u8).add((y * m.RowPitch + x * 4) as usize), 3);
            let rgb = [p[2], p[1], p[0]];
            gpu.context.Unmap(&copy, 0);
            rgb
        }
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6)
    }

    /// All pixels of a part as RGB.
    fn pixels(gpu: &Gpu, t: &ID3D11Texture2D, [x, y, w, h]: [i32; 4]) -> Vec<[u8; 3]> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags, d.MiscFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
            let mut copy = None;
            gpu.device.CreateTexture2D(&d, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            gpu.context.CopyResource(&copy, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let all = std::slice::from_raw_parts(m.pData as *const u8, (m.RowPitch * d.Height) as usize);
            let at = |x: i32, y: i32| (y as u32 * m.RowPitch + x as u32 * 4) as usize;
            let list = (y..y + h).flat_map(|y| (x..x + w).map(move |x| (x, y))).map(|(x, y)| [all[at(x, y) + 2], all[at(x, y) + 1], all[at(x, y)]]).collect();
            gpu.context.Unmap(&copy, 0);
            list
        }
    }

    /// Real writing of Windows, lines below each other.
    fn writing(gpu: &Gpu, t: &ID3D11Texture2D, lines: &[&str], height: i32, ink: u32, ground: u32) {
        use windows::Win32::Graphics::Gdi::*;
        let (w, h) = (800, 400);
        unsafe {
            let dc = CreateCompatibleDC(None);
            let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &BITMAPINFO { bmiHeader: head, ..Default::default() }, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(dc, bmp.into());
            let brush = CreateSolidBrush(COLORREF(ground));
            FillRect(dc, &RECT { left: 0, top: 0, right: w, bottom: h }, brush);
            let font = CreateFontW(-height, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, windows::core::w!("Segoe UI"));
            let before = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(ink));
            for (i, l) in lines.iter().enumerate() {
                let _ = TextOutW(dc, 60, 60 + i as i32 * height * 3 / 2, &l.encode_utf16().collect::<Vec<_>>());
            }
            let _ = GdiFlush();
            gpu.upload(t, w as usize, h as usize, std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize));
            SelectObject(dc, before);
            SelectObject(dc, old);
            let _ = (DeleteObject(font.into()), DeleteObject(brush.into()), DeleteObject(bmp.into()), DeleteDC(dc));
        }
    }

    #[test]
    #[ignore]
    fn writing_below_an_area_cannot_be_told_apart() {
        let gpu = Gpu::new(None).unwrap();
        let t = gpu.texture(800, 400).unwrap();
        let veil = Veil::new(&gpu, &t, (800, 400)).unwrap();
        let rect = [40, 50, 520, 150];
        let texts = [["Account 4711 0815 2342", "Password: correct horse"], ["Account 9999 1111 8888", "Password: MMMWWW illlij"], ["iiiii lllll ..... ,,,,", "WWWWW MMMMM @@@@@ #####"]];
        let mut most = 0;
        for (ink, ground) in [(0, 0xFFFFFF), (0xE0E0E0, 0x1E1E1E), (0x606060, 0xF3F3F3), (0xD07000, 0xFFFFFF), (0xFFFFFF, 0xB06020), (0x202020, 0x909090), (0xB0B0B0, 0x404040)] {
            for (height, scale) in [(12, 1.0), (16, 1.0), (24, 1.0), (24, 1.5), (32, 2.0)] {
                for count in [1, 2] {
                    let look = |cover| texts.map(|l| {
                        writing(&gpu, &t, &l[..count], height, ink, ground);
                        let patch = Patch { cover, rect, parts: vec![rect], scale };
                        let picture = veil.draw(&gpu, &t, &[patch]).unwrap();
                        // Around it nothing changes.
                        for around in [[0, 0, 800, 50], [0, 200, 800, 200], [560, 50, 240, 150]] {
                            assert_eq!(pixels(&gpu, picture, around), pixels(&gpu, &t, around));
                        }
                        pixels(&gpu, picture, rect)
                    });
                    let [a, b, c] = look(Cover::Solid);
                    assert!(a == b && b == c && a.iter().all(|p| near(*p, [43, 50, 59])), "solid");
                    let [a, b, c] = look(Cover::Blur);
                    let far = |a: &[[u8; 3]], b: &[[u8; 3]]| a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                    let off = far(&a, &b).max(far(&a, &c));
                    if off > 0 {
                        println!("ink {ink:06x} on {ground:06x}, {height} px, scale {scale}, {count} lines: {off}");
                    }
                    most = most.max(off);
                }
            }
        }
        assert_eq!(most, 0, "the texts look different");
    }

    #[test]
    #[ignore]
    fn picture_is_put_together_correctly() {
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let d = display(&gpu);
        let (green, red, blue, pink) = ([0, 200, 0], [200, 0, 0], [0, 0, 200], [200, 0, 200]);
        let webcam = Webcam { on: true, x: 1.0, y: 1.0, size: 0.5, ..Default::default() };

        let cfg = config(Format::TikTok, Fit::Whole);
        let mut c = Composer::new(&gpu, &[(&d, (1920, 1080))], &cfg.videos[0]).unwrap();
        c.run(&gpu, &[true], Some((0, &webcam, &frame(1)))).unwrap();
        for (x, y, want) in [
            (540, 100, blue),
            (540, 652, blue),
            (100, 662, green),
            (1000, 960, red),
            (100, 1270, blue),
            (1070, 1910, pink),
            (545, 1625, pink),
            (530, 1800, blue),
        ] {
            let got = pixel(&gpu, &c.canvas, x, y);
            assert!(near(got, want), "whole {x},{y}: {got:?} instead of {want:?}");
        }
        // Moved and resized while recording, with the same webcam picture.
        for (size, inside, outside) in [(1.0, (5, 5), (5, 615)), (0.25, (265, 145), (275, 5))] {
            let moved = Webcam { x: 0.0, y: 0.0, size, ..webcam.clone() };
            c.run(&gpu, &[true], Some((0, &moved, &frame(1)))).unwrap();
            for (at, want) in [(inside, pink), (outside, blue), ((1070, 1910), blue)] {
                let got = pixel(&gpu, &c.canvas, at.0, at.1);
                assert!(near(got, want), "moved, {size} {at:?}: {got:?} instead of {want:?}");
            }
        }
        // Switched off again: nothing may be left over.
        c.run(&gpu, &[true], None).unwrap();
        assert!(near(pixel(&gpu, &c.canvas, 1070, 1910), blue));
        // Another wallpaper while recording.
        c.set_background(&gpu, &RgbaImage::from_pixel(1080, 1920, image::Rgba([200, 200, 0, 255])));
        c.run(&gpu, &[true], None).unwrap();
        assert!(near(pixel(&gpu, &c.canvas, 1070, 1910), [200, 200, 0]));
        assert!(near(pixel(&gpu, &c.canvas, 100, 662), green));

        // The left part fills the video, so nothing of the red half is visible.
        let mut c = Composer::new(&gpu, &[(&d, (1920, 1080))], &config(Format::TikTok, Fit::Fill).videos[0]).unwrap();
        c.run(&gpu, &[true], None).unwrap();
        for (x, y) in [(2, 2), (1077, 2), (2, 1917), (1077, 1917)] {
            assert!(near(pixel(&gpu, &c.canvas, x, y), green));
        }
    }

    /// The display behind the webcam keeps moving, whatever the webcam looks like and looked like before. With a real
    /// display and moving bars, pictures in memory do not show the mistake. Reads only the last picture, because
    /// reading helps the graphics card to notice a new one.
    #[test]
    #[ignore]
    fn display_keeps_moving_behind_every_outline() {
        super::super::display::use_real_pixels();
        let _rt = Runtime::new().unwrap();
        let m = super::super::monitors().remove(0);
        let _bars = Bars::show(&m);
        std::thread::sleep(Duration::from_millis(500));
        let cfg = {
            let mut cfg = config(Format::Display, Fit::Whole);
            cfg.videos = Settings::default().videos(std::slice::from_ref(&m));
            cfg
        };
        let plain = (Outline::Rectangle, false);
        let mut wrong = Vec::new();
        let changes = [(plain, plain), (plain, (Outline::Circle, false)), ((Outline::Circle, false), plain), ((Outline::Rounded, true), plain), (plain, (Outline::Rectangle, true))];
        // Direct2D also draws areas; this one is at the bottom, where nothing is compared.
        let area = Area::on_display(Cover::Blur, [m.x, m.y + m.h * 3 / 4, m.w / 2, m.h / 8], std::slice::from_ref(&m)).unwrap();
        for ((before, after), areas) in changes.into_iter().flat_map(|c| [(c, Vec::new()), (c, vec![area.clone()])]) {
            let watch = Lookout::new(Arc::new(Filter::new(&[])), areas, std::iter::empty(), vec![m.clone()]);
            let gpu = Gpu::new(None).unwrap();
            let mut screen = [Screen::open(&gpu, &m, false).unwrap()];
            let (conv, mut c) = Film::compose(&gpu, &screen, &cfg.videos[0]).unwrap();
            let file = std::env::temp_dir().join("clean-recorder-test-outline.mp4");
            let writer = Writer::start(&gpu, &file, cfg.videos[0].spec, false, false).unwrap();
            let mut n = 0;
            // Until shortly after the change: some cards notice new pictures again after about 200 ms.
            while n < 12 {
                let s = &mut screen[0];
                s.pending = s.source.latest(&gpu, &s.latest).unwrap().or(s.pending);
                let _ = s.accept(&gpu, Instant::now(), None, false, &watch);
                if s.has_clean {
                    let (outline, mirror) = if n < 4 { before } else { after };
                    let w = Webcam { on: true, outline, mirror, ..Default::default() };
                    c.run(&gpu, &[std::mem::take(&mut s.changed)], Some((0, &w, &frame(1)))).unwrap();
                    write_frames([(&writer, &conv)].into_iter(), n, 60).unwrap();
                    n += 1;
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            let (seen, there) = (picture(&gpu, &c.canvas), picture(&gpu, &screen[0].clean));
            let differ = seen.rows().zip(there.rows()).take(300).flat_map(|(a, b)| a.zip(b)).filter(|(a, b)| a.0[0].abs_diff(b.0[0]) > 40).count();
            println!("{before:?} then {after:?}: {differ} pixels are old");
            if differ > 500 {
                wrong.push((before, after, differ));
            }
            drop(writer);
            let _ = std::fs::remove_file(&file);
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The outline of the webcam, its mirror and its soft edge, measured in the finished picture.
    #[test]
    #[ignore]
    fn webcam_has_the_right_outline() {
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let d = display(&gpu);
        // Left quarter red, right quarter blue, top quarter green, a white block above the middle on the left.
        // The quarters end just inside of the circle, so a squeezed picture has them in other places.
        let camera = |w: usize, h: usize, number| {
            let color = |x: usize, y: usize| match (x * 4 / w, y * 2 / h) {
                _ if y * 4 < h => [0, 200, 0, 0],
                (0, _) => [0, 0, 250, 0],
                (3, _) => [250, 0, 0, 0],
                (1, 0) => [250, 250, 250, 0],
                _ => [120, 120, 120, 0],
            };
            CameraFrame { w, h, bgra: Arc::new((0..h).flat_map(|y| (0..w).flat_map(move |x| color(x, y))).collect()), number }
        };
        let mut number = 0;
        for format in [Format::Display, Format::TikTok] {
            let cfg = config(format, Fit::Whole);
            let layout = &cfg.videos[0].layout;
            let mut c = Composer::new(&gpu, &[(&d, (1920, 1080))], &cfg.videos[0]).unwrap();
            c.run(&gpu, &[true], None).unwrap();
            let empty = picture(&gpu, &c.canvas);
            for (w, h) in [(1280, 720), (720, 1280)] {
                for outline in Outline::ALL {
                    for mirror in [false, true] {
                        number += 1;
                        let webcam = Webcam { on: true, x: 0.3, y: 0.7, size: 0.4, outline, mirror, ..Default::default() };
                        let [x, y, cw, ch] = layout.webcam_rect(0, &webcam, w as f32 / h as f32);
                        c.run(&gpu, &[false], Some((0, &webcam, &camera(w, h, number)))).unwrap();
                        let full = picture(&gpu, &c.canvas);
                        let name = format!("{format:?} {w}x{h} {outline:?} mirror {mirror}");
                        let of = |p: &image::RgbaImage, px: u32, py: u32| { let c = p.get_pixel(px, py).0; [c[0], c[1], c[2]] };
                        let mut soft = 0;
                        // The webcam and a little around it.
                        let near_it = (y.saturating_sub(20)..(y + ch + 20).min(full.height())).flat_map(|py| (x.saturating_sub(20)..(x + cw + 20).min(full.width())).map(move |px| (px, py)));
                        for (px, py) in near_it {
                            let inside = px >= x && py >= y && px < x + cw && py < y + ch;
                            let cover = if inside { outline.coverage(cw as f32, ch as f32, (px - x) as f32 + 0.5, (py - y) as f32 + 0.5, 0.0) } else { 0.0 };
                            // The display behind it is untouched, also in the corners.
                            if cover == 0.0 && !(inside && outline.coverage(cw as f32, ch as f32, (px - x) as f32 + 0.5, (py - y) as f32 + 0.5, -1.0) > 0.0) {
                                assert_eq!(of(&full, px, py), of(&empty, px, py), "{name} {px},{py}");
                            }
                            soft += (cover > 0.2 && cover < 0.8) as u32;
                        }
                        assert_eq!(soft > 20, outline != Outline::Rectangle, "{name}: {soft} soft pixels");
                        // Where the camera shows its white block: left of the middle, right of it in the mirror.
                        // Written down here, so that a mistake in `Webcam::part` is noticed too.
                        let part = match (outline, w > h) {
                            (Outline::Circle, true) => [280, 0, 720, 720],
                            (Outline::Circle, false) => [0, 280, 720, 720],
                            _ => [0, 0, w as u32, h as u32],
                        };
                        assert!((cw as f32 / ch as f32 - part[2] as f32 / part[3] as f32).abs() < 0.02, "{name}: {cw}x{ch}");
                        let at = |u: f32, v: f32| {
                            let u = (u * w as f32 - part[0] as f32) / part[2] as f32;
                            let v = (v * h as f32 - part[1] as f32) / part[3] as f32;
                            let u = if mirror { 1.0 - u } else { u };
                            of(&full, x + (u * cw as f32) as u32, y + (v * ch as f32) as u32)
                        };
                        assert!(near(at(0.4, 0.4), [250, 250, 250]), "{name}: {:?}", at(0.4, 0.4));
                        for (u, v) in [(0.6, 0.4), (0.4, 0.6), (0.6, 0.6)] {
                            assert!(near(at(u, v), [120, 120, 120]), "{name}: {:?}", at(u, v));
                        }
                        for (u, v, want) in [(0.235, 0.45, [250, 0, 0]), (0.265, 0.45, [250, 250, 250]), (0.765, 0.55, [0, 0, 250]), (0.45, 0.235, [0, 200, 0]), (0.45, 0.265, [250, 250, 250])] {
                            assert!(near(at(u, v), want), "{name} {u},{v}: {:?} instead of {want:?}", at(u, v));
                        }
                        // The block ends where it should, so nothing is stretched.
                        assert!(near(at(0.485, 0.4), [250, 250, 250]) && near(at(0.515, 0.4), [120, 120, 120]), "{name}");
                    }
                }
            }
        }
    }

    /// A whole texture as a picture.
    fn picture(gpu: &Gpu, t: &ID3D11Texture2D) -> image::RgbaImage {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut copy = None;
            gpu.device.CreateTexture2D(&d, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            gpu.context.CopyResource(&copy, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let bytes = std::slice::from_raw_parts(m.pData as *const u8, (m.RowPitch * d.Height) as usize);
            let img = image::RgbaImage::from_fn(d.Width, d.Height, |x, y| {
                let p = &bytes[(y * m.RowPitch + x * 4) as usize..][..4];
                image::Rgba([p[2], p[1], p[0], 255])
            });
            gpu.context.Unmap(&copy, 0);
            img
        }
    }

    /// A picture in one color.
    fn plain(gpu: &Gpu, w: u32, h: u32, [r, g, b]: [u8; 3]) -> ID3D11Texture2D {
        let t = gpu.texture(w, h).unwrap();
        gpu.upload(&t, w as usize, h as usize, &[b, g, r, 255].repeat((w * h) as usize));
        t
    }

    /// Three displays of different sizes, exactly where the layout says, and the webcam on the first one.
    #[test]
    #[ignore]
    fn several_displays_are_put_together_as_calculated() {
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let displays: Vec<MonitorInfo> = [(0, 0, 1920, 1080), (-2560, 0, 2560, 1440), (1920, -200, 1080, 1920)]
            .into_iter()
            .map(|(x, y, w, h)| MonitorInfo { x, y, w, h, scale: 1.0, ..Default::default() })
            .collect();
        let colors = [[200, 0, 0], [0, 200, 0], [200, 200, 0]];
        let (blue, pink, white) = ([0, 0, 200], [200, 0, 200], [220, 220, 220]);
        let pictures: Vec<_> = displays.iter().zip(colors).map(|(m, c)| plain(&gpu, m.w as u32, m.h as u32, c)).collect();
        for format in [Format::Display, Format::TikTok, Format::InstagramFeed, Format::Square, Format::YouTube] {
            let mut cfg = config(format, Fit::Whole);
            cfg.videos[0].layout = Settings { format, ..Default::default() }.video_layout(&displays);
            let out = cfg.videos[0].layout.out;
            cfg.videos[0].background = Some(Arc::new(image::RgbaImage::from_pixel(out.0, out.1, image::Rgba([0, 0, 200, 255]))));
            let list: Vec<_> = pictures.iter().zip(&displays).map(|(t, m)| (t, (m.w as u32, m.h as u32))).collect();
            let mut c = Composer::new(&gpu, &list, &cfg.videos[0]).unwrap();
            let webcam = Webcam { on: true, x: 1.0, y: 1.0, size: 0.3, ..Default::default() };
            // First on another display: it must not leave anything behind there.
            c.run(&gpu, &[true; 3], Some((1, &webcam, &frame(1)))).unwrap();
            let [x, y, w, h] = cfg.videos[0].layout.webcam_rect(1, &webcam, 16.0 / 9.0);
            assert!(near(pixel(&gpu, &c.canvas, x + w / 2, y + h / 2), [200, 0, 200]));
            c.run(&gpu, &[true; 3], Some((0, &webcam, &frame(1)))).unwrap();
            let camera = cfg.videos[0].layout.webcam_rect(0, &webcam, 16.0 / 9.0);
            let inside = |r: [u32; 4], x: u32, y: u32| x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3];
            let expected = |x: u32, y: u32| {
                let shown = cfg.videos[0].layout.places.iter().position(|p| inside(p.dst, x, y));
                if inside(camera, x, y) { pink } else { shown.map_or(blue, |i| colors[i]) }
            };
            // Both sides of every edge.
            for [x, y, w, h] in cfg.videos[0].layout.places.iter().map(|p| p.dst).chain([camera]) {
                let (mx, my) = (x + w / 2, y + h / 2);
                for (px, py) in [(x, my), (x.wrapping_sub(1), my), (x + w - 1, my), (x + w, my), (mx, y), (mx, y.wrapping_sub(1)), (mx, y + h - 1), (mx, y + h)] {
                    if px < out.0 && py < out.1 {
                        let (got, want) = (pixel(&gpu, &c.canvas, px, py), expected(px, py));
                        assert!(near(got, want), "{format:?} {px},{py}: {got:?} instead of {want:?}, {:?}", cfg.videos[0].layout);
                    }
                }
            }
            // Only the display with a new picture is drawn again.
            let [x, y, w, h] = cfg.videos[0].layout.places[1].dst;
            gpu.upload(&pictures[1], 2560, 1440, &[220, 220, 220, 255].repeat(2560 * 1440));
            c.run(&gpu, &[true, false, true], None).unwrap();
            assert!(near(pixel(&gpu, &c.canvas, x + w / 2, y + h / 2), colors[1]));
            c.run(&gpu, &[false, true, false], None).unwrap();
            assert!(near(pixel(&gpu, &c.canvas, x + w / 2, y + h / 2), white));
            gpu.upload(&pictures[1], 2560, 1440, &[0, 200, 0, 255].repeat(2560 * 1440));
        }
    }

    /// Displays that lie on top of each other, arranged by hand: every pixel shows the one in front.
    #[test]
    #[ignore]
    fn overlapping_displays_are_put_together_as_calculated() {
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let displays: Vec<MonitorInfo> = [(0, 0, 1920, 1080), (-2560, 0, 2560, 1440), (1920, -200, 1080, 1920)]
            .into_iter()
            .enumerate()
            .map(|(i, (x, y, w, h))| MonitorInfo { id: format!("d{i}"), x, y, w, h, scale: 1.0, ..Default::default() })
            .collect();
        let colors = [[200, 0, 0], [0, 200, 0], [200, 200, 0]];
        let pictures: Vec<_> = displays.iter().zip(colors).map(|(m, c)| plain(&gpu, m.w as u32, m.h as u32, c)).collect();
        let list: Vec<_> = pictures.iter().zip(&displays).map(|(t, m)| (t, (m.w as u32, m.h as u32))).collect();
        for format in [Format::Display, Format::TikTok, Format::InstagramFeed, Format::Square, Format::YouTube] {
            for front in 0..3 {
                let mut s = Settings { format, ..Default::default() };
                let mut a = s.arrangement(&displays);
                // All of them towards the middle, so that they overlap, and in different sizes.
                for i in 0..3 {
                    a.scale(i, 0.6 + 0.15 * i as f64);
                    let [x, y, w, h] = a.places[i];
                    a.shift(i, ((a.size.0 / 2.0 - x - w / 2.0) * 0.6, (a.size.1 / 2.0 - y - h / 2.0) * 0.6), None);
                }
                a.to_front(front);
                a.settle();
                s.arrange(&displays, &a);
                let mut cfg = config(format, Fit::Whole);
                cfg.videos[0].layout = s.video_layout(&displays);
                assert_eq!(cfg.videos[0].layout.order[2], front);
                let out = cfg.videos[0].layout.out;
                cfg.videos[0].background = Some(Arc::new(image::RgbaImage::from_pixel(out.0, out.1, image::Rgba([0, 0, 200, 255]))));
                let mut c = Composer::new(&gpu, &list, &cfg.videos[0]).unwrap();
                c.run(&gpu, &[true; 3], None).unwrap();
                let inside = |r: [u32; 4], x: u32, y: u32| x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3];
                let expected = |x: u32, y: u32| {
                    let shown = cfg.videos[0].layout.order.iter().rev().find(|&&i| inside(cfg.videos[0].layout.places[i].dst, x, y));
                    shown.map_or([0, 0, 200], |&i| colors[i])
                };
                let mut covered = 0;
                for x in (0..12).map(|k| (2 * k + 1) * out.0 / 24) {
                    for y in (0..12).map(|k| (2 * k + 1) * out.1 / 24) {
                        covered += (cfg.videos[0].layout.places.iter().filter(|p| inside(p.dst, x, y)).count() > 1) as u32;
                        let (got, want) = (pixel(&gpu, &c.canvas, x, y), expected(x, y));
                        assert!(near(got, want), "{format:?} {x},{y}: {got:?} instead of {want:?}, {:?}", cfg.videos[0].layout);
                    }
                }
                assert!(covered > 5, "{format:?}: they do not overlap");
            }
        }
    }

    /// Switches the sound off and on again while writing; the track has no gaps.
    #[test]
    #[ignore]
    fn sound_can_be_switched_while_recording() {
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound.system_audio = false;
        let mut c = Composer::new(&gpu, &[(&display(&gpu), (1920, 1080))], &cfg.videos[0]).unwrap();
        let conv = c.converter(&gpu).unwrap();
        let path = dir.join("Sound.mp4");
        let writer = Writer::new(&gpu, Some(&path), cfg.videos[0].spec, true, 1).or_else(|_| Writer::new(&gpu, Some(&path), cfg.videos[0].spec, false, 1)).unwrap();
        let clock = Arc::new(Clock::default());
        let mut sound = Sound::open(&cfg.sound, &clock, &Arc::new(Filter::new(&[]))).unwrap();
        let _tone = audio::tests::Tone::play();
        let mut seen = Vec::new();
        for n in 0..240u64 {
            if n % 80 == 40 {
                cfg.sound.system_audio = !cfg.sound.system_audio;
                sound.change(&cfg.sound);
            }
            clock.run(Instant::now());
            c.run(&gpu, &[true], None).unwrap();
            writer.write_frame(&conv, n, 60).unwrap();
            sound.write([&writer].into_iter(), false).unwrap();
            assert_eq!(sound.error(), None);
            seen.push(sound.tracks.iter().any(|t| matches!(t.state, Sounding::On(_))));
            let due = clock.due((n + 1) as f64 / 60.0).unwrap();
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        clock.pause(Instant::now());
        sound.finish();
        sound.write([&writer].into_iter(), true).unwrap();
        writer.finish(&path).unwrap();
        // Off, on from frame 40, off from 120, on from 200; opening may take a moment.
        assert!(!seen[39] && seen[110] && !seen[121] && seen[239]);
        let end = clock.position(Instant::now()).unwrap();
        let written = sound.mixer.written as f64 / audio::RATE as f64;
        assert!((end - written).abs() < 0.05, "{end} {written}");
    }

    fn player(folder: &str, window: WindowMode) -> AppEntry {
        let target = Some(Player::exe(folder).display().to_string());
        AppEntry { id: folder.into(), name: folder.into(), target, choice: Choice { window, ..Default::default() }, ..Default::default() }
    }

    /// Two other programs play different tones; only the allowed one is heard, also after changes.
    #[test]
    #[ignore]
    fn only_allowed_apps_are_heard() {
        let _rt = Runtime::new().unwrap();
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound.sound_from = SoundFrom::Apps;
        cfg.apps = vec![player("first", WindowMode::Open), player("second", WindowMode::Off)];
        let _first = Player::start("first", 700, None);
        let filter = Arc::new(Filter::new(&cfg.apps));
        let clock = Arc::new(Clock::default());
        let mut sound = Sound::open(&cfg.sound, &clock, &filter).unwrap();
        clock.run(Instant::now());
        let mut pcm = Vec::new();
        let mut seen = 0;
        let mut second = None;
        while clock.position(Instant::now()).unwrap() < 8.0 {
            let at = clock.position(Instant::now()).unwrap();
            // Starts while recording, is allowed for a while, then hidden again.
            if at > 1.0 && second.is_none() {
                second = Some(Player::start("second", 1300, None));
            }
            let window = if (4.0..6.0).contains(&at) { WindowMode::Launchable } else { WindowMode::Off };
            if cfg.apps[1].choice.window != window {
                cfg.apps[1].choice.window = window;
                filter.set_modes(&cfg.apps);
                sound.change(&cfg.sound);
            }
            if let Some(p) = sound.next(false) {
                assert_eq!(p.start as usize, pcm.len() / audio::BLOCK);
                pcm.extend(p.pcm);
            }
            assert_eq!((sound.error(), sound.hint()), (None, None));
            // The levels do not flicker, although the sound arrives in portions, and tell nothing about hidden apps.
            let levels = sound.levels();
            let app = |id: &str| levels.apps.get(id).map(|(state, l)| (state.clone(), l.peak > 0.001, l.quiet));
            if at > 1.5 {
                assert_eq!(app("first"), Some((AppSound::Running, true, false)), "at {at:.2} s");
                seen += 1;
            }
            if at < 4.0 || at > 6.5 {
                assert_eq!(app("second"), None);
            } else if (5.3..6.0).contains(&at) {
                assert_eq!(app("second"), Some((AppSound::Running, true, false)), "at {at:.2} s");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(seen > 100);
        clock.pause(Instant::now());
        sound.finish();
        pcm.extend(sound.next(true).into_iter().flat_map(|p| p.pcm));
        let end = clock.position(Instant::now()).unwrap();
        assert!((end - (pcm.len() / audio::BLOCK) as f64 / audio::RATE as f64).abs() < 0.05);
        let level = |from: f64, to: f64, hz: f32| {
            let byte = |s: f64| (s * audio::RATE as f64) as usize * audio::BLOCK;
            audio::tests::level(&pcm[byte(from)..byte(to).min(pcm.len())], hz)
        };
        let list: Vec<_> = (0..16).map(|i| i as f64 / 2.0).map(|s| (s, level(s, s + 0.5, 700.0), level(s, s + 0.5, 1300.0))).collect();
        println!("{list:.1?}");
        // A tone has level 65.
        assert!(level(0.5, 8.0, 700.0) > 50.0);
        assert!(level(1.0, 4.0, 1300.0) < 1.0, "hidden app is heard");
        assert!(level(5.0, 6.0, 1300.0) > 50.0, "added app is not heard");
        assert!(level(6.3, 8.0, 1300.0) < 1.0, "removed app is heard");
    }

    /// An allowed app starts another program. It is heard as well, unless it belongs to a hidden app.
    #[test]
    #[ignore]
    fn child_processes_are_heard_unless_hidden() {
        let _rt = Runtime::new().unwrap();
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound.sound_from = SoundFrom::Apps;
        cfg.apps = vec![player("parent", WindowMode::Open), player("child", WindowMode::Off)];
        let _both = Player::start("parent", 850, Some(("child", 1550)));
        std::thread::sleep(Duration::from_millis(1000));
        // The hidden app is listed only in the second round.
        let levels = [1, 2].map(|known| {
            let clock = Arc::new(Clock::default());
            let filter = Arc::new(Filter::new(&cfg.apps[..known]));
            let begin = Instant::now();
            println!("{} trees, checked in {:?}", filter.audible().len(), begin.elapsed());
            let mut sound = Sound::open(&cfg.sound, &clock, &filter).unwrap();
            clock.run(Instant::now());
            let mut pcm = Vec::new();
            while clock.position(Instant::now()).unwrap() < 1.5 {
                pcm.extend(sound.next(false).into_iter().flat_map(|p| p.pcm));
                std::thread::sleep(Duration::from_millis(10));
            }
            clock.pause(Instant::now());
            sound.finish();
            pcm.extend(sound.next(true).into_iter().flat_map(|p| p.pcm));
            [850.0, 1550.0].map(|hz| audio::tests::level(&pcm, hz))
        });
        println!("{levels:.1?}");
        assert!(levels[0].iter().all(|l| *l > 50.0));
        // Windows cannot leave out a child process, so both are silent.
        assert!(levels[1].iter().all(|l| *l < 1.0));
    }

    /// Microphone and three processes of two apps with the same name, each with a constant sound.
    #[test]
    fn volumes_change_without_opening_anything_again() {
        let volume = |percent| Volume { percent, muted: false };
        let program = |pid, app: &str| Program { pid, created: Some(1), app: app.into(), name: "Same name".into(), ..Default::default() };
        let clock = Arc::new(Clock::default());
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound.system_audio = false;
        cfg.sound.volumes = Volumes { microphone: volume(50), pc: volume(100), apps: [("b".into(), volume(20))].into() };
        let mut s = Sound::open(&cfg.sound, &clock, &Arc::new(Filter::new(&[]))).unwrap();
        let microphone = Input::Microphone(Device { id: "m".into(), name: "Mic".into() });
        s.microphone = Some(microphone.clone());
        let inputs = [microphone, Input::App(program(1, "a")), Input::App(program(2, "a")), Input::App(program(3, "b"))];
        let mut senders = Vec::new();
        for (id, input) in inputs.into_iter().enumerate() {
            let (tx, packets) = channel();
            senders.push(tx);
            s.tracks.push(Track { id, input, state: Sounding::On(Recorder::fake(packets)), held: VecDeque::new() });
            s.mixer.start(id);
        }
        s.next_id = 4;
        let check = |third: &str| Some(Check { until: u64::MAX, programs: Some(vec![program(1, "a"), program(2, "a"), program(3, third)]), apps: BTreeMap::new() });
        s.check = check("b");
        let mut start = 0;
        // 50 ms, then the last value: any change has faded in by then.
        let mut play = |s: &mut Sound| {
            for (tx, v) in senders.iter().zip([1000i16, 2000, 3000, 5000]) {
                tx.send(Packet { start, pcm: v.to_le_bytes().repeat(4800) }).unwrap();
            }
            start += 2400;
            let p = s.next(false).unwrap();
            assert_eq!(p.end(), start);
            i16::from_le_bytes(p.pcm[p.pcm.len() - 2..].try_into().unwrap())
        };
        assert_eq!(play(&mut s), 500 + 5000 + 1000);
        let mut volumes = cfg.sound.volumes.clone();
        // One slider for both processes of the app.
        volumes.apps.insert("a".into(), volume(10));
        s.set_volumes(volumes.clone());
        assert_eq!(play(&mut s), 500 + 500 + 1000);
        // On top of the apps, but not of the microphone.
        volumes.pc = volume(150);
        s.set_volumes(volumes.clone());
        assert_eq!(play(&mut s), 500 + 750 + 1500);
        volumes.microphone.muted = true;
        s.set_volumes(volumes.clone());
        assert_eq!(play(&mut s), 750 + 1500);
        // The process turns out to belong to the other app.
        s.check = check("a");
        assert_eq!(play(&mut s), 750 + 750);
        assert_eq!((s.tracks.iter().map(|t| t.id).collect::<Vec<_>>(), s.next_id), (vec![0, 1, 2, 3], 4));
    }

    /// Sound that arrived after the last check waits for the next one.
    #[test]
    fn unconfirmed_sound_is_held_back() {
        let program = |pid| Program { pid, created: Some(1), app: "app".into(), name: "App".into(), ..Default::default() };
        let clock = Arc::new(Clock::default());
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound.system_audio = false;
        let mut s = Sound::open(&cfg.sound, &clock, &Arc::new(Filter::new(&[]))).unwrap();
        let (tx, packets) = channel();
        s.tracks.push(Track { id: 7, input: Input::App(program(5)), state: Sounding::On(Recorder::fake(packets)), held: VecDeque::new() });
        s.mixer.start(7);
        let packet = |start| Packet { start, pcm: vec![1; 100 * audio::BLOCK] };
        // Nor may the unconfirmed part show up in a level.
        let quiet = |s: &Sound, at| [Channel::Mix, Channel::Pc, Channel::App("app".into())].iter().all(|c| s.mixer.level(c, at).quiet);
        let check = |until, pids: &[u32]| Some(Check { until, programs: Some(pids.iter().map(|p| program(*p)).collect()), apps: BTreeMap::new() });
        tx.send(packet(0)).unwrap();
        tx.send(packet(100)).unwrap();
        s.check = check(50, &[5]);
        assert!(s.next(false).is_none() && quiet(&s, 200));
        // The check began before the end of the second packet.
        s.check = check(150, &[5]);
        let p = s.next(false).unwrap();
        assert_eq!((p.start, p.end()), (0, 100));
        assert!(!quiet(&s, 200) && s.mixer.written == 100);
        assert!(s.next(false).is_none());
        // The next check no longer allows the process: the rest is never heard.
        s.check = check(400, &[]);
        assert!(s.next(false).is_none() && s.tracks.is_empty());
        // Windows cannot separate sound by app: everything is recorded, with a hint.
        assert_eq!(s.hint(), None);
        s.check = Some(Check { until: 0, programs: None, apps: BTreeMap::new() });
        assert!(s.wanted() == [Input::System] && s.hint().is_some());
    }

    /// Sound of a launcher goes to its file only while no other app runs inside of it, and never what was
    /// played between two checks of which only one says so.
    #[test]
    fn unclear_sound_is_in_no_file() {
        let clock = Arc::new(Clock::default());
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound.system_audio = false;
        let mut s = Sound::open_for(&cfg.sound, &clock, &Arc::new(Filter::new(&[])), true).unwrap();
        let program = |pid, own, within: Option<&str>| Program {
            pid,
            created: Some(1),
            app: if pid == 1 { "launcher" } else { "game" }.into(),
            own_from: own,
            within: within.map(String::from),
            ..Default::default()
        };
        let mut senders = Vec::new();
        for id in [1, 2] {
            let (tx, packets) = channel();
            senders.push(tx);
            s.tracks.push(Track { id, input: Input::App(program(id as u32, None, None)), state: Sounding::On(Recorder::fake(packets)), held: VecDeque::new() });
            s.mixer.start(id);
        }
        s.next_id = 3;
        let mut before = Vec::new();
        let mut start = 0;
        // 0.2 s each: values of the launcher and of the game, and what the check at the end of it says.
        let mut play = |launcher: i16, mut now: Vec<Program>| {
            for (tx, v) in senders.iter().zip([launcher, 2000]) {
                for i in 0..20 {
                    let _ = tx.send(Packet { start: start + i * 480, pcm: v.to_le_bytes().repeat(960) });
                }
            }
            start += 9600;
            settle(&before, &mut now, start);
            before.clone_from(&now);
            s.check = Some(Check { until: start, programs: Some(now), apps: BTreeMap::new() });
            let b = s.next(false).unwrap();
            assert_eq!(b.end(), start);
            let first = |pcm: &[u8]| i16::from_le_bytes([pcm[0], pcm[1]]);
            let last = |pcm: &[u8]| i16::from_le_bytes([pcm[pcm.len() - 2], pcm[pcm.len() - 1]]);
            let of = |id: &str| b.parts.iter().find(|p| p.channel == Channel::App(id.into())).map(|p| (first(&p.pcm), last(&p.pcm)));
            (last(&b.pcm), of("launcher"), of("game"))
        };
        let (alone, both) = (program(1, Some(0), None), program(1, None, None));
        let game = program(2, Some(0), Some("launcher"));
        // The first check says nothing about what was played before it.
        play(1000, vec![alone.clone(), game.clone()]);
        // The game is not in the mix a second time.
        assert_eq!(play(3000, vec![both.clone(), game.clone()]), (3000, None, Some((2000, 2000))));
        assert_eq!(play(3000, vec![both, game.clone()]), (3000, None, Some((2000, 2000))));
        // The game is no longer inside: neither the sound since the last check nor what comes a little late.
        assert_eq!(play(1000, vec![alone.clone(), game.clone()]).1, None);
        assert_eq!(play(1000, vec![alone.clone(), game.clone()]).1, Some((0, 1000)));
        assert_eq!(play(1000, vec![alone, game]).1, Some((1000, 1000)));
    }

    /// Three programs with different tones: two apps, and a hidden one that the second app has started. Each
    /// file has only its own tone, the video both. A third app runs inside of the first one and is heard there.
    #[test]
    #[ignore]
    fn every_app_has_its_own_file() {
        let _rt = Runtime::new().unwrap();
        let dir = std::env::temp_dir().join("clean-recorder-test").join("Every app");
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound.sound_from = SoundFrom::Apps;
        cfg.sound.volumes.apps.insert("alone".into(), Volume { percent: 50, muted: false });
        let list = [("alone", WindowMode::Open), ("launcher", WindowMode::Open), ("game", WindowMode::Launchable), ("blocked", WindowMode::Open), ("secret", WindowMode::Off)];
        cfg.apps = list.map(|(folder, window)| player(folder, window)).to_vec();
        let _players = [
            Player::start("alone", 700, None),
            Player::start("launcher", 1100, Some(("game", 1700))),
            Player::start("blocked", 2600, Some(("secret", 2900))),
        ];
        std::thread::sleep(Duration::from_millis(1000));
        let clock = Arc::new(Clock::default());
        let mut sound = Sound::open_for(&cfg.sound, &clock, &Arc::new(Filter::new(&cfg.apps)), true).unwrap();
        let names = cfg.apps.iter().map(|a| (a.id.clone(), a.name.clone())).collect();
        sound.files = Some(AppFiles::start(dir.clone(), names));
        clock.run(Instant::now());
        let mut mix = Vec::new();
        let mut take = |sound: &mut Sound, rest| {
            if let Some(b) = sound.next(rest) {
                sound.files.as_ref().unwrap().write(b.start, b.end(), b.parts);
                mix.extend(b.pcm);
            }
        };
        while clock.position(Instant::now()).unwrap() < 3.0 {
            take(&mut sound, false);
            assert_eq!((sound.error(), sound.file_hint()), (None, None));
            std::thread::sleep(Duration::from_millis(10));
        }
        clock.pause(Instant::now());
        sound.finish();
        take(&mut sound, true);
        assert_eq!(sound.files.take().unwrap().finish(), None);
        let mut found: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        found.sort();
        let second = audio::RATE as usize * audio::BLOCK;
        let levels = |pcm: &[u8]| [700.0, 1100.0, 1700.0, 2600.0, 2900.0].map(|hz| audio::tests::level(&pcm[second..second * 2], hz));
        println!("Mix: {:.1?}", levels(&mix));
        // The launcher cannot be separated from its game, and the hidden app leaves no trace.
        assert_eq!(found, ["alone.m4a", "game.m4a"]);
        for (name, own) in [("alone.m4a", 0), ("game.m4a", 2)] {
            let (first, pcm) = read_audio(&dir.join(name)).remove(0);
            println!("{name}: from {first} s, {:.3} s, {:.1?}", pcm.len() as f64 / second as f64, levels(&pcm));
            assert!(first == 0.0 && pcm.len().abs_diff(mix.len()) <= 1024 * audio::BLOCK);
            assert!(levels(&pcm).iter().enumerate().all(|(i, l)| if i == own { *l > 50.0 } else { *l < 2.0 }));
        }
        let [alone, launcher, game, blocked, secret] = levels(&mix);
        assert!((25.0..40.0).contains(&alone) && launcher > 50.0 && game > 50.0 && blocked < 1.0 && secret < 1.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Writes one video per shape with a pause in the middle, to check with a player:
    /// `%TEMP%\clean-recorder-test`. Plays a barely audible tone that must end up in the sound.
    #[test]
    #[ignore]
    fn every_shape_can_be_written() {
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let d = display(&gpu);
        let webcam = Webcam { on: true, ..Default::default() };
        for format in [Format::TikTok, Format::InstagramFeed, Format::Square, Format::YouTube] {
            let cfg = config(format, Fit::Whole);
            let mut c = Composer::new(&gpu, &[(&d, (1920, 1080))], &cfg.videos[0]).unwrap();
            let conv = c.converter(&gpu).unwrap();
            let path = dir.join(format!("{format:?}.mp4"));
            let writer = Writer::new(&gpu, Some(&path), cfg.videos[0].spec, true, 1).or_else(|e| {
                println!("{format:?}: without hardware encoder: {}", e.message());
                Writer::new(&gpu, Some(&path), cfg.videos[0].spec, false, 1)
            });
            let writer = writer.unwrap();
            let clock = Arc::new(Clock::default());
            let mut sound = Sound::open(&cfg.sound, &clock, &Arc::new(Filter::new(&[]))).unwrap();
            let _tone = audio::tests::Tone::play();
            let mut written = 0;
            for n in 0..120u64 {
                if n == 60 {
                    clock.pause(Instant::now());
                    std::thread::sleep(Duration::from_millis(700));
                    sound.write([&writer].into_iter(), false).unwrap();
                }
                clock.run(Instant::now());
                c.run(&gpu, &[true], Some((0, &webcam, &frame(n)))).unwrap();
                written += writer.write_frame(&conv, n, 60).unwrap() as u32;
                sound.write([&writer].into_iter(), false).unwrap();
                let due = clock.due((n + 1) as f64 / 60.0).unwrap();
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
            clock.pause(Instant::now());
            sound.finish();
            sound.write([&writer].into_iter(), true).unwrap();
            writer.finish(&path).unwrap();
            println!("{format:?}: {written} of 120 frames, {:.3} s", clock.position(Instant::now()).unwrap());
            assert!(written > 110);
        }
    }

    /// Brightness of every picture in a video, with its time.
    fn brightness(path: &Path) -> Vec<(i64, f64)> {
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).unwrap();
            let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).unwrap();
            reader.SetStreamSelection(video, true).unwrap();
            let t = MFCreateMediaType().unwrap();
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).unwrap();
            reader.SetCurrentMediaType(video, None, &t).unwrap();
            let mut out = Vec::new();
            loop {
                let (mut flags, mut at, mut sample) = (0, 0, None);
                reader.ReadSample(video, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)).unwrap();
                if let Some(s) = sample {
                    let buf = s.ConvertToContiguousBuffer().unwrap();
                    let (mut data, mut len) = (std::ptr::null_mut(), 0);
                    buf.Lock(&mut data, None, Some(&mut len)).unwrap();
                    let part = std::slice::from_raw_parts(data, len as usize / 3);
                    out.push((at, part.iter().step_by(101).map(|v| *v as f64).sum::<f64>() / part.len().div_ceil(101) as f64));
                    buf.Unlock().unwrap();
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return out;
                }
            }
        }
    }

    /// Two files of different size, with a pause and with one file that cannot keep up for a while: same number
    /// of pictures, same times, same sound, and a flash is at the same time in both.
    #[test]
    #[ignore]
    fn several_files_are_in_sync_and_equally_long() {
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let specs = [(1920, 1080), (1080, 1920)].map(|size| VideoSpec { size, fps: 60, bitrate: 8_000_000 });
        let pictures = specs.map(|s| plain(&gpu, s.size.0, s.size.1, [20, 20, 20]));
        let paths = [1, 2].map(|i| dir.join(format!("Sync.display-{i}.mp4")));
        let files: Vec<_> = (0..2)
            .map(|i| {
                let (w, h) = specs[i].size;
                let conv = Converter::new(&gpu, &pictures[i], (w, h), [0, 0, w, h], (w, h), 60, Colors::Video).unwrap();
                (Writer::start(&gpu, &paths[i], specs[i], false, false).unwrap(), conv)
            })
            .collect();
        let clock = Arc::new(Clock::default());
        let mut sound = Sound::open(&config(Format::Square, Fit::Whole).sound, &clock, &Arc::new(Filter::new(&[]))).unwrap();
        let _tone = audio::tests::Tone::play();
        let (mut written, mut held) = (0, Vec::new());
        for n in 0..180u64 {
            if n == 60 {
                clock.pause(Instant::now());
                std::thread::sleep(Duration::from_millis(400));
                sound.write(files.iter().map(|f| &f.0), false).unwrap();
            }
            if n == 90 || n == 100 {
                let v = if n == 90 { 230 } else { 20 };
                for (t, s) in pictures.iter().zip(&specs) {
                    gpu.upload(t, s.size.0 as usize, s.size.1 as usize, &[v, v, v, 255].repeat((s.size.0 * s.size.1) as usize));
                }
            }
            // The second file has no room left for ten pictures, as with a busy encoder.
            if n == 130 {
                while let Some(s) = files[1].0.room().unwrap() {
                    held.push(s);
                }
            }
            if n == 140 {
                held.clear();
            }
            clock.run(Instant::now());
            let done = write_frames(files.iter().map(|(w, c)| (w, c)), n, 60).unwrap();
            assert!(!done || held.is_empty());
            written += done as u32;
            sound.write(files.iter().map(|f| &f.0), false).unwrap();
            let due = clock.due((n + 1) as f64 / 60.0).unwrap();
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        clock.pause(Instant::now());
        sound.finish();
        sound.write(files.iter().map(|f| &f.0), true).unwrap();
        for ((w, _), path) in files.into_iter().zip(&paths) {
            w.finish(path).unwrap();
        }
        let [a, b] = [0, 1].map(|i| (self::pictures(&paths[i]), brightness(&paths[i]), read_audio(&paths[i])));
        println!("{written} pictures written, {:?} and {:?}", a.0, b.0);
        assert_eq!((a.0, a.0.0), (b.0, written));
        assert!(written < 175, "nothing was left out");
        assert_eq!(a.1.iter().map(|p| p.0).collect::<Vec<_>>(), b.1.iter().map(|p| p.0).collect::<Vec<_>>());
        assert!(a.2 == b.2 && a.2.len() == 1, "the sound is different");
        let flash = |list: &[(i64, f64)]| {
            let bright: Vec<i64> = list.iter().filter(|p| p.1 > 120.0).map(|p| p.0).collect();
            (bright[0], bright[bright.len() - 1])
        };
        assert_eq!(flash(&a.1), flash(&b.1));
        assert!((flash(&a.1).0 as f64 / 1e7 - 1.5).abs() < 0.04, "{:?}", flash(&a.1));
    }

    /// Every graphics card can be chosen, and the video is written by the encoder of the same one.
    #[test]
    #[ignore]
    fn the_chosen_graphics_card_does_all_the_work() {
        let _rt = Runtime::new().unwrap();
        let list = adapters();
        assert!(!list.is_empty());
        for (name, adapter) in &list {
            let wanted = unsafe { adapter.GetDesc1() }.unwrap();
            let gpu = Gpu::new(Some(name)).unwrap();
            let device: IDXGIDevice = gpu.device.cast().unwrap();
            let used = unsafe { device.GetAdapter().unwrap().GetDesc() }.unwrap();
            assert_eq!((used.AdapterLuid.LowPart, used.AdapterLuid.HighPart), (wanted.AdapterLuid.LowPart, wanted.AdapterLuid.HighPart));
            let spec = VideoSpec { size: (1920, 1080), fps: 60, bitrate: 8_000_000 };
            let writer = Writer::new(&gpu, None, spec, true, 1).unwrap();
            let ex: IMFSinkWriterEx = writer.sink.cast().unwrap();
            let mut vendor = None;
            for i in 0.. {
                let (mut kind, mut transform) = (GUID::zeroed(), None);
                if unsafe { ex.GetTransformForStream(writer.video, i, Some(&mut kind), &mut transform) }.is_err() {
                    break;
                }
                if kind == MFT_CATEGORY_VIDEO_ENCODER {
                    let mut text = [0u16; 64];
                    let at = unsafe { transform.unwrap().GetAttributes() }.unwrap();
                    if unsafe { at.GetString(&MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, &mut text, None) }.is_ok() {
                        vendor = Some(String::from_utf16_lossy(&text).trim_end_matches('\0').to_string());
                    }
                }
            }
            println!("{name}: encoder {vendor:?}");
            assert_eq!(vendor, Some(format!("VEN_{:04X}", wanted.VendorId)));
        }
        // A card that is gone is no reason to fail.
        assert!(Gpu::new(Some("Not there")).is_ok());
    }

    /// The trial before a recording: a few videos work, and it says so if there are too many.
    #[test]
    #[ignore]
    fn too_many_videos_are_noticed_before_a_recording() {
        let spec = |(w, h)| VideoSpec { size: (w, h), fps: 60, bitrate: Quality::High.bitrate(w, h, 60) };
        // For comparison with `dropped_pictures`; what a card can do is different on every PC. Not every time,
        // the load would disturb the tests that measure times.
        let measure = std::env::var_os("CLEAN_RECORDER_MEASURE").is_some();
        for card in graphics_cards().iter().filter(|_| measure) {
            for sizes in [[(1920, 1080), (2560, 1440)], [(3840, 2160); 2]] {
                let begin = Instant::now();
                let speed = writing_speed(&sizes.map(spec), Some(card));
                println!("{card}, {sizes:?}: {speed:.0?} pictures per second, took {:.1?}", begin.elapsed());
            }
        }
        assert_eq!(try_writing(&[spec((1920, 1080)); 2], None), Trial::Works);
        // 360 pictures in 4K per second.
        assert_ne!(try_writing(&[spec((4096, 2160)); 6], None), Trial::Works);
    }

    /// Covers a display with moving bars, in front of everything, until it is dropped.
    struct Bars(Arc<AtomicBool>, Option<JoinHandle<()>>);

    impl Bars {
        fn show(m: &MonitorInfo) -> Self {
            use windows::Win32::Graphics::Dwm::DwmFlush;
            use windows::Win32::Graphics::Gdi::*;
            use windows::Win32::UI::WindowsAndMessaging::*;
            let (stop, m) = (Arc::new(AtomicBool::new(false)), m.clone());
            let stopped = stop.clone();
            let thread = std::thread::spawn(move || unsafe {
                super::super::display::use_real_pixels();
                let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                let h = CreateWindowExW(ex, w!("STATIC"), PCWSTR::null(), WS_POPUP | WS_VISIBLE, m.x, m.y, m.w, m.h, None, None, None, None).unwrap();
                let (dc, colors) = (GetDC(Some(h)), [0x3040C0, 0x40B060, 0xB06030].map(|c| CreateSolidBrush(COLORREF(c))));
                for step in 0.. {
                    for (i, x) in (0..m.w).step_by(120).enumerate() {
                        let y = (step * 9 + i as i32 * 70) % m.h;
                        FillRect(dc, &RECT { left: x, top: y - m.h, right: x + 100, bottom: y }, colors[i % 3]);
                        FillRect(dc, &RECT { left: x, top: y, right: x + 100, bottom: y + m.h }, colors[(i + 1) % 3]);
                    }
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    if stopped.load(Ordering::Relaxed) || DwmFlush().is_err() {
                        break;
                    }
                }
                ReleaseDC(Some(h), dc);
                colors.into_iter().for_each(|c| assert!(DeleteObject(c.into()).as_bool()));
                DestroyWindow(h).unwrap();
            });
            Self(stop, Some(thread))
        }
    }

    impl Drop for Bars {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            let _ = self.1.take().unwrap().join();
        }
    }

    /// Pictures in the video track of a file, and its length in seconds.
    fn pictures(path: &Path) -> (u32, f64) {
        let file = std::fs::read(path).unwrap();
        let number = |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
        let track = boxes(child(&file, b"moov")).into_iter().find(|(n, t)| *n == b"trak" && kind(t) == b"vide").unwrap().1;
        let sizes = child(child(child(child(track, b"mdia"), b"minf"), b"stbl"), b"stsz");
        let head = child(child(track, b"mdia"), b"mdhd");
        let (scale, length) = match head[0] {
            1 => (number(head, 20), u64::from_be_bytes(head[24..32].try_into().unwrap())),
            _ => (number(head, 12), number(head, 16) as u64),
        };
        (number(sizes, 8), length as f64 / scale as f64)
    }

    /// Not a test but a measurement: how many pictures are left out at 60 fps. Covers the displays with moving
    /// bars, so it runs only on request:
    /// `CLEAN_RECORDER_MEASURE=1 cargo test --release dropped_pictures -- --ignored --nocapture`
    /// With `CLEAN_RECORDER_AREAS=5` there are five areas on each display.
    #[test]
    #[ignore]
    fn dropped_pictures() {
        if std::env::var_os("CLEAN_RECORDER_MEASURE").is_none() {
            return;
        }
        super::super::display::use_real_pixels();
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let all = super::super::monitors();
        let mut runs: Vec<(Files, Vec<MonitorInfo>)> = all.iter().map(|m| (Files::OneVideo, vec![m.clone()])).collect();
        if all.len() > 1 {
            runs.extend(Files::ALL.map(|files| (files, all.clone())));
        }
        for (files, chosen) in runs {
            let _bars: Vec<Bars> = chosen.iter().map(Bars::show).collect();
            std::thread::sleep(Duration::from_millis(500));
            let mut cfg = config(Format::Display, Fit::Whole);
            cfg.displays = chosen.iter().map(|m| StageDisplay { monitor: m.clone(), wallpaper: Default::default(), gone: false }).collect();
            cfg.videos = Settings { files, ..Default::default() }.videos(&chosen);
            cfg.sound.system_audio = false;
            cfg.output = (0..cfg.videos.len()).map(|i| dir.join(format!("Dropped {i}.mp4"))).collect();
            let control = Control::default();
            let result = std::thread::scope(|s| {
                let t = s.spawn(|| {
                    super::super::display::use_real_pixels();
                    let mut filter = Filter::new(&[]);
                    filter.allow_all = true;
                    let filter = Arc::new(filter);
                    let count = std::env::var("CLEAN_RECORDER_AREAS").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
                    let areas = (0..count).flat_map(|i| {
                        let chosen = &chosen;
                        let cover = Cover::ALL[i as usize % 2];
                        chosen.iter().filter_map(move |m| Area::on_display(cover, [m.x + m.w / 10, m.y + m.h * (i + 1) / 7, m.w / 2, m.h / 10], chosen))
                    });
                    let watch = Lookout::new(filter.clone(), areas.collect(), std::iter::empty(), chosen.clone());
                    let _watching = super::super::guard::Watching::start(watch.clone());
                    record(&cfg, &filter, &LiveWebcam::new(Webcam::default()), &control, &Mutex::default(), &watch)
                });
                std::thread::sleep(Duration::from_secs(8));
                control.stop.store(true, Ordering::Relaxed);
                t.join().unwrap()
            });
            result.unwrap();
            for (v, path) in cfg.videos.iter().zip(&cfg.output) {
                let (count, seconds) = pictures(path);
                std::fs::remove_file(path).unwrap();
                let names: Vec<&str> = v.displays.iter().map(|&i| chosen[i].name.as_str()).collect();
                let expected = (seconds * 60.0).round();
                let left_out = 100.0 * (1.0 - count as f64 / expected);
                println!("{}, {names:?}, {:?}: {count} of {expected} pictures in {seconds:.2} s, {left_out:.2} % left out", files.label(), v.spec.size);
            }
        }
    }

    /// An hour into a recording, three apps are heard for the first time, so three hours of silence are
    /// written. Shows how many pictures are left out meanwhile, compared to a recording without that, and how
    /// long finishing takes if this happens right before the end.
    /// `CLEAN_RECORDER_MEASURE=1 cargo test --release late_apps -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn late_apps_cost_no_pictures() {
        if std::env::var_os("CLEAN_RECORDER_MEASURE").is_none() {
            return;
        }
        super::super::display::use_real_pixels();
        let _rt = Runtime::new().unwrap();
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let folder = dir.join("Late.audio");
        let _ = std::fs::remove_dir_all(&folder);
        let m = super::super::monitors().remove(0);
        let late = |seconds: u64| {
            let files = AppFiles::start(folder.clone(), [("a", "A"), ("b", "B"), ("c", "C")].map(|(id, name)| (id.into(), name.into())).into());
            let at = seconds * audio::RATE as u64;
            let part = |id: &str| audio::Part { channel: Channel::App(id.into()), pcm: 1000i16.to_le_bytes().repeat(9600), heard: true };
            files.write(at, at + 4800, ["a", "b", "c"].map(part).into());
            files
        };
        let _bars = Bars::show(&m);
        std::thread::sleep(Duration::from_millis(500));
        for with in [false, true, false, true] {
            let mut cfg = config(Format::Display, Fit::Whole);
            cfg.displays = vec![StageDisplay { monitor: m.clone(), wallpaper: Default::default(), gone: false }];
            cfg.videos = Settings::default().videos(std::slice::from_ref(&m));
            cfg.sound.system_audio = false;
            cfg.output = vec![dir.join("Late.mp4")];
            let control = Control::default();
            let mut filled = None;
            std::thread::scope(|s| {
                let t = s.spawn(|| {
                    super::super::display::use_real_pixels();
                    let mut filter = Filter::new(&[]);
                    filter.allow_all = true;
                    record(&cfg, &Arc::new(filter), &LiveWebcam::new(Webcam::default()), &control, &Mutex::default(), &nothing_covered())
                });
                std::thread::sleep(Duration::from_secs(2));
                if with {
                    let begin = Instant::now();
                    assert_eq!(late(3600).finish(), None);
                    filled = Some(begin.elapsed());
                }
                std::thread::sleep(Duration::from_secs(8).saturating_sub(filled.unwrap_or_default()));
                control.stop.store(true, Ordering::Relaxed);
                t.join().unwrap().unwrap();
            });
            let times: Vec<i64> = brightness(&cfg.output[0]).into_iter().map(|p| p.0).collect();
            let gaps = times.windows(2).map(|w| ((w[1] - w[0]) as f64 * 60.0 / 1e7).round() as i64 - 1);
            let (left_out, longest) = gaps.fold((0, 0), |(sum, max), gap| (sum + gap, max.max(gap)));
            let expected = times.len() as i64 + left_out;
            println!("Late apps: {with}, {left_out} of {expected} pictures left out, at most {longest} in a row, three hours written in {filled:?}");
        }
        for app in ["A", "B", "C"] {
            let path = folder.join(app).with_extension("m4a");
            let (_, seconds, _) = audio_times(&path);
            println!("{app}: {seconds:.3} s, {} MB", std::fs::metadata(&path).unwrap().len() / 1_000_000);
            assert!((seconds - 3600.1).abs() < 0.03);
        }
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_file(dir.join("Late.mp4")).unwrap();
    }

    /// One track of an MP4 as the file itself lists it, without the help of Windows.
    struct Listed {
        kind: String,
        seconds: f64,
        /// Players skip tracks that are switched off.
        on: bool,
    }

    fn boxes(data: &[u8]) -> Vec<(&[u8], &[u8])> {
        super::boxes(data).expect("damaged file")
    }

    fn child<'a>(data: &'a [u8], name: &[u8]) -> &'a [u8] {
        boxes(data).into_iter().find(|b| b.0 == name).expect("box is missing").1
    }

    fn kind(track: &[u8]) -> &[u8] {
        &child(child(track, b"mdia"), b"hdlr")[8..12]
    }

    /// The sound of each audio track in the order of the file. Windows lists them in an order of its own,
    /// so each one is read from a copy in which the other audio tracks are marked as empty space.
    fn audio_in_file_order(path: &Path) -> Vec<(f64, Vec<u8>)> {
        let file = std::fs::read(path).unwrap();
        let names: Vec<usize> = boxes(child(&file, b"moov"))
            .into_iter()
            .filter(|(name, track)| *name == b"trak" && kind(track) == b"soun")
            .map(|(name, _)| name.as_ptr() as usize - file.as_ptr() as usize)
            .collect();
        let copy = path.with_extension("one.mp4");
        let read = names.iter().map(|keep| {
            let mut one = file.clone();
            for at in names.iter().filter(|at| *at != keep) {
                one[*at..at + 4].copy_from_slice(b"free");
            }
            std::fs::write(&copy, one).unwrap();
            let mut read = read_audio(&copy);
            assert_eq!(read.len(), 1);
            read.remove(0)
        });
        let read = read.collect();
        std::fs::remove_file(&copy).unwrap();
        read
    }

    fn listed_tracks(path: &Path) -> Vec<Listed> {
        let file = std::fs::read(path).unwrap();
        let tracks = boxes(child(&file, b"moov")).into_iter().filter(|b| b.0 == b"trak");
        tracks
            .map(|(_, track)| {
                let media = child(track, b"mdia");
                let head = child(media, b"mdhd");
                let u32_at = |i: usize| u32::from_be_bytes(head[i..i + 4].try_into().unwrap()) as f64;
                // Version 1 has 64 bits for each time.
                let (scale, length) = if head[0] == 1 { (u32_at(20), u32_at(24) * 2f64.powi(32) + u32_at(28)) } else { (u32_at(12), u32_at(16)) };
                Listed {
                    kind: String::from_utf8_lossy(kind(track)).into_owned(),
                    seconds: length / scale,
                    on: child(track, b"tkhd")[3] & 1 != 0,
                }
            })
            .collect()
    }

    /// For each audio track, in the order of Windows: whether Windows plays it without being asked to.
    fn chosen_by_windows(path: &Path) -> Vec<bool> {
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).unwrap();
            let types = (0..).map_while(|i| Some((i, reader.GetNativeMediaType(i, 0).ok()?)));
            types
                .filter(|(_, t)| t.GetMajorType().unwrap() == MFMediaType_Audio)
                .map(|(i, _)| reader.GetStreamSelection(i).unwrap().as_bool())
                .collect()
        }
    }

    /// Decodes all audio tracks with Windows: start of the first sample in seconds, and the sound.
    fn read_audio(path: &Path) -> Vec<(f64, Vec<u8>)> {
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).unwrap();
            let mut out = Vec::new();
            for i in 0.. {
                let Ok(t) = reader.GetNativeMediaType(i, 0) else { break };
                if t.GetMajorType().unwrap() != MFMediaType_Audio {
                    continue;
                }
                reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).unwrap();
                reader.SetStreamSelection(i, true).unwrap();
                reader.SetCurrentMediaType(i, None, &pcm_type().unwrap()).unwrap();
                reader.SetCurrentPosition(&GUID::zeroed(), &0i64.into()).unwrap();
                let (mut first, mut pcm) = (None, Vec::new());
                loop {
                    let (mut flags, mut at, mut sample) = (0, 0, None);
                    reader.ReadSample(i, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)).unwrap();
                    if let Some(s) = sample {
                        first.get_or_insert(at as f64 / 1e7);
                        let buf = s.ConvertToContiguousBuffer().unwrap();
                        let (mut data, mut len) = (std::ptr::null_mut(), 0);
                        buf.Lock(&mut data, None, Some(&mut len)).unwrap();
                        pcm.extend_from_slice(std::slice::from_raw_parts(data, len as usize));
                        buf.Unlock().unwrap();
                    }
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        break;
                    }
                }
                out.push((first.unwrap(), pcm));
            }
            out
        }
    }

    #[test]
    fn a_failing_track_is_no_reason_for_the_slow_encoder() {
        // Which attempts are made if only some of them work.
        let attempts = |tracks, works: fn(bool, usize) -> bool| {
            let mut list = Vec::new();
            let result = first_that_works(tracks, |hardware, tracks| {
                list.push((hardware, tracks));
                if works(hardware, tracks) { Ok((hardware, tracks)) } else { Err(()) }
            });
            assert_eq!(result.ok(), list.last().copied().filter(|a| works(a.0, a.1)));
            list
        };
        assert_eq!(attempts(3, |_, _| true), [(true, 3)]);
        assert_eq!(attempts(3, |_, tracks| tracks == 1), [(true, 3), (true, 1)]);
        assert_eq!(attempts(3, |hardware, _| !hardware), [(true, 3), (true, 1), (false, 3)]);
        assert_eq!(attempts(3, |_, _| false), [(true, 3), (true, 1), (false, 3), (false, 1)]);
        assert_eq!(attempts(1, |hardware, _| !hardware), [(true, 1), (false, 1)]);
        assert_eq!(attempts(1, |_, _| false), [(true, 1), (false, 1)]);
    }

    /// A whole recording with PC sound at half volume and separate tracks, first in the video, then as
    /// files next to it, as on a PC that cannot do the former.
    #[test]
    #[ignore]
    fn separate_tracks_are_saved_in_the_video_or_next_to_it() {
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let _rt = Runtime::new().unwrap();
        let begin = Instant::now();
        assert!(can_separate_tracks());
        println!("Tried out in {:?}", begin.elapsed());
        let gpu = Gpu::new(None).unwrap();
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.separate_tracks = true;
        cfg.sound.volumes.pc.percent = 50;
        let mut c = Composer::new(&gpu, &[(&display(&gpu), (1920, 1080))], &cfg.videos[0]).unwrap();
        let conv = c.converter(&gpu).unwrap();
        let _tone = audio::tests::Tone::new(2300.0);
        for inside in [true, false] {
            let path = dir.join(format!("Separate {inside}.mp4"));
            let writer = Writer::start(&gpu, &path, cfg.videos[0].spec, true, inside).unwrap();
            assert_eq!(writer.hint.get(), (!inside).then_some(SIDE_FILES_HINT));
            let clock = Arc::new(Clock::default());
            let mut sound = Sound::open(&cfg.sound, &clock, &Arc::new(Filter::new(&[]))).unwrap();
            sound.mixer.separate = true;
            for n in 0..120u64 {
                clock.run(Instant::now());
                c.run(&gpu, &[true], None).unwrap();
                writer.write_frame(&conv, n, 60).unwrap();
                sound.write([&writer].into_iter(), false).unwrap();
                let due = clock.due((n + 1) as f64 / 60.0).unwrap();
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
            clock.pause(Instant::now());
            sound.finish();
            sound.write([&writer].into_iter(), true).unwrap();
            writer.finish(&path).unwrap();
            let mut tracks = audio_in_file_order(&path);
            let side = side_files(&path);
            assert_eq!(tracks.len(), if inside { 4 } else { 1 });
            if inside {
                // Everything once more, for players that take the last track.
                assert!(tracks.pop().unwrap() == tracks[0]);
            }
            assert!(side.iter().all(|p| p.exists() != inside));
            if !inside {
                tracks.extend(side.iter().flat_map(|p| read_audio(p)));
                side.iter().for_each(|p| std::fs::remove_file(p).unwrap());
            }
            let second = audio::RATE as usize * audio::BLOCK;
            let levels: Vec<f32> = tracks.iter().map(|(_, pcm)| audio::tests::level(&pcm[second / 2..second * 3 / 2], 2300.0)).collect();
            println!("Inside {inside}: {levels:.1?}, {:.3} s", tracks[0].1.len() as f64 / second as f64);
            // The tone has level 65.
            assert!((25.0..40.0).contains(&levels[0]) && levels[1] < 1.0 && (55.0..75.0).contains(&levels[2]));
            assert!(tracks.iter().all(|(start, pcm)| start.abs() < 0.05 && pcm.len() == tracks[0].1.len()));
        }
    }

    #[test]
    fn the_first_audio_track_is_listed_again_at_the_end() {
        let part = |name: &[u8], content: &[u8]| [&(content.len() as u32 + 8).to_be_bytes()[..], name, content].concat();
        let track = |id: u8, kind: &[u8], version: u8| {
            let mut head = vec![0; if version == 1 { 96 } else { 84 }];
            head[0] = version;
            head[if version == 1 { 23 } else { 15 }] = id;
            let media = part(b"mdia", &part(b"hdlr", &[&[0; 8], kind, &[0; 12]].concat()));
            part(b"trak", &[part(b"tkhd", &head), media].concat())
        };
        let index = |next: u8, tracks: &[Vec<u8>]| {
            let mut head = vec![0; 100];
            head[99] = next;
            part(b"moov", &[part(b"mvhd", &head), tracks.concat(), part(b"udta", b"some more")].concat())
        };
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Index.mp4");
        for v in [0, 1] {
            let tracks = [track(1, b"vide", v), track(2, b"soun", v), track(3, b"soun", v)];
            let old = index(4, &tracks);
            let new = index(5, &[&tracks[..], &[track(4, b"soun", v)]].concat());
            assert!(with_first_track_again(&old).unwrap() == new);
            // The sound itself, here with 64 bits for the size, stays where it is.
            let sound = [&[0, 0, 0, 1][..], b"mdat", &20u64.to_be_bytes(), b"loud"].concat();
            std::fs::write(&path, [&sound[..], &old].concat()).unwrap();
            repeat_first_track(&path).unwrap();
            let unused = part(b"free", &old[8..]);
            assert!(std::fs::read(&path).unwrap() == [&sound[..], &unused, &new].concat());
        }
        // Damaged or without sound: the file stays as it is.
        let silent = index(2, &[track(1, b"vide", 0)]);
        let whole = index(3, &[track(1, b"vide", 0), track(2, b"soun", 0)]);
        for bad in [&silent[..], &whole[..whole.len() - 3], b"", b"\0\0\0\0moov"] {
            std::fs::write(&path, bad).unwrap();
            assert!(repeat_first_track(&path).is_err());
            assert!(std::fs::read(&path).unwrap() == bad);
        }
        std::fs::remove_file(&path).unwrap();
    }

    /// Microsoft documents one audio track per MP4. Three must work all the same: right number, order,
    /// length and content, with the encoder of the graphics card and with the processor.
    #[test]
    #[ignore]
    fn three_audio_tracks_fit_into_one_file() {
        const TONES: [f32; 3] = [500.0, 1100.0, 1900.0];
        const SECONDS: u64 = 4;
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let cfg = config(Format::Square, Fit::Whole);
        let mut c = Composer::new(&gpu, &[(&display(&gpu), (1920, 1080))], &cfg.videos[0]).unwrap();
        let conv = c.converter(&gpu).unwrap();
        c.run(&gpu, &[true], None).unwrap();
        for (name, hardware) in [("graphics card", true), ("processor", false)] {
            let path = dir.join(format!("Three tracks, {name}.mp4"));
            let _ = std::fs::remove_file(&path);
            let writer = Writer::new(&gpu, Some(&path), cfg.videos[0].spec, hardware, TONES.len()).unwrap();
            let per_frame = (audio::RATE / 60) as u64;
            let mut written = 0;
            for n in 0..SECONDS * 60 {
                // The encoder may be slower than this loop.
                while !writer.write_frame(&conv, n, 60).unwrap() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                written += 1;
                for (track, hz) in TONES.iter().enumerate() {
                    // Silent at first, so that the start of the tone shows whether the tracks are in sync.
                    let start = n * per_frame;
                    let tone = |i: u64| if i < audio::RATE as u64 { 0.0 } else { (i as f32 / audio::RATE as f32 * hz * std::f32::consts::TAU).sin() * 8000.0 };
                    let pcm = (start..start + per_frame).flat_map(|i| [tone(i) as i16; 2]).flat_map(i16::to_le_bytes).collect::<Vec<u8>>();
                    write_pcm(&writer.sink, writer.audio[track], start, &pcm).unwrap();
                }
            }
            writer.finish(&path).unwrap();

            let listed = listed_tracks(&path);
            println!("Encoder of the {name}, {written} frames");
            for t in &listed {
                println!("  In the file: {}, {:.3} s, on: {}", t.kind, t.seconds, t.on);
            }
            assert_eq!(listed.iter().map(|t| t.kind.as_str()).collect::<Vec<_>>(), ["vide", "soun", "soun", "soun", "soun"]);
            assert!(listed.iter().all(|t| t.on && (t.seconds - SECONDS as f64).abs() < 0.05));

            let second = audio::RATE as usize * audio::BLOCK;
            let levels = |pcm: &[u8]| TONES.map(|hz| audio::tests::level(&pcm[second * 2..second * 3], hz));
            // Windows finds every track as well, in whatever order.
            let mut found: Vec<usize> =
                read_audio(&path).iter().map(|(_, pcm)| levels(pcm).iter().position(|l| *l > 7000.0).unwrap()).collect();
            let chosen = chosen_by_windows(&path);
            println!("  Order in which Windows lists them: {:?}, chosen: {chosen:?}", found.iter().map(|t| t + 1).collect::<Vec<_>>());
            // The media player of Windows plays the chosen one: it must have all the sound.
            assert_eq!(chosen.iter().zip(&found).filter(|(chosen, _)| **chosen).map(|(_, t)| *t).collect::<Vec<_>>(), [0]);
            found.sort();
            assert_eq!(found, [0, 0, 1, 2]);

            let read = audio_in_file_order(&path);
            assert_eq!(read.len(), TONES.len() + 1);
            assert!(read[3] == read[0]);
            let mut starts = Vec::new();
            for (track, (first, pcm)) in read.iter().enumerate() {
                let levels = levels(pcm);
                // First sample of the tone.
                let loud = pcm.chunks_exact(2).position(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() > 4000).unwrap();
                starts.push(first + (loud / 2) as f64 / audio::RATE as f64);
                let length = pcm.len() as f64 / second as f64;
                println!("  Track {}: from {first:.3} s, {length:.3} s long, tone at {:.4} s, levels {levels:.0?}", track + 1, starts[track]);
                assert!(first.abs() < 0.05 && (length - SECONDS as f64).abs() < 0.05);
                for (i, level) in levels.iter().enumerate() {
                    assert!(if i == track % 3 { *level > 7000.0 } else { *level < 50.0 }, "track {track}: {levels:?}");
                }
            }
            assert!(read.iter().all(|(_, pcm)| pcm.len() == read[0].1.len()));
            assert!(starts.iter().all(|s| (s - 1.0).abs() < 0.03 && (s - starts[0]).abs() < 0.002), "{starts:?}");
        }
    }

    /// What the file itself says about the times of its first audio track, without the help of Windows:
    /// number of AAC packets, their length in seconds, and the edits (length and first position, in seconds).
    fn audio_times(path: &Path) -> (u32, f64, Vec<(f64, f64)>) {
        let file = std::fs::read(path).unwrap();
        let index = child(&file, b"moov");
        let u32_at = |data: &[u8], i: usize| u32::from_be_bytes(data[i..i + 4].try_into().unwrap());
        let scale = |head: &[u8]| u32_at(head, if head[0] == 1 { 20 } else { 12 }) as f64;
        let track = boxes(index).into_iter().find(|b| b.0 == b"trak" && kind(b.1) == b"soun").unwrap().1;
        let media = child(track, b"mdia");
        let (whole, own) = (scale(child(index, b"mvhd")), scale(child(media, b"mdhd")));
        let table = child(child(media, b"minf"), b"stbl");
        let (times, sizes) = (child(table, b"stts"), child(table, b"stsz"));
        let ticks: u64 = (0..u32_at(times, 4) as usize).map(|i| u32_at(times, 8 + i * 8) as u64 * u32_at(times, 12 + i * 8) as u64).sum();
        let edits = boxes(track).into_iter().find(|b| b.0 == b"edts").map_or(Vec::new(), |(_, edits)| {
            let list = child(edits, b"elst");
            let u64_at = |i: usize| (u32_at(list, i) as u64) << 32 | u32_at(list, i + 4) as u64;
            (0..u32_at(list, 4) as usize)
                .map(|i| match list[0] {
                    1 => (u64_at(8 + i * 20) as f64 / whole, u64_at(16 + i * 20) as i64 as f64 / own),
                    _ => (u32_at(list, 8 + i * 12) as f64 / whole, u32_at(list, 12 + i * 12) as i32 as f64 / own),
                })
                .collect()
        });
        (u32_at(sizes, 8), ticks as f64 / own, edits)
    }

    /// AAC can start a few milliseconds late. The same short sound at one second and after ten minutes, in a
    /// video and in an audio file: it must be in the same place in both. The files stay, to compare them in an
    /// editing program; the picture is white while the sound can be heard.
    #[test]
    #[ignore]
    fn audio_files_are_in_sync_with_the_video() {
        const FPS: u32 = 30;
        const RATE: u64 = audio::RATE as u64;
        const LENGTH: u64 = RATE / 10;
        const AT: [u64; 2] = [RATE, 600 * RATE];
        const SECONDS: u64 = 605;
        let dir = std::env::temp_dir().join("clean-recorder-test").join("Sync");
        std::fs::create_dir_all(&dir).unwrap();
        let (video, beside) = (dir.join("Sync.mp4"), dir.join("Sync.m4a"));
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let size = (1280, 720);
        let pictures = [[40; 3], [255; 3]].map(|color| {
            Converter::new(&gpu, &plain(&gpu, size.0, size.1, color), size, [0, 0, size.0, size.1], size, FPS, Colors::Video).unwrap()
        });
        // Rises from 500 to 4000 Hz, so it fits in one place only.
        let sound: Vec<i16> = (0..LENGTH)
            .map(|i| {
                let t = i as f64 / RATE as f64;
                ((500.0 * t + 17_500.0 * t * t) * std::f64::consts::TAU).sin() * 12_000.0
            })
            .map(|v| v as i16)
            .collect();
        let writer = Writer::new(&gpu, Some(&video), VideoSpec { size, fps: FPS, bitrate: 2_000_000 }, true, 1).unwrap();
        let (sink, track) = audio_file(&beside).unwrap();
        let per_frame = RATE / FPS as u64;
        for n in 0..SECONDS * FPS as u64 {
            let start = n * per_frame;
            let loud = |i: u64| AT.iter().find_map(|at| sound.get(i.checked_sub(*at)? as usize)).copied();
            while !writer.write_frame(&pictures[loud(start).is_some() as usize], n, FPS).unwrap() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let pcm: Vec<u8> = (start..start + per_frame).flat_map(|i| [loud(i).unwrap_or(0); 2]).flat_map(i16::to_le_bytes).collect();
            write_pcm(&writer.sink, writer.audio[0], start, &pcm).unwrap();
            write_pcm(&sink, track, start, &pcm).unwrap();
        }
        unsafe { sink.Finalize() }.unwrap();
        drop(sink);
        writer.finish(&video).unwrap();

        let ms = |frames: f64| frames * 1000.0 / RATE as f64;
        let found = [&video, &beside].map(|path| {
            let (first, pcm) = read_audio(path).remove(0);
            let left: Vec<f32> = pcm.chunks_exact(audio::BLOCK).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32).collect();
            // By how much the sound is late, found where it fits best.
            let late = AT.map(|at| {
                let from = at as usize - RATE as usize / 5;
                let fits = |by: usize| sound.iter().zip(&left[from + by..]).map(|(a, b)| *a as f32 * b).sum::<f32>();
                let best = (0..RATE as usize * 2 / 5).map(|by| (by, fits(by))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
                (from + best) as f64 - at as f64
            });
            let length = left.len() as f64 / RATE as f64;
            let (packets, listed, edits) = audio_times(path);
            println!("{}", path.display());
            println!("  Read by Windows: from {first:.4} s, {length:.4} s long");
            println!("  Sound is late by {:.2} ms at 1 s, {:.2} ms after 10 minutes", ms(late[0]) + first * 1000.0, ms(late[1]) + first * 1000.0);
            println!("  In the file: {packets} packets of 1024 = {:.4} s, listed {listed:.4} s, edits {edits:?}", packets as f64 * 1024.0 / RATE as f64);
            (late.map(|l| ms(l) + first * 1000.0), length, edits)
        });
        let [(video, long, edits), (beside, length, other_edits)] = found;
        for (a, b) in video.iter().zip(beside) {
            println!("Distance: {:.2} ms", b - a);
            assert!((a - b).abs() <= 10.0);
        }
        assert!((long - length).abs() < 0.03);
        assert_eq!(edits.is_empty(), other_edits.is_empty());
    }
}
