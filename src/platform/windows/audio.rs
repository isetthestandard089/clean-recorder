//! Audio capture from the microphone and of the sound the PC plays (WASAPI, 48 kHz stereo).

use super::clock::Clock;
use crate::model::Device;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_NOT_FOUND};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::HSTRING;

pub const RATE: u32 = 48_000;
/// Bytes per frame: two channels of 16 bits each.
pub const BLOCK: usize = 4;

const FORMAT: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: WAVE_FORMAT_PCM as u16,
    nChannels: 2,
    nSamplesPerSec: RATE,
    nAvgBytesPerSec: RATE * BLOCK as u32,
    nBlockAlign: BLOCK as u16,
    wBitsPerSample: 16,
    cbSize: 0,
};

pub struct Packet {
    pub start: u64,
    pub pcm: Vec<u8>,
}

struct ComMta;
impl ComMta {
    fn new() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Self
    }
}
impl Drop for ComMta {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// All active recording devices, default device first.
pub fn audio_devices() -> Vec<Device> {
    std::thread::spawn(|| {
        let _com = ComMta::new();
        list().unwrap_or_default()
    })
    .join()
    .unwrap_or_default()
}

fn list() -> windows::core::Result<Vec<Device>> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let default = en.GetDefaultAudioEndpoint(eCapture, eConsole).ok().and_then(|d| id_of(&d));
        let all = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..all.GetCount()? {
            let d = all.Item(i)?;
            let Some(id) = id_of(&d) else { continue };
            let name = d
                .OpenPropertyStore(STGM_READ)
                .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
                .map(|v| v.to_string())
                .unwrap_or_default();
            out.push(Device { id, name: if name.is_empty() { format!("Recording device {}", i + 1) } else { name } });
        }
        out.sort_by_key(|d| (Some(&d.id) != default.as_ref(), d.name.to_lowercase()));
        Ok(out)
    }
}

/// What to record.
#[derive(Clone, PartialEq)]
pub enum Input {
    Microphone(Device),
    /// Everything the PC plays on its default output.
    System,
}

impl Input {
    fn name(&self) -> &str {
        match self {
            Input::Microphone(d) => &d.name,
            Input::System => "PC sound",
        }
    }
}

pub struct Recorder {
    pub packets: Receiver<Packet>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Packets start with the first video frame, as told by the clock, or at the current position of
    /// a running video.
    pub fn open(input: Input, clock: Arc<Clock>) -> Result<Self, String> {
        let (tx, packets) = channel();
        let (ready_tx, ready) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (s, i) = (stop.clone(), input.clone());
        let begin = clock.position(Instant::now()).map_or(0, |p| (p * RATE as f64) as u64);
        let thread = std::thread::spawn(move || {
            let _com = ComMta::new();
            match Connection::open(&i) {
                Ok(c) => {
                    let _ = ready_tx.send(Ok(()));
                    pump(&i, c, &s, &clock, &tx, begin);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        });
        let me = Self { packets, stop, thread: Some(thread) };
        let name = input.name();
        match (ready.recv(), &input) {
            (Ok(Ok(())), _) => Ok(me),
            (Ok(Err(e)), Input::Microphone(_)) if e.code() == E_ACCESSDENIED => Err(format!(
                "Windows does not allow access to “{name}”. Turn on access for desktop apps in Settings under Privacy & security, Microphone."
            )),
            (Ok(Err(e)), Input::System) if e.code() == ERROR_NOT_FOUND.to_hresult() => {
                Err("Cannot record PC sound because no speakers or headphones are connected.".into())
            }
            (Ok(Err(e)), _) => Err(format!("Cannot open “{name}”: {}", e.message())),
            (Err(_), _) => Err(format!("Cannot open “{name}”.")),
        }
    }

    pub fn finish(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish();
    }
}

struct Connection {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    id: String,
}

impl Connection {
    fn open(input: &Input) -> windows::core::Result<Self> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (dev, loopback) = match input {
                Input::Microphone(d) => (en.GetDevice(&HSTRING::from(&d.id))?, 0),
                Input::System => (en.GetDefaultAudioEndpoint(eRender, eConsole)?, AUDCLNT_STREAMFLAGS_LOOPBACK),
            };
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            // Windows converts the device's sample rate and channels for us.
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | loopback;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &FORMAT, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { client, capture, id: id_of(&dev).unwrap_or_default() })
        }
    }

    /// `Ok(None)`: nothing new. `Err`: the device is gone.
    fn next(&self) -> windows::core::Result<Option<(Instant, Vec<u8>)>> {
        unsafe {
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(None);
            }
            let mut data = std::ptr::null_mut();
            let (mut frames, mut flags, mut qpc) = (0u32, 0u32, 0u64);
            self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
            let bytes = frames as usize * BLOCK;
            let pcm = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                vec![0; bytes]
            } else {
                std::slice::from_raw_parts(data, bytes).to_vec()
            };
            let _ = self.capture.ReleaseBuffer(frames);
            // Packet age from the Windows clock, otherwise estimated from its length.
            let valid = qpc > 0 && flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0;
            let age = if valid { qpc_now().saturating_sub(qpc) as f64 / 1e7 } else { frames as f64 / RATE as f64 };
            let now = Instant::now();
            Ok(Some((now.checked_sub(Duration::from_secs_f64(age)).unwrap_or(now), pcm)))
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

