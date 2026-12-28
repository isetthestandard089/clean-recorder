//! Shared data types: apps, settings, icon layout.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Name of the app. Change it only here.
pub const APP_NAME: &str = "Clean Recorder";

/// Shortcut that ends a recording or test run (registered in `platform::windows::session`).
pub const STOP_HOTKEY: &str = "Ctrl+Shift+F9";
/// Shortcut that pauses and resumes a recording.
pub const PAUSE_HOTKEY: &str = "Ctrl+Shift+F8";
/// Shortcut that hides and shows the webcam while recording.
pub const WEBCAM_HOTKEY: &str = "Ctrl+Shift+F7";
/// Shortcut that hides and shows the control window while recording.
pub const WINDOW_HOTKEY: &str = "Ctrl+Shift+F6";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum WindowMode {
    /// Never appears in the video.
    #[default]
    Off,
    /// Appears once the app is opened. Called "Open" in the user interface.
    Launchable,
    /// Opens by itself and is visible from the start. Called "On launch" in the user interface; the names
    /// here are older and stay, because they are in saved settings.
    Open,
}

impl WindowMode {
    pub const ALL: [WindowMode; 3] = [WindowMode::Off, WindowMode::Launchable, WindowMode::Open];
    pub fn label(self) -> &'static str {
        match self {
            WindowMode::Off => "Hidden",
            WindowMode::Launchable => "Open",
            WindowMode::Open => "On launch",
        }
    }
    /// Shown for the options in the list of apps.
    pub fn help(self) -> &'static str {
        match self {
            WindowMode::Off => "Never in the video, neither its window nor its icon",
            WindowMode::Launchable => "Its icon is there, its window appears once you open it",
            WindowMode::Open => "Opens by itself when the recording starts",
        }
    }
}

/// Volume in the recording. What is heard on the PC stays as it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Volume {
    /// 100 leaves the sound exactly as it is.
    pub percent: u8,
    pub muted: bool,
}

impl Default for Volume {
    fn default() -> Self {
        Self { percent: 100, muted: false }
    }
}

impl Volume {
    pub const MAX: u8 = 150;

    pub fn factor(self) -> f32 {
        if self.muted { 0.0 } else { self.percent.min(Self::MAX) as f32 / 100.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Choice {
    /// Every app that is not hidden also has its icon on the desktop and in the taskbar.
    pub window: WindowMode,
    #[serde(default)]
    pub volume: Volume,
}

/// RGBA, not premultiplied.
#[derive(Clone, Debug)]
pub struct IconImage {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct AppEntry {
    /// AppUserModelID, desktop item or path to the .exe.
    pub id: String,
    pub name: String,
    /// Path to the .exe if Windows knows it.
    pub target: Option<String>,
    pub on_desktop: bool,
    /// Folder, Recycle Bin etc.: opens an Explorer window.
    pub is_folder: bool,
    pub icon: Option<IconImage>,
    pub choice: Choice,
}

impl AppEntry {
    pub fn selected(&self) -> bool {
        self.choice.window != WindowMode::Off
    }

    /// May be heard with `SoundFrom::Apps`. Explorer, which also shows the folders, is never recorded.
    pub fn audible(&self) -> bool {
        self.choice.window != WindowMode::Off && !self.is_folder && !self.id.eq_ignore_ascii_case("Microsoft.Windows.Explorer")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorInfo {
    pub handle: isize,
    /// Stays the same after a restart and when other displays come or go.
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Resolution {
    Original,
    P1080,
    P1440,
    P2160,
}

impl Resolution {
    pub const ALL: [Resolution; 4] =
        [Resolution::Original, Resolution::P1080, Resolution::P1440, Resolution::P2160];
    pub fn label(self) -> &'static str {
        match self {
            Resolution::Original => "Original",
            Resolution::P1080 => "1080p",
            Resolution::P1440 => "1440p",
            Resolution::P2160 => "4K",
        }
    }
    /// Target size at the same aspect ratio; always even and at most 4096 wide (H.264).
    pub fn output_size(self, w: u32, h: u32) -> (u32, u32) {
        let th = match self {
            Resolution::Original => h,
            Resolution::P1080 => 1080,
            Resolution::P1440 => 1440,
            Resolution::P2160 => 2160,
        };
        let (mut ow, mut oh) = (w as f64 * th as f64 / h as f64, th as f64);
        let k = (4096.0 / ow).min(4096.0 / oh).min(1.0);
        ow *= k;
        oh *= k;
        (((ow / 2.0).round() as u32) * 2, ((oh / 2.0).round() as u32) * 2)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Quality {
    Small,
    Medium,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Small, Quality::Medium, Quality::High];
    pub fn label(self) -> &'static str {
        match self {
            Quality::Small => "Small",
            Quality::Medium => "Medium",
            Quality::High => "High",
        }
    }
    pub fn bitrate(self, w: u32, h: u32, fps: u32) -> u32 {
        let per_pixel = match self {
            Quality::Small => 0.05,
            Quality::Medium => 0.09,
            Quality::High => 0.16,
        };
        ((w as f64 * h as f64 * fps as f64 * per_pixel) as u32).clamp(2_000_000, 120_000_000)
    }
}

/// Bits per second of each audio track.
pub const AUDIO_BITRATE: u32 = 192_000;
/// With separate tracks: everything, microphone, apps.
pub const AUDIO_TRACKS: usize = 3;

/// Files for microphone and apps next to the video, if they cannot be tracks inside of it.
pub fn side_files(video: &std::path::Path) -> [PathBuf; 2] {
    ["microphone.m4a", "apps.m4a"].map(|end| video.with_extension(end))
}

/// Shown while recording if separate tracks have to be files of their own, or fail altogether.
pub const SIDE_FILES_HINT: &str = "This PC cannot put separate tracks into the video. Microphone and apps are saved as .m4a files next to it.";
pub const LOST_TRACKS_HINT: &str = "Microphone and apps cannot be saved separately. The video itself has all the sound.";

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Wallpaper {
    BuiltIn(usize),
    File(PathBuf),
}

/// Microphone or webcam.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// Which PC sound is recorded.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SoundFrom {
    /// Everything Windows plays.
    All,
    /// Only apps that are not hidden.
    #[default]
    Apps,
}

impl SoundFrom {
    pub const ALL: [SoundFrom; 2] = [SoundFrom::All, SoundFrom::Apps];
    pub fn label(self) -> &'static str {
        match self {
            SoundFrom::All => "All sound",
            SoundFrom::Apps => "Only apps in the video",
        }
    }
}

/// The volume of every sound source. Kept apart from `SessionConfig`, because it changes many times per
/// second while a slider moves.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Volumes {
    pub microphone: Volume,
    /// All PC sound; applies on top of the volume of each app.
    pub pc: Volume,
    /// By `AppEntry::id`; apps that are not listed have the default.
    pub apps: BTreeMap<String, Volume>,
}

impl Volumes {
    pub fn new(s: &Settings, apps: &[AppEntry]) -> Self {
        let changed = apps.iter().filter(|a| a.audible() && a.choice.volume != Volume::default());
        Self { microphone: s.mic_volume, pc: s.pc_volume, apps: changed.map(|a| (a.id.clone(), a.choice.volume)).collect() }
    }

    /// Volume of an app; the one of all PC sound comes on top.
    pub fn app(&self, id: &str) -> f32 {
        self.apps.get(id).copied().unwrap_or_default().factor()
    }
}

/// What is recorded and how loud, for the sound check and for a recording.
#[derive(Clone, PartialEq, Debug)]
pub struct SoundConfig {
    /// `None` = without microphone.
    pub microphone: Option<Device>,
    pub system_audio: bool,
    pub sound_from: SoundFrom,
    pub volumes: Volumes,
}

impl SoundConfig {
    pub fn new(s: &Settings, apps: &[AppEntry]) -> Self {
        Self { microphone: s.microphone().cloned(), system_audio: s.system_audio, sound_from: s.sound_from, volumes: Volumes::new(s, apps) }
    }
}

/// Length of the test in the sound check.
pub const CHECK_SECONDS: u32 = 10;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum CheckPhase {
    #[default]
    Live,
    /// Seconds that are left.
    Recording(u32),
    /// The test runs in a loop; nothing is recorded meanwhile.
    Playing,
}

#[derive(Clone, Debug, Default)]
pub struct CheckState {
    pub phase: CheckPhase,
    pub levels: Option<Levels>,
    pub error: Option<String>,
}

/// How loud something is right now, after its volume.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Level {
    /// 1 is the most the video can hold.
    pub peak: f32,
    /// Reached that a moment ago.
    pub loud: bool,
    /// Has played nothing for a while, whatever its volume.
    pub quiet: bool,
}

/// What is heard of an app in the video.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum AppSound {
    #[default]
    NotRunning,
    Running,
    /// Another app has started it. Windows records both as one, with the volume of the other one.
    With(String),
    /// Runs, but Windows cannot separate it from an app that must not be heard.
    Blocked,
}

/// Everything the sound page shows about a running recording.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Levels {
    pub mix: Level,
    pub microphone: Level,
    pub pc: Level,
    /// By `AppEntry::id`; an app that was just added is missing until the next check.
    pub apps: BTreeMap<String, (AppSound, Level)>,
    /// Windows cannot record single apps.
    pub all_sound: bool,
}

