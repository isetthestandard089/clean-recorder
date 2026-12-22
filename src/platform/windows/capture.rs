//! Records a display and writes it as MP4 (H.264, AAC).
//!
//! The picture runs at a constant frame rate. If a window shows up that must not be in the
//! video, the last clean frame stays until the window is gone.

use super::audio::{self, Input, Mixer, Packet, Recorder};
use super::clock::Clock;
use super::filter::{Filter, Program};
use super::webcam::{CameraFrame, LiveWebcam};
use crate::model::{ALL_SOUND_HINT, AUDIO_BITRATE, SessionConfig, SoundFrom, Webcam};
use image::RgbaImage;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use windows::Foundation::Metadata::ApiInformation;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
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
    pub hint: Option<&'static str>,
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

impl Gpu {
    fn new() -> Res<Self> {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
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
    fn open(gpu: &Gpu, cfg: &SessionConfig) -> Res<Self> {
        let what = "Cannot start screen capture";
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx(what)?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(HMONITOR(cfg.monitor.handle as *mut _)).ctx(what)?;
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
            source.show_cursor(cfg.cursor);
            source.session.StartCapture().ctx(what)?;
            Ok(source)
        }
    }

    fn show_cursor(&self, on: bool) {
        let _ = self.session.SetIsCursorCaptureEnabled(on);
    }

    /// The newest frame since the last call, copied to `to`.
    fn latest(&self, gpu: &Gpu, to: &ID3D11Texture2D) -> Res<bool> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            newest = Some(f);
        }
        let Some(frame) = newest else { return Ok(false) };
        let what = "Cannot read a frame";
        unsafe {
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface().and_then(|s| s.cast()).ctx(what)?;
            let tex: ID3D11Texture2D = access.GetInterface().ctx(what)?;
            gpu.context.CopyResource(to, &tex);
        }
        let _ = frame.Close();
        Ok(true)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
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
            // Set all areas explicitly: the chosen part to the whole target.
            let [x, y, w, h] = part.map(|v| v as i32);
            let part = RECT { left: x, top: y, right: x + w, bottom: y + h };
            context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&part));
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
            s.resize(to);
            Ok(s)
        }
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
    /// Place in the video: x, y, width, height.
    at: [u32; 4],
}

fn upload_image(gpu: &Gpu, to: &ID3D11Texture2D, img: &RgbaImage) {
    let bgra: Vec<u8> = img.pixels().flat_map(|p| [p.0[2], p.0[1], p.0[0], 255]).collect();
    gpu.upload(to, img.width() as usize, img.height() as usize, &bgra);
}

/// Puts background, display and webcam together into one picture.
struct Composer {
    canvas: ID3D11Texture2D,
    background: Option<ID3D11Texture2D>,
    scaler: Converter,
    scaled: ID3D11Texture2D,
    at: [u32; 4],
    webcam: Option<WebcamLayer>,
    out: (u32, u32),
    fps: u32,
}

