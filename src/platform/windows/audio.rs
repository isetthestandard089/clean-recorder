//! Audio capture from the microphone and of the sound the PC plays (WASAPI, 48 kHz stereo).

use super::clock::Clock;
use super::filter::Program;
use crate::model::{Device, Level, Volumes};
use std::collections::{BTreeMap, VecDeque};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{E_ACCESSDENIED, E_POINTER, ERROR_NOT_FOUND, ERROR_TIMEOUT};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, HSTRING, Interface, Ref, implement};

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

impl Packet {
    pub fn end(&self) -> u64 {
        self.start + (self.pcm.len() / BLOCK) as u64
    }
}

pub struct ComMta;
impl ComMta {
    pub fn new() -> Self {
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
    /// Only what this process and its child processes play.
    App(Program),
}

impl Input {
    fn name(&self) -> &str {
        match self {
            Input::Microphone(d) => &d.name,
            Input::System => "PC sound",
            Input::App(p) => &p.name,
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

    /// Without a device, for tests.
    #[cfg(test)]
    pub fn fake(packets: Receiver<Packet>) -> Self {
        Self { packets, stop: Arc::default(), thread: None }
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
            let devices = || CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL);
            let (client, id, loopback) = match input {
                Input::Microphone(d) => {
                    let dev = devices()?.GetDevice(&HSTRING::from(&d.id))?;
                    (dev.Activate(CLSCTX_ALL, None)?, d.id.clone(), 0)
                }
                Input::System => {
                    let dev = devices()?.GetDefaultAudioEndpoint(eRender, eConsole)?;
                    (dev.Activate(CLSCTX_ALL, None)?, id_of(&dev).unwrap_or_default(), AUDCLNT_STREAMFLAGS_LOOPBACK)
                }
                Input::App(p) => (process_client(p.pid)?, String::new(), AUDCLNT_STREAMFLAGS_LOOPBACK),
            };
            let client: IAudioClient = client;
            // Windows converts the device's sample rate and channels for us.
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | loopback;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &FORMAT, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { client, capture, id })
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

/// Plays sound on the default output, in the format of the mixer.
pub struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    id: Option<String>,
}

impl Output {
    pub fn open() -> windows::core::Result<Self> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &FORMAT, None)?;
            let render = client.GetService()?;
            client.Start()?;
            Ok(Self { client, render, id: id_of(&device) })
        }
    }

    /// How many frames can be written so that no more than `ahead` are waiting.
    pub fn room(&self, ahead: usize) -> windows::core::Result<usize> {
        let (size, waiting) = unsafe { (self.client.GetBufferSize()?, self.client.GetCurrentPadding()?) };
        Ok(ahead.min(size as usize).saturating_sub(waiting as usize))
    }

    /// Not more than `room`.
    pub fn write(&self, pcm: &[u8]) -> windows::core::Result<()> {
        unsafe {
            let frames = (pcm.len() / BLOCK) as u32;
            let to = self.render.GetBuffer(frames)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr(), to, frames as usize * BLOCK);
            self.render.ReleaseBuffer(frames, 0)
        }
    }

    /// Windows uses another output by now, or this one is gone.
    pub fn outdated(&self) -> bool {
        let now = default_output();
        self.room(1).is_err() || (now.is_some() && now != self.id)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);
impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Client for the sound of a process and its child processes (needs Windows build 20348 or later).
fn process_client(pid: u32) -> windows::core::Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = BLOB { cbSize: size_of_val(&params) as u32, pBlobData: &mut params as *mut _ as *mut u8 };
    // Never dropped: Windows would try to free the parameters, which live on the stack.
    let variant = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 { blob },
                ..Default::default()
            }),
        },
    });
    let (tx, done) = channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
    unsafe {
        let path = VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK;
        let operation = ActivateAudioInterfaceAsync(path, &IAudioClient::IID, Some(&*variant), &handler)?;
        done.recv_timeout(Duration::from_secs(5)).map_err(|_| windows::core::Error::from(ERROR_TIMEOUT))?;
        let (mut result, mut client) = (HRESULT(0), None);
        operation.GetActivateResult(&mut result, &mut client)?;
        result.ok()?;
        client.ok_or_else(|| windows::core::Error::from(E_POINTER))?.cast()
    }
}

/// Whether Windows can record the sound of single apps.
pub fn can_separate_apps() -> bool {
    let own = Program { pid: std::process::id(), created: None, ..Default::default() };
    let _com = ComMta::new();
    Connection::open(&Input::App(own)).is_ok()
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

/// Keeps the sum of several sources within the range of the format. Turns loud parts down for a moment
/// instead of cutting them off, which would crackle. Everything else stays exactly as it is.
struct Limiter {
    gain: f32,
}

impl Limiter {
    const MAX: f32 = i16::MAX as f32;
    /// Per frame: 2 ms from full volume to silence, 300 ms back.
    const DOWN: f32 = 1.0 / (0.002 * RATE as f32);
    const UP: f32 = 1.0 / (0.3 * RATE as f32);

    /// `sum`: left and right in turn.
    fn run(&mut self, sum: &[i32]) -> Vec<i16> {
        let mut gains: Vec<f32> = sum
            .chunks(2)
            .map(|f| Self::MAX / f.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0).max(i16::MAX as u32) as f32)
            .collect();
        // Backwards: start turning down shortly before a loud part.
        for i in (1..gains.len()).rev() {
            gains[i - 1] = gains[i - 1].min(gains[i] + Self::DOWN);
        }
        let mut out = Vec::with_capacity(sum.len());
        for (frame, limit) in sum.chunks(2).zip(gains) {
            self.gain = limit.min(self.gain + Self::UP);
            out.extend(frame.iter().map(|v| {
                let v = if self.gain < 1.0 { (*v as f32 * self.gain) as i32 } else { *v };
                v.clamp(-(i16::MAX as i32), i16::MAX as i32) as i16
            }));
        }
        out
    }
}