fn id_of(d: &IMMDevice) -> Option<String> {
    unsafe {
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn default_output() -> Option<String> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        id_of(&en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?)
    }
}

/// Maps packets to video time and fills gaps with silence so picture and sound stay in sync.
pub struct Aligner {
    written: u64,
}

impl Aligner {
    /// `begin`: position of the first packet, in frames.
    pub fn new(begin: u64) -> Self {
        Self { written: begin }
    }

    /// `at`: start of the packet relative to the start of the video, in frames (may be negative).
    pub fn place(&mut self, at: i64, pcm: &[u8]) -> Option<Packet> {
        let frames = (pcm.len() / BLOCK) as i64;
        let end = at + frames;
        if end <= 0 {
            return None;
        }
        let tolerance = RATE as i64 / 25; // 40 ms: smaller deviations are just measurement noise.
        let drift = at - self.written as i64;
        let start = self.written;
        let mut out = Vec::with_capacity(pcm.len());
        let mut skip = 0i64;
        if drift > tolerance {
            out.resize(drift as usize * BLOCK, 0);
        } else if drift < -tolerance {
            skip = (-drift).min(frames);
        }
        out.extend_from_slice(&pcm[skip as usize * BLOCK..]);
        if out.is_empty() {
            return None;
        }
        self.written += (out.len() / BLOCK) as u64;
        Some(Packet { start, pcm: out })
    }

    /// Silence up to a point in time, for example after the device was unplugged.
    pub fn silence_until(&mut self, frame: u64) -> Option<Packet> {
        let n = frame.checked_sub(self.written).filter(|n| *n > 0)?;
        let start = self.written;
        self.written = frame;
        Some(Packet { start, pcm: vec![0; n as usize * BLOCK] })
    }
}

/// Adds up several sources to one track without gaps. Sources come and go while recording;
/// without any source the track is silent.
pub struct Mixer {
    /// `None` while the source is off.
    waiting: Vec<Option<VecDeque<i16>>>,
    /// Length of the track so far, in frames.
    pub written: u64,
}

impl Mixer {
    pub fn new(sources: usize) -> Self {
        Self { waiting: vec![None; sources], written: 0 }
    }

    /// From now on the track waits for sound from this source.
    pub fn start(&mut self, source: usize) {
        self.waiting[source] = Some(VecDeque::new());
    }

    pub fn stop(&mut self, source: usize) {
        self.waiting[source] = None;
    }

    pub fn add(&mut self, source: usize, p: &Packet) {
        let Some(w) = &mut self.waiting[source] else { return };
        // A source that joins later does not fit exactly: cut off what is too early, fill what is missing.
        let next = self.written + (w.len() * 2 / BLOCK) as u64;
        w.extend(std::iter::repeat_n(0, p.start.saturating_sub(next) as usize * BLOCK / 2));
        let early = next.saturating_sub(p.start) as usize * BLOCK;
        w.extend(p.pcm.chunks_exact(2).skip(early / 2).map(|b| i16::from_le_bytes([b[0], b[1]])));
    }