/// Shown while recording if Windows is too old for `SoundFrom::Apps`.
pub const ALL_SOUND_HINT: &str = "Windows cannot separate sound by app. All PC sound is recorded.";

/// Target platform. Sets the size of the video; `Display` keeps the shape of the display.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Display,
    TikTok,
    InstagramReel,
    InstagramStory,
    YouTubeShorts,
    FacebookReel,
    FacebookStory,
    Snapchat,
    Pinterest,
    Threads,
    WhatsAppStatus,
    InstagramFeed,
    FacebookFeed,
    LinkedInFeed,
    Square,
    YouTube,
    X,
    LinkedIn,
    Facebook,
    Twitch,
    Reddit,
    Bluesky,
    Vimeo,
}

impl Format {
    /// For the menu, grouped by shape.
    pub const GROUPS: [(&'static str, &'static [Format]); 4] = [
        (
            "Vertical 9:16",
            &[
                Format::TikTok,
                Format::InstagramReel,
                Format::InstagramStory,
                Format::YouTubeShorts,
                Format::FacebookReel,
                Format::FacebookStory,
                Format::Snapchat,
                Format::Pinterest,
                Format::Threads,
                Format::WhatsAppStatus,
            ],
        ),
        ("Portrait 4:5", &[Format::InstagramFeed, Format::FacebookFeed, Format::LinkedInFeed]),
        ("Square 1:1", &[Format::Square]),
        (
            "Landscape 16:9",
            &[
                Format::YouTube,
                Format::X,
                Format::LinkedIn,
                Format::Facebook,
                Format::Twitch,
                Format::Reddit,
                Format::Bluesky,
                Format::Vimeo,
            ],
        ),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::Display => "Same as display",
            Format::TikTok => "TikTok",
            Format::InstagramReel => "Instagram Reel",
            Format::InstagramStory => "Instagram Story",
            Format::YouTubeShorts => "YouTube Shorts",
            Format::FacebookReel => "Facebook Reel",
            Format::FacebookStory => "Facebook Story",
            Format::Snapchat => "Snapchat",
            Format::Pinterest => "Pinterest",
            Format::Threads => "Threads",
            Format::WhatsAppStatus => "WhatsApp Status",
            Format::InstagramFeed => "Instagram feed",
            Format::FacebookFeed => "Facebook feed",
            Format::LinkedInFeed => "LinkedIn feed",
            Format::Square => "Square post",
            Format::YouTube => "YouTube",
            Format::X => "X (Twitter)",
            Format::LinkedIn => "LinkedIn",
            Format::Facebook => "Facebook",
            Format::Twitch => "Twitch",
            Format::Reddit => "Reddit",
            Format::Bluesky => "Bluesky",
            Format::Vimeo => "Vimeo",
        }
    }

    /// `None` = depends on display and resolution.
    pub fn size(self) -> Option<(u32, u32)> {
        let group = Format::GROUPS.iter().position(|(_, list)| list.contains(&self))?;
        Some([(1080, 1920), (1080, 1350), (1080, 1080), (1920, 1080)][group])
    }
}

/// How the display gets into a format with a different shape.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Fit {
    /// The whole display, with a background around it.
    #[default]
    Whole,
    /// Fills the video, the rest of the display is cut off.
    Fill,
}