impl Composer {
    fn new(gpu: &Gpu, display: &ID3D11Texture2D, size: (u32, u32), cfg: &SessionConfig) -> Res<Self> {
        let out = cfg.out_size;
        let [_, _, w, h] = cfg.layout.dst;
        let scaled = gpu.texture(w, h)?;
        let background = match &cfg.background {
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
            scaler: Converter::new(gpu, display, size, cfg.layout.src, (w, h), cfg.fps, Colors::Rgb)?,
            scaled,
            at: cfg.layout.dst,
            webcam: None,
            out,
            fps: cfg.fps,
        })
    }

    /// Another image of the same size.
    fn set_background(&self, gpu: &Gpu, img: &RgbaImage) {
        if let Some(t) = &self.background
            && img.dimensions() == self.out
        {
            upload_image(gpu, t, img);
        }
    }

    /// Turns the finished picture into the encoder's colors.
    fn converter(&self, gpu: &Gpu) -> Res<Converter> {
        Converter::new(gpu, &self.canvas, self.out, [0, 0, self.out.0, self.out.1], self.out, self.fps, Colors::Video)
    }

    fn run(&mut self, gpu: &Gpu, webcam: Option<(&Webcam, &CameraFrame)>) -> Res<()> {
        if let Some(b) = &self.background {
            unsafe { gpu.context.CopyResource(&self.canvas, b) };
        }
        self.scaler.run(&self.scaled, 0)?;
        gpu.place(&self.canvas, self.at, &self.scaled);
        let Some((settings, frame)) = webcam else { return Ok(()) };
        let at = settings.rect(frame.w as f32 / frame.h as f32, self.out);
        if self.webcam.as_ref().is_none_or(|l| l.size != (frame.w, frame.h)) {
            let from = (frame.w as u32, frame.h as u32);
            let input = gpu.texture(from.0, from.1)?;
            self.webcam = Some(WebcamLayer {
                number: 0,
                size: (frame.w, frame.h),
                scaler: Converter::new(gpu, &input, from, [0, 0, from.0, from.1], self.out, self.fps, Colors::Rgb)?,
                input,
                scaled: gpu.texture(self.out.0, self.out.1)?,
                at: [0; 4],
            });
        }
        if let Some(l) = &mut self.webcam {
            let (new, resized) = (l.number != frame.number, l.at[2..] != at[2..]);
            l.at = at;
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
            gpu.place(&self.canvas, at, &l.scaled);
        }
        Ok(())
    }
}

struct Writer {
    sink: IMFSinkWriter,
    frames: IMFVideoSampleAllocatorEx,
    _manager: IMFDXGIDeviceManager,
    video: u32,
    audio: u32,
}

impl Writer {
    fn new(gpu: &Gpu, path: &Path, cfg: &SessionConfig, hardware: bool) -> windows::core::Result<Self> {
        unsafe {
            let (w, h) = cfg.out_size;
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
            let sink = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attrs)?;

            let video_type = |sub: &GUID| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(cfg.fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(t)
            };
            let out = video_type(&MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, cfg.bitrate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let video = sink.AddStream(&out)?;
            let nv12 = video_type(&MFVideoFormat_NV12)?;
            sink.SetInputMediaType(video, &nv12, None)?;

            // Always there, so sound can be switched on while recording.
            let audio = {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio::RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AUDIO_BITRATE / 8)?;
                let id = sink.AddStream(&t)?;
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio::RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, audio::BLOCK as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, audio::RATE * audio::BLOCK as u32)?;
                t.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
                sink.SetInputMediaType(id, &t, None)?;
                id
            };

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
            Ok(Self { sink, frames, _manager: manager, video, audio })
        }
    }

    fn write_frame(&self, conv: &Converter, n: u64, fps: u32) -> Res<bool> {
        let what = "Cannot write the video";
        unsafe {
            let sample = match self.frames.AllocateSample() {
                Ok(s) => s,
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(false),
                Err(e) => return Err(e).ctx(what),
            };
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
            self.sink.WriteSample(self.video, &sample).ctx(what)?;
            Ok(true)
        }
    }

    fn write_audio(&self, p: &Packet) -> Res<()> {
        let what = "Cannot write the audio";
        unsafe {
            let buf = MFCreateMemoryBuffer(p.pcm.len() as u32).ctx(what)?;
            let mut data = std::ptr::null_mut();
            buf.Lock(&mut data, None, None).ctx(what)?;
            std::ptr::copy_nonoverlapping(p.pcm.as_ptr(), data, p.pcm.len());
            buf.Unlock().ctx(what)?;
            buf.SetCurrentLength(p.pcm.len() as u32).ctx(what)?;
            let sample = MFCreateSample().ctx(what)?;
            sample.AddBuffer(&buf).ctx(what)?;
            let t = |f: u64| (f * 10_000_000 / audio::RATE as u64) as i64;
            let end = p.start + (p.pcm.len() / audio::BLOCK) as u64;
            sample.SetSampleTime(t(p.start)).ctx(what)?;
            sample.SetSampleDuration(t(end) - t(p.start)).ctx(what)?;
            self.sink.WriteSample(self.audio, &sample).ctx(what)
        }
    }
}