    /// Everything that has arrived from all sources; with `rest` also what only some of them have.
    /// Without sources: silence up to `now`, the position in the video in frames.
    pub fn take(&mut self, rest: bool, now: u64) -> Option<Packet> {
        let lengths = self.waiting.iter().flatten().map(|w| w.len());
        let n = if rest { lengths.max() } else { lengths.min() };
        let n = n.unwrap_or(now.saturating_sub(self.written) as usize * BLOCK / 2);
        if n == 0 {
            return None;
        }
        let mut sum = vec![0i32; n];
        for w in self.waiting.iter_mut().flatten() {
            let have = w.len().min(n);
            for (s, v) in sum.iter_mut().zip(w.drain(..have)) {
                *s += v as i32;
            }
        }
        let pcm = sum.iter().flat_map(|v| ((*v).clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_le_bytes()).collect();
        let start = self.written;
        self.written += (n * 2 / BLOCK) as u64;
        Some(Packet { start, pcm })
    }
}

fn pump(input: &Input, first: Connection, stop: &AtomicBool, clock: &Clock, tx: &Sender<Packet>, begin: u64) {
    let frames = |seconds: f64| (seconds * RATE as f64).round() as i64;
    let mut align = Aligner::new(begin);
    let mut connection = Some(first);
    let mut checked = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(8));
        while let Some(c) = &connection {
            match c.next() {
                Ok(None) => break,
                Ok(Some((at, pcm))) => {
                    let length = Duration::from_secs_f64((pcm.len() / BLOCK) as f64 / RATE as f64);
                    if let Some(position) = clock.locate(at, length)
                        && let Some(p) = align.place(frames(position), &pcm)
                        && tx.send(p).is_err()
                    {
                        return;
                    }
                }
                Err(_) => connection = None,
            }
        }
        // Follow along when the output changes, for example after plugging in headphones.
        if matches!(input, Input::System) && checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            let now = default_output();
            if now.is_some() && now.as_ref() != connection.as_ref().map(|c| &c.id) {
                connection = Connection::open(input).ok();
            }
        }
        // Device gone or nothing playing: stay at most one second behind the picture.
        if let Some(position) = clock.position(Instant::now()) {
            let now = frames(position) as u64;
            if now > align.written + RATE as u64
                && let Some(p) = align.silence_until(now - RATE as u64 / 2)
                && tx.send(p).is_err()
            {
                return;
            }
        }
    }
    // The audio track ends with the picture and is never empty, even for short recordings.
    if let Some(position) = clock.position(Instant::now())
        && let Some(p) = align.silence_until(frames(position) as u64)
    {
        let _ = tx.send(p);
    }
}