/// Webcam picture in the video.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Webcam {
    pub on: bool,
    pub device: Option<Device>,
    /// Position within the free space: 0 = left or top, 1 = right or bottom.
    pub x: f32,
    pub y: f32,
    /// Width relative to the video.
    pub size: f32,
}

impl Default for Webcam {
    fn default() -> Self {
        Self { on: false, device: None, x: 0.98, y: 0.96, size: 0.25 }
    }
}

impl Webcam {
    pub const MIN: f32 = 0.08;

    /// Place in the video as x, y, width, height. Never sticks out.
    pub fn rect(&self, aspect: f32, out: (u32, u32)) -> [u32; 4] {
        let (ow, oh) = (out.0 as f32, out.1 as f32);
        let w = (ow * self.size.clamp(Self::MIN, 1.0)).min(oh * aspect);
        let even = |v: f32, max: u32| (((v / 2.0).round() as u32) * 2).clamp(2, max);
        let (w, h) = (even(w, out.0), even(w / aspect, out.1));
        let at = |pos: f32, free: u32| (pos.clamp(0.0, 1.0) * free as f32).round() as u32;
        [at(self.x, out.0 - w), at(self.y, out.1 - h), w, h]
    }
}

/// Which part of the display goes where in the video; each x, y, width, height.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FrameLayout {
    pub src: [u32; 4],
    pub dst: [u32; 4],
}

impl FrameLayout {
    /// `section`: which part stays visible with `Fit::Fill`, 0 = left or top, 1 = right or bottom.
    pub fn new(display: (u32, u32), out: (u32, u32), fit: Fit, section: f32) -> Self {
        let (dw, dh) = (display.0 as f64, display.1 as f64);
        let (kx, ky) = (out.0 as f64 / dw, out.1 as f64 / dh);
        let even = |v: f64, max: u32| (((v / 2.0).round() as u32) * 2).clamp(2, max);
        let (mut src, mut dst) = ([0, 0, display.0, display.1], [0, 0, out.0, out.1]);
        // Rounding to even sizes is no different shape.
        if (kx / ky - 1.0).abs() > 0.004 {
            match fit {
                Fit::Whole => {
                    let k = kx.min(ky);
                    let (w, h) = (even(dw * k, out.0), even(dh * k, out.1));
                    dst = [(out.0 - w) / 2, (out.1 - h) / 2, w, h];
                }
                Fit::Fill => {
                    let k = kx.max(ky);
                    let (w, h) = (even(out.0 as f64 / k, display.0), even(out.1 as f64 / k, display.1));
                    let at = |free: u32| (section.clamp(0.0, 1.0) * free as f32).round() as u32;
                    src = [at(display.0 - w), at(display.1 - h), w, h];
                }
            }
        }
        Self { src, dst }
    }

    /// Does the display fill the whole video?
    pub fn covers(&self, out: (u32, u32)) -> bool {
        self.dst == [0, 0, out.0, out.1]
    }
}

/// Where the webcam is on the display while recording.
///
/// If the display fills the video, this is exactly the place in the video. With a background around
/// the display, the edges of the display stand for the edges of the video.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct WebcamPlace {
    /// The visible part of the display in desktop coordinates: x, y, width, height.
    area: [i32; 4],
    out: (u32, u32),
}

impl WebcamPlace {
    pub fn new(m: &MonitorInfo, layout: &FrameLayout, out: (u32, u32)) -> Self {
        let [x, y, w, h] = layout.src.map(|v| v as i32);
        Self { area: [m.x + x, m.y + y, w, h], out }
    }

    /// Pixels on the display per pixel in the video.
    fn scale(&self) -> f32 {
        (self.area[2] as f32 / self.out.0 as f32).min(self.area[3] as f32 / self.out.1 as f32)
    }

    /// Place in desktop coordinates as x, y, width, height.
    pub fn rect(&self, webcam: &Webcam, aspect: f32) -> [i32; 4] {
        let [x, y, w, h] = self.area;
        let [_, _, cw, ch] = webcam.rect(aspect, self.out).map(|v| v as f32 * self.scale());
        let (cw, ch) = ((cw.round() as i32).clamp(1, w), (ch.round() as i32).clamp(1, h));
        let at = |pos: f32, free: i32| (pos.clamp(0.0, 1.0) * free as f32).round() as i32;
        [x + at(webcam.x, w - cw), y + at(webcam.y, h - ch), cw, ch]
    }

    /// Moves the webcam, or resizes it at a corner (left, top). The opposite corner stays in place.
    /// `start`: place when the drag began; `by`: mouse movement since then.
    pub fn drag(&self, webcam: &mut Webcam, aspect: f32, start: [i32; 4], corner: Option<(bool, bool)>, by: (i32, i32)) {
        let [ax, ay, aw, ah] = self.area;
        let [mut x, mut y, w, h] = start;
        if let Some((left, top)) = corner {
            let dx = if left { -by.0 } else { by.0 } as f32;
            let dy = if top { -by.1 } else { by.1 } as f32 * aspect;
            let grown = if dx.abs() > dy.abs() { dx } else { dy };
            let room_x = if left { x + w - ax } else { ax + aw - x } as f32;
            let room_y = if top { y + h - ay } else { ay + ah - y } as f32;
            let full = self.out.0 as f32 * self.scale();
            let max = (room_x.min(room_y * aspect) / full).clamp(Webcam::MIN, 1.0);
            webcam.size = ((w as f32 + grown) / full).clamp(Webcam::MIN, max);
            let [_, _, nw, nh] = self.rect(webcam, aspect);
            x += if left { w - nw } else { 0 };
            y += if top { h - nh } else { 0 };
        } else {
            (x, y) = (x + by.0, y + by.1);
        }
        let [_, _, w, h] = self.rect(webcam, aspect);
        let at = |pos: i32, free: i32, old: f32| if free > 0 { (pos as f32 / free as f32).clamp(0.0, 1.0) } else { old };
        webcam.x = at(x - ax, aw - w, webcam.x);
        webcam.y = at(y - ay, ah - h, webcam.y);
    }
}