/// Switches for a running recording.
#[derive(Default)]
pub struct Control {
    pub stop: AtomicBool,
    pub pause: AtomicBool,
    /// Changed settings, until the recording has taken them over.
    pub update: Mutex<Option<SessionConfig>>,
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
            loop {
                // First the time, then the check: later sound is not confirmed yet.
                let until = frames(&clock);
                let programs = separate.then(|| filter.audible());
                *out.lock().unwrap() = Some(Check { until, programs });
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

/// All sound sources, mixed to one track. Players and platforms use only the first track.
struct Sound {
    tracks: Vec<Track>,
    next_id: usize,
    mixer: Mixer,
    clock: Arc<Clock>,
    filter: Arc<Filter>,
    microphone: Option<Input>,
    /// Record everything the PC plays.
    everything: bool,
    /// Record only the apps in the video.
    watch: Option<Watch>,
    check: Option<Check>,
}

impl Sound {
    /// Before the recording: waits for the devices and reports errors.
    fn open(cfg: &SessionConfig, clock: &Arc<Clock>, filter: &Arc<Filter>) -> Res<Self> {
        let mut s = Self {
            tracks: Vec::new(),
            next_id: 0,
            mixer: Mixer::new(),
            clock: clock.clone(),
            filter: filter.clone(),
            microphone: None,
            everything: false,
            watch: None,
            check: None,
        };
        s.change(cfg);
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

    /// Takes over the settings, also while recording.
    fn change(&mut self, cfg: &SessionConfig) {
        self.microphone = cfg.audio.clone().map(Input::Microphone);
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
            Some(Check { programs: Some(list), .. }) => out.extend(list.iter().cloned().map(Input::App)),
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
            std::thread::spawn(move || drop(t));
        }
        for input in wanted.into_iter().filter(|_| open) {
            if self.tracks.iter().any(|t| t.input == input) {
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

    fn error(&self) -> Option<String> {
        self.tracks.iter().find_map(Track::error)
    }

    fn hint(&self) -> Option<&'static str> {
        matches!(self.check, Some(Check { programs: None, .. })).then_some(ALL_SOUND_HINT)
    }

    /// The next part of the mixed track; with `rest` everything that is left.
    fn next(&mut self, rest: bool) -> Option<Packet> {
        if !rest {
            self.follow();
            self.poll();
        }
        let confirmed = self.check.as_ref().map_or(0, |c| c.until);
        for t in &mut self.tracks {
            let Sounding::On(r) = &t.state else { continue };
            t.held.extend(r.packets.try_iter());
            let until = if matches!(t.input, Input::App(_)) { confirmed } else { u64::MAX };
            while let Some(p) = t.held.pop_front_if(|p| p.end() <= until) {
                self.mixer.add(t.id, &p);
            }
        }
        self.mixer.take(rest, frames(&self.clock))
    }

    fn write(&mut self, writer: &Writer, rest: bool) -> Res<()> {
        self.next(rest).map_or(Ok(()), |p| writer.write_audio(&p))
    }

    fn finish(&mut self) {
        for t in &mut self.tracks {
            match &mut t.state {
                Sounding::On(r) => r.finish(),
                state => *state = Sounding::Off,
            }
        }
        // One last check confirms the end of the recording.
        self.watch = None;
        if let Some(Check { until, programs: Some(list) }) = &mut self.check {
            (*until, *list) = (u64::MAX, self.filter.audible());
            self.update_tracks(false);
        }
    }
}

impl Track {
    fn error(&self) -> Option<String> {
        match (&self.state, &self.input) {
            (Sounding::Failed(_), Input::App(p)) => Some(format!("Cannot record the sound of {}", p.name)),
            (Sounding::Failed(e), _) => Some(e.clone()),
            _ => None,
        }
    }
}

pub fn record(
    cfg: &SessionConfig,
    path: &Path,
    filter: &Arc<Filter>,
    webcam: &LiveWebcam,
    control: &Control,
    progress: &Mutex<Progress>,
) -> Res<()> {
    let _rt = Runtime::new()?;
    let gpu = Gpu::new()?;
    let source = Source::open(&gpu, cfg)?;
    let latest = gpu.texture(source.size.0, source.size.1)?;
    let clean = gpu.texture(source.size.0, source.size.1)?;
    let mut cfg = cfg.clone();
    // Without webcam and border, the display goes straight to the encoder.
    let mut composer = if webcam.get().on || !cfg.layout.covers(cfg.out_size) {
        Some(Composer::new(&gpu, &clean, source.size, &cfg)?)
    } else {
        None
    };
    let mut conv = match &composer {
        Some(c) => c.converter(&gpu)?,
        None => Converter::new(&gpu, &clean, source.size, cfg.layout.src, cfg.out_size, cfg.fps, Colors::Video)?,
    };
    let clock = Arc::new(Clock::default());
    let mut sound = Sound::open(&cfg, &clock, filter)?;
    let writer = match Writer::new(&gpu, path, &cfg, true) {
        Ok(w) => w,
        // Some graphics cards reject the size or format; the processor does the work then.
        Err(_) => Writer::new(&gpu, path, &cfg, false).ctx("Cannot start the video encoder")?,
    };

    let m = &cfg.monitor;
    let area = RECT { left: m.x, top: m.y, right: m.x + m.w, bottom: m.y + m.h };
    let (mut pending, mut have_clean) = (false, false);
    let mut blocked_until: Option<Instant> = None;
    let mut blocked_since: Option<Instant> = None;
    let opened = Instant::now();
    let mut started = false;
    let mut n = 0u64;
    let mut result = Ok(());

    while !control.stop.load(Ordering::Relaxed) {
        if let Some(new) = control.update.lock().unwrap().take() {
            source.show_cursor(new.cursor);
            sound.change(&new);
            if let (Some(c), Some(img)) = (&composer, &new.background)
                && !cfg.background.as_ref().is_some_and(|old| Arc::ptr_eq(old, img))
            {
                c.set_background(&gpu, img);
            }
            cfg = new;
        }
        // Order matters: fetch the frame first, then check whether it was clean.
        match source.latest(&gpu, &latest) {
            Ok(new) => pending |= new,
            Err(e) => {
                result = Err(e);
                break;
            }
        }
        let now = Instant::now();
        let mut note = None;
        if let Some(title) = filter.offender(&area) {
            // Grace period so the minimize animation is not visible either.
            blocked_until = Some(now + Duration::from_millis(350));
            let since = *blocked_since.get_or_insert(now);
            if since.elapsed() > Duration::from_secs(2) {
                let title = if title.is_empty() { "A window".into() } else { format!("“{title}”") };
                note = Some(format!("{title} cannot be hidden, video is frozen"));
            }
        } else {
            blocked_since = None;
        }
        if pending && blocked_until.is_none_or(|t| now >= t) {
            unsafe { gpu.context.CopyResource(&clean, &latest) };
            pending = false;
            have_clean = true;
        }
        if !have_clean {
            if opened.elapsed() > Duration::from_secs(8) {
                result = Err(note.unwrap_or_else(|| "Windows does not provide a picture of this display.".into()));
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
            if picture.is_some() && composer.is_none() {
                match Composer::new(&gpu, &clean, source.size, &cfg).and_then(|c| Ok((c.converter(&gpu)?, c))) {
                    Ok((v, c)) => (conv, composer) = (v, Some(c)),
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            let drawn = composer.as_mut().map_or(Ok(()), |c| c.run(&gpu, picture.as_ref().map(|(w, f)| (w, f))));
            if let Err(e) = drawn.and_then(|_| writer.write_frame(&conv, n, cfg.fps)) {
                result = Err(e);
                break;
            }
        }
        if let Err(e) = sound.write(&writer, false) {
            result = Err(e);
            break;
        }
        let position = clock.position(Instant::now()).unwrap_or(0.0);
        *progress.lock().unwrap() = Progress { seconds: position as u64, paused, note: note.or_else(|| sound.error()), hint: sound.hint() };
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
        let _ = sound.write(&writer, true);
    }
    drop(source);
    if !started {
        // Without a single frame there is no usable file.
        drop(writer);
        let _ = std::fs::remove_file(path);
        return result.and(Err("The recording was stopped before the first frame arrived.".into()));
    }
    let done = unsafe { writer.sink.Finalize() }.ctx("Cannot finish the video file");
    match (result, done) {
        (Err(e), Ok(())) => Err(format!("{e}. What was recorded until then is in {}.", path.display())),
        (Err(e), Err(_)) | (Ok(()), Err(e)) => Err(e),
        (Ok(()), Ok(())) => Ok(()),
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
        let out_size = format.size().unwrap_or(display);
        SessionConfig {
            monitor: MonitorInfo { handle: 0, name: String::new(), x: 0, y: 0, w: 1920, h: 1080, scale: 1.0 },
            wallpaper: Default::default(),
            label_dark: false,
            label_shadow: false,
            apps: Vec::new(),
            taskbar: false,
            cursor: false,
            audio: None,
            system_audio: true,
            sound_from: SoundFrom::All,
            webcam: Webcam::default(),
            layout: FrameLayout::new(display, out_size, fit, 0.0),
            background: Some(Arc::new(image::RgbaImage::from_pixel(out_size.0, out_size.1, image::Rgba([0, 0, 200, 255])))),
            out_size,
            fps: 60,
            bitrate: 8_000_000,
            output: None,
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

    #[test]
    #[ignore]
    fn picture_is_put_together_correctly() {
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new().unwrap();
        let d = display(&gpu);
        let (green, red, blue, pink) = ([0, 200, 0], [200, 0, 0], [0, 0, 200], [200, 0, 200]);
        let webcam = Webcam { on: true, x: 1.0, y: 1.0, size: 0.5, ..Default::default() };

        let cfg = config(Format::TikTok, Fit::Whole);
        let mut c = Composer::new(&gpu, &d, (1920, 1080), &cfg).unwrap();
        c.run(&gpu, Some((&webcam, &frame(1)))).unwrap();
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
            c.run(&gpu, Some((&moved, &frame(1)))).unwrap();
            for (at, want) in [(inside, pink), (outside, blue), ((1070, 1910), blue)] {
                let got = pixel(&gpu, &c.canvas, at.0, at.1);
                assert!(near(got, want), "moved, {size} {at:?}: {got:?} instead of {want:?}");
            }
        }
        // Switched off again: nothing may be left over.
        c.run(&gpu, None).unwrap();
        assert!(near(pixel(&gpu, &c.canvas, 1070, 1910), blue));
        // Another wallpaper while recording.
        c.set_background(&gpu, &RgbaImage::from_pixel(1080, 1920, image::Rgba([200, 200, 0, 255])));
        c.run(&gpu, None).unwrap();
        assert!(near(pixel(&gpu, &c.canvas, 1070, 1910), [200, 200, 0]));
        assert!(near(pixel(&gpu, &c.canvas, 100, 662), green));

        // The left part fills the video, so nothing of the red half is visible.
        let mut c = Composer::new(&gpu, &d, (1920, 1080), &config(Format::TikTok, Fit::Fill)).unwrap();
        c.run(&gpu, None).unwrap();
        for (x, y) in [(2, 2), (1077, 2), (2, 1917), (1077, 1917)] {
            assert!(near(pixel(&gpu, &c.canvas, x, y), green));
        }
    }

    /// Switches the sound off and on again while writing; the track has no gaps.
    #[test]
    #[ignore]
    fn sound_can_be_switched_while_recording() {
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new().unwrap();
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.system_audio = false;
        let mut c = Composer::new(&gpu, &display(&gpu), (1920, 1080), &cfg).unwrap();
        let conv = c.converter(&gpu).unwrap();
        let path = dir.join("Sound.mp4");
        let writer = Writer::new(&gpu, &path, &cfg, true).or_else(|_| Writer::new(&gpu, &path, &cfg, false)).unwrap();
        let clock = Arc::new(Clock::default());
        let mut sound = Sound::open(&cfg, &clock, &Arc::new(Filter::new(&[]))).unwrap();
        let _tone = audio::tests::Tone::play();
        let mut seen = Vec::new();
        for n in 0..240u64 {
            if n % 80 == 40 {
                cfg.system_audio = !cfg.system_audio;
                sound.change(&cfg);
            }
            clock.run(Instant::now());
            c.run(&gpu, None).unwrap();
            writer.write_frame(&conv, n, 60).unwrap();
            sound.write(&writer, false).unwrap();
            assert_eq!(sound.error(), None);
            seen.push(sound.tracks.iter().any(|t| matches!(t.state, Sounding::On(_))));
            let due = clock.due((n + 1) as f64 / 60.0).unwrap();
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        clock.pause(Instant::now());
        sound.finish();
        sound.write(&writer, true).unwrap();
        unsafe { writer.sink.Finalize() }.unwrap();
        // Off, on from frame 40, off from 120, on from 200; opening may take a moment.
        assert!(!seen[39] && seen[110] && !seen[121] && seen[239]);
        let end = clock.position(Instant::now()).unwrap();
        let written = sound.mixer.written as f64 / audio::RATE as f64;
        assert!((end - written).abs() < 0.05, "{end} {written}");
    }

    fn player(folder: &str, window: WindowMode) -> AppEntry {
        let target = Some(Player::exe(folder).display().to_string());
        AppEntry { id: folder.into(), name: folder.into(), target, choice: Choice { icon: false, window }, ..Default::default() }
    }

    /// Two other programs play different tones; only the allowed one is heard, also after changes.
    #[test]
    #[ignore]
    fn only_allowed_apps_are_heard() {
        let _rt = Runtime::new().unwrap();
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.sound_from = SoundFrom::Apps;
        cfg.apps = vec![player("first", WindowMode::Open), player("second", WindowMode::Off)];
        let _first = Player::start("first", 700, None);
        let filter = Arc::new(Filter::new(&cfg.apps));
        let clock = Arc::new(Clock::default());
        let mut sound = Sound::open(&cfg, &clock, &filter).unwrap();
        clock.run(Instant::now());
        let mut pcm = Vec::new();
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
                sound.change(&cfg);
            }
            if let Some(p) = sound.next(false) {
                assert_eq!(p.start as usize, pcm.len() / audio::BLOCK);
                pcm.extend(p.pcm);
            }
            assert_eq!((sound.error(), sound.hint()), (None, None));
            std::thread::sleep(Duration::from_millis(10));
        }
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
        cfg.sound_from = SoundFrom::Apps;
        cfg.apps = vec![player("parent", WindowMode::Open), player("child", WindowMode::Off)];
        let _both = Player::start("parent", 850, Some(("child", 1550)));
        std::thread::sleep(Duration::from_millis(1000));
        // The hidden app is listed only in the second round.
        let levels = [1, 2].map(|known| {
            let clock = Arc::new(Clock::default());
            let filter = Arc::new(Filter::new(&cfg.apps[..known]));
            let begin = Instant::now();
            println!("{} trees, checked in {:?}", filter.audible().len(), begin.elapsed());
            let mut sound = Sound::open(&cfg, &clock, &filter).unwrap();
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

    /// Sound that arrived after the last check waits for the next one.
    #[test]
    fn unconfirmed_sound_is_held_back() {
        let program = |pid| Program { pid, created: Some(1), name: "App".into() };
        let clock = Arc::new(Clock::default());
        let mut cfg = config(Format::Square, Fit::Whole);
        cfg.system_audio = false;
        let mut s = Sound::open(&cfg, &clock, &Arc::new(Filter::new(&[]))).unwrap();
        let (tx, packets) = channel();
        s.tracks.push(Track { id: 7, input: Input::App(program(5)), state: Sounding::On(Recorder::fake(packets)), held: VecDeque::new() });
        s.mixer.start(7);
        let packet = |start| Packet { start, pcm: vec![1; 100 * audio::BLOCK] };
        let check = |until, pids: &[u32]| Some(Check { until, programs: Some(pids.iter().map(|p| program(*p)).collect()) });
        tx.send(packet(0)).unwrap();
        tx.send(packet(100)).unwrap();
        // The check began before the end of the second packet.
        s.check = check(150, &[5]);
        let p = s.next(false).unwrap();
        assert_eq!((p.start, p.end()), (0, 100));
        assert!(s.next(false).is_none());
        // The next check no longer allows the process: the rest is never heard.
        s.check = check(400, &[]);
        assert!(s.next(false).is_none() && s.tracks.is_empty());
        // Windows cannot separate sound by app: everything is recorded, with a hint.
        assert_eq!(s.hint(), None);
        s.check = Some(Check { until: 0, programs: None });
        assert!(s.wanted() == [Input::System] && s.hint().is_some());
    }

    /// Writes one video per shape with a pause in the middle, to check with a player:
    /// `%TEMP%\clean-recorder-test`. Plays a barely audible tone that must end up in the sound.
    #[test]
    #[ignore]
    fn every_shape_can_be_written() {
        let dir = std::env::temp_dir().join("clean-recorder-test");
        std::fs::create_dir_all(&dir).unwrap();
        let _rt = Runtime::new().unwrap();
        let gpu = Gpu::new().unwrap();
        let d = display(&gpu);
        let webcam = Webcam { on: true, ..Default::default() };
        for format in [Format::TikTok, Format::InstagramFeed, Format::Square, Format::YouTube] {
            let cfg = config(format, Fit::Whole);
            let mut c = Composer::new(&gpu, &d, (1920, 1080), &cfg).unwrap();
            let conv = c.converter(&gpu).unwrap();
            let path = dir.join(format!("{format:?}.mp4"));
            let writer = Writer::new(&gpu, &path, &cfg, true).or_else(|e| {
                println!("{format:?}: without hardware encoder: {}", e.message());
                Writer::new(&gpu, &path, &cfg, false)
            });
            let writer = writer.unwrap();
            let clock = Arc::new(Clock::default());
            let mut sound = Sound::open(&cfg, &clock, &Arc::new(Filter::new(&[]))).unwrap();
            let _tone = audio::tests::Tone::play();
            let mut written = 0;
            for n in 0..120u64 {
                if n == 60 {
                    clock.pause(Instant::now());
                    std::thread::sleep(Duration::from_millis(700));
                    sound.write(&writer, false).unwrap();
                }
                clock.run(Instant::now());
                c.run(&gpu, Some((&webcam, &frame(n)))).unwrap();
                written += writer.write_frame(&conv, n, 60).unwrap() as u32;
                sound.write(&writer, false).unwrap();
                let due = clock.due((n + 1) as f64 / 60.0).unwrap();
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
            clock.pause(Instant::now());
            sound.finish();
            sound.write(&writer, true).unwrap();
            unsafe { writer.sink.Finalize() }.unwrap();
            println!("{format:?}: {written} of 120 frames, {:.3} s", clock.position(Instant::now()).unwrap());
            assert!(written > 110);
        }
    }
}