/// Volume of one source. Changes take a moment, a jump would crackle.
struct Fader {
    now: f32,
    target: f32,
    step: f32,
    /// Before the first sound there is nothing to fade.
    fresh: bool,
}

impl Fader {
    /// 20 ms.
    const FRAMES: f32 = 0.02 * RATE as f32;

    fn new() -> Self {
        Self { now: 1.0, target: 1.0, step: 0.0, fresh: true }
    }

    fn set(&mut self, target: f32) {
        if self.fresh {
            self.now = target;
        }
        if self.target != target {
            self.target = target;
            self.step = (target - self.now) / Self::FRAMES;
        }
    }

    /// Volume of the next frame.
    fn next(&mut self) -> f32 {
        self.fresh = false;
        if self.now != self.target {
            self.now += self.step;
            if (self.target - self.now) * self.step <= 0.0 {
                self.now = self.target;
            }
        }
        self.now
    }
}

/// The next part of all tracks. They come from the same samples in one go, so they always start and end
/// together.
pub struct Block {
    pub start: u64,
    /// Everything, with all volumes.
    pub pcm: Vec<u8>,
    /// Only with separate tracks: the microphone as it was recorded, and the PC sound with the volume of
    /// each app, but without the one for all PC sound. What is muted is silent here as well.
    pub separate: Option<[Vec<u8>; 2]>,
    /// Only with files for every app: the sound of each one that is not silent, of the same length as `pcm`.
    pub parts: Vec<Part>,
}

/// Sound of one app or of the microphone as it was recorded, without any volume. What is muted is silent.
pub struct Part {
    pub channel: Channel,
    pub pcm: Vec<u8>,
    /// More than the noise some programs play all the time.
    pub heard: bool,
}

impl Block {
    pub fn end(&self) -> u64 {
        self.start + (self.pcm.len() / BLOCK) as u64
    }
}

/// What a source belongs to, and what has a level of its own.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Channel {
    /// Everything together.
    Mix,
    Microphone,
    /// All PC sound, also the sum of the apps.
    Pc,
    /// By `AppEntry::id`.
    App(String),
}

/// At 1 exactly the same value.
fn scaled(v: i16, volume: f32) -> i32 {
    if volume == 1.0 { v as i32 } else { (v as f32 * volume).round() as i32 }
}

/// Sound of a source that has not been written yet.
struct Waiting {
    pcm: VecDeque<i16>,
    channel: Channel,
    volume: Fader,
    /// The same for the separate track.
    apart: Fader,
    /// The same for the file of its own, where it is only on or off.
    own: Fader,
    /// Already part of the source of this app: not in the mix once more.
    within: Option<String>,
    /// Whose file the sound belongs to, in the order of `pcm`: number of values and channel. `None`: nobody's.
    owners: VecDeque<(usize, Option<Channel>)>,
}

impl Waiting {
    /// Adds the next values to the files they belong to.
    fn share(&mut self, have: usize, n: usize, files: &mut BTreeMap<Channel, Vec<i32>>) {
        let raw = &self.pcm.make_contiguous()[..have];
        let mut at = 0;
        while at < have {
            let (left, owner) = self.owners.front_mut().map_or((have - at, None), |(left, owner)| (*left, owner.clone()));
            let end = have.min(at + left);
            let volumes: Vec<f32> = (at..end).step_by(2).map(|_| self.own.next()).collect();
            if let Some(channel) = owner {
                let to = files.entry(channel).or_insert_with(|| vec![0; n]);
                for (i, volume) in (at..end).step_by(2).zip(volumes) {
                    for k in i..(i + 2).min(end) {
                        to[k] += scaled(raw[k], volume);
                    }
                }
            }
            if let Some((left, _)) = self.owners.front_mut() {
                *left -= end - at;
                if *left == 0 {
                    self.owners.pop_front();
                }
            }
            at = end;
        }
    }
}

/// Remembers for a moment how loud a channel was. It is shown a little later than it was mixed: the
/// sound of apps arrives in portions, one for each check, and would only flicker otherwise.
#[derive(Default)]
struct Meter {
    /// End of each part and its peak.
    peaks: VecDeque<(u64, f32)>,
    /// When it last reached the limit, and when anything was heard, even with its volume at 0.
    loud: Option<u64>,
    heard: Option<u64>,
}

impl Meter {
    const PART: usize = RATE as usize / 60;
    /// How long the peak stays visible, and how long the marks do.
    const SHOWN: u64 = RATE as u64 / 10;
    const MARKED: u64 = RATE as u64 * 3 / 2;
    /// About -66 dB. Some programs play noise that nobody hears.
    const SILENCE: u16 = 16;

    /// `sum`: left and right in turn, before the limiter.
    fn add(&mut self, start: u64, sum: &[i32]) {
        let mut end = start;
        for part in sum.chunks(Self::PART * 2) {
            end += part.len() as u64 / 2;
            let peak = part.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0) as f32 / i16::MAX as f32;
            if peak >= 1.0 {
                self.loud = Some(end);
            }
            self.peaks.push_back((end, peak));
        }
        while self.peaks.front().is_some_and(|p| p.0 + 2 * (RATE as u64) < end) {
            self.peaks.pop_front();
        }
    }

    fn level(&self, at: u64) -> Level {
        let shown = self.peaks.iter().filter(|p| p.0 <= at && p.0 + Self::SHOWN > at);
        let lately = |t: Option<u64>| t.is_some_and(|t| t + Self::MARKED > at);
        Level { peak: shown.map(|p| p.1).fold(0.0, f32::max), loud: lately(self.loud), quiet: !lately(self.heard) }
    }
}

/// A short recording in memory: every source by itself, before its volume, all of the same length.
pub struct Tape {
    frames: usize,
    length: usize,
    tracks: BTreeMap<usize, (Channel, Vec<i16>)>,
}