/// A named setup: everything except file name and save location.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Template {
    /// Number of the first display. Only for older versions, which know no `displays`.
    #[serde(default)]
    pub monitor: usize,
    /// `MonitorInfo::id` of the chosen displays. Empty in templates from older versions.
    #[serde(default)]
    pub displays: BTreeSet<String>,
    pub wallpaper: Wallpaper,
    pub taskbar: bool,
    pub cursor: bool,
    pub resolution: Resolution,
    pub fps: u32,
    pub quality: Quality,
    #[serde(default)]
    pub audio: Option<Device>,
    /// Older templates have no switch: the microphone is on if one is chosen.
    #[serde(default = "on")]
    pub mic: bool,
    #[serde(default)]
    pub system_audio: bool,
    #[serde(default)]
    pub sound_from: SoundFrom,
    #[serde(default)]
    pub mic_volume: Volume,
    #[serde(default)]
    pub pc_volume: Volume,
    #[serde(default)]
    pub separate_tracks: bool,
    #[serde(default)]
    pub webcam: Webcam,
    #[serde(default)]
    pub format: Format,
    #[serde(default)]
    pub fit: Fit,
    #[serde(default = "middle")]
    pub section: f32,
    pub choices: BTreeMap<String, Choice>,
}

fn on() -> bool {
    true
}

fn middle() -> f32 {
    0.5
}

/// Light or dark user interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Look {
    /// As set in Windows.
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub look: Look,
    /// As in `Template`.
    pub monitor: usize,
    /// As in `Template`. Displays that are not connected stay in here until another choice is made.
    pub displays: BTreeSet<String>,
    pub wallpaper: Wallpaper,
    pub taskbar: bool,
    pub cursor: bool,
    pub resolution: Resolution,
    pub fps: u32,
    pub quality: Quality,
    /// Chosen microphone; recorded only if `mic` is on.
    pub audio: Option<Device>,
    pub mic: bool,
    /// Sound the PC plays.
    pub system_audio: bool,
    pub sound_from: SoundFrom,
    pub mic_volume: Volume,
    /// The volume of each app is in `choices`.
    pub pc_volume: Volume,
    /// Microphone and apps also as audio tracks of their own.
    pub separate_tracks: bool,
    pub webcam: Webcam,
    pub format: Format,
    pub fit: Fit,
    /// Visible part of the display with `Fit::Fill`.
    pub section: f32,
    pub choices: BTreeMap<String, Choice>,
    pub templates: BTreeMap<String, Template>,
    /// Most recently loaded or saved template.
    pub template: Option<String>,
    /// Without extension; empty = automatic name with date and time.
    pub file_name: String,
    /// `None` = "Recordings" folder inside Videos.
    pub folder: Option<PathBuf>,
    /// Programs added by the user.
    pub extra: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            look: Look::System,
            monitor: 0,
            displays: BTreeSet::new(),
            wallpaper: Wallpaper::BuiltIn(0),
            taskbar: false,
            cursor: true,
            resolution: Resolution::Original,
            fps: 60,
            quality: Quality::High,
            audio: None,
            mic: on(),
            system_audio: false,
            sound_from: SoundFrom::default(),
            mic_volume: Volume::default(),
            pc_volume: Volume::default(),
            separate_tracks: false,
            webcam: Webcam::default(),
            format: Format::Display,
            fit: Fit::Whole,
            section: middle(),
            choices: BTreeMap::new(),
            templates: BTreeMap::new(),
            template: None,
            file_name: String::new(),
            folder: None,
            extra: Vec::new(),
        }
    }
}

impl Settings {
    pub fn dir() -> PathBuf {
        // The sample data must not get into the real settings.
        let name = if cfg!(feature = "sample") { "Clean Recorder Sample" } else { "Clean Recorder" };
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join(name)
    }
    pub fn to_template(&self) -> Template {
        Template {
            monitor: self.monitor,
            displays: self.displays.clone(),
            wallpaper: self.wallpaper.clone(),
            taskbar: self.taskbar,
            cursor: self.cursor,
            resolution: self.resolution,
            fps: self.fps,
            quality: self.quality,
            audio: self.audio.clone(),
            mic: self.mic,
            system_audio: self.system_audio,
            sound_from: self.sound_from,
            mic_volume: self.mic_volume,
            pc_volume: self.pc_volume,
            separate_tracks: self.separate_tracks,
            webcam: self.webcam.clone(),
            format: self.format,
            fit: self.fit,
            section: self.section,
            choices: self.choices.clone(),
        }
    }

    pub fn apply_template(&mut self, t: &Template) {
        self.monitor = t.monitor;
        self.displays = t.displays.clone();
        self.wallpaper = t.wallpaper.clone();
        self.taskbar = t.taskbar;
        self.cursor = t.cursor;
        self.resolution = t.resolution;
        self.fps = t.fps;
        self.quality = t.quality;
        self.audio = t.audio.clone();
        self.mic = t.mic;
        self.system_audio = t.system_audio;
        self.sound_from = t.sound_from;
        self.mic_volume = t.mic_volume;
        self.pc_volume = t.pc_volume;
        self.separate_tracks = t.separate_tracks;
        self.webcam = t.webcam.clone();
        self.format = t.format;
        self.fit = t.fit;
        self.section = t.section;
        self.choices = t.choices.clone();
    }

    /// Whether a template would change nothing.
    pub fn matches(&self, t: &Template) -> bool {
        let mut own = self.to_template();
        // The same display can have another number by now.
        if !own.displays.is_empty() {
            own.monitor = t.monitor;
        }
        own == *t
    }

    /// Turns display numbers from older versions into ids. A display that is not connected keeps its
    /// number, perhaps it comes back.
    pub fn adopt_displays(&mut self, all: &[MonitorInfo]) {
        let own = (self.monitor, &mut self.displays);
        for (number, ids) in self.templates.values_mut().map(|t| (t.monitor, &mut t.displays)).chain([own]) {
            if ids.is_empty() {
                ids.extend(all.get(number).map(|m| m.id.clone()));
            }
        }
    }

    /// The chosen displays as places in `all`, which has the main display first. The main display if none
    /// of them is connected.
    pub fn chosen_displays(&self, all: &[MonitorInfo]) -> Vec<usize> {
        let mut list: Vec<usize> = (0..all.len()).filter(|&i| self.displays.contains(&all[i].id)).collect();
        if list.is_empty() && !all.is_empty() {
            list.push(0);
        }
        list
    }