/// Windows clock in steps of 100 ns, matching the WASAPI timestamps.
fn qpc_now() -> u64 {
    use windows::Win32::System::Performance::*;
    let (mut c, mut f) = (0i64, 1i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (c as i128 * 10_000_000 / f.max(1) as i128) as u64
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Plays 1000 Hz at -54 dB on the default output until dropped.
    pub struct Tone(Arc<AtomicBool>, Option<JoinHandle<()>>);
    impl Tone {
        pub fn play() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let s = stop.clone();
            let thread = std::thread::spawn(move || unsafe {
                let _com = ComMta::new();
                let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
                let client: IAudioClient = en.GetDefaultAudioEndpoint(eRender, eConsole).unwrap().Activate(CLSCTX_ALL, None).unwrap();
                let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &FORMAT, None).unwrap();
                let render: IAudioRenderClient = client.GetService().unwrap();
                let size = client.GetBufferSize().unwrap();
                client.Start().unwrap();
                let mut n = 0u32;
                while !s.load(Ordering::Relaxed) {
                    let free = size - client.GetCurrentPadding().unwrap();
                    if free > 0 {
                        let out = std::slice::from_raw_parts_mut(render.GetBuffer(free).unwrap() as *mut [i16; 2], free as usize);
                        for o in out {
                            let v = (n as f32 / RATE as f32 * 1000.0 * std::f32::consts::TAU).sin() * 65.0;
                            *o = [v as i16; 2];
                            n = (n + 1) % RATE;
                        }
                        render.ReleaseBuffer(free, 0).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = client.Stop();
            });
            Self(stop, Some(thread))
        }
    }
    impl Drop for Tone {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            let _ = self.1.take().unwrap().join();
        }
    }

    #[test]
    fn continuous_audio_is_unchanged() {
        let mut a = Aligner::new(0);
        for i in 0..100i64 {
            let p = a.place(i * 480 + (i % 3) * 40, &[1; 480 * BLOCK]).unwrap();
            assert_eq!(p.start, i as u64 * 480);
            assert_eq!(p.pcm.len(), 480 * BLOCK);
        }
    }

    #[test]
    fn gaps_become_silence() {
        let mut a = Aligner::new(0);
        a.place(0, &[1; 480 * BLOCK]);
        let p = a.place(48_000, &[1; 480 * BLOCK]).unwrap();
        assert_eq!(p.start, 480);
        assert_eq!(a.written, 48_480);
        assert_eq!(p.pcm[0], 0);
        assert_eq!(*p.pcm.last().unwrap(), 1);
    }

    #[test]
    fn audio_before_the_video_is_dropped() {
        let mut a = Aligner::new(0);
        assert!(a.place(-960, &[1; 480 * BLOCK]).is_none());
        assert_eq!(a.silence_until(100).unwrap().pcm.len(), 100 * BLOCK);
        assert!(a.silence_until(100).is_none());
    }

    fn packet(values: &[i16]) -> Packet {
        Packet { start: 0, pcm: values.iter().flat_map(|v| v.to_le_bytes()).collect() }
    }

    #[test]
    fn sources_are_mixed_and_never_wrap() {
        let mut m = Mixer::new(2);
        m.start(0);
        m.start(1);
        m.add(0, &packet(&[100, -100, 30_000, -30_000, 7, 7]));
        assert!(m.take(false, 99).is_none());
        m.add(1, &packet(&[1, 1, 30_000, -30_000]));
        let p = m.take(false, 99).unwrap();
        assert_eq!((p.start, p.pcm), (0, packet(&[101, -99, i16::MAX, i16::MIN]).pcm));
        // At the end the longer source is kept.
        let p = m.take(true, 99).unwrap();
        assert_eq!((p.start, p.pcm), (2, packet(&[7, 7]).pcm));
        assert!(m.take(true, 99).is_none());
    }

    #[test]
    fn sources_join_and_leave_while_recording() {
        let at = |start, values: &[i16]| Packet { start, ..packet(values) };
        let mut m = Mixer::new(2);
        // Silence as long as nothing is switched on.
        let p = m.take(false, 3).unwrap();
        assert_eq!((p.start, p.pcm), (0, packet(&[0; 6]).pcm));
        assert!(m.take(false, 3).is_none());
        // Sound from before joining is cut off.
        m.start(0);
        m.add(0, &at(2, &[1, 1, 2, 2]));
        let p = m.take(false, 9).unwrap();
        assert_eq!((p.start, p.pcm), (3, packet(&[2, 2]).pcm));
        // The second source joins late: the gap is filled.
        m.start(1);
        m.add(0, &at(4, &[3, 3, 4, 4]));
        m.add(1, &at(5, &[10, 10]));
        let p = m.take(false, 9).unwrap();
        assert_eq!((p.start, p.pcm), (4, packet(&[3, 3, 14, 14]).pcm));
        // Leaving again: the other one goes on alone, then silence.
        m.stop(1);
        m.add(0, &at(6, &[5, 5]));
        assert_eq!(m.take(false, 9).unwrap().pcm, packet(&[5, 5]).pcm);
        m.stop(0);
        m.add(0, &at(7, &[6, 6]));
        let p = m.take(false, 9).unwrap();
        assert_eq!((p.start, p.pcm), (7, packet(&[0; 4]).pcm));
    }
}