impl Tape {
    fn add(&mut self, source: usize, channel: &Channel, raw: &[i16]) {
        let track = self.tracks.entry(source).or_insert_with(|| (channel.clone(), Vec::new()));
        // Perhaps it joined late, or belongs to another app by now.
        track.0 = channel.clone();
        track.1.resize(self.frames * 2, 0);
        track.1.extend_from_slice(raw);
    }

    /// Same length for all, and soft ends, because it is played in a loop.
    fn finish(mut self) -> Self {
        const SOFT: usize = RATE as usize / 200;
        self.frames = self.length;
        for (_, pcm) in self.tracks.values_mut() {
            pcm.resize(self.length * 2, 0);
            let soft = SOFT.min(self.length / 2);
            for i in 0..soft {
                for at in [i, self.length - 1 - i] {
                    for v in &mut pcm[at * 2..at * 2 + 2] {
                        *v = (*v as i32 * i as i32 / soft as i32) as i16;
                    }
                }
            }
        }
        self
    }

    #[cfg(test)]
    pub fn tracks(&self) -> impl Iterator<Item = (&Channel, &[i16])> {
        self.tracks.values().map(|(c, pcm)| (c, &pcm[..]))
    }
}

/// Plays a tape again and again through a mixer like the one of a recording.
pub struct Loop {
    tape: Tape,
    pub mixer: Mixer,
}

impl Loop {
    pub fn new(tape: Tape) -> Self {
        let mut mixer = Mixer::new();
        for (source, (channel, _)) in &tape.tracks {
            mixer.start(*source);
            mixer.set_channel(*source, channel.clone());
        }
        Self { tape, mixer }
    }

    pub fn next(&mut self, frames: usize, volumes: &Volumes) -> Vec<u8> {
        let start = self.mixer.written;
        for (source, (_, pcm)) in &self.tape.tracks {
            let at = (start as usize % self.tape.frames) * 2;
            let part = pcm.iter().cycle().skip(at).take(frames * 2).flat_map(|v| v.to_le_bytes()).collect();
            self.mixer.add(*source, &Packet { start, pcm: part });
        }
        self.mixer.set_volumes(volumes);
        self.mixer.take(false, start + frames as u64).map_or(Vec::new(), |p| p.pcm)
    }
}

/// Adds up several sources to one track without gaps, and on request also to separate ones. Sources come
/// and go while recording; without any source the tracks are silent.
pub struct Mixer {
    /// Also make the separate tracks.
    pub separate: bool,
    /// Also make a part for the file of every app. Only sound that was assigned with `assign` gets into it.
    pub files: bool,
    /// Several processes of an app can be too loud together.
    file_limiters: BTreeMap<Channel, Limiter>,
    waiting: BTreeMap<usize, Waiting>,
    /// Volume of all PC sound, on top of the volume of each source.
    pc: Fader,
    limiter: Limiter,
    /// Several apps together can be too loud in their separate track, too.
    apps_limiter: Limiter,
    meters: BTreeMap<Channel, Meter>,
    tape: Option<Tape>,
    /// Length of the track so far, in frames.
    pub written: u64,
}

impl Mixer {
    pub fn new() -> Self {
        Self {
            waiting: BTreeMap::new(),
            pc: Fader::new(),
            separate: false,
            files: false,
            file_limiters: BTreeMap::new(),
            limiter: Limiter { gain: 1.0 },
            apps_limiter: Limiter { gain: 1.0 },
            meters: BTreeMap::new(),
            tape: None,
            written: 0,
        }
    }

    /// From now on the track waits for sound from this source.
    pub fn start(&mut self, source: usize) {
        let (pcm, owners) = (VecDeque::new(), VecDeque::new());
        let [volume, apart, own] = [(); 3].map(|_| Fader::new());
        self.waiting.insert(source, Waiting { pcm, channel: Channel::Microphone, volume, apart, own, within: None, owners });
    }

    /// `within`: the source is already heard as part of this app.
    pub fn set_within(&mut self, source: usize, within: Option<String>) {
        if let Some(w) = self.waiting.get_mut(&source) {
            w.within = within;
        }
    }

    /// Whose file everything belongs to that was added since the last call. It stays like that, even if the
    /// source belongs to another app before it is written.
    pub fn assign(&mut self, source: usize, owner: Option<Channel>) {
        if let Some(w) = self.waiting.get_mut(&source).filter(|_| self.files) {
            let new = w.pcm.len() - w.owners.iter().map(|o| o.0).sum::<usize>();
            match w.owners.back_mut() {
                Some((n, last)) if *last == owner => *n += new,
                _ if new > 0 => w.owners.push_back((new, owner)),
                _ => {}
            }
        }
    }

    pub fn set_channel(&mut self, source: usize, channel: Channel) {
        if let Some(w) = self.waiting.get_mut(&source) {
            w.channel = channel;
        }
    }

    /// Only what is mixed from now on.
    pub fn set_volumes(&mut self, v: &Volumes) {
        self.pc.set(v.pc.factor());
        for w in self.waiting.values_mut() {
            let unless = |muted: bool| if muted { 0.0 } else { 1.0 };
            let (volume, apart) = match &w.channel {
                Channel::Microphone => (v.microphone.factor(), unless(v.microphone.muted)),
                Channel::App(id) => (v.app(id), v.app(id) * unless(v.pc.muted)),
                Channel::Pc | Channel::Mix => (1.0, unless(v.pc.muted)),
            };
            let own = match &w.channel {
                Channel::Microphone => v.microphone.muted,
                Channel::App(id) => v.pc.muted || v.muted(id) || w.within.as_ref().is_some_and(|a| v.muted(a)),
                Channel::Pc | Channel::Mix => v.pc.muted,
            };
            w.volume.set(volume);
            w.apart.set(apart);
            w.own.set(unless(own));
        }
    }