    /// How many of the chosen displays are not connected.
    pub fn missing_displays(&self, all: &[MonitorInfo]) -> usize {
        match self.displays.len() {
            0 => (self.monitor >= all.len()) as usize,
            _ => self.displays.iter().filter(|id| !all.iter().any(|m| m.id == **id)).count(),
        }
    }

    /// Displays that are not connected are no longer part of the choice afterwards.
    pub fn choose_displays(&mut self, all: &[MonitorInfo], list: &[usize]) {
        self.displays = list.iter().map(|&i| all[i].id.clone()).collect();
        self.monitor = list.iter().copied().min().unwrap_or(0);
    }

    /// Adds a display to the choice or removes it. The last one stays.
    pub fn toggle_display(&mut self, all: &[MonitorInfo], i: usize) {
        let mut list = self.chosen_displays(all);
        match list.iter().position(|x| *x == i) {
            Some(at) if list.len() > 1 => drop(list.remove(at)),
            Some(_) => {}
            None => list.push(i),
        }
        self.choose_displays(all, &list);
    }

    /// The microphone to record, if it is switched on.
    pub fn microphone(&self) -> Option<&Device> {
        self.audio.as_ref().filter(|_| self.mic)
    }

    /// Size of the video for a display of this size.
    pub fn output_size(&self, w: u32, h: u32) -> (u32, u32) {
        self.format.size().unwrap_or_else(|| self.resolution.output_size(w, h))
    }

    /// Estimated megabytes per minute with a lot of motion; still pictures need far less.
    pub fn megabytes_per_minute(&self, out: (u32, u32)) -> f64 {
        // The audio tracks are always there and need the same space even when they are silent.
        let tracks = if self.separate_tracks { AUDIO_TRACKS as u32 } else { 1 };
        (self.quality.bitrate(out.0, out.1, self.fps) + tracks * AUDIO_BITRATE) as f64 * 60.0 / 8.0 / 1e6
    }

    pub fn output_dir(&self) -> PathBuf {
        self.folder.clone().unwrap_or_else(|| {
            dirs::video_dir().or_else(dirs::home_dir).unwrap_or_default().join("Recordings")
        })
    }

    /// Creates the folder and returns a path that does not overwrite an existing file.
    pub fn next_output(&self) -> Result<PathBuf, String> {
        let dir = self.output_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("The save location {} is not available: {e}", dir.display()))?;
        let mut name = clean_file_name(&self.file_name);
        if name.is_empty() {
            name = chrono::Local::now().format("Recording %Y-%m-%d %H-%M-%S").to_string();
        }
        let mut path = dir.join(format!("{name}.mp4"));
        let mut n = 2;
        while path.exists() || side_files(&path).iter().any(|p| p.exists()) {
            path = dir.join(format!("{name} ({n}).mp4"));
            n += 1;
        }
        Ok(path)
    }

    pub fn load() -> Self {
        std::fs::read(Self::dir().join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .map(Self::without_hidden_apps)
            .unwrap_or_default()
    }

    /// In older versions a hidden app could have an icon. It stays hidden, to be on the safe side.
    fn without_hidden_apps(mut self) -> Self {
        for choices in self.templates.values_mut().map(|t| &mut t.choices).chain([&mut self.choices]) {
            choices.retain(|_, c| c.window != WindowMode::Off);
        }
        self
    }
    pub fn save(&self) {
        let dir = Self::dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(dir.join("settings.json"), json);
        }
    }
}

/// Removes characters Windows does not allow in file names, and a duplicate extension.
pub fn clean_file_name(raw: &str) -> String {
    let mut s: String = raw.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    if s.to_lowercase().ends_with(".mp4") {
        s.truncate(s.len() - 4);
    }
    let s: String = s.trim().trim_end_matches(['.', ' ']).chars().take(120).collect();
    let stem = s.split('.').next().unwrap_or("").to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.chars().count() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if reserved { format!("_{s}") } else { s }
}

/// A display that gets the clean desktop.
#[derive(Clone)]
pub struct StageDisplay {
    pub monitor: MonitorInfo,
    /// Wallpaper at monitor size, RGBA.
    pub wallpaper: std::sync::Arc<image::RgbaImage>,
    /// Not connected any more.
    pub gone: bool,
}

/// Everything a recording or test run needs. Wallpaper, background, apps, taskbar, mouse pointer and
/// sound can be changed while it is running.
#[derive(Clone)]
pub struct SessionConfig {
    /// Never empty. The icons are on the first one that is connected.
    pub displays: Vec<StageDisplay>,
    pub label_dark: bool,
    pub label_shadow: bool,
    pub apps: Vec<AppEntry>,
    pub taskbar: bool,
    pub cursor: bool,
    /// Volumes at the start; changes come through `Session::set_volumes`.
    pub sound: SoundConfig,
    /// Cannot change while recording.
    pub separate_tracks: bool,
    pub webcam: Webcam,
    pub layout: FrameLayout,
    /// Visible around the display if it does not fill the video.
    pub background: Option<std::sync::Arc<image::RgbaImage>>,
    pub out_size: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
    /// `None` = test run without recording.
    pub output: Option<PathBuf>,
}

impl SessionConfig {
    /// The displays that are connected, with their place in the list.
    pub fn connected(&self) -> impl Iterator<Item = (usize, &StageDisplay)> {
        self.displays.iter().enumerate().filter(|(_, d)| !d.gone)
    }

