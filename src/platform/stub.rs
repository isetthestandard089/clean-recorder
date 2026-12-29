use crate::model::*;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub enum AppEvent {
    List(Vec<AppEntry>),
    Icon(usize, IconImage),
    Finished,
}

pub fn startup() {}
pub fn attach(_cc: &eframe::CreationContext<'_>) {}
/// `CLEAN_RECORDER_ROOM=960x500` as if the display was that small.
pub fn room() -> eframe::egui::Vec2 {
    let room = std::env::var("CLEAN_RECORDER_ROOM").ok();
    let room = room.as_deref().and_then(|r| r.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    room.map_or(eframe::egui::Vec2::INFINITY, |(w, h)| eframe::egui::vec2(w, h))
}
pub fn keep_on_screen() {}
pub fn exclude_from_capture(_on: bool) {}
/// Whether Windows shows animations. `CLEAN_RECORDER_STILL=1` for none.
pub fn animations() -> bool {
    number("CLEAN_RECORDER_STILL", 0) == 0
}
/// Only F5 is taken, to see how that looks.
pub fn shortcut_free(s: &Shortcut) -> bool {
    s.key != 0x74
}
pub fn key_name(key: u16) -> String {
    match key {
        0x70..=0x87 => format!("F{}", key - 0x6F),
        _ => char::from_u32(key as u32).filter(|c| c.is_ascii_alphanumeric()).map_or(format!("Key {key}"), String::from),
    }
}
/// As on a German keyboard.
pub fn types_character(s: &Shortcut) -> Option<String> {
    (s.ctrl && s.alt && s.key == 0x51).then(|| "@".into())
}
pub fn event_loop() -> Option<eframe::EventLoopBuilderHook> {
    None
}
/// Never reads a key.
pub struct KeyReader;
impl KeyReader {
    pub fn new(_ctx: eframe::egui::Context) -> Self {
        Self
    }
    pub fn next(&self) -> Option<Pressed> {
        None
    }
}
pub fn show_file(_p: &std::path::Path) {}
pub fn open_folder(_p: &std::path::Path) {}

pub fn audio_devices() -> Vec<Device> {
    ["Microphone (USB Audio)", "Headset (Bluetooth)", "Line-In"]
        .iter()
        .enumerate()
        .map(|(i, n)| Device { id: format!("demo.{i}"), name: long(n) })
        .collect()
}

pub fn webcams() -> Vec<Device> {
    vec![Device { id: "demo.cam".into(), name: long("HD Webcam") }]
}

#[derive(Clone)]
pub struct CameraFrame {
    pub w: usize,
    pub h: usize,
    pub bgra: Arc<Vec<u8>>,
    pub number: u64,
}

/// Shows a still color gradient.
pub struct Camera(CameraFrame);
impl Camera {
    pub fn open(_d: &Device) -> Self {
        let (w, h) = (640, 360);
        let bgra = (0..w * h).flat_map(|i| [(i % w * 255 / w) as u8, 120, (i / w * 255 / h) as u8, 255]).collect();
        Self(CameraFrame { w, h, bgra: Arc::new(bgra), number: 1 })
    }
    pub fn frame(&self) -> Option<CameraFrame> {
        Some(self.0.clone())
    }
    pub fn error(&self) -> Option<String> {
        None
    }
}

/// Number from an environment variable, to see the user interface with few or many displays and apps:
/// `CLEAN_RECORDER_DISPLAYS`, `CLEAN_RECORDER_APPS`. With `CLEAN_RECORDER_LONG=1` all names are long.
fn number(name: &str, usual: usize) -> usize {
    std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(usual)
}
fn long(name: &str) -> String {
    if number("CLEAN_RECORDER_LONG", 0) == 0 { name.into() } else { format!("{name} with a very long name that nobody could read to the end") }
}

pub fn monitors() -> Vec<MonitorInfo> {
    // Different sizes and scales, one upright, and some left of and above the main display.
    let more = (0..).map(|i| (6400 + 1920 * i, 0, 1920, 1080, 1.0));
    [(0, 0, 2560, 1440, 1.25), (-1080, -300, 1080, 1920, 1.0), (320, -1080, 1920, 1080, 1.0), (2560, 0, 3840, 2160, 1.5)]
        .into_iter()
        .chain(more)
        .take(number("CLEAN_RECORDER_DISPLAYS", 4))
        .enumerate()
        .map(|(i, (x, y, w, h, scale))| {
            let n = i + 1;
            MonitorInfo { handle: n as isize, id: format!("sample.{n}"), name: format!("Display {n}"), x, y, w, h, scale }
        })
        .collect()
}

pub fn load_apps(_extra: Vec<std::path::PathBuf>, _ctx: eframe::egui::Context) -> Receiver<AppEvent> {
    let names = [
        "Browser", "Editor", "File Explorer", "Terminal", "Mail", "Music", "Calculator", "Calendar", "Maps",
        "Photos", "Notes", "Paint", "Settings", "Weather", "Clock", "Camera", "Video Editor",
        "Spreadsheet", "Word Processor", "Presentation", "Database Manager", "Task Scheduler",
    ];
    let (tx, rx) = channel();
    let mut list: Vec<AppEntry> = names
        .iter()
        .enumerate()
        .map(|(i, n)| AppEntry { id: format!("demo.{i}"), name: long(n), on_desktop: i < 4, ..Default::default() })
        .collect();
    let more = names.len()..number("CLEAN_RECORDER_APPS", 0);
    list.extend(more.map(|i| AppEntry { id: format!("demo.{i}"), name: long(&format!("Program {i}")), ..Default::default() }));
    list.push(AppEntry { id: "demo.bin".into(), name: "Recycle Bin".into(), on_desktop: true, is_folder: true, ..Default::default() });
    let n = list.len();
    let _ = tx.send(AppEvent::List(list));
    for i in 0..n {
        let hue = [[31u8, 102, 193], [59, 70, 87], [168, 100, 15], [16, 22, 29], [29, 122, 114], [154, 53, 99]][i % 6];
        let mut rgba = Vec::new();
        for y in 0..64i32 {
            for x in 0..64i32 {
                let (dx, dy) = ((x - 32).abs() - 20, (y - 32).abs() - 20);
                let inside = dx.max(0).pow(2) + dy.max(0).pow(2) <= 100;
                rgba.extend_from_slice(&[hue[0], hue[1], hue[2], if inside { 255 } else { 0 }]);
            }
        }
        let _ = tx.send(AppEvent::Icon(i, IconImage { w: 64, h: 64, rgba }));
    }
    let _ = tx.send(AppEvent::Finished);
    rx
}

pub fn live_windows(apps: &[AppEntry], displays: &[MonitorInfo], places: &Places) -> Vec<LiveWindow> {
    let window = |(i, a): (usize, &AppEntry)| {
        let rect = [0.28, 0.14, 0.62, 0.66];
        (!places.contains_key(&a.id)).then(|| LiveWindow { hwnd: i as isize + 1, later: false, app: i, display: i % displays.len().max(1), rect })
    };
    let mut out: Vec<_> = apps.iter().enumerate().filter(|(_, a)| a.choice.window == WindowMode::Open).filter_map(window).collect();
    out.extend(planned_windows(apps, displays, |i| places.get(&apps[i].id), |_| 0));
    out
}

#[derive(Default)]
pub struct Thumbnails;
impl Thumbnails {
    /// `false`: no live thumbnails available, the user interface draws placeholders.
    pub fn update(&mut self, _w: &[LiveWindow], _displays: &[(eframe::egui::Rect, eframe::egui::Rect)], _ppp: f32) -> bool {
        false
    }
    pub fn clear(&mut self) {}
}

pub fn graphics_cards() -> Vec<String> {
    vec!["Sample Graphics".into(), "Example GeForce RTX 4000 Laptop GPU".into()]
}

/// As with a graphics card for at most three videos and not much 4K, so that the messages can be seen.
pub fn try_writing(specs: &[VideoSpec], _graphics: Option<&str>) -> Trial {
    std::thread::sleep(Duration::from_millis(600));
    match specs {
        _ if specs.len() > 3 => Trial::TooMany,
        _ if specs.iter().filter(|s| s.size.0.min(s.size.1) >= 2160).count() > 1 => Trial::TooSlow,
        _ => Trial::Works,
    }
}

pub struct Session {
    start: Instant,
    stopped: bool,
    record: bool,
    paused_at: Option<Instant>,
    paused: Duration,
    webcam: Webcam,
    apps: Vec<AppEntry>,
    volumes: Volumes,
    displays: Vec<MonitorInfo>,
    board: AreaBoard,
}

/// Moving levels. The apps take turns in what can be said about them.
fn sample_levels(apps: &[AppEntry], v: &Volumes, t: f32) -> Levels {
    let wave = |speed: f32, factor: f32| {
        let peak = (0.35 + 0.3 * (t * speed).sin() * (t * speed * 0.37).cos()) * factor;
        Level { peak, loud: peak >= 0.6, quiet: false }
    };
    let microphone = wave(5.0, v.microphone.factor());
    let mut pc = 0.0;
    let mut list = std::collections::BTreeMap::new();
    let first = apps.iter().find(|a| a.audible()).map(|a| a.name.clone()).unwrap_or_default();
    for (i, a) in apps.iter().filter(|a| a.audible()).enumerate() {
        let quiet = Level { quiet: true, ..Default::default() };
        let of = match i % 5 {
            0 => (AppSound::Running, wave(4.0 + i as f32, v.app(&a.id) * v.pc.factor())),
            1 => (AppSound::Running, quiet),
            2 => (AppSound::NotRunning, quiet),
            3 => (AppSound::With(first.clone()), quiet),
            _ => (AppSound::Blocked, quiet),
        };
        pc += of.1.peak;
        list.insert(a.id.clone(), of);
    }
    let level = |peak: f32| Level { peak, loud: peak >= 1.0, quiet: peak == 0.0 };
    Levels { mix: level(microphone.peak + pc), microphone, pc: level(pc), apps: list, all_sound: false }
}

impl Session {
    pub fn start(cfg: SessionConfig, _ctx: eframe::egui::Context) -> Self {
        let record = !cfg.output.is_empty();
        Self {
            start: Instant::now(),
            stopped: false,
            record,
            paused_at: None,
            paused: Duration::ZERO,
            webcam: cfg.webcam,
            apps: cfg.apps,
            volumes: cfg.sound.volumes,
            displays: cfg.displays.into_iter().map(|d| d.monitor).collect(),
            board: AreaBoard { areas: cfg.areas, ..Default::default() },
        }
    }
    /// As if every app had been opened and moved a little.
    fn places(&self) -> SeenPlaces {
        let open = self.apps.iter().filter(|a| a.selected()).enumerate();
        open.map(|(i, a)| {
            let m = &self.displays[i % self.displays.len()];
            let rect = [m.x + m.w * (1 + 3 * (i as i32 % 3)) / 12, m.y + m.h * (1 + 2 * (i as i32 % 3)) / 10, m.w / 2, m.h / 2];
            (a.id.clone(), vec![WindowPlace::of(rect, WindowState::Normal, &self.displays)])
        })
        .collect()
    }
    pub fn stop(&mut self) {
        self.stopped = true;
    }
    pub fn toggle_pause(&mut self) {
        match self.paused_at.take() {
            Some(t) => self.paused += t.elapsed(),
            None => self.paused_at = Some(Instant::now()),
        }
    }
    pub fn update(&mut self, cfg: SessionConfig) {
        self.apps = cfg.apps;
    }
    pub fn set_volumes(&mut self, v: Volumes) {
        self.volumes = v;
    }
    pub fn levels(&self) -> Option<Levels> {
        let t = self.start.elapsed().as_secs_f32();
        (self.record && t > 3.0).then(|| sample_levels(&self.apps, &self.volumes, t))
    }
    pub fn open_app(&mut self, _app: usize) {}
    pub fn areas(&self) -> AreaBoard {
        self.board.clone()
    }
    /// There is no screen to draw on, so a new area is on the first app at once.
    pub fn area(&mut self, c: AreaCommand) {
        let b = &mut self.board;
        match c {
            AreaCommand::Draw(cover) | AreaCommand::Middle(cover) => {
                let n = b.areas.len() as i32;
                let window = self.places().into_iter().find_map(|(id, l)| Some((id, l.into_iter().flatten().next()?)));
                let b = &mut self.board;
                let new = match window.filter(|_| n % 3 < 2) {
                    Some((id, p)) => {
                        let m = self.displays.iter().find(|m| m.id == p.display).expect("was just placed there");
                        let [x, y, w, h] = p.on(m);
                        let rect = [[x, y + h / 8, w, h / 10], [x + w / 2, y + h / 2, w / 3, h / 4]][n as usize % 2];
                        Some(Area::on_app(cover, &id, rect, [x, y, w, h], m.scale))
                    }
                    None => self.displays.first().and_then(|m| Area::on_display(cover, [m.x + m.w * 3 / 4, m.y + m.h / 8, m.w / 6, m.h / 8], &self.displays)),
                };
                b.areas.extend(new);
                b.picked = Some(b.areas.len() - 1);
            }
            AreaCommand::Cover(i, cover) => b.areas[i].cover = cover,
            AreaCommand::Remove(i) => {
                b.areas.remove(i);
                b.picked = None;
            }
            AreaCommand::Pick(i) => b.picked = i,
            AreaCommand::Edit(on) => b.editing = on,
            AreaCommand::Cancel => b.drawing = None,
            AreaCommand::Move(..) => {}
        }
    }
    pub fn webcam(&self) -> Webcam {
        self.webcam.clone()
    }
    pub fn camera_aspect(&self) -> Option<f32> {
        None
    }
    pub fn set_webcam(&mut self, w: Webcam) {
        self.webcam = w;
    }
    pub fn state(&self) -> SessionState {
        if self.stopped {
            return SessionState::Done(if self.record { Err("Recording only works on Windows.".into()) } else { Ok(Saved { places: self.places(), ..Default::default() }) });
        }
        let pause = self.paused + self.paused_at.map_or(Duration::ZERO, |t| t.elapsed());
        match (self.start.elapsed() - pause).as_secs() {
            s @ 0..3 => SessionState::Countdown(3 - s as u32),
            s => SessionState::Running {
                seconds: s - 3,
                paused: self.paused_at.is_some(),
                note: None,
            },
        }
    }
}

/// Records and plays nothing, but behaves as if it did.
pub struct SoundCheck {
    start: Instant,
    test: Option<Instant>,
    apps: Vec<AppEntry>,
    volumes: Volumes,
}
impl SoundCheck {
    pub fn open(cfg: SoundConfig, apps: Vec<AppEntry>) -> Self {
        Self { start: Instant::now(), test: None, apps, volumes: cfg.volumes }
    }
    pub fn update(&mut self, _cfg: SoundConfig) {}
    pub fn set_volumes(&mut self, v: Volumes) {
        self.volumes = v;
    }
    pub fn test(&mut self) {
        self.test = Some(Instant::now());
    }
    pub fn stop(&mut self) {
        self.test = None;
    }
    pub fn open_app(&mut self, _app: usize) {}
    pub fn state(&self) -> CheckState {
        let phase = match self.test.map(|t| t.elapsed().as_secs() as u32) {
            None => CheckPhase::Live,
            Some(s) if s < CHECK_SECONDS => CheckPhase::Recording(CHECK_SECONDS - s),
            Some(_) => CheckPhase::Playing,
        };
        let levels = sample_levels(&self.apps, &self.volumes, self.start.elapsed().as_secs_f32());
        CheckState { phase, levels: Some(levels), error: None }
    }
}