    /// Keeps the next part of every source in memory, besides the track.
    pub fn record(&mut self, frames: usize) {
        self.tape = Some(Tape { frames: 0, length: frames, tracks: BTreeMap::new() });
    }

    pub fn discard(&mut self) {
        self.tape = None;
    }

    /// Frames until the tape is full.
    pub fn missing(&self) -> Option<usize> {
        self.tape.as_ref().map(|t| t.length.saturating_sub(t.frames))
    }

    /// The tape, once it is full.
    pub fn recorded(&mut self) -> Option<Tape> {
        self.tape.take_if(|t| t.frames >= t.length).map(Tape::finish)
    }

    pub fn stop(&mut self, source: usize) {
        self.waiting.remove(&source);
    }

    pub fn add(&mut self, source: usize, p: &Packet) {
        let Some(Waiting { pcm: w, .. }) = self.waiting.get_mut(&source) else { return };
        // A source that joins later does not fit exactly: cut off what is too early, fill what is missing.
        let next = self.written + (w.len() * 2 / BLOCK) as u64;
        w.extend(std::iter::repeat_n(0, p.start.saturating_sub(next) as usize * BLOCK / 2));
        let early = next.saturating_sub(p.start) as usize * BLOCK;
        w.extend(p.pcm.chunks_exact(2).skip(early / 2).map(|b| i16::from_le_bytes([b[0], b[1]])));
    }

    /// Everything that has arrived from all sources; with `rest` also what only some of them have.
    /// Without sources: silence up to `now`, the position in the video in frames.
    pub fn take(&mut self, rest: bool, now: u64) -> Option<Block> {
        let lengths = self.waiting.values().map(|w| w.pcm.len());
        let n = if rest { lengths.max() } else { lengths.min() };
        let n = n.unwrap_or(now.saturating_sub(self.written) as usize * BLOCK / 2);
        if n == 0 {
            return None;
        }
        let start = self.written;
        let pc: Vec<f32> = (0..n / 2).map(|_| self.pc.next()).collect();
        let mut sums: BTreeMap<Channel, Vec<i32>> = BTreeMap::from([(Channel::Mix, vec![0; n])]);
        // Microphone and apps.
        let mut separate = self.separate.then(|| [vec![0i32; n], vec![0; n]]);
        let mut files = BTreeMap::new();
        for (source, w) in &mut self.waiting {
            let have = w.pcm.len().min(n);
            if self.files {
                w.share(have, n, &mut files);
            }
            if w.within.is_some() {
                w.pcm.drain(..have);
                continue;
            }
            if let Some(t) = &mut self.tape {
                let (a, b) = w.pcm.as_slices();
                let a = &a[..a.len().min(have)];
                t.add(*source, &w.channel, &[a, &b[..have - a.len()]].concat());
            }
            if let Some([microphone, apps]) = &mut separate {
                let to = if w.channel == Channel::Microphone { microphone } else { apps };
                for (to, raw) in to.chunks_mut(2).zip(w.pcm.make_contiguous()[..have].chunks(2)) {
                    let volume = w.apart.next();
                    to.iter_mut().zip(raw).for_each(|(s, v)| *s += scaled(*v, volume));
                }
            }
            let mut last = None;
            let mut sound = Vec::with_capacity(have);
            let mut raw = w.pcm.drain(..have);
            for (frame, pc) in pc[..have / 2].iter().enumerate() {
                let volume = w.volume.next() * if w.channel == Channel::Microphone { 1.0 } else { *pc };
                for v in raw.by_ref().take(2) {
                    if v.unsigned_abs() > Meter::SILENCE {
                        last = Some(start + frame as u64);
                    }
                    sound.push(scaled(v, volume));
                }
            }
            let mut into = vec![Channel::Mix, w.channel.clone()];
            if matches!(w.channel, Channel::App(_)) {
                into.push(Channel::Pc);
            }
            for channel in into {
                for (s, v) in sums.entry(channel.clone()).or_insert_with(|| vec![0; n]).iter_mut().zip(&sound) {
                    *s += v;
                }
                if last.is_some() {
                    self.meters.entry(channel).or_default().heard = last;
                }
            }
        }
        if let Some(t) = &mut self.tape {
            t.frames += n / 2;
        }
        for (channel, sum) in &sums {
            self.meters.entry(channel.clone()).or_default().add(start, sum);
        }
        let sum = &sums[&Channel::Mix];
        let bytes = |pcm: Vec<i16>| pcm.into_iter().flat_map(i16::to_le_bytes).collect();
        let pcm = bytes(self.limiter.run(sum));
        let separate = separate.map(|[microphone, apps]| {
            // One source at its own volume is never too loud.
            let microphone = microphone.into_iter().map(|v| v.clamp(i16::MIN as i32, i16::MAX as i32) as i16).collect();
            [bytes(microphone), bytes(self.apps_limiter.run(&apps))]
        });
        files.retain(|_, sum| sum.iter().any(|v| *v != 0));
        let parts = files.into_iter().map(|(channel, sum)| {
            let sum = self.file_limiters.entry(channel.clone()).or_insert(Limiter { gain: 1.0 }).run(&sum);
            Part { channel, heard: sum.iter().any(|v| v.unsigned_abs() > Meter::SILENCE), pcm: bytes(sum) }
        });
        let parts = parts.collect();
        self.written += (n * 2 / BLOCK) as u64;
        Some(Block { start, pcm, separate, parts })
    }