    /// Takes over which displays there are now and where. Windows moves the others when one is unplugged.
    /// Returns whether anything is different.
    pub fn follow(&mut self, now: &[MonitorInfo]) -> bool {
        let mut changed = false;
        for d in &mut self.displays {
            let found = now.iter().find(|m| m.id == d.monitor.id);
            changed |= d.gone != found.is_none();
            d.gone = found.is_none();
            let Some(m) = found.filter(|m| **m != d.monitor) else { continue };
            changed = true;
            if (m.w, m.h) != (d.monitor.w, d.monitor.h) {
                d.wallpaper = std::sync::Arc::new(crate::wallpaper::cover(&d.wallpaper, m.w as u32, m.h as u32));
            }
            d.monitor = m.clone();
        }
        changed
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionState {
    Countdown(u32),
    Running { seconds: u64, paused: bool, note: Option<String> },
    Finishing,
    Done(Result<Option<PathBuf>, String>),
}

/// A running window for the preview, coordinates relative to the monitor (0..1).
#[derive(Clone, Debug, PartialEq)]
pub struct LiveWindow {
    pub hwnd: isize,
    pub app: usize,
    pub rect: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub icon: f32,
}

/// Desktop icon layout as in Windows: top to bottom, then the next column.
pub fn icon_cells(count: usize, w: f32, h: f32, scale: f32, reserved_bottom: f32) -> Vec<Cell> {
    let (cw, ch, margin) = (92.0 * scale, 98.0 * scale, 14.0 * scale);
    let rows = (((h - reserved_bottom - 2.0 * margin) / ch).floor() as usize).max(1);
    let cols = (((w - 2.0 * margin) / cw).floor() as usize).max(1);
    (0..count.min(rows * cols))
        .map(|i| Cell {
            x: margin + (i / rows) as f32 * cw,
            y: margin + (i % rows) as f32 * ch,
            w: cw,
            h: ch,
            icon: 48.0 * scale,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_keeps_ratio_and_is_even() {
        assert_eq!(Resolution::P1080.output_size(2560, 1440), (1920, 1080));
        assert_eq!(Resolution::Original.output_size(1920, 1200), (1920, 1200));
        let (w, h) = Resolution::Original.output_size(5120, 1440);
        assert_eq!((w, h), (4096, 1152));
        let (w, h) = Resolution::P1080.output_size(1366, 768);
        assert!(w % 2 == 0 && h % 2 == 0);
    }

    #[test]
    fn icons_stay_on_screen() {
        for c in icon_cells(500, 1920.0, 1080.0, 1.25, 60.0) {
            assert!(c.x + c.w <= 1920.0 && c.y + c.h <= 1020.0);
        }
    }

    #[test]
    fn file_names() {
        assert_eq!(clean_file_name("Part 1: Start/End?.mp4"), "Part 1- Start-End-");
        assert_eq!(clean_file_name("  Demo v1.2. "), "Demo v1.2");
        assert_eq!(clean_file_name("con"), "_con");
        assert_eq!(clean_file_name("Compact"), "Compact");
    }

    #[test]
    fn never_overwrites() {
        let dir = std::env::temp_dir().join(format!("sr-test-{}", std::process::id()));
        let s = Settings { folder: Some(dir.clone()), file_name: "Demo".into(), ..Default::default() };
        let a = s.next_output().unwrap();
        std::fs::write(&a, b"x").unwrap();
        let b = s.next_output().unwrap();
        assert_eq!(b.file_name().unwrap(), "Demo (2).mp4");
        // Files with separate tracks count as well, even without their video.
        let side = side_files(&b);
        assert_eq!(side[0].file_name().unwrap(), "Demo (2).microphone.m4a");
        std::fs::write(&side[1], b"x").unwrap();
        assert_eq!(s.next_output().unwrap().file_name().unwrap(), "Demo (3).mp4");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn template_restores_everything() {
        let mut s = Settings {
            taskbar: true,
            fps: 30,
            file_name: "Mine".into(),
            mic: false,
            system_audio: true,
            sound_from: SoundFrom::All,
            mic_volume: Volume { percent: 130, muted: false },
            pc_volume: Volume { percent: 40, muted: true },
            separate_tracks: true,
            format: Format::TikTok,
            fit: Fit::Fill,
            section: 0.3,
            webcam: Webcam { on: true, x: 0.1, y: 0.7, size: 0.33, ..Default::default() },
            ..Default::default()
        };
        s.choices.insert("a".into(), Choice { window: WindowMode::Open, volume: Volume { percent: 70, muted: false } });
        let t: Template = serde_json::from_slice(&serde_json::to_vec(&s.to_template()).unwrap()).unwrap();
        let mut other = Settings { file_name: "Other".into(), ..Default::default() };
        other.apply_template(&t);
        assert_eq!(other.to_template(), s.to_template());
        assert_eq!(other.file_name, "Other");
    }

    #[test]
    fn templates_from_older_versions_still_load() {
        let old = r#"{"monitor":0,"wallpaper":{"BuiltIn":1},"taskbar":true,"cursor":true,"resolution":"Original",
            "fps":60,"quality":"High","audio":{"id":"a","name":"Mic"},
            "choices":{"x":{"icon":true,"window":"Open"}}}"#;
        let t: Template = serde_json::from_str(old).unwrap();
        let mut s = Settings::default();
        s.apply_template(&t);
        assert_eq!(s.microphone().unwrap().name, "Mic");
        assert!(!s.system_audio && !s.webcam.on);
        assert_eq!(s.sound_from, SoundFrom::Apps);
        let full = Volume { percent: 100, muted: false };
        assert_eq!((s.mic_volume, s.pc_volume, s.choices["x"].volume), (full, full, full));
        assert!(!s.separate_tracks);
        assert_eq!(s.output_size(1920, 1080), (1920, 1080));
    }

    /// The main display and others with these ids.
    fn displays(ids: &[&str]) -> Vec<MonitorInfo> {
        ids.iter().map(|id| MonitorInfo { id: id.to_string(), w: 1920, h: 1080, scale: 1.0, ..Default::default() }).collect()
    }

    #[test]
    fn display_numbers_from_older_versions_become_ids() {
        let template = |n: usize| {
            let old = format!(
                r#"{{"monitor":{n},"wallpaper":{{"BuiltIn":1}},"taskbar":true,"cursor":true,"resolution":"Original",
                "fps":60,"quality":"High","choices":{{}}}}"#
            );
            serde_json::from_str::<Template>(&old).unwrap()
        };
        let mut s: Settings = serde_json::from_str(r#"{"monitor":1}"#).unwrap();
        s.templates.extend([("first".to_string(), template(0)), ("third".to_string(), template(2))]);

        // The second display is not connected: the main one takes its place, but its number is kept.
        let one = displays(&["a"]);
        s.adopt_displays(&one);
        assert_eq!((s.chosen_displays(&one), s.missing_displays(&one)), (vec![0], 1));
        assert!(s.displays.is_empty() && s.monitor == 1);
        assert!(s.templates["first"].displays.iter().eq(["a"]));

        let two = displays(&["a", "b"]);
        s.adopt_displays(&two);
        assert_eq!((s.chosen_displays(&two), s.missing_displays(&two)), (vec![1], 0));
        assert_eq!(s.templates["third"], template(2));

        // Now the display is known, wherever it is in the list.
        assert_eq!(s.chosen_displays(&displays(&["b", "c", "a"])), [0]);
        // Older versions still find a number in every template.
        assert!(serde_json::to_string(&s.templates["first"]).unwrap().contains(r#""monitor":0"#));
    }

    #[test]
    fn any_number_of_displays_can_be_chosen() {
        for count in 1..=6 {
            let ids: Vec<String> = (0..count).map(|i| format!("d{i}")).collect();
            let all = displays(&ids.iter().map(String::as_str).collect::<Vec<_>>());
            let mut s = Settings::default();
            s.adopt_displays(&all);
            assert_eq!(s.chosen_displays(&all), [0]);
            (1..count).for_each(|i| s.toggle_display(&all, i));
            assert_eq!(s.chosen_displays(&all), (0..count).collect::<Vec<_>>());
            // One after the other off again, but never the last one.
            (0..count).for_each(|i| s.toggle_display(&all, i));
            assert_eq!((s.chosen_displays(&all), s.monitor), (vec![count - 1], count - 1));
        }
    }

    #[test]
    fn missing_displays_come_back() {
        let (both, one) = (displays(&["a", "b", "c"]), displays(&["a", "c"]));
        let mut s = Settings::default();
        s.choose_displays(&both, &[1, 2]);
        s.templates.insert("t".into(), s.to_template());
        assert!(s.matches(&s.templates["t"]));
        assert_eq!((s.chosen_displays(&one), s.missing_displays(&one)), (vec![1], 1));
        // None is left.
        assert_eq!((s.chosen_displays(&displays(&["a"])), s.missing_displays(&displays(&["a"]))), (vec![0], 2));
        assert_eq!((s.chosen_displays(&both), s.chosen_displays(&[])), (vec![1, 2], vec![]));

        // Another choice counts from now on. The template still knows all of its displays.
        s.toggle_display(&one, 0);
        assert_eq!((s.chosen_displays(&both), s.missing_displays(&one)), (vec![0, 2], 0));
        let t = s.templates["t"].clone();
        assert!(!s.matches(&t) && t.displays.iter().eq(["b", "c"]));
        s.apply_template(&t);
        assert!(s.matches(&t));
        // The same displays in another order.
        s.monitor = 0;
        assert!(s.matches(&t));
    }

    #[test]
    fn a_session_follows_the_displays() {
        // Small, so that the pictures are made quickly.
        let displays = |ids: &[&str]| -> Vec<MonitorInfo> { displays(ids).into_iter().map(|m| MonitorInfo { w: 192, h: 108, ..m }).collect() };
        let all = displays(&["a", "b", "c"]);
        let image = std::sync::Arc::new(image::RgbaImage::new(192, 108));
        let mut cfg = SessionConfig {
            displays: all.iter().map(|m| StageDisplay { monitor: m.clone(), wallpaper: image.clone(), gone: false }).collect(),
            label_dark: false,
            label_shadow: false,
            apps: Vec::new(),
            taskbar: false,
            cursor: false,
            sound: SoundConfig::new(&Settings::default(), &[]),
            separate_tracks: false,
            webcam: Webcam::default(),
            layout: FrameLayout::new((1920, 1080), (1920, 1080), Fit::Whole, 0.5),
            background: None,
            out_size: (1920, 1080),
            fps: 60,
            bitrate: 1,
            output: None,
        };
        // The order and displays that were not chosen do not matter.
        assert!(!cfg.follow(&displays(&["other", "c", "b", "a"])));

        // "a" is unplugged, "b" moves and "c" is turned upright.
        let mut now = displays(&["b", "c"]);
        now[0].x = -192;
        (now[1].w, now[1].h) = (108, 192);
        assert!(cfg.follow(&now) && !cfg.follow(&now));
        assert!(cfg.connected().map(|(i, d)| (i, d.monitor.x, d.wallpaper.dimensions())).eq([(1, -192, (192, 108)), (2, 0, (108, 192))]));
        assert!(std::sync::Arc::ptr_eq(&cfg.displays[1].wallpaper, &image));

        assert!(cfg.follow(&all));
        assert_eq!(cfg.connected().count(), 3);
    }

    #[test]
    fn settings_from_older_versions_have_full_volume() {
        let old = r#"{"mic":true,"system_audio":true,"choices":{"x":{"icon":false,"window":"Launchable"}}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        let full = Volume { percent: 100, muted: false };
        assert_eq!((s.mic_volume, s.pc_volume, s.choices["x"].volume, Choice::default().volume), (full, full, full, full));
        assert!(!s.separate_tracks);
    }

    #[test]
    fn volumes_are_kept_by_app() {
        let app = |id: &str, window, percent| AppEntry {
            id: id.into(),
            name: "Same name".into(),
            choice: Choice { window, volume: Volume { percent, muted: false }, ..Default::default() },
            ..Default::default()
        };
        let s = Settings { pc_volume: Volume { percent: 50, muted: true }, ..Default::default() };
        let apps = [app("a", WindowMode::Open, 80), app("b", WindowMode::Launchable, 150), app("c", WindowMode::Off, 10)];
        let v = Volumes::new(&s, &apps);
        assert_eq!((v.app("a"), v.app("b"), v.app("other"), v.pc.factor()), (0.8, 1.5, 1.0, 0.0));
        assert!(!v.apps.contains_key("c"));
        // Too much, for example from a file changed by hand.
        assert_eq!(Volume { percent: 255, muted: false }.factor(), 1.5);
    }

    #[test]
    fn file_size_follows_the_settings() {
        let mut s = Settings { fps: 60, quality: Quality::High, ..Default::default() };
        let high = s.megabytes_per_minute((1920, 1080));
        assert!((high - 150.7).abs() < 0.1, "{high}");
        s.separate_tracks = true;
        let more = s.megabytes_per_minute((1920, 1080)) - high;
        assert!((more - 2.88).abs() < 0.01, "{more}");
        (s.fps, s.quality) = (30, Quality::Small);
        assert!(s.megabytes_per_minute((1920, 1080)) < high / 5.0);
    }

    #[test]
    fn every_format_has_a_size() {
        assert_eq!(Format::Display.size(), None);
        assert_eq!(Format::TikTok.size(), Some((1080, 1920)));
        assert_eq!(Format::InstagramFeed.size(), Some((1080, 1350)));
        assert_eq!(Format::YouTube.size(), Some((1920, 1080)));
    }

    #[test]
    fn display_fits_into_the_format() {
        let (display, out) = ((1920, 1080), (1080, 1920));
        let whole = FrameLayout::new(display, out, Fit::Whole, 0.5);
        assert_eq!(whole, FrameLayout { src: [0, 0, 1920, 1080], dst: [0, 656, 1080, 608] });
        assert!(!whole.covers(out));
        for (section, x) in [(0.0, 0), (0.5, 656), (1.0, 1312)] {
            let fill = FrameLayout::new(display, out, Fit::Fill, section);
            assert_eq!(fill, FrameLayout { src: [x, 0, 608, 1080], dst: [0, 0, 1080, 1920] });
        }
        // Same shape: nothing is cut off and there is no border, even after rounding.
        for out in [(1920, 1080), (1366, 768)] {
            assert_eq!(FrameLayout::new(display, out, Fit::Fill, 0.0).src, [0, 0, 1920, 1080]);
            assert!(FrameLayout::new(display, out, Fit::Whole, 0.0).covers(out));
        }
    }

    #[test]
    fn webcam_stays_in_the_video() {
        for out in [(1920, 1080), (1080, 1920), (1080, 1080)] {
            for aspect in [16.0 / 9.0, 4.0 / 3.0, 9.0 / 16.0] {
                for size in [0.0, 0.25, 1.0, 5.0] {
                    for pos in [-1.0, 0.0, 0.5, 1.0, 2.0] {
                        let [x, y, w, h] = Webcam { x: pos, y: pos, size, ..Default::default() }.rect(aspect, out);
                        assert!(x + w <= out.0 && y + h <= out.1 && w % 2 == 0 && h % 2 == 0);
                        assert!((w as f32 / h as f32 / aspect - 1.0).abs() < 0.05);
                    }
                }
            }
        }
    }

    fn second_display() -> MonitorInfo {
        MonitorInfo { x: -2560, y: 100, w: 2560, h: 1440, scale: 1.0, ..Default::default() }
    }

    #[test]
    fn webcam_on_the_display_matches_the_video() {
        let (m, aspect) = (second_display(), 16.0 / 9.0);
        // One pixel in the video is one pixel (Fill) or 4/3 pixels (same shape) on the display.
        for (out, fit, k) in [((1920, 1080), Fit::Whole, 4.0 / 3.0), ((810, 1440), Fit::Fill, 1.0)] {
            let layout = FrameLayout::new((2560, 1440), out, fit, 0.3);
            let place = WebcamPlace::new(&m, &layout, out);
            let webcam = Webcam { x: 0.9, y: 0.2, size: 0.3, ..Default::default() };
            let video = webcam.rect(aspect, out).map(|v| v as f32 * k);
            let [x, y, w, h] = place.rect(&webcam, aspect);
            let shown = [x - m.x - layout.src[0] as i32, y - m.y, w, h];
            assert!(video.iter().zip(shown).all(|(a, b)| (a - b as f32).abs() <= 2.0), "{video:?} {shown:?}");
        }
    }

    #[test]
    fn webcam_follows_the_mouse() {
        let aspect = 16.0 / 9.0;
        for (out, fit) in [((1920, 1080), Fit::Whole), ((1080, 1920), Fit::Whole), ((1080, 1920), Fit::Fill)] {
            let place = WebcamPlace::new(&second_display(), &FrameLayout::new((2560, 1440), out, fit, 0.5), out);
            let [ax, ay, aw, ah] = place.area;
            let mut webcam = Webcam { x: 0.5, y: 0.5, size: 0.4, ..Default::default() };
            let start = place.rect(&webcam, aspect);
            place.drag(&mut webcam, aspect, start, None, (40, -30));
            let moved = place.rect(&webcam, aspect);
            assert_eq!(moved, [start[0] + 40, start[1] - 30, start[2], start[3]]);

            for corner in [(false, false), (false, true), (true, false), (true, true)] {
                let fixed = |r: [i32; 4]| (if corner.0 { r[0] + r[2] } else { r[0] }, if corner.1 { r[1] + r[3] } else { r[1] });
                for by in [30, -30, 5000, -5000] {
                    let mut w = webcam.clone();
                    let sign = |left: bool| if left { -by } else { by };
                    place.drag(&mut w, aspect, moved, Some(corner), (sign(corner.0), sign(corner.1)));
                    let r = place.rect(&w, aspect);
                    let (a, b) = (fixed(moved), fixed(r));
                    assert!((a.0 - b.0).abs() <= 2 && (a.1 - b.1).abs() <= 2, "{out:?} {corner:?} {by}: {moved:?} {r:?}");
                    assert_eq!(r[2] > moved[2], by > 0);
                    assert!(r[0] >= ax && r[1] >= ay && r[0] + r[2] <= ax + aw && r[1] + r[3] <= ay + ah);
                }
            }
            // Far outside: stops at the edge.
            place.drag(&mut webcam, aspect, moved, None, (9000, 9000));
            assert_eq!((webcam.x, webcam.y), (1.0, 1.0));
        }
    }

    #[test]
    fn choices_from_older_versions_still_load() {
        // They had a switch for the icon.
        let old = r#"{"choices":{"a":{"icon":true,"window":"Off"},"b":{"icon":false,"window":"Open"},"c":{"icon":true,"window":"Launchable"}}}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        s.templates.insert("t".into(), s.to_template());
        let s = s.without_hidden_apps();
        assert!(s.choices.keys().eq(["b", "c"]) && s.templates["t"].choices == s.choices);
        assert_eq!((s.choices["b"].window.label(), s.choices["c"].window.label()), ("On launch", "Open"));
    }

    #[test]
    fn settings_roundtrip() {
        let mut s = Settings::default();
        s.choices.insert("x".into(), Choice { window: WindowMode::Open, ..Default::default() });
        let t: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(t.choices, s.choices);
    }
}