    /// `at`: position in the track, in frames.
    pub fn level(&self, channel: &Channel, at: u64) -> Level {
        self.meters.get(channel).map_or(Level { quiet: true, ..Default::default() }, |m| m.level(at.min(self.written)))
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

    /// Plays a tone, by default 1000 Hz at -54 dB, on the default output until dropped.
    pub struct Tone(Arc<AtomicBool>, Option<JoinHandle<()>>);
    impl Tone {
        pub fn play() -> Self {
            Self::new(1000.0)
        }
        pub fn new(hz: f32) -> Self {
            Self::with(hz, 65.0)
        }
        fn with(hz: f32, level: f32) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let s = stop.clone();
            let thread = std::thread::spawn(move || {
                let _com = ComMta::new();
                let output = Output::open().unwrap();
                let mut n = 0u32;
                while !s.load(Ordering::Relaxed) {
                    let mut pcm = Vec::new();
                    for _ in 0..output.room(usize::MAX).unwrap() {
                        let v = (n as f32 / RATE as f32 * hz * std::f32::consts::TAU).sin() * level;
                        pcm.extend([v as i16; 2].iter().flat_map(|v| v.to_le_bytes()));
                        n = (n + 1) % RATE;
                    }
                    if !pcm.is_empty() {
                        output.write(&pcm).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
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

    /// Not a test by itself: other tests start this program again to have an app that plays a tone.
    #[test]
    #[ignore]
    fn helper_plays_a_tone() {
        if let Ok(hz) = std::env::var("CLEAN_RECORDER_TONE") {
            let _tone = Tone::new(hz.parse().unwrap());
            // Path and tone of a program to start from here.
            let child = std::env::var("CLEAN_RECORDER_CHILD").ok();
            let _child = child.as_deref().and_then(|c| c.split_once('|')).map(|(exe, hz)| Player::run(exe.as_ref(), hz, None));
            // Until the test ends, even if it fails.
            let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0]);
        }
    }

    /// Another program that plays a tone. Quits when dropped.
    pub struct Player(std::process::Child);
    impl Player {
        /// `folder`: the filter recognizes apps by where they are.
        pub fn start(folder: &str, hz: u32, child: Option<(&str, u32)>) -> Self {
            let child = child.map(|(folder, hz)| format!("{}|{hz}", Self::copy(folder).display()));
            Self::run(&Self::copy(folder), &hz.to_string(), child)
        }
        fn copy(folder: &str) -> std::path::PathBuf {
            let exe = Self::exe(folder);
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            exe
        }
        fn run(exe: &std::path::Path, hz: &str, child: Option<String>) -> Self {
            use std::process::{Command, Stdio};
            let mut c = Command::new(exe);
            c.args(["--ignored", "--exact", "platform::windows::audio::tests::helper_plays_a_tone"]);
            c.env("CLEAN_RECORDER_TONE", hz).env_remove("CLEAN_RECORDER_CHILD").envs(child.map(|c| ("CLEAN_RECORDER_CHILD", c)));
            Self(c.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap())
        }
        pub fn exe(folder: &str) -> std::path::PathBuf {
            std::env::temp_dir().join("clean-recorder-test").join(folder).join("player.exe")
        }
    }
    impl Drop for Player {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    /// How loud one frequency is (0 to 32767).
    pub fn level(pcm: &[u8], hz: f32) -> f32 {
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (i, b) in pcm.chunks_exact(BLOCK).enumerate() {
            let phase = (i as f32 * hz / RATE as f32).fract() * std::f32::consts::TAU;
            let v = i16::from_le_bytes([b[0], b[1]]) as f32;
            (re, im) = (re + v * phase.cos(), im + v * phase.sin());
        }
        re.hypot(im) * 2.0 / (pcm.len() / BLOCK).max(1) as f32
    }

    /// Sound per app must carry the same time as the sound of the whole PC, otherwise it drifts from the picture.
    #[test]
    #[ignore]
    fn sound_per_app_is_in_sync() {
        let _com = ComMta::new();
        assert!(can_separate_apps());
        let own = Program { pid: std::process::id(), created: None, ..Default::default() };
        // Keeps the output running; its start would take a moment.
        let _idle = Tone::play();
        let sources = [Connection::open(&Input::App(own)).unwrap(), Connection::open(&Input::System).unwrap()];
        let begin = Instant::now();
        let mut starts = [const { Vec::<Instant>::new() }; 2];
        let mut last = [begin; 2];
        let mut tone = None;
        while begin.elapsed() < Duration::from_secs(5) {
            // Three parts at a pitch that nothing else plays.
            let on = begin.elapsed().as_millis() % 1500 > 1000;
            if on != tone.is_some() {
                tone = on.then(|| Tone::with(4000.0, 600.0));
            }
            for (i, c) in sources.iter().enumerate() {
                while let Some((at, pcm)) = c.next().unwrap() {
                    // In steps of 5 ms.
                    for n in pcm.chunks(240 * BLOCK).enumerate().filter(|(_, b)| level(b, 4000.0) > 200.0).map(|(n, _)| n) {
                        let t = at + Duration::from_millis(n as u64 * 5);
                        if t.saturating_duration_since(last[i]) > Duration::from_millis(200) {
                            starts[i].push(t);
                        }
                        last[i] = t;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        assert!(starts[0].len() == 3 && starts[1].len() == 3, "{} {}", starts[0].len(), starts[1].len());
        for (app, system) in starts[0].iter().zip(&starts[1]) {
            let late = app.saturating_duration_since(*system).max(system.saturating_duration_since(*app));
            println!("Difference: {:.1} ms", late.as_secs_f64() * 1000.0);
            assert!(late < Duration::from_millis(50), "{late:?}");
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
    fn sources_are_mixed() {
        let mut m = Mixer::new();
        m.start(0);
        m.start(1);
        m.add(0, &packet(&[100, -100, 20_000, -20_000, 7, 7]));
        assert!(m.take(false, 99).is_none());
        m.add(1, &packet(&[1, 1, 12_000, -12_000]));
        let p = m.take(false, 99).unwrap();
        assert_eq!((p.start, p.pcm), (0, packet(&[101, -99, 32_000, -32_000]).pcm));
        // At the end the longer source is kept.
        let p = m.take(true, 99).unwrap();
        assert_eq!((p.start, p.pcm), (2, packet(&[7, 7]).pcm));
        assert!(m.take(true, 99).is_none());
    }

    impl Mixer {
        fn set_volume(&mut self, source: usize, factor: f32) {
            self.waiting.get_mut(&source).unwrap().volume.set(factor);
        }
    }

    /// First value of each track in the last frame.
    fn ends(b: &Block) -> [i16; 3] {
        let [microphone, apps] = b.separate.as_ref().unwrap();
        [&b.pcm, microphone, apps].map(|t| i16::from_le_bytes(t[t.len() - BLOCK..][..2].try_into().unwrap()))
    }

    #[test]
    fn separate_tracks_have_their_own_volumes() {
        use crate::model::Volume;
        let volume = |percent| Volume { percent, muted: false };
        let muted = |percent| Volume { percent, muted: true };
        let app = |id: &str| Channel::App(id.into());
        let mut m = Mixer::new();
        m.separate = true;
        for (source, channel) in [Channel::Microphone, app("a"), app("b")].into_iter().enumerate() {
            m.start(source);
            m.set_channel(source, channel);
        }
        let mut play = |microphone, pc, a| {
            m.set_volumes(&Volumes { microphone, pc, apps: [("a".into(), a)].into() });
            // Longer than any change takes.
            for (source, v) in [1000i16, 2000, 4000].into_iter().enumerate() {
                m.add(source, &Packet { start: m.written, ..packet(&[v; 4800]) });
            }
            ends(&m.take(false, 0).unwrap())
        };
        assert_eq!(play(volume(100), volume(100), volume(100)), [7000, 1000, 6000]);
        // Microphone: only in the mix. App: in both. All PC sound: only in the mix.
        assert_eq!(play(volume(50), volume(100), volume(100)), [6500, 1000, 6000]);
        assert_eq!(play(volume(0), volume(100), volume(50)), [5000, 1000, 5000]);
        assert_eq!(play(volume(100), volume(50), volume(50)), [3500, 1000, 5000]);
        // Muted is off, so it is silent in every track.
        assert_eq!(play(muted(100), volume(50), volume(50)), [2500, 0, 5000]);
        assert_eq!(play(volume(100), volume(100), muted(50)), [5000, 1000, 4000]);
        assert_eq!(play(volume(100), muted(100), volume(100)), [1000, 1000, 0]);
        // All PC sound as one source.
        m.stop(1);
        m.stop(2);
        m.start(3);
        m.set_channel(3, Channel::Pc);
        m.set_volumes(&Volumes { pc: volume(50), ..Default::default() });
        for (source, v) in [(0, 1000), (3, 2000)] {
            m.add(source, &Packet { start: m.written, ..packet(&[v; 4800]) });
        }
        assert_eq!(ends(&m.take(false, 0).unwrap()), [2000, 1000, 2000]);
    }

    /// The files have the original level: sliders change only the mix, but muted is silent.
    #[test]
    fn files_of_apps_have_no_volume() {
        use crate::model::Volume;
        let volume = |percent| Volume { percent, muted: false };
        let muted = Volume { percent: 100, muted: true };
        let app = |id: &str| Channel::App(id.into());
        let mut m = Mixer::new();
        m.files = true;
        // Two processes of app a; app c runs inside of app b, which is only in the mix.
        for (source, channel) in [Channel::Microphone, app("a"), app("a"), app("b"), app("c")].into_iter().enumerate() {
            m.start(source);
            m.set_channel(source, channel);
        }
        m.set_within(4, Some("b".into()));
        let mut play = |microphone, pc, a, b, c| {
            m.set_volumes(&Volumes { microphone, pc, apps: [("a".into(), a), ("b".into(), b), ("c".into(), c)].into() });
            for (source, v) in [1000i16, 2000, 3000, 7000, 5000].into_iter().enumerate() {
                m.add(source, &Packet { start: m.written, ..packet(&[v; 4800]) });
                m.assign(source, [Some(Channel::Microphone), Some(app("a")), Some(app("a")), None, Some(app("c"))][source].clone());
            }
            let b = m.take(false, 0).unwrap();
            assert!(b.parts.iter().all(|p| p.pcm.len() == b.pcm.len()));
            let end = |pcm: &[u8]| i16::from_le_bytes(pcm[pcm.len() - BLOCK..][..2].try_into().unwrap());
            let of = |c: Channel| b.parts.iter().find(|p| p.channel == c).map(|p| end(&p.pcm));
            assert_eq!(of(app("b")), None);
            (end(&b.pcm), of(Channel::Microphone), of(app("a")), of(app("c")))
        };
        let full = volume(100);
        let all = (Some(1000), Some(5000), Some(5000));
        let with = |mix, (m, a, c): (Option<i16>, Option<i16>, Option<i16>)| (mix, m, a, c);
        assert_eq!(play(full, full, full, full, full), with(13_000, all));
        assert_eq!(play(volume(50), volume(50), volume(20), full, volume(10)), with(500 + 500 + 3500, all));
        assert_eq!(play(volume(0), volume(0), full, full, full), with(0, all));
        // Muting fades out first, so a part is there once more.
        play(muted, full, muted, full, full);
        assert_eq!(play(muted, full, muted, full, full), (7000, None, None, Some(5000)));
        play(full, full, full, muted, full);
        assert_eq!(play(full, full, full, muted, full), (6000, Some(1000), Some(5000), None));
        play(full, muted, full, full, full);
        assert_eq!(play(full, muted, full, full, full), (1000, Some(1000), None, None));
    }

    /// Several processes of an app together must not crackle, and sound stays with the app it was assigned to.
    #[test]
    fn files_of_apps_are_limited_and_keep_their_owner() {
        let app = |id: &str| Some(Channel::App(id.into()));
        let mut m = Mixer::new();
        m.files = true;
        for source in 0..2 {
            m.start(source);
            m.set_channel(source, Channel::App("a".into()));
            m.add(source, &packet(&[30_000; 960]));
            m.assign(source, app("a"));
        }
        let b = m.take(false, 0).unwrap();
        let all = |pcm: &[u8], v: i16| pcm.chunks_exact(2).all(|x| i16::from_le_bytes([x[0], x[1]]).abs_diff(v) < 2);
        assert!(b.parts.len() == 1 && b.parts[0].heard && all(&b.parts[0].pcm, i16::MAX));
        // Assigned to a, to nobody, and then the source belongs to b, all before it is written.
        let mut m = Mixer::new();
        m.files = true;
        m.start(0);
        for (v, owner) in [(100, app("a")), (200, None), (300, app("b"))] {
            m.add(0, &Packet { start: m.written + (v as u64 / 100 - 1) * 480, ..packet(&[v; 960]) });
            m.assign(0, owner);
        }
        m.set_channel(0, Channel::App("b".into()));
        let b = m.take(false, 0).unwrap();
        let values = |pcm: &[u8]| pcm.chunks_exact(BLOCK * 480).map(|x| i16::from_le_bytes([x[1916], x[1917]])).collect::<Vec<_>>();
        assert_eq!(values(&b.pcm), [100, 200, 300]);
        assert_eq!(b.parts.iter().map(|p| (p.channel.clone(), values(&p.pcm))).collect::<Vec<_>>(), [
            (app("a").unwrap(), vec![100, 0, 0]),
            (app("b").unwrap(), vec![0, 0, 300]),
        ]);
        // Without files there are no parts.
        m.files = false;
        m.add(0, &Packet { start: m.written, ..packet(&[100; 960]) });
        assert!(m.take(false, 0).unwrap().parts.is_empty());
    }

    /// Sources come, go and pause; at the end some have more than others.
    #[test]
    fn separate_tracks_have_the_same_length() {
        let mut m = Mixer::new();
        m.separate = true;
        let mut lengths = [0; 3];
        let mut count = |b: Option<Block>, m: &Mixer| {
            if let Some(b) = b {
                let [microphone, apps] = b.separate.unwrap();
                assert_eq!(b.start as usize * BLOCK, lengths[0]);
                [b.pcm, microphone, apps].iter().zip(&mut lengths).for_each(|(t, l)| *l += t.len());
            }
            assert_eq!(lengths, [m.written as usize * BLOCK; 3]);
        };
        // Without any source, then only an app, then both, at first out of step.
        count(m.take(false, 700), &m);
        for step in 0..40u64 {
            match step {
                3 => m.start(1),
                9 => m.start(0),
                20 => m.stop(1),
                25 => m.start(2),
                33 => m.stop(0),
                _ => {}
            }
            for (source, channel) in [(0, Channel::Microphone), (1, Channel::App("a".into())), (2, Channel::Pc)] {
                m.set_channel(source, channel);
                // Nothing arrives during a pause.
                if !(14..17).contains(&step) {
                    m.add(source, &Packet { start: 700 + step * 480 + source as u64 * 37, ..packet(&[500; 960]) });
                }
            }
            count(m.take(false, 700 + step * 480), &m);
        }
        m.start(0);
        m.add(0, &Packet { start: m.written, ..packet(&[500; 1234]) });
        count(m.take(true, 0), &m);
        assert!(m.written > 700 + 39 * 480);
        // Switched off: only the mix.
        m.separate = false;
        assert!(m.take(false, 99_999).is_none_or(|b| b.separate.is_none()));
    }

    /// The loop sounds exactly like the recording it was made during.
    #[test]
    fn test_sounds_like_the_recording() {
        use crate::model::Volume;
        let volume = |percent| Volume { percent, muted: false };
        let volumes = Volumes { microphone: volume(140), pc: volume(60), apps: [("a".into(), volume(30))].into() };
        let mut m = Mixer::new();
        for (source, channel) in [Channel::Microphone, Channel::App("a".into()), Channel::App("b".into())].into_iter().enumerate() {
            m.start(source);
            m.set_channel(source, channel);
        }
        let sound = |source: usize, n: u64| ((n as f32 * (source as f32 + 1.0) * 0.05).sin() * 14_000.0) as i16;
        let mut recording = Vec::new();
        let mut tape = None;
        for start in (0..12_000).step_by(480) {
            if start == 960 {
                m.record(9_600);
                // Leaves during the test, the tape stays complete.
            } else if start == 4_800 {
                m.stop(2);
            }
            for source in 0..3 {
                let pcm: Vec<i16> = (start..start + 480).flat_map(|n| [sound(source, n); 2]).collect();
                m.add(source, &Packet { start, ..packet(&pcm) });
            }
            m.set_volumes(&volumes);
            recording.extend(m.take(false, 0).unwrap().pcm);
            tape = tape.or_else(|| m.recorded());
        }
        let tape = tape.unwrap();
        assert!(m.missing().is_none() && tape.tracks().count() == 3);
        assert!(tape.tracks().all(|(_, pcm)| pcm.len() == 19_200));
        // Without the volumes.
        assert_eq!(tape.tracks().next().unwrap().1[5_000], sound(0, 960 + 2_500));
        let mut again = Loop::new(tape);
        let played: Vec<u8> = (0..45).flat_map(|_| again.next(441, &volumes)).collect();
        // Apart from the soft ends. The second round is the same as the first.
        let range = 480 * BLOCK..9_100 * BLOCK;
        assert!(played[range.clone()] == recording[960 * BLOCK..][range.clone()]);
        assert!(played[9_600 * BLOCK..][range.clone()] == played[range]);
        // Muted while playing: silent after the fade.
        let muted = Volumes { microphone: Volume { percent: 100, muted: true }, pc: Volume { percent: 0, muted: false }, apps: BTreeMap::new() };
        assert!(again.next(2_000, &muted)[960 * BLOCK..].iter().all(|b| *b == 0));
    }

    #[test]
    fn volume_is_exact_and_changes_without_a_jump() {
        let mut m = Mixer::new();
        m.start(0);
        m.start(1);
        m.set_volume(0, 0.5);
        let mut at = 0;
        // Both sources play a constant value, 10 ms at a time.
        let mut play = |m: &mut Mixer| {
            for (source, v) in [(0, 10_000i16), (1, 1_000)] {
                m.add(source, &Packet { start: at, ..packet(&[v; 960]) });
            }
            at += 480;
            let pcm = m.take(false, 0).unwrap().pcm;
            pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()
        };
        // From the first sample on, and only for this source.
        assert_eq!(play(&mut m), [6_000; 960]);
        m.set_volume(0, 1.5);
        let fade = [play(&mut m), play(&mut m)].concat();
        assert!(fade.windows(3).all(|v| (0..=12).contains(&(v[2] - v[0]))), "{fade:?}");
        assert!(fade[0] < 6_050 && fade[1919] > 15_950);
        assert_eq!(play(&mut m), [16_000; 960]);
        // Turned back in the middle of a change.
        m.set_volume(0, 0.0);
        play(&mut m);
        m.set_volume(0, 1.0);
        play(&mut m);
        play(&mut m);
        assert_eq!(play(&mut m), [11_000; 960]);
        // Louder than the format allows: the limiter takes over.
        m.set_volume(0, 1.5);
        m.set_volume(1, 1.5);
        m.start(2);
        for _ in 0..3 {
            m.add(2, &Packet { start: m.written, ..packet(&[30_000; 960]) });
            assert_eq!(play(&mut m).last(), Some(&i16::MAX));
        }
    }

    #[test]
    fn levels_follow_the_volume() {
        let mut m = Mixer::new();
        let app = |id: &str| Channel::App(id.into());
        for (source, channel) in [Channel::Microphone, app("a"), app("a"), app("b")].into_iter().enumerate() {
            m.start(source);
            m.set_channel(source, channel);
        }
        m.pc.set(0.5);
        m.set_volume(3, 0.0);
        // One second: the microphone is loud only in the first half, app b has its volume at 0.
        for start in (0..48_000).step_by(4_800) {
            for (source, v) in [(0, if start < 24_000 { 30_000 } else { 0 }), (1, 8_000), (2, 4_000), (3, 20_000)] {
                m.add(source, &Packet { start, ..packet(&[v; 9_600]) });
            }
            m.take(false, 0).unwrap();
        }
        let level = |channel, at| m.level(&channel, at);
        let near = |a: f32, b: f32| (a * i16::MAX as f32 - b).abs() < 1.0;
        for at in [12_000, 40_000] {
            assert!(near(level(app("a"), at).peak, 6_000.0) && near(level(Channel::Pc, at).peak, 6_000.0));
            // At volume 0 there is no level, but the app is not quiet.
            assert_eq!(level(app("b"), at), Level { peak: 0.0, loud: false, quiet: false });
        }
        assert!(near(level(Channel::Microphone, 12_000).peak, 30_000.0) && level(Channel::Microphone, 40_000).peak == 0.0);
        // Together they are above the limit; the mark stays longer than the peak.
        assert!(level(Channel::Mix, 12_000).peak > 1.0 && level(Channel::Mix, 40_000).loud);
        assert!(near(level(Channel::Mix, 40_000).peak, 6_000.0) && !level(Channel::Microphone, 12_000).loud);
        assert_eq!(level(app("c"), 40_000), Level { peak: 0.0, loud: false, quiet: true });
        // Two seconds of silence later.
        (0..4).for_each(|i| m.stop(i));
        m.take(false, 144_000).unwrap();
        let silent = Level { peak: 0.0, loud: false, quiet: true };
        assert!([Channel::Mix, Channel::Microphone, Channel::Pc, app("a")].iter().all(|c| m.level(c, 144_000) == silent));
    }

    #[test]
    fn loud_sources_are_turned_down_together() {
        // Three loud tones for 50 ms, then a quiet one, in packets of 10 ms.
        let tone = |n: usize| (n as f32 * 1000.0 / RATE as f32 * std::f32::consts::TAU).sin();
        let mut m = Mixer::new();
        (0..3).for_each(|i| m.start(i));
        let mut out = Vec::new();
        for start in (0..48_000).step_by(480) {
            for i in 0..3 {
                let level = if start < 2400 { 30_000.0 } else { 1000.0 };
                let pcm: Vec<i16> = (start..start + 480).flat_map(|n| [(tone(n) * level) as i16, (tone(n) * level / 2.0) as i16]).collect();
                m.add(i, &Packet { start: start as u64, ..packet(&pcm) });
            }
            let p = m.take(false, 0).unwrap();
            assert_eq!(p.start, start as u64);
            out.extend(p.pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        }
        // Loud: only the peaks are at the limit. Cutting off would leave more than a third of the samples there.
        let loud = &out[960..4800];
        let at_limit = loud.iter().filter(|v| v.unsigned_abs() > 32_700).count();
        assert!(loud.iter().max().unwrap() > &32_000 && at_limit < loud.len() / 20, "{at_limit}");
        // Left and right keep their relation.
        assert!(loud.chunks(2).all(|f| (f[0] as i32 - 2 * f[1] as i32).abs() <= 3));
        // Afterwards exactly the plain sum again.
        for n in 24_000..48_000 {
            assert_eq!(out[n * 2] as i32, 3 * (tone(n) * 1000.0) as i16 as i32);
        }
    }

    #[test]
    fn sources_join_and_leave_while_recording() {
        let at = |start, values: &[i16]| Packet { start, ..packet(values) };
        let mut m = Mixer::new();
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
