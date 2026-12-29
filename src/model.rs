//! Shared data types: apps, settings, icon layout.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Name of the app. Change it only here.
pub const APP_NAME: &str = "Clean Recorder";

/// What a shortcut does while recording.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    /// Hides and shows the control window.
    Window,
    /// Hides and shows the webcam.
    Webcam,
    /// Pauses and resumes the recording.
    Pause,
    /// Ends the recording, or setting up the desktop.
    Stop,
}

impl Command {
    pub const ALL: [Command; 4] = [Command::Window, Command::Webcam, Command::Pause, Command::Stop];

    pub fn label(self) -> &'static str {
        match self {
            Command::Window => "Hide or show control window",
            Command::Webcam => "Hide or show webcam",
            Command::Pause => "Pause and resume",
            Command::Stop => "Stop",
        }
    }
}

/// A key with Ctrl, Alt and Shift.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Shortcut {
    /// Virtual key code of Windows.
    pub key: u16,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
}

/// What was pressed while a new shortcut is chosen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pressed {
    Keys(Shortcut),
    WindowsKey,
    Cancel,
}

impl Shortcut {
    /// Ctrl, Alt, Shift, the Windows key and keys that switch something, such as Caps Lock.
    pub fn is_modifier(key: u16) -> bool {
        matches!(key, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91 | 0xA0..=0xA5)
    }

    /// Why it cannot be used, if so.
    pub fn refused(&self) -> Option<&'static str> {
        let Self { key, ctrl, alt, shift } = *self;
        let function_key = (0x70..=0x87).contains(&key);
        if Self::is_modifier(key) || matches!(key, 0..=6 | 0xE5 | 0xE7 | 0xFF..) {
            return Some("This key cannot be used.");
        }
        let windows = match key {
            // Escape: Start menu, Task Manager, next window. It also cancels here.
            0x1B => true,
            // Tab, Print Screen
            0x09 | 0x2C => alt,
            // Delete
            0x2E => ctrl && alt,
            // Space, F4
            0x20 | 0x73 => alt && !ctrl,
            _ => false,
        };
        if windows {
            Some("Windows needs this one itself.")
        } else if ctrl || alt || function_key && !shift {
            None
        } else {
            Some("Use a key together with Ctrl or Alt, or one of F1 to F24 alone.")
        }
    }

    /// `key`: name of the key on the keyboard.
    pub fn text(&self, key: &str) -> String {
        let held = [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")];
        held.into_iter().filter(|h| h.0).map(|h| h.1).chain([key]).collect()
    }
}

/// The shortcuts for a recording; `None` if one was removed. They belong to the PC, so they are not in templates.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct Shortcuts {
    window: Option<Shortcut>,
    webcam: Option<Shortcut>,
    pause: Option<Shortcut>,
    stop: Option<Shortcut>,
}

impl Default for Shortcuts {
    /// Ctrl+Shift+F6 to F9.
    fn default() -> Self {
        let key = |key| Some(Shortcut { key, ctrl: true, alt: false, shift: true });
        Self { window: key(0x75), webcam: key(0x76), pause: key(0x77), stop: key(0x78) }
    }
}

impl Shortcuts {
    pub fn get(&self, c: Command) -> Option<Shortcut> {
        match c {
            Command::Window => self.window,
            Command::Webcam => self.webcam,
            Command::Pause => self.pause,
            Command::Stop => self.stop,
        }
    }

    fn slot(&mut self, c: Command) -> &mut Option<Shortcut> {
        match c {
            Command::Window => &mut self.window,
            Command::Webcam => &mut self.webcam,
            Command::Pause => &mut self.pause,
            Command::Stop => &mut self.stop,
        }
    }

    /// Changes nothing if it is not allowed, and says why.
    pub fn set(&mut self, c: Command, s: Shortcut) -> Result<(), String> {
        if let Some(why) = s.refused() {
            return Err(why.into());
        }
        if let Some(other) = Command::ALL.into_iter().find(|&o| o != c && self.get(o) == Some(s)) {
            return Err(format!("Already used for “{}”.", other.label()));
        }
        *self.slot(c) = Some(s);
        Ok(())
    }

    /// One of these two has to stay: a hidden control window could not be reached otherwise.
    pub fn can_remove(&self, c: Command) -> bool {
        self.get(c).is_some()
            && match c {
                Command::Window => self.stop.is_some(),
                Command::Stop => self.window.is_some(),
                Command::Webcam | Command::Pause => true,
            }
    }

    pub fn remove(&mut self, c: Command) {
        if self.can_remove(c) {
            *self.slot(c) = None;
        }
    }

    /// A damaged file must not cost the other settings, so nothing in here is an error. A shortcut that is
    /// missing or not allowed is the usual one; if they do not fit together, all of them are.
    fn from_file<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let file = serde_json::Value::deserialize(d)?;
        let usual = Self::default();
        let read = |name: &str, c: Command| match file.get(name) {
            Some(serde_json::Value::Null) => None,
            Some(v) => serde_json::from_value::<Shortcut>(v.clone()).ok().filter(|s| s.refused().is_none()).or(usual.get(c)),
            None => usual.get(c),
        };
        let s = Self {
            window: read("window", Command::Window),
            webcam: read("webcam", Command::Webcam),
            pause: read("pause", Command::Pause),
            stop: read("stop", Command::Stop),
        };
        let list: Vec<Shortcut> = Command::ALL.into_iter().filter_map(|c| s.get(c)).collect();
        let twice = list.iter().enumerate().any(|(i, a)| list[..i].contains(a));
        Ok(if twice || s.window.is_none() && s.stop.is_none() { usual } else { s })
    }
}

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

/// Folder for one audio file per app, next to the video. All videos of a recording share one:
/// "Name.display-1.mp4" and "Name.display-2.mp4" have "Name.audio".
pub fn audio_folder(videos: &[PathBuf]) -> PathBuf {
    match videos {
        [] => PathBuf::new(),
        [one] => one.with_extension("audio"),
        [first, ..] => first.with_extension("").with_extension("audio"),
    }
}

/// What is saved besides everything together, for editing. Settings keep it as two switches, see
/// `Settings::tracks`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tracks {
    Off,
    /// As tracks in the video.
    MicAndApps,
    /// As files next to the video.
    EveryApp,
}

impl Tracks {
    pub const ALL: [Tracks; 3] = [Tracks::Off, Tracks::MicAndApps, Tracks::EveryApp];

    pub fn label(self) -> &'static str {
        match self {
            Tracks::Off => "Off",
            Tracks::MicAndApps => "Mic and apps",
            Tracks::EveryApp => "Every app",
        }
    }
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

    pub fn muted(&self, app: &str) -> bool {
        self.apps.get(app).is_some_and(|v| v.muted)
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
    /// `microphones`: the ones that are connected.
    pub fn new(s: &Settings, microphones: &[Device], apps: &[AppEntry]) -> Self {
        Self { microphone: s.microphone_among(microphones).cloned(), system_audio: s.system_audio, sound_from: s.sound_from, volumes: Volumes::new(s, apps) }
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

    pub fn shape(self) -> CanvasShape {
        match self.size() {
            None => CanvasShape::Display,
            Some((w, h)) if w > h => CanvasShape::Landscape,
            Some((w, h)) if w == h => CanvasShape::Square,
            Some((w, h)) if w * 5 == h * 4 => CanvasShape::FourFive,
            Some(_) => CanvasShape::Portrait,
        }
    }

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

/// Outline of the webcam picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Outline {
    #[default]
    Rectangle,
    Rounded,
    /// The middle of the picture.
    Circle,
}

impl Outline {
    pub const ALL: [Outline; 3] = [Outline::Rectangle, Outline::Rounded, Outline::Circle];

    pub fn label(self) -> &'static str {
        match self {
            Outline::Rectangle => "Rectangle",
            Outline::Rounded => "Rounded",
            Outline::Circle => "Circle",
        }
    }

    /// Radius of the corners for this size.
    pub fn radius(self, w: f32, h: f32) -> f32 {
        w.min(h)
            * match self {
                Outline::Rectangle => 0.0,
                Outline::Rounded => 0.12,
                Outline::Circle => 0.5,
            }
    }

    /// How much of the pixel around this point belongs to the picture, from 0 to 1. `edge` moves the outline
    /// inwards. Preview, screen and video are the same because they all use `radius`.
    pub fn coverage(self, w: f32, h: f32, x: f32, y: f32, edge: f32) -> f32 {
        let r = self.radius(w, h);
        let (dx, dy) = ((x - w / 2.0).abs() - w / 2.0 + r, (y - h / 2.0).abs() - h / 2.0 + r);
        let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
        (0.5 - distance - edge).clamp(0.0, 1.0)
    }

    pub fn contains(self, w: f32, h: f32, x: f32, y: f32) -> bool {
        self.coverage(w, h, x, y, 0.0) >= 0.5
    }

    /// Where the handle for a corner (left, top) is: on the visible edge.
    pub fn handle(self, w: f32, h: f32, (left, top): (bool, bool)) -> (f32, f32) {
        let inset = self.radius(w, h) * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        (if left { inset } else { w - inset }, if top { inset } else { h - inset })
    }
}

/// Webcam picture in the video.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Webcam {
    pub on: bool,
    pub device: Option<Device>,
    /// Id of the display it lies on. If that one is not chosen, or for settings from before there were
    /// several, it is on the first one.
    pub display: String,
    /// Position within the free space of that display: 0 = left or top, 1 = right or bottom. If the display
    /// is alone in its video, the whole video counts instead.
    pub x: f32,
    pub y: f32,
    /// Width, relative to the same.
    pub size: f32,
    pub outline: Outline,
    /// Like in a mirror.
    pub mirror: bool,
}

impl Default for Webcam {
    fn default() -> Self {
        Self { on: false, device: None, display: String::new(), x: 0.98, y: 0.96, size: 0.25, outline: Outline::Rectangle, mirror: false }
    }
}

impl Webcam {
    const MIN: f32 = 0.08;

    /// A circle is as high as the picture was, so it may be narrower.
    fn smallest(&self) -> f32 {
        if self.outline == Outline::Circle { Self::MIN * 9.0 / 16.0 } else { Self::MIN }
    }

    /// Width to height in the video. `camera`: of the whole picture.
    pub fn aspect(&self, camera: f32) -> f32 {
        if self.outline == Outline::Circle { 1.0 } else { camera }
    }

    /// The part of a camera picture of this size that is visible, as x, y, width, height.
    pub fn part(&self, w: u32, h: u32) -> [u32; 4] {
        if self.outline != Outline::Circle {
            return [0, 0, w, h];
        }
        let side = w.min(h);
        [(w - side) / 2, (h - side) / 2, side, side]
    }

    /// Another outline around the same middle. A circle is as large as the short side of the picture.
    /// `out`: where it can move, as in `rect`.
    pub fn set_outline(&mut self, to: Outline, camera: f32, out: (u32, u32)) {
        if (self.outline == Outline::Circle) == (to == Outline::Circle) {
            self.outline = to;
            return;
        }
        let (ow, oh) = (out.0 as f32, out.1 as f32);
        let size = |w: &Self| {
            let aspect = w.aspect(camera);
            let width = (ow * w.size.clamp(w.smallest(), 1.0)).min(oh * aspect);
            (width, width / aspect)
        };
        let (w, h) = size(self);
        let middle = (self.x.clamp(0.0, 1.0) * (ow - w) + w / 2.0, self.y.clamp(0.0, 1.0) * (oh - h) + h / 2.0);
        self.outline = to;
        self.size = w.min(h) * self.aspect(camera).max(1.0) / ow;
        let (w, h) = size(self);
        let at = |middle: f32, size: f32, room: f32, old: f32| if room > size + 0.5 { ((middle - size / 2.0) / (room - size)).clamp(0.0, 1.0) } else { old };
        self.x = at(middle.0, w, ow, self.x);
        self.y = at(middle.1, h, oh, self.y);
    }

    /// Which of these displays it lies on.
    pub fn home<'a>(&self, mut ids: impl Iterator<Item = &'a str>) -> usize {
        ids.position(|id| id == self.display).unwrap_or(0)
    }

    /// Place in the video as x, y, width, height. Never sticks out. `camera`: width to height of its picture.
    pub fn rect(&self, camera: f32, out: (u32, u32)) -> [u32; 4] {
        let aspect = self.aspect(camera);
        let (ow, oh) = (out.0 as f32, out.1 as f32);
        let w = (ow * self.size.clamp(self.smallest(), 1.0)).min(oh * aspect);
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
}

/// Largest width and height of a video.
const LIMIT: f64 = 4096.0;

/// Most blocks of 16 × 16 pixels in a picture, by level 5.2 of H.264.
const LEVEL: u32 = 36_864;

/// Shrinks a video evenly until it is within level 5.2 of H.264. Graphics cards refuse more than that,
/// and many players cannot play it.
fn within_level(out: (u32, u32), fps: u32) -> (u32, u32) {
    let blocks = |(w, h): (u32, u32)| w.div_ceil(16) * h.div_ceil(16);
    let most = LEVEL.min(2_073_600 / fps.max(1));
    let (mut size, mut k) = (out, 1.0);
    while blocks(size) > most {
        k = (k * 0.998f64).min((most as f64 / blocks(out) as f64).sqrt());
        size = (even(out.0 as f64 * k, out.0), even(out.1 as f64 * k, out.1));
    }
    size
}

fn even(v: f64, max: u32) -> u32 {
    (((v / 2.0).round() as u32) * 2).clamp(2, max)
}

/// The order in which displays are read: rows from top to bottom, each from left to right.
fn reading_order(displays: &[MonitorInfo]) -> Vec<usize> {
    let mut list: Vec<usize> = (0..displays.len()).collect();
    list.sort_by_key(|&i| (displays[i].y, displays[i].x));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in list {
        let middle = displays[i].y + displays[i].h / 2;
        match rows.last_mut() {
            Some(row) if middle < displays[row[0]].y + displays[row[0]].h => row.push(i),
            _ => rows.push(vec![i]),
        }
    }
    for row in &mut rows {
        row.sort_by_key(|&i| displays[i].x);
    }
    rows.concat()
}

/// Shapes of a video. Each one has its own arrangement of the displays.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum CanvasShape {
    /// Adapts to the displays.
    Display,
    Landscape,
    Portrait,
    FourFive,
    Square,
}

/// An arrangement as it is saved.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SavedArrangement {
    /// Only `CanvasShape::Display` needs it: the size of the video in pixels, before any limits.
    size: (f64, f64),
    /// From back to front.
    places: Vec<SavedPlace>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct SavedPlace {
    /// `MonitorInfo::id`
    id: String,
    /// x, y, width, height relative to the video.
    rect: [f64; 4],
}

/// Ready-made arrangements.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Preset {
    SideBySide,
    Stacked,
    Windows,
    LargeAndSmall,
}

impl Preset {
    pub const ALL: [Preset; 4] = [Preset::SideBySide, Preset::Stacked, Preset::Windows, Preset::LargeAndSmall];

    pub fn label(self) -> &'static str {
        match self {
            Preset::SideBySide => "Side by side",
            Preset::Stacked => "Stacked",
            Preset::Windows => "Like in Windows",
            Preset::LargeAndSmall => "Large and small",
        }
    }
}

/// Lines a display has snapped to: x of a vertical one, y of a horizontal one.
pub type Guides = [Option<f64>; 2];

/// Smallest display: this share of the width or of the height of the video.
const MIN_SHARE: f64 = 0.15;

fn overlapping(a: &[f64; 4], b: &[f64; 4]) -> bool {
    // Neighbours may touch, also after rounding.
    let e = 1e-6 * (a[2] + b[2]);
    a[0] + e < b[0] + b[2] && b[0] + e < a[0] + a[2] && a[1] + e < b[1] + b[3] && b[1] + e < a[1] + a[3]
}

/// Smallest rectangle around all of them: left, top, right, bottom.
fn bounds(places: &[[f64; 4]]) -> [f64; 4] {
    places.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
        [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0] + p[2]), b[3].max(p[1] + p[3])]
    })
}

/// Several displays in one picture, never distorted. In any unit, only the proportions count.
#[derive(Clone, PartialEq, Debug)]
pub struct Arrangement {
    pub size: (f64, f64),
    /// x, y, width, height in the order of the displays.
    pub places: Vec<[f64; 4]>,
    /// From back to front. Numbers from `places.len()` on stand for `absent`.
    order: Vec<usize>,
    /// Displays with a saved place that are not there right now, by id.
    absent: Vec<(String, [f64; 4])>,
    /// The video adapts to the displays, otherwise its size is fixed.
    pub adapts: bool,
}

impl Arrangement {
    fn new(size: (f64, f64), places: Vec<[f64; 4]>, adapts: bool) -> Self {
        Self { size, order: (0..places.len()).collect(), places, absent: Vec::new(), adapts }
    }

    /// `large`: the display that gets most of the room in `Preset::LargeAndSmall`.
    pub fn preset(preset: Preset, displays: &[MonitorInfo], canvas: Option<(u32, u32)>, large: usize) -> Self {
        let shape = |i: usize| displays[i].w as f64 / displays[i].h as f64;
        let mut order: Vec<usize> = (0..displays.len()).collect();
        match preset {
            Preset::SideBySide => {
                order.sort_by_key(|&i| (displays[i].x, displays[i].y));
                let row = (order.iter().map(|&i| shape(i)).sum(), order);
                Self::from_rows(displays, &[row], canvas).0
            }
            Preset::Stacked => {
                order.sort_by_key(|&i| (displays[i].y, displays[i].x));
                let rows: Vec<_> = order.into_iter().map(|i| (shape(i), vec![i])).collect();
                Self::from_rows(displays, &rows, canvas).0
            }
            Preset::Windows => {
                Self::fitted(displays.iter().map(|m| [m.x as f64, m.y as f64, m.w as f64, m.h as f64]).collect(), canvas).0
            }
            Preset::LargeAndSmall => {
                let (w, h) = (displays[large].w as f64, displays[large].h as f64);
                let small: Vec<usize> = reading_order(displays).into_iter().filter(|&i| i != large).collect();
                // The others in a strip beside or below, at most a third as high or as wide as the large one.
                let sum = |f: &dyn Fn(usize) -> f64| small.iter().map(|&i| f(i)).sum::<f64>();
                let (narrowest, widest) = small.iter().fold((f64::MAX, 0.0f64), |(a, b), &i| (a.min(shape(i)), b.max(shape(i))));
                let column = (h / sum(&|i| 1.0 / shape(i))).min(h / 3.0 * narrowest);
                let row = (w / sum(&|i| shape(i))).min(w / 3.0 / widest);
                let mut beside = vec![[0.0, 0.0, w, h]; displays.len()];
                let mut below = beside.clone();
                let mut y = (h - sum(&|i| column / shape(i))) / 2.0;
                let mut x = (w - sum(&|i| row * shape(i))) / 2.0;
                for &i in &small {
                    beside[i] = [w, y, column, column / shape(i)];
                    below[i] = [x, h, row * shape(i), row];
                    y += column / shape(i);
                    x += row * shape(i);
                }
                let (beside, below) = (Self::fitted(beside, canvas), Self::fitted(below, canvas));
                if below.1 > beside.1 * 1.001 { below.0 } else { beside.0 }
            }
        }
    }

    /// Puts any rectangles into the middle of the video, or the video around them. Also how much they were scaled,
    /// including the limits of a video.
    fn fitted(places: Vec<[f64; 4]>, canvas: Option<(u32, u32)>) -> (Self, f64) {
        let [left, top, right, bottom] = bounds(&places);
        let (w, h) = (right - left, bottom - top);
        let (size, k) = match canvas {
            Some((cw, ch)) => ((cw as f64, ch as f64), (cw as f64 / w).min(ch as f64 / h)),
            None => ((w, h), 1.0),
        };
        let (dx, dy) = ((size.0 - w * k) / 2.0, (size.1 - h * k) / 2.0);
        let places = places.into_iter().map(|[x, y, w, h]| [(x - left) * k + dx, (y - top) * k + dy, w * k, h * k]).collect();
        let scale = if canvas.is_some() { k } else { Self::shrink(size) };
        (Self::new(size, places, canvas.is_none()), scale)
    }

    /// What is left of a size once the video is within its limits.
    fn shrink((w, h): (f64, f64)) -> f64 {
        (LIMIT / w).min(LIMIT / h).min(f64::sqrt(LEVEL as f64 * 256.0 / w / h)).min(1.0)
    }

    fn from_rows(displays: &[MonitorInfo], rows: &[(f64, Vec<usize>)], canvas: Option<(u32, u32)>) -> (Self, f64, bool) {
        match canvas {
            Some((w, h)) => Self::centered(displays, rows, (w as f64, h as f64)),
            None => Self::filled(displays, rows),
        }
    }

    /// Displays from back to front.
    pub fn order(&self) -> Vec<usize> {
        self.order.iter().copied().filter(|&i| i < self.places.len()).collect()
    }

    pub fn to_front(&mut self, i: usize) {
        self.order.retain(|&x| x != i);
        self.order.push(i);
    }

    pub fn to_back(&mut self, i: usize) {
        self.order.retain(|&x| x != i);
        self.order.insert(0, i);
    }

    /// Moves a display by this much from where it is. `reach`: how far away it snaps, `None` for not at all.
    /// If the video adapts, the display may leave it until `settle`, but not further than to its edge.
    pub fn shift(&mut self, i: usize, by: (f64, f64), reach: Option<f64>) -> Guides {
        let start = self.places[i];
        let [x, y, w, h] = start;
        let mut guides = [None, None];
        let mut to = [x + by.0, y + by.1];
        for axis in 0..2 {
            let (length, end) = ([w, h][axis], [self.size.0, self.size.1][axis]);
            let snapped = reach.and_then(|reach| {
                let at = to[axis];
                self.targets(i, axis)
                    .into_iter()
                    .flat_map(|(line, middle)| if middle { vec![(line, line - length / 2.0)] } else { vec![(line, line), (line, line - length)] })
                    .filter(|(_, new)| (new - at).abs() <= reach)
                    .min_by(|a, b| (a.1 - at).abs().total_cmp(&(b.1 - at).abs()))
            });
            if let Some((_, new)) = snapped {
                to[axis] = new;
            }
            let (least, most) = if self.adapts { (-length, end) } else { (0.0, (end - length).max(0.0)) };
            let free = to[axis];
            to[axis] = free.clamp(least, most);
            guides[axis] = snapped.filter(|_| to[axis] == free).map(|s| s.0);
        }
        let place = |t: f64| [x + (to[0] - x) * t, y + (to[1] - y) * t, w, h];
        let t = self.allowed(i, place);
        self.places[i] = place(t);
        if t < 1.0 { [None, None] } else { guides }
    }

    /// Drags a corner (left, top) by this much; the opposite one stays where it is.
    pub fn resize(&mut self, i: usize, (left, top): (bool, bool), by: (f64, f64), reach: Option<f64>) -> Guides {
        let [x, y, w, h] = self.places[i];
        let aspect = w / h;
        let (dx, dy) = (if left { -by.0 } else { by.0 }, if top { -by.1 } else { by.1 } * aspect);
        let mut width = w + if dx.abs() > dy.abs() { dx } else { dy };
        // The corner that stays, and the width at which an edge reaches a line.
        let fixed = (if left { x + w } else { x }, if top { y + h } else { y });
        let to_x = |line: f64| if left { fixed.0 - line } else { line - fixed.0 };
        let to_y = |line: f64| (if top { fixed.1 - line } else { line - fixed.1 }) * aspect;
        let mut guides = [None, None];
        if let Some(reach) = reach {
            // An edge can snap to the middle of the video, but not to the middle of another display.
            let lines = |axis: usize| {
                let middle = [self.size.0, self.size.1][axis] / 2.0;
                self.targets(i, axis).into_iter().filter(move |t| !t.1 || t.0 == middle).map(|t| t.0)
            };
            let best = lines(0)
                .map(|line| (0, line, to_x(line), reach))
                .chain(lines(1).map(|line| (1, line, to_y(line), reach * aspect)))
                .filter(|(_, _, new, reach)| (new - width).abs() <= *reach)
                .min_by(|a, b| (a.2 - width).abs().total_cmp(&(b.2 - width).abs()));
            if let Some((axis, line, new, _)) = best {
                width = new;
                guides[axis] = Some(line);
            }
        }
        // If the video adapts, there is half of it as room on each side.
        let out = if self.adapts { 0.5 } else { 0.0 };
        let ends = |size: f64| (-out * size, (1.0 + out) * size);
        let (across, down) = (ends(self.size.0), ends(self.size.1));
        let most = to_x(if left { across.0 } else { across.1 }).min(to_y(if top { down.0 } else { down.1 }));
        let least = self.least_width(i).min(most);
        let wanted = width.clamp(least, most);
        let place = |t: f64| {
            let w = w + (wanted - w) * t;
            let h = w / aspect;
            [if left { fixed.0 - w } else { fixed.0 }, if top { fixed.1 - h } else { fixed.1 }, w, h]
        };
        let t = self.allowed(i, place);
        self.places[i] = place(t);
        if t < 1.0 || wanted != width { [None, None] } else { guides }
    }

    /// Where the mouse has a display, without snapping and limits. Only to draw it while it is dragged.
    pub fn unbound(&self, i: usize, corner: Option<(bool, bool)>, by: (f64, f64)) -> [f64; 4] {
        dragged_freely(self.places[i], corner, by)
    }

    /// Makes a display larger or smaller around its middle.
    pub fn scale(&mut self, i: usize, factor: f64) {
        let [x, y, w, h] = self.places[i];
        let mut most = w.max(self.size.0.min(self.size.1 * w / h));
        if self.adapts {
            most *= 2.0;
        }
        let wanted = (w * factor).clamp(self.least_width(i), most);
        let (size, adapts) = (self.size, self.adapts);
        let place = |t: f64| {
            let k = 1.0 + (wanted / w - 1.0) * t;
            let (nw, nh) = (w * k, h * k);
            let (nx, ny) = (x + (w - nw) / 2.0, y + (h - nh) / 2.0);
            match adapts {
                true => [nx, ny, nw, nh],
                false => [nx.clamp(0.0, (size.0 - nw).max(0.0)), ny.clamp(0.0, (size.1 - nh).max(0.0)), nw, nh],
            }
        };
        let t = self.allowed(i, place);
        self.places[i] = place(t);
    }

    fn least_width(&self, i: usize) -> f64 {
        let [_, _, w, h] = self.places[i];
        // One that is smaller already may stay so.
        (MIN_SHARE * self.size.0).min(MIN_SHARE * self.size.1 * w / h).min(w)
    }

    /// Lines to snap to, and whether they are for the middle of a display instead of its edges.
    fn targets(&self, i: usize, axis: usize) -> Vec<(f64, bool)> {
        let end = [self.size.0, self.size.1][axis];
        let others = self.places.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, p)| (p[axis], p[axis + 2]));
        [(0.0, false), (end, false), (end / 2.0, true)]
            .into_iter()
            .chain(others.flat_map(|(at, length)| [(at, false), (at + length, false), (at + length / 2.0, true)]))
            .collect()
    }

    /// If the video adapts, a large or distant display makes all others smaller. How far on its way (0 to 1) a
    /// display can go until one of them would fall below the smallest size.
    fn allowed(&self, i: usize, place: impl Fn(f64) -> [f64; 4]) -> f64 {
        if !self.adapts {
            return 1.0;
        }
        let share = |p: &[f64; 4], size: (f64, f64)| (p[2] / size.0).max(p[3] / size.1);
        let fine = |t: f64| {
            let mut places = self.places.clone();
            places[i] = place(t);
            let [left, top, right, bottom] = bounds(&places);
            places.iter().zip(&self.places).all(|(new, old)| share(new, (right - left, bottom - top)) >= MIN_SHARE.min(share(old, self.size)) - 1e-9)
        };
        if fine(1.0) {
            return 1.0;
        }
        let (mut good, mut bad) = (0.0, 1.0);
        for _ in 0..24 {
            let t = (good + bad) / 2.0;
            if fine(t) { good = t } else { bad = t }
        }
        good
    }

    /// After a change: the video adapts to the displays, or every display goes back into the video.
    pub fn settle(&mut self) {
        if self.adapts {
            let [left, top, right, bottom] = bounds(&self.places);
            for p in self.places.iter_mut().chain(self.absent.iter_mut().map(|a| &mut a.1)) {
                (p[0], p[1]) = (p[0] - left, p[1] - top);
            }
            self.size = (right - left, bottom - top);
            return;
        }
        for [x, y, w, h] in &mut self.places {
            let k = (self.size.0 / *w).min(self.size.1 / *h).min(1.0);
            (*w, *h) = (*w * k, *h * k);
            (*x, *y) = (x.clamp(0.0, (self.size.0 - *w).max(0.0)), y.clamp(0.0, (self.size.1 - *h).max(0.0)));
        }
    }

    /// The largest free place for a display of this shape, if it is not much smaller than the others.
    fn free_place(size: (f64, f64), taken: &[[f64; 4]], aspect: f64) -> Option<[f64; 4]> {
        let lines = |axis: usize, end: f64| {
            let mut list: Vec<f64> = taken.iter().flat_map(|p| [p[axis], p[axis] + p[axis + 2]]).chain([0.0, end]).filter(|v| (0.0..=end).contains(v)).collect();
            list.sort_by(f64::total_cmp);
            list.dedup();
            list
        };
        let (xs, ys) = (lines(0, size.0), lines(1, size.1));
        let mut best: Option<[f64; 4]> = None;
        for (a, &left) in xs.iter().enumerate() {
            for &right in &xs[a + 1..] {
                for (b, &top) in ys.iter().enumerate() {
                    for &bottom in &ys[b + 1..] {
                        let w = (right - left).min((bottom - top) * aspect);
                        if best.is_none_or(|p| w > p[2]) && !taken.iter().any(|p| overlapping(p, &[left, top, right - left, bottom - top])) {
                            let h = w / aspect;
                            best = Some([(left + right - w) / 2.0, (top + bottom - h) / 2.0, w, h]);
                        }
                    }
                }
            }
        }
        let area = |p: &[f64; 4]| p[2] * p[3];
        let smallest = taken.iter().map(area).fold(f64::MAX, f64::min);
        best.filter(|p| area(p) >= smallest / 4.0)
    }

    /// Rows and columns so that the displays get as large as possible; side by side if that makes no difference.
    /// `canvas`: the size of the video, `None` if it adapts to the displays. Then one unit is one pixel and no
    /// display is smaller than in reality.
    pub fn automatic(displays: &[MonitorInfo], canvas: Option<(u32, u32)>) -> Self {
        let order = reading_order(displays);
        let shape = |i: usize| displays[i].w as f64 / displays[i].h as f64;
        let mut best: Option<(Self, f64, bool)> = None;
        // Break the row like a text, at every width that makes a difference.
        let mut widths: Vec<f64> =
            (0..order.len()).flat_map(|a| (a..order.len()).map(move |b| (a, b))).map(|(a, b)| order[a..=b].iter().map(|&i| shape(i)).sum()).collect();
        widths.sort_by(|a, b| b.total_cmp(a));
        for width in widths {
            let mut rows: Vec<(f64, Vec<usize>)> = Vec::new();
            for &i in &order {
                match rows.last_mut() {
                    Some((sum, row)) if *sum + shape(i) <= width + 1e-9 => {
                        *sum += shape(i);
                        row.push(i);
                    }
                    _ => rows.push((shape(i), vec![i])),
                }
            }
            let (arrangement, value, blown_up) = Self::from_rows(displays, &rows, canvas);
            // The first ones have the fewest rows.
            let better = best.as_ref().is_none_or(|(_, v, b)| value > v * 1.001 || value > v * 0.999 && *b && !blown_up);
            if better {
                best = Some((arrangement, value, blown_up));
            }
        }
        best.map_or(Self::new((1.0, 1.0), Vec::new(), canvas.is_none()), |b| b.0)
    }

    /// Each row as high as possible, all of them in the middle. The more is better: the average height of a
    /// display. It is the geometric mean, so a large one does not make up for a tiny one.
    fn centered(displays: &[MonitorInfo], rows: &[(f64, Vec<usize>)], size: (f64, f64)) -> (Self, f64, bool) {
        // Rows that already have the full width leave their room to the others.
        let mut order: Vec<usize> = (0..rows.len()).collect();
        order.sort_by(|&a, &b| rows[b].0.total_cmp(&rows[a].0));
        let (mut heights, mut left) = (vec![0.0; rows.len()], size.1);
        for (n, &r) in order.iter().enumerate() {
            heights[r] = (size.0 / rows[r].0).min(left / (rows.len() - n) as f64);
            left -= heights[r];
        }
        let sum: f64 = rows.iter().zip(&heights).map(|((_, row), h)| row.len() as f64 * h.ln()).sum();
        let value = (sum / displays.len() as f64).exp();
        (Self::new(size, Self::rows(displays, rows, &heights, left / 2.0, size), false), value, false)
    }

    /// All rows have the same width, so nothing stays empty. The more is better: how large the displays still are
    /// once the video is within its limits. Also whether a display is enlarged a lot.
    fn filled(displays: &[MonitorInfo], rows: &[(f64, Vec<usize>)]) -> (Self, f64, bool) {
        let real = |i: usize| displays[i].h as f64;
        let width = rows.iter().flat_map(|(sum, row)| row.iter().map(move |&i| real(i) * sum)).fold(0.0, f64::max);
        let heights: Vec<f64> = rows.iter().map(|(sum, _)| width / sum).collect();
        let size: (f64, f64) = (width, heights.iter().sum());
        let blown_up = rows.iter().zip(&heights).any(|((_, row), h)| row.iter().any(|&i| h / real(i) > 1.5));
        (Self::new(size, Self::rows(displays, rows, &heights, 0.0, size), true), Self::shrink(size), blown_up)
    }

    fn rows(displays: &[MonitorInfo], rows: &[(f64, Vec<usize>)], heights: &[f64], top: f64, size: (f64, f64)) -> Vec<[f64; 4]> {
        let mut places = vec![[0.0; 4]; displays.len()];
        let mut y = top;
        for ((sum, row), &h) in rows.iter().zip(heights) {
            let mut x = (size.0 - sum * h) / 2.0;
            for &i in row {
                let w = h * displays[i].w as f64 / displays[i].h as f64;
                places[i] = [x, y, w, h];
                x += w;
            }
            y += h;
        }
        places
    }

    /// The same in pixels of the video. Displays next to each other stay without a gap.
    fn layouts(&self, displays: &[MonitorInfo], out: (u32, u32)) -> Vec<FrameLayout> {
        let edge = |v: f64, size: f64, out: u32| (((v / size * out as f64 / 2.0).round() as u32) * 2).min(out);
        let place = |&[x, y, w, h]: &[f64; 4]| {
            let (left, top) = (edge(x, self.size.0, out.0).min(out.0 - 2), edge(y, self.size.1, out.1).min(out.1 - 2));
            let (right, bottom) = (edge(x + w, self.size.0, out.0), edge(y + h, self.size.1, out.1));
            [left, top, right.max(left + 2) - left, bottom.max(top + 2) - top]
        };
        displays.iter().zip(&self.places).map(|(m, p)| FrameLayout { src: [0, 0, m.w as u32, m.h as u32], dst: place(p) }).collect()
    }
}

/// How the whole video is put together. Preview and recording use the same.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct VideoLayout {
    pub out: (u32, u32),
    /// In the order of the displays.
    pub places: Vec<FrameLayout>,
    /// The same from back to front.
    pub order: Vec<usize>,
}

impl VideoLayout {
    pub fn single(place: FrameLayout, out: (u32, u32)) -> Self {
        Self { out, places: vec![place], order: vec![0] }
    }

    /// Is there no room left for the background?
    pub fn covers(&self) -> bool {
        let edges = |axis: usize, end: u32| {
            let mut list: Vec<u32> = self.places.iter().flat_map(|p| [p.dst[axis], p.dst[axis] + p.dst[axis + 2]]).chain([0, end]).collect();
            list.sort();
            list.dedup();
            list
        };
        let (xs, ys) = (edges(0, self.out.0), edges(1, self.out.1));
        let covered = |x: u32, y: u32| {
            self.places.iter().any(|p| (p.dst[0]..p.dst[0] + p.dst[2]).contains(&x) && (p.dst[1]..p.dst[1] + p.dst[3]).contains(&y))
        };
        xs[..xs.len() - 1].iter().all(|&x| ys[..ys.len() - 1].iter().all(|&y| covered(x, y)))
    }

    /// The part of the video in which the webcam moves if it is on the display at this place.
    pub fn webcam_area(&self, at: usize) -> [u32; 4] {
        match &self.places[..] {
            [_] => [0, 0, self.out.0, self.out.1],
            list => list[at].dst,
        }
    }

    /// Place of the webcam in the video.
    pub fn webcam_rect(&self, at: usize, webcam: &Webcam, aspect: f32) -> [u32; 4] {
        let [x, y, w, h] = self.webcam_area(at);
        let [wx, wy, ww, wh] = webcam.rect(aspect, (w, h));
        [x + wx, y + wy, ww, wh]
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

    /// The same in the video itself instead of on the screen, for the preview.
    pub fn in_video(area: [u32; 4]) -> Self {
        Self { area: area.map(|v| v as i32), out: (area[2], area[3]) }
    }

    /// Size of a webcam that is this wide here.
    fn size_of(&self, width: i32, smallest: f32) -> f32 {
        (width as f32 / (self.out.0 as f32 * self.scale())).clamp(smallest, 1.0)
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
    pub fn drag(&self, webcam: &mut Webcam, camera: f32, start: [i32; 4], corner: Option<(bool, bool)>, by: (i32, i32)) {
        let aspect = webcam.aspect(camera);
        let [ax, ay, aw, ah] = self.area;
        let [mut x, mut y, w, h] = start;
        if let Some((left, top)) = corner {
            let dx = if left { -by.0 } else { by.0 } as f32;
            let dy = if top { -by.1 } else { by.1 } as f32 * aspect;
            let grown = if dx.abs() > dy.abs() { dx } else { dy };
            let room_x = if left { x + w - ax } else { ax + aw - x } as f32;
            let room_y = if top { y + h - ay } else { ay + ah - y } as f32;
            let full = self.out.0 as f32 * self.scale();
            let max = (room_x.min(room_y * aspect) / full).clamp(webcam.smallest(), 1.0);
            webcam.size = ((w as f32 + grown) / full).clamp(webcam.smallest(), max);
            let [_, _, nw, nh] = self.rect(webcam, camera);
            x += if left { w - nw } else { 0 };
            y += if top { h - nh } else { 0 };
        } else {
            (x, y) = (x + by.0, y + by.1);
        }
        let [_, _, w, h] = self.rect(webcam, camera);
        let at = |pos: i32, free: i32, old: f32| if free > 0 { (pos as f32 / free as f32).clamp(0.0, 1.0) } else { old };
        webcam.x = at(x - ax, aw - w, webcam.x);
        webcam.y = at(y - ay, ah - h, webcam.y);
    }
}

/// A display the webcam can be dragged to.
#[derive(Clone, PartialEq, Debug)]
pub struct WebcamSpot {
    /// Of the display.
    pub id: String,
    pub place: WebcamPlace,
    /// The whole display, in the same coordinates as `place`.
    pub display: [i32; 4],
    pub scale: f32,
    pub connected: bool,
}

/// A rectangle moved by this much, or one corner (left, top) of it. The opposite one stays, and so does the shape.
fn dragged_freely([x, y, w, h]: [f64; 4], corner: Option<(bool, bool)>, by: (f64, f64)) -> [f64; 4] {
    let Some((left, top)) = corner else { return [x + by.0, y + by.1, w, h] };
    let aspect = w / h;
    let (dx, dy) = (if left { -by.0 } else { by.0 }, if top { -by.1 } else { by.1 } * aspect);
    let nw = (w + if dx.abs() > dy.abs() { dx } else { dy }).max(1.0);
    let nh = nw / aspect;
    [if left { x + w - nw } else { x }, if top { y + h - nh } else { y }, nw, nh]
}

/// The webcam when a drag began.
#[derive(Clone, PartialEq, Debug)]
pub struct WebcamGrab {
    pub webcam: Webcam,
    pub rect: [i32; 4],
    /// Left, top; `None` moves the webcam.
    pub corner: Option<(bool, bool)>,
}

impl WebcamGrab {
    /// Where the mouse has it, without limits. Only to draw it while it is dragged.
    pub fn unbound(&self, by: (f64, f64)) -> [f64; 4] {
        dragged_freely(self.rect.map(f64::from), self.corner, by)
    }

    /// `over`: the display below the mouse. The webcam belongs to it from now on and stays as large as it was.
    /// `by`: mouse movement since the drag began.
    pub fn drag(&self, webcam: &mut Webcam, spots: &[WebcamSpot], over: Option<usize>, aspect: f32, by: (i32, i32)) {
        let home = self.webcam.home(spots.iter().map(|s| s.id.as_str()));
        let now = webcam.home(spots.iter().map(|s| s.id.as_str()));
        // Between two displays it stays where it was last.
        let to = if self.corner.is_some() { home } else { over.unwrap_or(now) };
        let Some(spot) = spots.get(to) else { return };
        webcam.display = spot.id.clone();
        webcam.size = if to == home { self.webcam.size } else { spot.place.size_of(self.rect[2], self.webcam.smallest()) };
        spot.place.drag(webcam, aspect, self.rect, self.corner, by);
    }
}

/// Which connected display is at this point of the screen.
pub fn spot_at(spots: &[WebcamSpot], (px, py): (i32, i32)) -> Option<usize> {
    let inside = |[x, y, w, h]: [i32; 4]| (x..x + w).contains(&px) && (y..y + h).contains(&py);
    spots.iter().position(|s| s.connected && inside(s.display))
}

/// How a window fills its display. Do not rename the variants, they are stored in saved settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum WindowState {
    #[default]
    Normal,
    Maximized,
    FullScreen,
}

/// Where a window was when the desktop was set up. Never its title or anything in it.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlace {
    /// `MonitorInfo::id`.
    pub display: String,
    /// x, y, width, height of the visible frame in pixels, relative to the display.
    pub rect: [i32; 4],
    /// Size and scale of the display at that time.
    pub size: [i32; 2],
    pub scale: f32,
    pub state: WindowState,
}

/// The places of each app by `AppEntry::id`, its windows in the order in which they were opened.
pub type Places = BTreeMap<String, Vec<WindowPlace>>;

/// What was seen while the desktop was set up, like `Places`. `None`: the window is still where it was put, so
/// the saved place counts, even if it had to be adapted to another display.
pub type SeenPlaces = BTreeMap<String, Vec<Option<WindowPlace>>>;

impl WindowPlace {
    /// `rect`: the visible frame on the desktop. It belongs to the display that has most of it; `None` if it is
    /// on none of them.
    pub fn of(rect: [i32; 4], state: WindowState, displays: &[MonitorInfo]) -> Option<Self> {
        let [x, y, w, h] = rect;
        let share = |m: &MonitorInfo| {
            let length = |a: i32, l: i32, b: i32, k: i32| ((a + l).min(b + k) - a.max(b)).max(0) as i64;
            length(x, w, m.x, m.w) * length(y, h, m.y, m.h)
        };
        let m = displays.iter().rev().max_by_key(|m| share(m)).filter(|m| share(m) > 0)?;
        Some(Self { display: m.id.clone(), rect: [x - m.x, y - m.y, w, h], size: [m.w, m.h], scale: m.scale, state })
    }

    /// The visible frame on the desktop. With the same resolution exactly as it was, otherwise in proportion and
    /// completely visible.
    pub fn on(&self, m: &MonitorInfo) -> [i32; 4] {
        let [x, y, w, h] = self.rect;
        if self.size == [m.w, m.h] {
            return [m.x + x, m.y + y, w, h];
        }
        let fit = |start: i32, length: i32, old: i32, new: i32| {
            let part = |v: i32| (v as f64 * new as f64 / old.max(1) as f64).round() as i32;
            let length = part(length).clamp(1, new.max(1));
            (part(start).clamp(0, new - length), length)
        };
        let ((x, w), (y, h)) = (fit(x, w, self.size[0], m.w), fit(y, h, self.size[1], m.h));
        [m.x + x, m.y + y, w, h]
    }

    /// A file can be damaged or made by hand.
    fn makes_sense(&self) -> bool {
        let far = |v: &i32| v.unsigned_abs() > 100_000;
        !self.display.is_empty() && self.rect[2..].iter().chain(&self.size).all(|v| *v > 0) && !self.rect.iter().chain(&self.size).any(far)
    }
}

/// Damaged places must not cost the other settings.
fn places_from_file<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Places, D::Error> {
    let raw = serde_json::Value::deserialize(d)?;
    let list = |v: &serde_json::Value| -> Vec<WindowPlace> {
        let one = |v: &serde_json::Value| serde_json::from_value(v.clone()).ok().filter(WindowPlace::makes_sense);
        v.as_array().map(|l| l.iter().map_while(one).collect()).unwrap_or_default()
    };
    let all = raw.as_object().into_iter().flatten().map(|(id, v)| (id.clone(), list(v)));
    Ok(all.filter(|(_, l)| !l.is_empty()).collect())
}

/// How an area is covered in the video. Do not rename the variants, they are stored in saved settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Cover {
    #[default]
    Blur,
    Solid,
}

impl Cover {
    pub const ALL: [Cover; 2] = [Cover::Blur, Cover::Solid];

    pub fn label(self) -> &'static str {
        match self {
            Cover::Blur => "Blur",
            Cover::Solid => "Solid",
        }
    }
}

/// One edge of an area: its distance to the nearer edge of the window in units of 1/96 inch.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Edge {
    /// Measured from the right or bottom edge of the window.
    pub far: bool,
    pub by: f32,
}

/// What an area belongs to.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum AreaHome {
    /// All main windows of an app, by `AppEntry::id`. Left, top, right, bottom. `state`: of the window it was drawn on.
    App {
        id: String,
        edges: [Edge; 4],
        #[serde(default)]
        state: WindowState,
    },
    /// A display; the state is not used.
    Display(WindowPlace),
}

/// A part of the screen that nobody may see in the video.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Area {
    pub cover: Cover,
    pub home: AreaHome,
}

impl Area {
    /// Smaller ones are hard to grab and rarely what was meant.
    pub const SMALLEST: i32 = 12;

    /// `frame`: the visible frame of the window, x, y, width, height like `rect`. `scale`: of its display.
    pub fn on_app(cover: Cover, id: &str, rect: [i32; 4], frame: [i32; 4], scale: f32) -> Self {
        let edge = |at: i32, axis: usize| {
            let (near, far) = (at - frame[axis], frame[axis] + frame[axis + 2] - at);
            Edge { far: far < near, by: near.min(far) as f32 / scale }
        };
        let [x, y, w, h] = rect;
        Self { cover, home: AreaHome::App { id: id.into(), edges: [edge(x, 0), edge(y, 1), edge(x + w, 0), edge(y + h, 1)], state: WindowState::Normal } }
    }

    pub fn drawn_on(mut self, now: WindowState) -> Self {
        if let AreaHome::App { state, .. } = &mut self.home {
            *state = now;
        }
        self
    }

    pub fn on_display(cover: Cover, rect: [i32; 4], displays: &[MonitorInfo]) -> Option<Self> {
        Some(Self { cover, home: AreaHome::Display(WindowPlace::of(rect, WindowState::Normal, displays)?) })
    }

    pub fn app(&self) -> Option<&str> {
        match &self.home {
            AreaHome::App { id, .. } => Some(id),
            AreaHome::Display(_) => None,
        }
    }

    /// Where it is on a window. `None` if it belongs to a display.
    pub fn in_window(&self, frame: [i32; 4], scale: f32) -> Option<[i32; 4]> {
        let AreaHome::App { edges, .. } = &self.home else { return None };
        let at = |e: Edge, axis: usize| {
            let by = (e.by * scale).round() as i32;
            if e.far { frame[axis] + frame[axis + 2] - by } else { frame[axis] + by }
        };
        let side = |axis: usize| {
            let (from, to) = (at(edges[axis], axis), at(edges[axis + 2], axis));
            // The window has become so small that the edges have met. Nobody knows where the content is now.
            let met = to - from < (Self::SMALLEST as f32 * scale / 2.0) as i32;
            if met { (frame[axis], frame[axis + 2]) } else { (from, to - from) }
        };
        let ((x, w), (y, h)) = (side(0), side(1));
        Some([x, y, w, h])
    }

    /// Like `in_window`, but large enough if the window fills its display and did not when the area was drawn, or
    /// the other way round. Windows moves the content closer to the edges of a maximized window, and in full screen
    /// whole bars are missing; nobody knows how high they are.
    pub fn in_state(&self, frame: [i32; 4], scale: f32, now: WindowState) -> Option<[i32; 4]> {
        let [x, y, w, h] = self.in_window(frame, scale)?;
        let AreaHome::App { state, .. } = &self.home else { return None };
        let more = |by: f32| (by * scale).ceil() as i32;
        let (side, up, down) = match (*state, now) {
            (a, b) if a == b => return Some([x, y, w, h]),
            (WindowState::FullScreen, _) | (_, WindowState::FullScreen) => (more(2.0), frame[3], frame[3]),
            (_, WindowState::Maximized) => (more(2.0), more(10.0), more(1.0)),
            _ => (more(2.0), more(1.0), more(10.0)),
        };
        // Not beyond the window, unless it was drawn there.
        let grow = |from: i32, to: i32, axis: usize, before: i32, after: i32| {
            let (first, last) = (frame[axis], frame[axis] + frame[axis + 2]);
            let (a, b) = ((from - before).max(first.min(from)), (to + after).min(last.max(to)));
            (a, b - a)
        };
        let ((x, w), (y, h)) = (grow(x, x + w, 0, side, side), grow(y, y + h, 1, up, down));
        Some([x, y, w, h])
    }

    /// Where it is on its display. `None` if it belongs to an app or the display is not there.
    pub fn on_desktop(&self, displays: &[MonitorInfo]) -> Option<[i32; 4]> {
        let AreaHome::Display(place) = &self.home else { return None };
        displays.iter().find(|m| m.id == place.display).map(|m| place.on(m))
    }

    /// Damaged areas must not cost the other settings, but must not uncover anything either: the whole window or
    /// the whole display is covered then.
    fn from_value(v: &serde_json::Value) -> Option<Self> {
        let cover = v.get("cover").and_then(|c| Cover::deserialize(c).ok()).unwrap_or(Cover::Solid);
        let home = v.get("home")?;
        if let Some(app) = home.get("App") {
            let edges = app.get("edges").and_then(|e| <[Edge; 4]>::deserialize(e).ok());
            let fine = edges.filter(|e| e.iter().all(|e| e.by.is_finite() && e.by.abs() < 100_000.0));
            let whole = [false, false, true, true].map(|far| Edge { far, by: 0.0 });
            let (cover, edges) = fine.map_or((Cover::Solid, whole), |e| (cover, e));
            let state = app.get("state").and_then(|s| WindowState::deserialize(s).ok()).unwrap_or_default();
            return Some(Self { cover, home: AreaHome::App { id: app.get("id")?.as_str()?.into(), edges, state } });
        }
        let place = home.get("Display")?;
        let fine = WindowPlace::deserialize(place).ok().filter(WindowPlace::makes_sense);
        // A size of one pixel that fills the display, whatever its resolution is.
        let whole = || Some(WindowPlace { display: place.get("display")?.as_str()?.into(), rect: [0, 0, 1, 1], size: [1, 1], ..Default::default() });
        let (cover, place) = match fine {
            Some(p) => (cover, p),
            None => (Cover::Solid, whole()?),
        };
        Some(Self { cover, home: AreaHome::Display(place) })
    }
}

/// Changes to the areas while the desktop is set up or recorded. Numbers are places in the list.
#[derive(Clone, PartialEq, Debug)]
pub enum AreaCommand {
    /// The next drag with the mouse draws one.
    Draw(Cover),
    Cancel,
    /// A new one in the middle of the front window, for the keyboard.
    Middle(Cover),
    /// Moves it by x, y and makes it larger by width, height.
    Move(usize, [i32; 4]),
    Cover(usize, Cover),
    Remove(usize),
    /// Marked on the screen.
    Pick(Option<usize>),
    /// They can be changed with the mouse.
    Edit(bool),
}

/// The areas as they are right now.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct AreaBoard {
    pub areas: Vec<Area>,
    pub drawing: Option<Cover>,
    pub picked: Option<usize>,
    pub editing: bool,
    /// Windows cannot keep them out of the video, so they are not on the screen. The video is covered all the same.
    pub invisible: bool,
}

fn areas_from_file<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Area>, D::Error> {
    let raw = serde_json::Value::deserialize(d)?;
    Ok(raw.as_array().map(|l| l.iter().filter_map(Area::from_value).collect()).unwrap_or_default())
}

/// Which window a new area belongs to: the one with most of it. `windows`: front to back. Only an area without
/// any window below it belongs to the display.
pub fn window_below([x, y, w, h]: [i32; 4], windows: &[[i32; 4]]) -> Option<usize> {
    const STEPS: i32 = 24;
    let mut found = vec![0; windows.len()];
    for i in 0..STEPS * STEPS {
        let middle = |start: i32, length: i32, n: i32| start + ((2 * n + 1) as i64 * length as i64 / (2 * STEPS) as i64) as i32;
        let (px, py) = (middle(x, w, i % STEPS), middle(y, h, i / STEPS));
        let inside = |[x, y, w, h]: &[i32; 4]| (*x..x + w).contains(&px) && (*y..y + h).contains(&py);
        if let Some(k) = windows.iter().position(inside) {
            found[k] += 1;
        }
    }
    (0..windows.len()).rev().max_by_key(|k| found[*k]).filter(|k| found[*k] > 0)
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
    #[serde(default)]
    pub dark_taskbar: bool,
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
    pub app_files: bool,
    #[serde(default)]
    pub webcam: Webcam,
    /// No notifications of Windows in the video.
    #[serde(default = "on")]
    pub hide_notifications: bool,
    #[serde(default)]
    pub format: Format,
    #[serde(default)]
    pub fit: Fit,
    #[serde(default = "middle")]
    pub section: f32,
    /// How several displays are arranged; shapes without an entry are arranged automatically.
    #[serde(default)]
    pub arrangements: BTreeMap<CanvasShape, SavedArrangement>,
    #[serde(default)]
    pub files: Files,
    /// Like `section`, for each display with `Files::PerDisplay`, by id.
    #[serde(default)]
    pub sections: BTreeMap<String, f32>,
    pub choices: BTreeMap<String, Choice>,
    /// Set up with "Set up desktop". Apps without an entry open like without Clean Recorder.
    #[serde(default, deserialize_with = "places_from_file")]
    pub places: Places,
    /// What is covered in the video.
    #[serde(default, deserialize_with = "areas_from_file")]
    pub areas: Vec<Area>,
}

fn on() -> bool {
    true
}

fn middle() -> f32 {
    0.5
}

/// How several displays are saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Files {
    #[default]
    OneVideo,
    PerDisplay,
}

impl Files {
    pub const ALL: [Files; 2] = [Files::OneVideo, Files::PerDisplay];

    pub fn label(self) -> &'static str {
        match self {
            Files::OneVideo => "One video",
            Files::PerDisplay => "One video per display",
        }
    }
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
    /// Our own taskbar in the video; it does not depend on `look`.
    pub dark_taskbar: bool,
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
    /// Microphone and apps also as audio tracks of their own. Read and change it only with `tracks` and
    /// `set_tracks`. It stays a switch, because version 1.5.0 would lose all settings otherwise.
    pub separate_tracks: bool,
    /// Together with `separate_tracks`: one file for each app instead. Older versions do not know it and
    /// make the separate tracks.
    pub app_files: bool,
    pub webcam: Webcam,
    /// As in `Template`.
    pub hide_notifications: bool,
    pub format: Format,
    pub fit: Fit,
    /// Visible part of the display with `Fit::Fill`.
    pub section: f32,
    /// As in `Template`.
    pub arrangements: BTreeMap<CanvasShape, SavedArrangement>,
    /// Matters only if several displays are chosen.
    pub files: Files,
    /// Name of the graphics card that records; `None` leaves the choice to Windows. Belongs to the PC, so it
    /// is not in templates.
    pub graphics: Option<String>,
    #[serde(deserialize_with = "Shortcuts::from_file")]
    pub shortcuts: Shortcuts,
    /// As in `Template`.
    pub sections: BTreeMap<String, f32>,
    pub choices: BTreeMap<String, Choice>,
    /// As in `Template`. A hidden app keeps its place.
    #[serde(deserialize_with = "places_from_file")]
    pub places: Places,
    /// As in `Template`.
    #[serde(deserialize_with = "areas_from_file")]
    pub areas: Vec<Area>,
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
            wallpaper: Wallpaper::BuiltIn(crate::wallpaper::FIRST),
            taskbar: false,
            dark_taskbar: false,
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
            app_files: false,
            webcam: Webcam::default(),
            hide_notifications: on(),
            format: Format::Display,
            fit: Fit::Whole,
            section: middle(),
            arrangements: BTreeMap::new(),
            files: Files::default(),
            graphics: None,
            shortcuts: Shortcuts::default(),
            sections: BTreeMap::new(),
            choices: BTreeMap::new(),
            places: Places::new(),
            areas: Vec::new(),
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
        // Tests must not touch the real settings, nor the note for a crash that is next to them.
        if cfg!(test) {
            return std::env::temp_dir().join(format!("clean-recorder-test-{}", std::process::id()));
        }
        #[cfg(feature = "check")]
        if let Some(dir) = std::env::var_os("CLEAN_RECORDER_DIR") {
            return dir.into();
        }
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
            dark_taskbar: self.dark_taskbar,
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
            app_files: self.app_files,
            webcam: self.webcam.clone(),
            hide_notifications: self.hide_notifications,
            format: self.format,
            fit: self.fit,
            section: self.section,
            arrangements: self.arrangements.clone(),
            files: self.files,
            sections: self.sections.clone(),
            choices: self.choices.clone(),
            places: self.places.clone(),
            areas: self.areas.clone(),
        }
    }

    pub fn apply_template(&mut self, t: &Template) {
        self.monitor = t.monitor;
        self.displays = t.displays.clone();
        self.wallpaper = t.wallpaper.clone();
        self.taskbar = t.taskbar;
        self.dark_taskbar = t.dark_taskbar;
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
        self.app_files = t.app_files;
        self.webcam = t.webcam.clone();
        self.hide_notifications = t.hide_notifications;
        self.format = t.format;
        self.fit = t.fit;
        self.section = t.section;
        self.arrangements = t.arrangements.clone();
        self.files = t.files;
        self.sections = t.sections.clone();
        self.choices = t.choices.clone();
        self.places = t.places.clone();
        self.areas = t.areas.clone();
    }

    /// Takes over where the windows are after the desktop was set up. Windows that were not open keep their
    /// place. Returns whether anything is different.
    pub fn take_places(&mut self, seen: &SeenPlaces) -> bool {
        let before = self.places.clone();
        for (id, windows) in seen {
            let old = self.places.remove(id).unwrap_or_default();
            let count = old.len().max(windows.len());
            let new: Vec<_> = (0..count).filter_map(|i| windows.get(i).cloned().flatten().or_else(|| old.get(i).cloned())).collect();
            if !new.is_empty() {
                self.places.insert(id.clone(), new);
            }
        }
        self.places != before
    }

    pub fn tracks(&self) -> Tracks {
        match (self.separate_tracks, self.app_files) {
            (false, _) => Tracks::Off,
            (true, false) => Tracks::MicAndApps,
            (true, true) => Tracks::EveryApp,
        }
    }

    pub fn set_tracks(&mut self, t: Tracks) {
        (self.separate_tracks, self.app_files) = (t != Tracks::Off, t == Tracks::EveryApp);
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

    /// The chosen microphone, if it is switched on. Perhaps it is not connected.
    pub fn microphone(&self) -> Option<&Device> {
        self.audio.as_ref().filter(|_| self.mic)
    }

    /// The microphone that is really recorded. If the chosen one is missing, the first of `connected` takes its
    /// place, the default one of Windows. The choice stays, so it is back as soon as it is plugged in.
    pub fn microphone_among<'a>(&self, connected: &'a [Device]) -> Option<&'a Device> {
        let chosen = self.microphone()?;
        let same = connected.iter().find(|d| d.id == chosen.id);
        // At another USB port Windows takes it for a new device.
        same.or_else(|| connected.iter().find(|d| d.name == chosen.name)).or(connected.first())
    }

    /// What to tell if the chosen microphone is not the one that is recorded.
    pub fn microphone_note(&self, connected: &[Device]) -> Option<String> {
        let chosen = &self.microphone()?.name;
        match self.microphone_among(connected) {
            Some(d) if d.name == *chosen || self.audio.as_ref().is_some_and(|a| a.id == d.id) => None,
            Some(d) => Some(format!("“{chosen}” is not connected. “{}” is used instead.", d.name)),
            None => Some(format!("“{chosen}” is not connected. No microphone is recorded.")),
        }
    }

    /// Changes the outline of the webcam in the video of these displays; the middle stays where it is.
    pub fn set_outline(&mut self, to: Outline, camera: f32, displays: &[MonitorInfo]) {
        let home = self.webcam.home(displays.iter().map(|m| m.id.as_str()));
        let area = self.videos(displays).iter().find_map(|v| Some(v.layout.webcam_area(v.place_of(home)?)));
        match area {
            Some([_, _, w, h]) => self.webcam.set_outline(to, camera, (w, h)),
            None => self.webcam.outline = to,
        }
    }

    /// The files of a recording of these displays, still without background. Preview, estimate and recording
    /// use the same.
    pub fn videos(&self, displays: &[MonitorInfo]) -> Vec<Video> {
        let video = |displays: Vec<usize>, layout: VideoLayout| {
            let size = layout.out;
            let spec = VideoSpec { size, fps: self.fps, bitrate: self.quality.bitrate(size.0, size.1, self.fps) };
            Video { displays, layout, background: None, spec }
        };
        if self.files == Files::OneVideo || displays.len() < 2 {
            return vec![video((0..displays.len()).collect(), self.video_layout(displays))];
        }
        let each = displays.iter().enumerate().map(|(i, m)| {
            let display = (m.w as u32, m.h as u32);
            let out = within_level(self.output_size(display.0, display.1), self.fps);
            let section = self.sections.get(&m.id).copied().unwrap_or(self.section);
            video(vec![i], VideoLayout::single(FrameLayout::new(display, out, self.fit, section), out))
        });
        each.collect()
    }

    /// How these displays get into one video.
    pub fn video_layout(&self, displays: &[MonitorInfo]) -> VideoLayout {
        if let [m] = displays {
            let display = (m.w as u32, m.h as u32);
            let out = self.output_size(display.0, display.1);
            return VideoLayout::single(FrameLayout::new(display, out, self.fit, self.section), out);
        }
        let arrangement = self.arrangement(displays);
        let out = self.format.size().unwrap_or_else(|| {
            let (w, h) = arrangement.size;
            within_level(self.resolution.output_size(w.round() as u32, h.round() as u32), self.fps)
        });
        let places = arrangement.layouts(displays, out);
        VideoLayout { out, places, order: arrangement.order() }
    }

    /// How several displays are arranged in the video: as saved for this shape, otherwise automatically.
    pub fn arrangement(&self, displays: &[MonitorInfo]) -> Arrangement {
        let canvas = self.format.size();
        self.saved_arrangement(displays, canvas).unwrap_or_else(|| Arrangement::automatic(displays, canvas))
    }

    /// `None` if nothing is saved for these displays, or if there is no room for one that was added.
    fn saved_arrangement(&self, displays: &[MonitorInfo], canvas: Option<(u32, u32)>) -> Option<Arrangement> {
        let saved = self.arrangements.get(&self.format.shape())?;
        let size = canvas.map_or(saved.size, |(w, h)| (w as f64, h as f64));
        let usable = |v: f64| v.is_finite() && v > 0.0;
        if !usable(size.0) || !usable(size.1) {
            return None;
        }
        let mut known = vec![None; displays.len()];
        let (mut absent, mut order) = (Vec::new(), Vec::new());
        for p in &saved.places {
            let [x, y, w, h] = [p.rect[0] * size.0, p.rect[1] * size.1, p.rect[2] * size.0, p.rect[3] * size.1];
            if !x.is_finite() || !y.is_finite() || !usable(w) || !usable(h) {
                continue;
            }
            match displays.iter().position(|m| m.id == p.id) {
                Some(i) if known[i].is_none() => {
                    // Another resolution or turned by now: as large as possible in the same place.
                    let aspect = displays[i].w as f64 / displays[i].h as f64;
                    let (nw, nh) = if (w / h / aspect - 1.0).abs() < 1e-6 { (w, h) } else { (w.min(h * aspect), h.min(w / aspect)) };
                    known[i] = Some([x + (w - nw) / 2.0, y + (h - nh) / 2.0, nw, nh]);
                    order.push(i);
                }
                Some(_) => {}
                None => {
                    order.push(displays.len() + absent.len());
                    absent.push((p.id.clone(), [x, y, w, h]));
                }
            }
        }
        if known.iter().all(|p| p.is_none()) {
            return None;
        }
        for (i, m) in displays.iter().enumerate() {
            if known[i].is_none() {
                let taken: Vec<[f64; 4]> = known.iter().flatten().copied().collect();
                known[i] = Some(Arrangement::free_place(size, &taken, m.w as f64 / m.h as f64)?);
                order.push(i);
            }
        }
        let mut a = Arrangement { size, places: known.into_iter().flatten().collect(), order, absent, adapts: canvas.is_none() };
        a.settle();
        Some(a)
    }

    /// Saves an arrangement for the current shape. Displays that are chosen but not connected keep their place.
    pub fn arrange(&mut self, displays: &[MonitorInfo], a: &Arrangement) {
        let relative = |[x, y, w, h]: [f64; 4]| [x / a.size.0, y / a.size.1, w / a.size.0, h / a.size.1];
        let place = |i: usize| match displays.get(i) {
            Some(m) => Some((&m.id, a.places[i])),
            None => a.absent.get(i - displays.len()).filter(|(id, _)| self.displays.contains(id)).map(|(id, p)| (id, *p)),
        };
        let places = a.order.iter().filter_map(|&i| place(i)).map(|(id, p)| SavedPlace { id: id.clone(), rect: relative(p) }).collect();
        self.arrangements.insert(self.format.shape(), SavedArrangement { size: a.size, places });
    }

    /// Size of the video for a display of this size.
    pub fn output_size(&self, w: u32, h: u32) -> (u32, u32) {
        self.format.size().unwrap_or_else(|| self.resolution.output_size(w, h))
    }

    /// Estimated megabytes per minute with a lot of motion, all videos together; still pictures need far less.
    pub fn megabytes_per_minute(&self, sizes: &[(u32, u32)]) -> f64 {
        // The audio tracks are always there and need the same space even when they are silent.
        let tracks = if self.tracks() == Tracks::MicAndApps { AUDIO_TRACKS as u32 } else { 1 };
        let bits = |&(w, h): &(u32, u32)| (self.quality.bitrate(w, h, self.fps) + tracks * AUDIO_BITRATE) as f64;
        sizes.iter().map(bits).sum::<f64>() * 60.0 / 8.0 / 1e6
    }

    /// The same for the audio files next to the videos, if every app in the video can be heard. There is
    /// one set of them, however many videos there are.
    pub fn audio_megabytes_per_minute(&self, apps: &[AppEntry]) -> f64 {
        if self.tracks() != Tracks::EveryApp {
            return 0.0;
        }
        let pc = match self.sound_from {
            _ if !self.system_audio => 0,
            SoundFrom::All => 1,
            SoundFrom::Apps => apps.iter().filter(|a| a.audible()).count(),
        };
        let files = pc + self.microphone().is_some() as usize;
        files as f64 * AUDIO_BITRATE as f64 * 60.0 / 8.0 / 1e6
    }

    pub fn output_dir(&self) -> PathBuf {
        self.folder.clone().unwrap_or_else(|| {
            dirs::video_dir().or_else(dirs::home_dir).unwrap_or_default().join("Recordings")
        })
    }

    /// Creates the folder and returns paths that do not overwrite an existing file. `displays`: names of the
    /// displays that get a file each; none for a single file.
    pub fn next_output(&self, displays: &[&str]) -> Result<Vec<PathBuf>, String> {
        let dir = self.output_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("The save location {} is not available: {e}", dir.display()))?;
        let mut name = clean_file_name(&self.file_name);
        if name.is_empty() {
            name = chrono::Local::now().format("Recording %Y-%m-%d %H-%M-%S").to_string();
        }
        let paths = |name: &str| -> Vec<PathBuf> {
            match displays {
                [] => vec![dir.join(format!("{name}.mp4"))],
                // "Display 1" becomes "Name.display-1.mp4".
                _ => displays.iter().map(|d| dir.join(format!("{name}.{}.mp4", d.to_lowercase().replace(' ', "-")))).collect(),
            }
        };
        let taken = |p: &PathBuf| p.exists() || side_files(p).iter().any(|p| p.exists());
        let mut list = paths(&name);
        let mut n = 2;
        // All files of a recording have the same number.
        while list.iter().any(taken) || audio_folder(&list).exists() {
            list = paths(&format!("{name} ({n})"));
            n += 1;
        }
        Ok(list)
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

/// Size and quality of one file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VideoSpec {
    pub size: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
}

/// Whether the graphics card can write several videos at the same time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trial {
    Works,
    TooSlow,
    TooMany,
}

/// One file of a recording: which displays are in it and how.
#[derive(Clone)]
pub struct Video {
    /// Places in the list of the chosen displays, in the order of `layout.places`.
    pub displays: Vec<usize>,
    pub layout: VideoLayout,
    /// Visible wherever no display is; `None` if there is no such place.
    pub background: Option<std::sync::Arc<image::RgbaImage>>,
    pub spec: VideoSpec,
}

impl Video {
    /// Where in `layout.places` a display is.
    pub fn place_of(&self, display: usize) -> Option<usize> {
        self.displays.iter().position(|&d| d == display)
    }
}

/// Everything needed to record or to set up the desktop. Wallpaper, background, apps, taskbar, mouse pointer and
/// sound can be changed while it is running.
#[derive(Clone)]
pub struct SessionConfig {
    /// Never empty. The icons are on the first one that is connected.
    pub displays: Vec<StageDisplay>,
    pub label_dark: bool,
    pub label_shadow: bool,
    pub apps: Vec<AppEntry>,
    pub taskbar: bool,
    pub dark_taskbar: bool,
    pub cursor: bool,
    /// As in `Settings`.
    pub hide_notifications: bool,
    /// Volumes at the start; changes come through `Session::set_volumes`.
    pub sound: SoundConfig,
    /// Microphone and apps as tracks in the video. Cannot change while recording.
    pub separate_tracks: bool,
    /// A file for the microphone and for each app, in the `audio_folder`. Cannot change either.
    pub every_app: bool,
    pub webcam: Webcam,
    /// Never empty. All of them have the same pictures per second, length and sound.
    pub videos: Vec<Video>,
    pub fps: u32,
    /// As in `Settings`.
    pub graphics: Option<String>,
    /// With the text to show for each. Cannot change while recording.
    pub shortcuts: Vec<(Command, Shortcut, String)>,
    /// As in `Settings`. Cannot change while recording.
    pub places: Places,
    /// Areas at the start; changes come through `Session::area`.
    pub areas: Vec<Area>,
    /// One file for each video; empty while the desktop is only set up.
    pub output: Vec<PathBuf>,
}

impl SessionConfig {
    /// Where the webcam can be on the screen: on every display, in the same order.
    pub fn webcam_spots(&self) -> Vec<WebcamSpot> {
        let spot = |(i, d): (usize, &StageDisplay)| {
            let (layout, at) = self.videos.iter().find_map(|v| Some((&v.layout, v.place_of(i)?)))?;
            let ([_, _, w, h], m) = (layout.webcam_area(at), &d.monitor);
            Some(WebcamSpot {
                id: m.id.clone(),
                place: WebcamPlace::new(m, &layout.places[at], (w, h)),
                display: [m.x, m.y, m.w, m.h],
                scale: m.scale,
                connected: !d.gone,
            })
        };
        self.displays.iter().enumerate().filter_map(spot).collect()
    }

    /// Where the webcam is on the screen.
    pub fn webcam_rect(&self, aspect: f32) -> [i32; 4] {
        let spots = self.webcam_spots();
        spots[self.webcam.home(spots.iter().map(|s| s.id.as_str()))].place.rect(&self.webcam, aspect)
    }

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
    Done(Result<Saved, String>),
}

/// What a recording has left behind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    /// The videos; none if the desktop was only set up.
    pub files: Vec<PathBuf>,
    /// What went wrong with the audio files next to them.
    pub note: Option<String>,
    /// Where the windows were; only after the desktop was set up.
    pub places: SeenPlaces,
}

/// What to tell after the desktop was set up: how much of it the next recording will use.
pub fn setup_message(apps: usize, areas: usize, changed: bool) -> String {
    if !changed {
        return "Nothing was changed.".into();
    }
    let places = match apps {
        0 => None,
        1 => Some("The place of 1 app".to_string()),
        n => Some(format!("Places of {n} apps")),
    };
    let blurred = match areas {
        0 => None,
        1 => Some("1 blur area".to_string()),
        n => Some(format!("{n} blur areas")),
    };
    let what: Vec<String> = [places, blurred].into_iter().flatten().collect();
    if what.is_empty() {
        return "Desktop saved. Your next recording has no saved places or blur areas.".into();
    }
    format!("Desktop saved. {} will be used in your next recording.", what.join(" and "))
}

/// A running window for the preview, coordinates relative to its display (0..1).
#[derive(Clone, Debug, PartialEq)]
pub struct LiveWindow {
    /// 0 if this is only a saved place.
    pub hwnd: isize,
    /// Not there from the start: it appears at this place once it is opened.
    pub later: bool,
    pub app: usize,
    /// Place in the list of displays. A window on two of them is listed for both.
    pub display: usize,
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

/// The displays on which something is visible, with its place relative to each of them.
pub fn on_displays([x, y, w, h]: [i32; 4], displays: &[MonitorInfo]) -> Vec<(usize, [f32; 4])> {
    let relative = |m: &MonitorInfo| {
        let (mw, mh) = (m.w as f32, m.h as f32);
        [(x - m.x) as f32 / mw, (y - m.y) as f32 / mh, w as f32 / mw, h as f32 / mh]
    };
    let visible = |[x, y, w, h]: [f32; 4]| x < 1.0 && y < 1.0 && x + w > 0.0 && y + h > 0.0;
    displays.iter().map(relative).enumerate().filter(|(_, r)| visible(*r)).collect()
}

/// Where the preview shows a window with a saved place. Empty if the display of that place is not there.
pub fn planned(place: &WindowPlace, displays: &[MonitorInfo]) -> Vec<(usize, [f32; 4])> {
    let Some(i) = displays.iter().position(|m| m.id == place.display) else { return Vec::new() };
    match place.state {
        WindowState::Normal => on_displays(place.on(&displays[i]), displays),
        _ => vec![(i, [0.0, 0.0, 1.0, 1.0])],
    }
}

/// The saved places the preview has to show besides the windows that are open. `open`: how many windows each app
/// that opens by itself has already; it is not asked for the others, they start without a window.
pub fn planned_windows<'a>(apps: &[AppEntry], displays: &[MonitorInfo], places: impl Fn(usize) -> Option<&'a Vec<WindowPlace>>, open: impl Fn(usize) -> usize) -> Vec<LiveWindow> {
    let mut out = Vec::new();
    for (app, a) in apps.iter().enumerate().filter(|(_, a)| a.selected()) {
        let itself = a.choice.window == WindowMode::Open;
        let there = if itself { open(app) } else { 0 };
        for (n, p) in places(app).into_iter().flatten().enumerate().skip(there) {
            // Starting an app opens one window.
            let later = !itself || n > 0;
            out.extend(planned(p, displays).into_iter().map(|(display, rect)| LiveWindow { hwnd: 0, later, app, display, rect }));
        }
    }
    // What is there from the start is behind the rest.
    out.sort_by_key(|l| l.later);
    out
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
    fn another_microphone_is_used_if_the_chosen_one_is_missing() {
        let mic = |id: &str, name: &str| Device { id: id.into(), name: name.into() };
        let (usb, laptop) = (mic("usb", "USB Mic"), mic("laptop", "Laptop"));
        let mut s = Settings { audio: Some(usb.clone()), mic: true, ..Default::default() };
        let used = |s: &Settings, list: &[Device]| (SoundConfig::new(s, list, &[]).microphone, s.microphone_note(list));

        assert_eq!(used(&s, &[laptop.clone(), usb.clone()]), (Some(usb.clone()), None));
        let (d, note) = used(&s, std::slice::from_ref(&laptop));
        assert_eq!((d, note.unwrap()), (Some(laptop.clone()), "“USB Mic” is not connected. “Laptop” is used instead.".into()));
        assert_eq!(s.audio, Some(usb.clone()), "the choice stays");
        // Without any microphone the recording works too, but says so.
        let (d, note) = used(&s, &[]);
        assert_eq!((d, note.unwrap()), (None, "“USB Mic” is not connected. No microphone is recorded.".into()));
        // The same one at another port, and one with a new name.
        let other_port = mic("usb.2", "USB Mic");
        assert_eq!(used(&s, &[laptop.clone(), other_port.clone()]), (Some(other_port), None));
        assert_eq!(used(&s, &[laptop.clone(), mic("usb", "Renamed")]), (Some(mic("usb", "Renamed")), None));
        s.mic = false;
        assert_eq!(used(&s, &[laptop]), (None, None));
    }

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
    fn setup_message_counts_correctly() {
        let used = |what: &str| format!("Desktop saved. {what} will be used in your next recording.");
        assert_eq!(setup_message(3, 2, true), used("Places of 3 apps and 2 blur areas"));
        assert_eq!(setup_message(1, 1, true), used("The place of 1 app and 1 blur area"));
        assert_eq!(setup_message(2, 0, true), used("Places of 2 apps"));
        assert_eq!(setup_message(0, 1, true), used("1 blur area"));
        assert_eq!(setup_message(3, 2, false), "Nothing was changed.");
        // Everything was deleted.
        assert_eq!(setup_message(0, 0, true), "Desktop saved. Your next recording has no saved places or blur areas.");
    }

    fn place_on(id: &str, rect: [i32; 4], size: [i32; 2]) -> WindowPlace {
        WindowPlace { display: id.into(), rect, size, scale: 1.0, state: WindowState::Normal }
    }

    #[test]
    fn a_window_belongs_to_the_display_with_most_of_it() {
        // The second one is left of and above the main display, with another scale.
        let mut list = placed(&[(0, 0, 1920, 1080), (-2560, -300, 2560, 1440)]);
        list[1].scale = 1.5;
        let of = |rect| WindowPlace::of(rect, WindowState::Normal, &list);
        let p = of([-2000, -200, 800, 600]).unwrap();
        assert_eq!((p.display.as_str(), p.rect, p.size, p.scale), (list[1].id.as_str(), [560, 100, 800, 600], [2560, 1440], 1.5));
        // On both: mostly on the main display, and negative there.
        let p = of([-100, 50, 800, 600]).unwrap();
        assert_eq!((p.display.as_str(), p.rect), (list[0].id.as_str(), [-100, 50, 800, 600]));
        assert_eq!(of([5000, 5000, 100, 100]), None);
    }

    #[test]
    fn places_are_exact_with_the_same_resolution_and_visible_with_another() {
        let list = placed(&[(0, 0, 1920, 1080), (-2560, -300, 2560, 1440)]);
        for rect in [[-2000, -200, 801, 599], [-2570, -310, 700, 500], [-300, 900, 600, 400]] {
            let p = WindowPlace::of(rect, WindowState::Normal, &list).unwrap();
            assert_eq!(p.on(&list[1]), rect);
            // Another scale alone changes nothing, and the display may have been moved.
            let m = MonitorInfo { scale: 2.0, x: 1920, y: 40, ..list[1].clone() };
            assert_eq!(p.on(&m), [rect[0] + 4480, rect[1] + 340, rect[2], rect[3]]);
        }
        let half = MonitorInfo { x: 100, y: 200, w: 1280, h: 720, ..Default::default() };
        assert_eq!(place_on("a", [560, 100, 800, 600], [2560, 1440]).on(&half), [380, 250, 400, 300]);
        // Sticks out, is larger than the display, or the display is upright now.
        for rect in [[-300, -200, 900, 800], [2400, 1300, 900, 800], [0, 0, 5000, 3000], [2559, 1439, 1, 1]] {
            for m in [&half, &MonitorInfo { x: -1080, y: -500, w: 1080, h: 1920, ..Default::default() }] {
                let [x, y, w, h] = place_on("a", rect, [2560, 1440]).on(m);
                assert!(x >= m.x && y >= m.y && x + w <= m.x + m.w && y + h <= m.y + m.h && w > 0 && h > 0, "{rect:?}");
            }
        }
    }

    #[test]
    fn the_preview_shows_the_planned_desktop() {
        let displays = placed(&[(0, 0, 1920, 1080), (-2560, 0, 2560, 1440)]);
        let app = |id: &str, window| AppEntry { id: id.into(), choice: Choice { window, ..Default::default() }, ..Default::default() };
        let apps = [app("itself", WindowMode::Open), app("on click", WindowMode::Launchable), app("hidden", WindowMode::Off), app("no place", WindowMode::Open)];
        let on = |i: usize, x: i32| place_on(&displays[i].id, [x, 0, 960, 540], [displays[i].w, displays[i].h]);
        let places: Places = [("itself", vec![on(0, 0), on(1, 0)]), ("on click", vec![on(1, 1280)]), ("hidden", vec![on(0, 0)])].map(|(id, l)| (id.to_string(), l)).into();
        let shown = |displays: &[MonitorInfo], open: usize| {
            let list = planned_windows(&apps, displays, |i| places.get(&apps[i].id), |_| open);
            list.into_iter().map(|l| (l.app, l.later, l.display, l.rect[0])).collect::<Vec<_>>()
        };
        assert_eq!(shown(&displays, 0), [(0, false, 0, 0.0), (0, true, 1, 0.0), (1, true, 1, 0.5)]);
        // Its first window is open already and shown by itself.
        assert_eq!(shown(&displays, 1), [(0, true, 1, 0.0), (1, true, 1, 0.5)]);
        // The second display is not recorded.
        assert_eq!(shown(&displays[..1], 0), [(0, false, 0, 0.0)]);
    }

    #[test]
    fn areas_keep_the_distance_to_the_nearer_edges() {
        let frame = [-2000, 100, 1200, 800];
        // Over a whole bookmarks bar: stays over the whole bar. At the bottom right: stays there with its size.
        let bar = Area::on_app(Cover::Blur, "app", [-2000, 180, 1200, 40], frame, 1.0);
        let corner = Area::on_app(Cover::Blur, "app", [-1100, 800, 250, 60], frame, 1.0);
        assert_eq!((bar.in_window(frame, 1.0), corner.in_window(frame, 1.0)), (Some([-2000, 180, 1200, 40]), Some([-1100, 800, 250, 60])));
        for [x, y, w, h] in [[0, 0, 1920, 1080], [50, -40, 700, 500], [-3000, 7, 1201, 799]] {
            assert_eq!(bar.in_window([x, y, w, h], 1.0), Some([x, y + 80, w, 40]));
            assert_eq!(corner.in_window([x, y, w, h], 1.0), Some([x + w - 300, y + h - 100, 250, 60]));
        }
        // On a display with another scale, there and back.
        assert_eq!(bar.in_window([0, 0, 1800, 1200], 1.5), Some([0, 120, 1800, 60]));
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for rect in [[-1999, 101, 333, 77], [-1500, 333, 401, 299], [-2010, 90, 1300, 900]] {
                assert_eq!(Area::on_app(Cover::Solid, "app", rect, frame, scale).in_window(frame, scale), Some(rect));
            }
        }
        // The edges have met: everything between left and right is covered.
        let middle = Area::on_app(Cover::Blur, "app", [-1500, 180, 400, 40], frame, 1.0);
        assert_eq!(middle.in_window([0, 0, 700, 800], 1.0), Some([0, 80, 700, 40]));
        assert_eq!(middle.on_desktop(&placed(&[(0, 0, 1920, 1080)])), None);
    }

    #[test]
    fn areas_cover_what_moves_when_a_window_fills_its_display() {
        use WindowState::*;
        let (small, full) = ([300, 200, 1000, 700], [0, 0, 1920, 1080]);
        let a = Area::on_app(Cover::Solid, "app", [350, 300, 200, 50], small, 1.0);
        assert_eq!((a.in_state(small, 1.0, Normal), a.in_state(full, 1.0, Maximized)), (Some([350, 300, 200, 50]), Some([48, 90, 204, 61])));
        assert_eq!(a.in_state([0, 0, 2560, 1440], 1.5, Maximized), Some([72, 135, 306, 92]));
        assert_eq!(a.in_state(full, 1.0, FullScreen), Some([48, 0, 204, 1080]));
        let b = Area::on_app(Cover::Solid, "app", [50, 100, 200, 50], full, 1.0).drawn_on(Maximized);
        assert_eq!((b.in_state(full, 1.0, Maximized), b.in_state(small, 1.0, Normal)), (Some([50, 100, 200, 50]), Some([348, 299, 204, 61])));
        // A whole bar stays a whole bar, and what was drawn beyond the window stays there.
        let bar = Area::on_app(Cover::Solid, "app", [300, 200, 1000, 40], small, 1.0);
        assert_eq!(bar.in_state(full, 1.0, Maximized), Some([0, 0, 1920, 41]));
        let beyond = Area::on_app(Cover::Solid, "app", [280, 190, 1040, 40], small, 1.0);
        assert_eq!(beyond.in_state(full, 1.0, Maximized), Some([-20, -10, 1960, 41]));
        // Saved with it.
        let s = Settings { areas: vec![b], ..Default::default() };
        assert_eq!(serde_json::from_str::<Settings>(&serde_json::to_string(&s).unwrap()).unwrap().areas, s.areas);
    }

    #[test]
    fn areas_on_the_desktop_belong_to_their_display() {
        let list = placed(&[(0, 0, 1920, 1080), (-2560, -300, 2560, 1440)]);
        let a = Area::on_display(Cover::Solid, [-500, -200, 301, 99], &list).unwrap();
        assert_eq!((a.on_desktop(&list), a.app()), (Some([-500, -200, 301, 99]), None));
        assert_eq!((a.on_desktop(&list[..1]), a.in_window([0, 0, 9, 9], 1.0)), (None, None));
        assert_eq!(Area::on_display(Cover::Solid, [9000, 0, 10, 10], &list), None);
    }

    #[test]
    fn an_area_belongs_to_the_window_with_most_of_it() {
        let (front, back) = ([100, 100, 400, 300], [300, 200, 800, 600]);
        let below = |rect| window_below(rect, &[front, back]);
        assert_eq!(below([350, 220, 100, 50]), Some(0));
        assert_eq!(below([450, 220, 200, 50]), Some(1));
        // Only a small part is on a window: still better than leaving it uncovered when that moves.
        assert_eq!(below([1050, 700, 400, 400]), Some(1));
        assert_eq!((below([2000, 0, 50, 50]), window_below([0, 0, 50, 50], &[])), (None, None));
    }

    #[test]
    fn damaged_areas_cover_too_much_rather_than_too_little() {
        let list = placed(&[(0, 0, 1920, 1080)]);
        let app = Area::on_app(Cover::Blur, "app", [10, 20, 100, 50], [0, 0, 800, 600], 1.0);
        let desk = Area::on_display(Cover::Blur, [10, 20, 100, 50], &list).unwrap();
        let mut s = Settings { fps: 30, areas: vec![app.clone(), desk.clone()], ..Default::default() };
        let t = s.to_template();
        assert!(s.matches(&t) && !Settings { fps: 30, ..Default::default() }.matches(&t));
        s.templates.insert("mine".into(), t.clone());
        let mut json = serde_json::to_value(&s).unwrap();
        let read = |json: &serde_json::Value| serde_json::from_value::<Settings>(json.clone()).unwrap();
        assert_eq!((&read(&json).areas, &read(&json).templates["mine"].areas), (&s.areas, &s.areas));
        let mut other = Settings::default();
        other.apply_template(&t);
        assert_eq!(other.areas, s.areas);

        json["areas"][0]["home"]["App"]["edges"][1]["by"] = "x".into();
        json["areas"][1]["home"]["Display"]["rect"] = 5.into();
        let bad = read(&json);
        assert_eq!((bad.fps, bad.areas[0].cover, bad.areas[1].cover), (30, Cover::Solid, Cover::Solid));
        assert_eq!(bad.areas[0].in_window([5, 6, 700, 800], 1.5), Some([5, 6, 700, 800]));
        assert_eq!(bad.areas[1].on_desktop(&list), Some([0, 0, 1920, 1080]));
        // A kind of a later version.
        json = serde_json::to_value(&s).unwrap();
        json["areas"][0]["cover"] = "Mosaic".into();
        assert_eq!((read(&json).areas[0].cover, &read(&json).areas[0].home), (Cover::Solid, &app.home));
        // Older files have none.
        json.as_object_mut().unwrap().remove("areas").unwrap();
        json["templates"]["mine"].as_object_mut().unwrap().remove("areas").unwrap();
        assert!(read(&json).areas.is_empty() && read(&json).templates["mine"].areas.is_empty());
    }

    #[test]
    fn untouched_windows_keep_their_saved_place() {
        let (a, b, c) = (place_on("x", [1, 2, 300, 400], [1920, 1080]), place_on("y", [5, 6, 700, 800], [1920, 1080]), place_on("x", [9, 9, 90, 90], [800, 600]));
        let mut s = Settings::default();
        let seen = |list: &[(&str, Vec<Option<WindowPlace>>)]| list.iter().map(|(id, l)| (id.to_string(), l.clone())).collect::<SeenPlaces>();
        assert!(s.take_places(&seen(&[("one", vec![Some(a.clone()), Some(b.clone())]), ("two", vec![Some(c.clone())])])));
        assert_eq!(s.places["one"], [a.clone(), b.clone()]);
        // Nothing moved, and one app was not opened at all.
        assert!(!s.take_places(&seen(&[("one", vec![None, None])])));
        // Only one window this time: the place of the second one stays.
        assert!(s.take_places(&seen(&[("one", vec![Some(c.clone())])])));
        assert_eq!((&s.places["one"][..], &s.places["two"][..]), (&[c.clone(), b][..], &[c.clone()][..]));
        // A window without a saved place that was not seen anywhere leaves no gap.
        assert!(s.take_places(&seen(&[("three", vec![None, Some(a.clone())]), ("four", vec![None])])));
        assert_eq!((&s.places["three"][..], s.places.contains_key("four")), (&[a][..], false));
    }

    #[test]
    fn places_are_in_templates_and_damage_costs_nothing_else() {
        let mut s = Settings { fps: 30, ..Default::default() };
        let place = WindowPlace { state: WindowState::Maximized, scale: 1.5, ..place_on("x", [-8, 2, 300, 400], [2560, 1440]) };
        s.places.insert("app".into(), vec![place.clone()]);
        let t = s.to_template();
        assert!(s.matches(&t) && !Settings { fps: 30, ..Default::default() }.matches(&t));
        let mut other = Settings::default();
        other.apply_template(&serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap());
        assert_eq!(other.places, s.places);

        // Older files have none, neither in the settings nor in the templates.
        s.templates.insert("mine".into(), t);
        let mut json = serde_json::to_value(&s).unwrap();
        assert_eq!(serde_json::from_value::<Settings>(json.clone()).unwrap().places, s.places);
        json.as_object_mut().unwrap().remove("places").unwrap();
        json["templates"]["mine"].as_object_mut().unwrap().remove("places").unwrap();
        let old: Settings = serde_json::from_value(json.clone()).unwrap();
        assert!(old.places.is_empty() && old.templates["mine"].places.is_empty() && old.fps == 30);

        let good = serde_json::to_value(&place).unwrap();
        let with = |name: &str, v: serde_json::Value| {
            let mut bad = good.clone();
            bad[name] = v;
            bad
        };
        for bad in [with("state", "Sideways".into()), with("rect", vec![1, 2, 0, 4].into()), with("size", "x".into()), with("rect", vec![1, 2, i32::MAX, 4].into()), 7.into()] {
            json["places"] = serde_json::json!({ "app": [good.clone(), bad], "other": "?" });
            let s: Settings = serde_json::from_value(json.clone()).unwrap();
            assert_eq!((s.fps, s.places.len(), &s.places["app"][..]), (30, 1, &[place.clone()][..]));
        }
        json["places"] = 5.into();
        assert_eq!(serde_json::from_value::<Settings>(json).unwrap().fps, 30);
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
        let next = || s.next_output(&[]).unwrap().remove(0);
        let a = next();
        std::fs::write(&a, b"x").unwrap();
        let b = next();
        assert_eq!(b.file_name().unwrap(), "Demo (2).mp4");
        // Files with separate tracks count as well, even without their video.
        let side = side_files(&b);
        assert_eq!(side[0].file_name().unwrap(), "Demo (2).microphone.m4a");
        std::fs::write(&side[1], b"x").unwrap();
        assert_eq!(next().file_name().unwrap(), "Demo (3).mp4");
        // One file for each display. They get a number together, also if only one of them exists.
        let each = || -> Vec<String> {
            let list = s.next_output(&["Display 1", "Display 3"]).unwrap();
            list.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
        };
        assert_eq!(each(), ["Demo.display-1.mp4", "Demo.display-3.mp4"]);
        std::fs::write(dir.join("Demo.display-3.mp4"), b"x").unwrap();
        assert_eq!(each(), ["Demo (2).display-1.mp4", "Demo (2).display-3.mp4"]);
        std::fs::write(dir.join("Demo (2).display-1.apps.m4a"), b"x").unwrap();
        assert_eq!(each(), ["Demo (3).display-1.mp4", "Demo (3).display-3.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn audio_folders_are_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("sr-test-audio-{}", std::process::id()));
        // A dot in the name is part of it.
        let s = Settings { folder: Some(dir.clone()), file_name: "Demo v1.2".into(), ..Default::default() };
        let one = s.next_output(&[]).unwrap();
        assert_eq!(audio_folder(&one), dir.join("Demo v1.2.audio"));
        let displays = ["Display 1", "Display 3"];
        // One folder for all videos.
        assert_eq!(audio_folder(&s.next_output(&displays).unwrap()), dir.join("Demo v1.2.audio"));
        std::fs::create_dir_all(dir.join("Demo v1.2.audio")).unwrap();
        assert_eq!(s.next_output(&[]).unwrap(), [dir.join("Demo v1.2 (2).mp4")]);
        assert_eq!(s.next_output(&displays).unwrap()[1], dir.join("Demo v1.2 (2).display-3.mp4"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn separate_tracks_from_older_versions_still_load() {
        // Version 1.5.0 has only the switch.
        for (old, now) in [(true, Tracks::MicAndApps), (false, Tracks::Off)] {
            let s: Settings = serde_json::from_str(&format!(r#"{{"separate_tracks":{old}}}"#)).unwrap();
            assert_eq!(s.tracks(), now);
            let mut template = serde_json::to_value(Settings::default().to_template()).unwrap();
            template["separate_tracks"] = old.into();
            template.as_object_mut().unwrap().remove("app_files").unwrap();
            let mut s = Settings::default();
            s.set_tracks(Tracks::EveryApp);
            s.apply_template(&serde_json::from_value(template).unwrap());
            assert_eq!(s.tracks(), now);
        }
        for t in Tracks::ALL {
            let mut s = Settings::default();
            s.set_tracks(t);
            let json = serde_json::to_value(&s).unwrap();
            // Still a switch, otherwise older versions could not read any of the settings.
            assert!(json["separate_tracks"].is_boolean());
            assert_eq!(serde_json::from_value::<Settings>(json).unwrap().tracks(), t);
            let mut other = Settings::default();
            assert_eq!(other.matches(&s.to_template()), t == Tracks::Off);
            other.apply_template(&s.to_template());
            assert_eq!(other.tracks(), t);
        }
    }

    #[test]
    fn template_restores_everything() {
        let mut s = Settings {
            taskbar: true,
            dark_taskbar: true,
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
            webcam: Webcam { on: true, x: 0.1, y: 0.7, size: 0.33, outline: Outline::Circle, mirror: true, ..Default::default() },
            hide_notifications: false,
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
        let mut s = Settings { hide_notifications: false, dark_taskbar: true, ..Default::default() };
        s.apply_template(&t);
        // New in 2.0.0, the taskbar was always light before.
        assert!(s.taskbar && !s.dark_taskbar);
        // New in 1.7.0 and on by itself, also in settings from before.
        assert!(s.hide_notifications && serde_json::from_str::<Settings>("{}").unwrap().hide_notifications);
        assert_eq!(s.microphone().unwrap().name, "Mic");
        assert!(!s.system_audio && !s.webcam.on);
        let webcam: Webcam = serde_json::from_str(r#"{"on":true,"device":null,"display":"a","x":0.5,"y":0.5,"size":0.3}"#).unwrap();
        assert_eq!((webcam.outline, webcam.mirror, webcam.size), (Outline::Rectangle, false, 0.3));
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
            dark_taskbar: false,
            cursor: false,
            hide_notifications: false,
            sound: SoundConfig::new(&Settings::default(), &[], &[]),
            separate_tracks: false,
            every_app: false,
            webcam: Webcam::default(),
            videos: Settings::default().videos(&all),
            fps: 60,
            graphics: None,
            shortcuts: Vec::new(),
            places: Places::new(),
            areas: Vec::new(),
            output: Vec::new(),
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

    const fn key(key: u16, ctrl: bool, alt: bool, shift: bool) -> Shortcut {
        Shortcut { key, ctrl, alt, shift }
    }

    #[test]
    fn shortcuts_that_are_allowed() {
        let (f1, f4, f24, a, tab, esc, space, delete, print) = (0x70, 0x73, 0x87, 0x41, 0x09, 0x1B, 0x20, 0x2E, 0x2C);
        for s in [
            key(f1, false, false, false),
            key(f24, false, false, false),
            key(f4, false, false, false),
            key(f4, true, false, false),
            key(a, true, false, false),
            key(a, false, true, false),
            key(a, true, true, true),
            key(space, true, false, false),
            key(delete, true, false, true),
            key(tab, true, false, false),
        ] {
            assert_eq!(s.refused(), None, "{s:?}");
        }
        for s in [
            key(a, false, false, false),
            key(a, false, false, true),
            key(f1, false, false, true),
            key(f4, false, true, false),
            key(f4, false, true, true),
            key(delete, true, true, false),
            key(delete, true, true, true),
            key(tab, false, true, false),
            key(tab, false, true, true),
            key(tab, true, true, false),
            key(esc, true, false, false),
            key(esc, true, false, true),
            key(esc, false, true, false),
            key(space, false, true, false),
            key(print, false, true, false),
            // Only Ctrl, the Windows key, a mouse button.
            key(0xA2, true, false, false),
            key(0x5B, true, false, false),
            key(1, true, false, false),
        ] {
            assert!(s.refused().is_some(), "{s:?}");
        }
        assert_eq!(key(a, true, true, true).text("A"), "Ctrl+Alt+Shift+A");
        assert_eq!(key(f1, false, false, false).text("F1"), "F1");
    }

    #[test]
    fn shortcuts_are_never_double_and_one_way_back_stays() {
        let mut s = Shortcuts::default();
        let usual = |n| key(n, true, false, true);
        assert_eq!(Command::ALL.map(|c| s.get(c)), [0x75, 0x76, 0x77, 0x78].map(|n| Some(usual(n))));
        assert!(s.set(Command::Pause, usual(0x78)).unwrap_err().contains("Stop"));
        assert_eq!(s, Shortcuts::default());
        // The same one again is fine.
        s.set(Command::Stop, usual(0x78)).unwrap();
        s.set(Command::Stop, key(0x41, true, true, false)).unwrap();
        s.set(Command::Pause, usual(0x78)).unwrap();
        assert!(s.set(Command::Pause, key(0x41, false, false, false)).is_err());

        s.remove(Command::Stop);
        assert!(s.get(Command::Stop).is_none() && !s.can_remove(Command::Stop));
        s.remove(Command::Window);
        assert!(s.get(Command::Window).is_some() && !s.can_remove(Command::Window));
        s.remove(Command::Pause);
        s.remove(Command::Webcam);
        s.set(Command::Stop, usual(0x78)).unwrap();
        assert!(s.can_remove(Command::Window) && s.can_remove(Command::Stop));
    }

    #[test]
    fn shortcuts_are_saved_and_damage_costs_nothing_else() {
        let mut s = Settings { fps: 30, ..Default::default() };
        s.shortcuts.set(Command::Stop, key(0x41, true, true, false)).unwrap();
        s.shortcuts.remove(Command::Webcam);
        let again: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(again.shortcuts, s.shortcuts);
        // Not part of a template.
        assert!(!serde_json::to_string(&s.to_template()).unwrap().contains("shortcut"));
        assert!(s.matches(&Settings { fps: 30, ..Default::default() }.to_template()));

        let load = |shortcuts: &str| {
            let s: Settings = serde_json::from_str(&format!(r#"{{"fps":30,"shortcuts":{shortcuts}}}"#)).unwrap();
            assert_eq!(s.fps, 30);
            s.shortcuts
        };
        assert_eq!(serde_json::from_str::<Settings>(r#"{"fps":30}"#).unwrap().shortcuts, Shortcuts::default());
        let same = r#"{"key":65,"ctrl":true}"#;
        for damaged in [
            "null",
            "7",
            "\"x\"",
            "[]",
            "{}",
            r#"{"stop":{"key":"F9"}}"#,
            r#"{"stop":{"key":99999,"ctrl":true}}"#,
            r#"{"stop":{"key":65}}"#,
            r#"{"window":null,"stop":null}"#,
            &format!(r#"{{"stop":{same},"pause":{same}}}"#),
        ] {
            assert_eq!(load(damaged), Shortcuts::default(), "{damaged}");
        }
        // Only the damaged one is replaced.
        let one = load(&format!(r#"{{"stop":{same},"pause":{{"key":1}},"webcam":null}}"#));
        assert_eq!((one.get(Command::Stop), one.get(Command::Webcam)), (Some(key(65, true, false, false)), None));
        assert_eq!(one.get(Command::Pause), Shortcuts::default().get(Command::Pause));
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
        let high = s.megabytes_per_minute(&[(1920, 1080)]);
        assert!((high - 150.7).abs() < 0.1, "{high}");
        s.separate_tracks = true;
        let more = s.megabytes_per_minute(&[(1920, 1080)]) - high;
        assert!((more - 2.88).abs() < 0.01, "{more}");
        (s.fps, s.quality) = (30, Quality::Small);
        assert!(s.megabytes_per_minute(&[(1920, 1080)]) < high / 5.0);
    }

    #[test]
    fn file_size_counts_every_app() {
        let app = |id: &str, window| AppEntry { id: id.into(), choice: Choice { window, ..Default::default() }, ..Default::default() };
        let apps = [app("a", WindowMode::Open), app("b", WindowMode::Launchable), app("c", WindowMode::Off)];
        let mic = Some(Device { id: "m".into(), name: "Mic".into() });
        let mut s = Settings { audio: mic, system_audio: true, ..Default::default() };
        let video = s.megabytes_per_minute(&[(1920, 1080)]);
        // In files of 192 kbit/s.
        let files = |s: &Settings| (s.audio_megabytes_per_minute(&apps) / 1.44 * 1000.0).round() / 1000.0;
        for t in [Tracks::Off, Tracks::MicAndApps] {
            s.set_tracks(t);
            assert_eq!(files(&s), 0.0);
        }
        s.set_tracks(Tracks::EveryApp);
        assert_eq!(s.megabytes_per_minute(&[(1920, 1080)]), video, "the video has only one track");
        assert_eq!(files(&s), 3.0);
        s.sound_from = SoundFrom::All;
        assert_eq!(files(&s), 2.0);
        s.mic = false;
        assert_eq!(files(&s), 1.0);
        s.system_audio = false;
        assert_eq!(files(&s), 0.0);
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
        for (section, x) in [(0.0, 0), (0.5, 656), (1.0, 1312)] {
            let fill = FrameLayout::new(display, out, Fit::Fill, section);
            assert_eq!(fill, FrameLayout { src: [x, 0, 608, 1080], dst: [0, 0, 1080, 1920] });
        }
        // Same shape: nothing is cut off and there is no border, even after rounding.
        for out in [(1920, 1080), (1366, 768)] {
            assert_eq!(FrameLayout::new(display, out, Fit::Fill, 0.0).src, [0, 0, 1920, 1080]);
            assert_eq!(FrameLayout::new(display, out, Fit::Whole, 0.0).dst, [0, 0, out.0, out.1]);
        }
    }

    /// Displays at these places: x, y, width, height.
    fn placed(list: &[(i32, i32, i32, i32)]) -> Vec<MonitorInfo> {
        list.iter().enumerate().map(|(i, &(x, y, w, h))| MonitorInfo { id: format!("d{i}"), x, y, w, h, scale: 1.0, ..Default::default() }).collect()
    }

    /// From one to six displays: equal ones, mixed sizes, upright ones, left of and above the main display.
    fn setups() -> Vec<Vec<MonitorInfo>> {
        let equal = [(0, 0, 1920, 1080), (1920, 0, 1920, 1080), (-1920, 0, 1920, 1080), (0, -1080, 1920, 1080), (1920, -1080, 1920, 1080), (-1920, -1080, 1920, 1080)];
        let mixed = [(0, 0, 2560, 1440), (-1080, -300, 1080, 1920), (320, -1080, 1920, 1080), (2560, 0, 3840, 2160), (6400, 200, 1200, 1920), (-6200, 0, 5120, 1440)];
        let large = [(0, 0, 3840, 2160), (3840, 0, 7680, 4320), (-2160, 0, 2160, 3840), (0, 2160, 3840, 2160), (0, -600, 800, 600), (0, -1624, 1280, 1024)];
        [equal, mixed, large].iter().flat_map(|all| (1..=6).map(|n| placed(&all[..n]))).collect()
    }

    fn overlap(a: [u32; 4], b: [u32; 4]) -> bool {
        a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
    }

    #[test]
    fn displays_are_arranged_without_gaps_and_distortion() {
        let formats = [Format::Display, Format::TikTok, Format::InstagramFeed, Format::Square, Format::YouTube];
        for displays in setups() {
            for format in formats {
                for (resolution, fps) in Resolution::ALL.into_iter().flat_map(|r| [(r, 30), (r, 60)]) {
                    let s = Settings { format, resolution, fps, ..Default::default() };
                    let v = s.video_layout(&displays);
                    let what = format!("{} displays, {format:?}, {resolution:?}, {fps} fps: {v:?}", displays.len());
                    assert_eq!(v.places.len(), displays.len());
                    assert!(v.out.0 <= 4096 && v.out.1 <= 4096 && v.out.0 % 2 == 0 && v.out.1 % 2 == 0, "{what}");
                    for (i, (p, m)) in v.places.iter().zip(&displays).enumerate() {
                        let [x, y, w, h] = p.dst;
                        // A single display is centered to the pixel, as before.
                        assert!(displays.len() == 1 || p.dst.iter().all(|v| v % 2 == 0), "{what}");
                        assert!(w > 0 && h > 0 && x + w <= v.out.0 && y + h <= v.out.1, "{what}");
                        // Edges are rounded to two pixels.
                        assert!((w as f64 - h as f64 * m.w as f64 / m.h as f64).abs() <= 2.0 + 2.0 * m.w as f64 / m.h as f64, "{i}: {what}");
                        assert!(v.places[..i].iter().all(|other| !overlap(other.dst, p.dst)), "{i}: {what}");
                    }
                    if displays.len() > 1 {
                        assert_eq!(v.out, format.size().unwrap_or(v.out));
                        assert!(format != Format::Display || v.covers(), "{what}");
                        assert!(v.out.0.div_ceil(16) * v.out.1.div_ceil(16) * fps <= 2_073_600 || format != Format::Display, "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_display_can_get_a_file_of_its_own() {
        for displays in setups() {
            for format in SHAPES {
                let mut s = Settings { format, files: Files::PerDisplay, fit: Fit::Fill, ..Default::default() };
                let videos = s.videos(&displays);
                assert_eq!(videos.len(), displays.len());
                assert!((0..displays.len()).all(|d| videos.iter().filter(|v| v.place_of(d).is_some()).count() == 1));
                for (i, (v, m)) in videos.iter().zip(&displays).enumerate() {
                    assert_eq!((&v.displays[..], v.spec.size, v.layout.places.len()), (&[i][..], v.layout.out, 1));
                    assert_eq!(v.layout.out, format.size().unwrap_or(v.layout.out));
                    // As if it was the only one, apart from the limits of a video.
                    let alone = Settings { files: Files::OneVideo, ..s.clone() }.videos(std::slice::from_ref(m)).remove(0);
                    assert!(alone.layout.out.0.div_ceil(16) * alone.layout.out.1.div_ceil(16) > 34_560 || alone.layout == v.layout);
                    assert!(v.layout.covers());
                }
                // The estimate is for all files together.
                let sizes: Vec<_> = videos.iter().map(|v| v.layout.out).collect();
                let sum: f64 = sizes.iter().map(|size| s.megabytes_per_minute(&[*size])).sum();
                assert!((s.megabytes_per_minute(&sizes) - sum).abs() < 1e-6);
                s.files = Files::OneVideo;
                let one = s.videos(&displays);
                assert_eq!((one.len(), one[0].displays.len()), (1, displays.len()));
                assert_eq!(one[0].layout, s.video_layout(&displays));
            }
        }
        // Each one has its own visible part.
        let displays = &setups()[1];
        let mut s = Settings { format: Format::TikTok, files: Files::PerDisplay, fit: Fit::Fill, ..Default::default() };
        s.sections.insert(displays[1].id.clone(), 0.0);
        let left: Vec<u32> = s.videos(displays).iter().map(|v| v.layout.places[0].src[0]).collect();
        assert_eq!(left, [656, 0]);
        assert!(Settings::default().matches(&Settings::default().to_template()) && !Settings::default().matches(&s.to_template()));
    }

    #[test]
    fn displays_get_as_large_as_possible() {
        let two = placed(&[(0, 0, 1920, 1080), (1920, 0, 1920, 1080)]);
        let dst = |displays: &[MonitorInfo], s: &Settings| {
            let v = s.video_layout(displays);
            (v.out, v.places.iter().map(|p| p.dst).collect::<Vec<_>>())
        };
        let same = Settings::default();
        let to = |format| Settings { format, ..Default::default() };
        // No difference: side by side. In a high video they are larger one below the other.
        assert_eq!(dst(&two, &same), ((3840, 1080), vec![[0, 0, 1920, 1080], [1920, 0, 1920, 1080]]));
        assert_eq!(dst(&two, &to(Format::YouTube)).1, [[0, 270, 960, 540], [960, 270, 960, 540]]);
        assert_eq!(dst(&two, &to(Format::TikTok)).1, [[0, 352, 1080, 608], [0, 960, 1080, 608]]);
        // Side by side these two would be wider than 4096 pixels. The smaller one is enlarged.
        let unequal = placed(&[(0, 0, 1920, 1080), (-2560, 0, 2560, 1440)]);
        assert_eq!(dst(&unequal, &same), ((2560, 2880), vec![[0, 1440, 2560, 1440], [0, 0, 2560, 1440]]));
        // The resolution is the height of the whole video.
        assert_eq!(dst(&unequal, &Settings { resolution: Resolution::P1440, ..Default::default() }).0, (1280, 1440));
        // Four make a square, in the order in which they stand.
        let four = placed(&[(0, 0, 1920, 1080), (1920, 1080, 1920, 1080), (0, 1080, 1920, 1080), (1920, 0, 1920, 1080)]);
        assert_eq!(dst(&four, &same), ((3840, 2160), vec![[0, 0, 1920, 1080], [1920, 1080, 1920, 1080], [0, 1080, 1920, 1080], [1920, 0, 1920, 1080]]));
        // An upright one gets the room that a wide one leaves.
        let mixed = placed(&[(0, 0, 1920, 1080), (0, 1080, 1080, 1920)]);
        assert_eq!(dst(&mixed, &to(Format::TikTok)).1, [[0, 0, 1080, 608], [170, 608, 740, 1312]]);
        // The upright one shares a row, so the two others get the full width.
        let four = placed(&[(0, 0, 2560, 1440), (-1080, -300, 1080, 1920), (320, -1080, 1920, 1080), (2560, 0, 3840, 2160)]);
        let (_, list) = dst(&four, &to(Format::TikTok));
        assert_eq!(list.iter().filter(|p| p[2] == 1080).count(), 2, "{list:?}");
        assert!(list.iter().all(|p| p[3] >= 460), "{list:?}");
    }

    #[test]
    fn original_size_is_not_reduced_within_the_limits() {
        for displays in setups().into_iter().filter(|d| d.len() > 1) {
            let v = Settings { fps: 30, ..Default::default() }.video_layout(&displays);
            let smallest = v.places.iter().zip(&displays).map(|(p, m)| p.dst[2] as f64 / m.w as f64).fold(f64::MAX, f64::min);
            let full = v.out.0 >= 4094 || v.out.1 >= 4094 || v.out.0.div_ceil(16) * v.out.1.div_ceil(16) > 36_000;
            assert!(smallest > 0.998 || full, "{smallest}: {v:?}");
        }
        assert_eq!(within_level((4096, 2160), 60), (4096, 2160));
        assert_eq!(within_level((4096, 2304), 30), (4096, 2304));
        let (w, h) = within_level((4096, 4096), 60);
        assert!(w == h && (2900..3008).contains(&w), "{w}");
    }

    /// What must be true for every arrangement.
    fn check(a: &Arrangement, displays: &[MonitorInfo], what: &str) {
        assert_eq!(a.places.len(), displays.len(), "{what}");
        let mut order = a.order();
        order.sort();
        assert_eq!(order, (0..displays.len()).collect::<Vec<_>>(), "{what}");
        let e = 1e-6 * (a.size.0 + a.size.1);
        for ([x, y, w, h], m) in a.places.iter().zip(displays) {
            assert!((w / h * m.h as f64 / m.w as f64 - 1.0).abs() < 1e-6, "distorted, {what}: {a:?}");
            assert!(*x >= -e && *y >= -e && x + w <= a.size.0 + e && y + h <= a.size.1 + e, "outside, {what}: {a:?}");
        }
        if a.adapts {
            let [left, top, right, bottom] = bounds(&a.places);
            assert!(left.abs() < e && top.abs() < e && (right - a.size.0).abs() < e && (bottom - a.size.1).abs() < e, "empty border, {what}: {a:?}");
        }
    }

    const SHAPES: [Format; 5] = [Format::Display, Format::TikTok, Format::InstagramFeed, Format::Square, Format::YouTube];

    #[test]
    fn presets_never_overlap() {
        for displays in setups() {
            for format in SHAPES {
                for preset in Preset::ALL {
                    for large in 0..displays.len() {
                        let a = Arrangement::preset(preset, &displays, format.size(), large);
                        let what = format!("{} displays, {format:?}, {preset:?}, {large}", displays.len());
                        check(&a, &displays, &what);
                        for (i, p) in a.places.iter().enumerate() {
                            // The displays of the setups with real gaps between them do not overlap in Windows either.
                            let real = |i: usize| [displays[i].x, displays[i].y, displays[i].w, displays[i].h].map(f64::from);
                            assert!(a.places[..i].iter().enumerate().all(|(k, o)| !overlapping(o, p) || preset == Preset::Windows && overlapping(&real(k), &real(i))), "{what}: {a:?}");
                            assert!(preset != Preset::LargeAndSmall || i == large || p[3] * p[2] < a.places[large][2] * a.places[large][3] / 2.0, "{what}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn presets_look_like_their_names() {
        let two = placed(&[(0, 0, 1920, 1080), (-2560, 0, 2560, 1440)]);
        let places = |p, canvas, large| Arrangement::preset(p, &two, canvas, large);
        let a = places(Preset::SideBySide, None, 0);
        assert_eq!((a.size, a.places), ((5120.0, 1440.0), vec![[2560.0, 0.0, 2560.0, 1440.0], [0.0, 0.0, 2560.0, 1440.0]]));
        let a = places(Preset::Stacked, None, 0);
        assert_eq!((a.size, a.places), ((2560.0, 2880.0), vec![[0.0, 1440.0, 2560.0, 1440.0], [0.0, 0.0, 2560.0, 1440.0]]));
        let a = places(Preset::Windows, None, 0);
        assert_eq!((a.size, a.places), ((4480.0, 1440.0), vec![[2560.0, 0.0, 1920.0, 1080.0], [0.0, 0.0, 2560.0, 1440.0]]));
        // In a high video the small one is below, in a wide one beside the large one.
        let a = places(Preset::LargeAndSmall, Some((1080, 1920)), 1);
        assert!(a.places[1][2] > 1079.9 && a.places[0][1] >= a.places[1][1] + a.places[1][3] - 0.1, "{a:?}");
        let a = places(Preset::LargeAndSmall, Some((1920, 1080)), 0);
        assert!((a.places[0][0], a.places[1][0]) == (0.0, a.places[0][2]) && (a.places[1][3] * 3.0 - a.places[0][3]).abs() < 0.1, "{a:?}");
    }

    #[test]
    fn displays_snap_to_edges_middle_and_each_other() {
        let displays = placed(&[(0, 0, 1600, 900), (1600, 0, 1600, 900)]);
        let mut start = Arrangement::automatic(&displays, Some((1920, 1080)));
        start.places = vec![[100.0, 100.0, 800.0, 450.0], [1000.0, 500.0, 640.0, 360.0]];
        let moved = |x: f64, y: f64, reach: Option<f64>| {
            let mut a = start.clone();
            let guides = a.shift(1, (x - 1000.0, y - 500.0), reach);
            (a.places[1][0], a.places[1][1], guides)
        };
        // Edge of the video, right and bottom; its middle; the edge and the middle of the other display.
        assert_eq!(moved(1275.0, 725.0, Some(10.0)), (1280.0, 720.0, [Some(1920.0), Some(1080.0)]));
        assert_eq!(moved(645.0, 600.0, Some(10.0)), (640.0, 600.0, [Some(960.0), None]));
        assert_eq!(moved(907.0, 141.0, Some(10.0)), (900.0, 145.0, [Some(900.0), Some(325.0)]));
        // Not with the Alt key, and not from further away.
        assert_eq!(moved(1275.0, 725.0, None), (1275.0, 720.0, [None, None]));
        assert_eq!(moved(1265.0, 600.0, Some(10.0)), (1265.0, 600.0, [None, None]));
        // Never outside.
        assert_eq!(moved(5000.0, -400.0, None), (1280.0, 0.0, [None, None]));

        // The lower right corner snaps to the edge of the video, the upper left one stays.
        let mut a = start.clone();
        assert_eq!(a.resize(1, (false, false), (276.0, 0.0), Some(10.0)), [Some(1920.0), None]);
        assert_eq!(a.places[1], [1000.0, 500.0, 920.0, 517.5]);
        // The upper left corner; the lower right one stays.
        let mut a = start.clone();
        assert_eq!(a.resize(1, (true, true), (-96.0, 0.0), Some(10.0)), [Some(900.0), None]);
        assert_eq!(a.places[1], [900.0, 443.75, 740.0, 416.25]);
    }

    #[test]
    fn displays_keep_a_smallest_size() {
        let displays = placed(&[(0, 0, 1920, 1080), (1920, 0, 1920, 1080)]);
        for canvas in [None, Some((1080, 1920)), Some((1920, 1080))] {
            let mut a = Arrangement::automatic(&displays, canvas);
            for _ in 0..80 {
                a.scale(0, 0.9);
                a.settle();
            }
            a.resize(0, (false, false), (-9e9, -9e9), None);
            a.settle();
            check(&a, &displays, "smallest");
            let share = (a.places[0][2] / a.size.0).max(a.places[0][3] / a.size.1);
            assert!((0.14..0.3).contains(&share), "{share}: {a:?}");
        }
        // Growing without end does not make the other one tiny, neither does moving away again and again.
        let mut a = Arrangement::automatic(&displays, None);
        for n in 0..60 {
            a.resize(0, (true, true), (-9e9, -9e9), None);
            a.settle();
            a.shift(n % 2, (9e9, 0.0), None);
            a.settle();
            a.scale(0, 1.5);
            a.settle();
        }
        check(&a, &displays, "largest");
        let share = (a.places[1][2] / a.size.0).max(a.places[1][3] / a.size.1);
        assert!(share >= MIN_SHARE - 1e-6, "{share}: {a:?}");
    }

    /// Many random steps, always the same ones, with every kind of display.
    #[test]
    fn displays_stay_whole_whatever_happens() {
        let mut seed = 1u64;
        let mut random = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 40) as f64 / (1u64 << 24) as f64
        };
        for displays in setups().into_iter().filter(|d| d.len() > 1) {
            for format in SHAPES {
                let mut s = Settings { format, ..Default::default() };
                for step in 0..60 {
                    let mut a = s.arrangement(&displays);
                    let i = (random() * displays.len() as f64) as usize;
                    let by = ((random() - 0.5) * 2.0 * a.size.0, (random() - 0.5) * 2.0 * a.size.1);
                    let reach = (random() < 0.5).then_some(a.size.0 / 50.0);
                    match (random() * 5.0) as u32 {
                        0 => drop(a.shift(i, by, reach)),
                        1 => drop(a.resize(i, (random() < 0.5, random() < 0.5), by, reach)),
                        2 => a.scale(i, 0.5 + random() * 1.5),
                        3 => a.to_front(i),
                        _ => a.to_back(i),
                    }
                    a.settle();
                    let what = format!("{} displays, {format:?}, step {step}", displays.len());
                    check(&a, &displays, &what);
                    s.arrange(&displays, &a);
                    let v = s.video_layout(&displays);
                    assert!(v.out.0 <= 4096 && v.out.1 <= 4096, "{what}");
                    assert!(v.places.iter().all(|p| p.dst[0] + p.dst[2] <= v.out.0 && p.dst[1] + p.dst[3] <= v.out.1), "{what}");
                    assert_eq!(v.order, a.order());
                }
            }
        }
    }

    #[test]
    fn video_adapts_to_the_arrangement() {
        let displays = placed(&[(0, 0, 1920, 1080), (1920, 0, 1920, 1080)]);
        let mut s = Settings::default();
        // One display goes from the right side to below the other one.
        let mut a = s.arrangement(&displays);
        a.shift(1, (-1915.0, 1072.0), Some(20.0));
        assert_eq!(a.places[1], [0.0, 1080.0, 1920.0, 1080.0]);
        a.settle();
        s.arrange(&displays, &a);
        let v = s.video_layout(&displays);
        assert_eq!((v.out, v.covers()), ((1920, 2160), true));
        // Smaller only where it was made smaller; the other one keeps every pixel.
        let mut a = s.arrangement(&displays);
        a.resize(1, (false, false), (-960.0, 0.0), None);
        a.settle();
        s.arrange(&displays, &a);
        let v = s.video_layout(&displays);
        assert_eq!((v.out, v.places[0].dst, v.places[1].dst), ((1920, 1620), [0, 0, 1920, 1080], [0, 1080, 960, 540]));
        // Moved into the other one, the video gets smaller again. The first one can go to the back and to the front.
        let mut a = s.arrangement(&displays);
        a.shift(1, (960.0, -540.0), None);
        a.settle();
        a.to_front(0);
        s.arrange(&displays, &a);
        let v = s.video_layout(&displays);
        assert_eq!((v.out, v.places[1].dst, v.order.clone(), v.covers()), ((1920, 1080), [960, 540, 960, 540], vec![1, 0], true));
    }

    #[test]
    fn every_shape_has_its_own_arrangement() {
        let displays = placed(&[(0, 0, 1920, 1080), (1920, 0, 1920, 1080)]);
        let shapes: std::collections::BTreeSet<CanvasShape> = SHAPES.iter().map(|f| f.shape()).collect();
        assert_eq!(shapes.len(), 5);
        assert_eq!(Format::InstagramStory.shape(), Format::TikTok.shape());
        let mut s = Settings { format: Format::TikTok, ..Default::default() };
        let mut a = s.arrangement(&displays);
        a.shift(0, (0.0, -9e9), None);
        a.settle();
        s.arrange(&displays, &a);
        assert_eq!(s.arrangement(&displays).places[0][1], 0.0);
        s.format = Format::Square;
        assert_eq!(s.arrangement(&displays), Arrangement::automatic(&displays, Some((1080, 1080))));
        // Saved, loaded and part of a template.
        let read: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(read.arrangements.len(), 1);
        let t = s.to_template();
        let mut other = Settings::default();
        assert!(!other.matches(&t));
        other.apply_template(&t);
        assert!(other.matches(&t));
        assert_eq!(other.arrangements, s.arrangements);
    }

    #[test]
    fn missing_and_new_displays_leave_the_others_in_place() {
        let all = placed(&[(0, 0, 1920, 1080), (1920, 0, 1920, 1080), (3840, 0, 1080, 1920)]);
        for format in SHAPES {
            let mut s = Settings { format, displays: all.iter().map(|m| m.id.clone()).collect(), ..Default::default() };
            let mut a = Arrangement::preset(Preset::Windows, &all, format.size(), 0);
            a.scale(0, 0.8);
            a.settle();
            s.arrange(&all, &a);
            let before = s.arrangement(&all);
            // The first one is unplugged: the others stay as they are to each other.
            let left = s.arrangement(&all[1..]);
            check(&left, &all[1..], "one is missing");
            let between = |a: &[f64; 4], b: &[f64; 4]| [b[0] - a[0], b[1] - a[1], a[2], b[2]];
            let same = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6 * before.size.0);
            assert!(same(between(&left.places[0], &left.places[1]), between(&before.places[1], &before.places[2])), "{format:?}");
            // A change in the meantime does not take its place away.
            let mut changed = left.clone();
            changed.to_front(0);
            s.arrange(&all[1..], &changed);
            let back = s.arrangement(&all);
            assert!(same(between(&back.places[0], &back.places[1]), between(&before.places[0], &before.places[1])), "{format:?}");
            // No longer chosen and something changed: its place is forgotten.
            s.displays.remove(&all[0].id);
            let left = s.arrangement(&all[1..]);
            s.arrange(&all[1..], &left);
            assert_eq!(s.arrangements[&format.shape()].places.len(), 2);
        }
    }

    #[test]
    fn a_new_display_gets_a_free_place() {
        let all = placed(&[(0, 0, 1920, 1080), (1920, 0, 1920, 1080), (3840, 0, 1920, 1080)]);
        // Two in the corners of a square leave room at the right and below.
        let mut s = Settings { format: Format::Square, ..Default::default() };
        let mut a = Arrangement::preset(Preset::Stacked, &all[..2], Format::Square.size(), 0);
        a.shift(0, (0.0, -9e9), None);
        a.scale(1, 0.5);
        a.shift(1, (-9e9, 9e9), None);
        a.settle();
        s.arrange(&all[..2], &a);
        let two = s.arrangement(&all[..2]);
        let three = s.arrangement(&all);
        check(&three, &all, "a new one");
        assert_eq!(three.places[..2], two.places[..]);
        assert!(!three.places[..2].iter().any(|p| overlapping(p, &three.places[2])), "{three:?}");
        assert_eq!(three.order(), [0, 1, 2]);
        // Side by side nothing is free, so all of them are arranged again. The saved one stays.
        let mut s = Settings::default();
        s.arrange(&all[..2], &Arrangement::preset(Preset::SideBySide, &all[..2], None, 0));
        assert_eq!(s.arrangement(&all), Arrangement::automatic(&all, None));
        assert_eq!(s.arrangement(&all[..2]).size, (3840.0, 1080.0));
        // Turned by now: not distorted and still in the same place.
        let turned = placed(&[(0, 0, 1080, 1920), (1920, 0, 1920, 1080)]);
        check(&s.arrangement(&turned), &turned, "turned");
        // Damaged values are ignored.
        let broken = SavedArrangement { size: (0.0, 1.0), places: Vec::new() };
        s.arrangements.insert(CanvasShape::Display, broken);
        assert_eq!(s.arrangement(&all), Arrangement::automatic(&all, None));
    }

    #[test]
    fn displays_are_read_like_a_text() {
        let order = |list: &[(i32, i32, i32, i32)]| reading_order(&placed(list));
        assert_eq!(order(&[(0, 0, 1920, 1080), (-2560, 0, 2560, 1440)]), [1, 0]);
        // Not exactly at the same height, and one above the others.
        assert_eq!(order(&[(0, 0, 2560, 1440), (-1080, -300, 1080, 1920), (320, -1080, 1920, 1080), (2560, 0, 3840, 2160)]), [2, 1, 0, 3]);
        assert!(order(&[]).is_empty());
    }

    #[test]
    fn webcam_belongs_to_its_display() {
        let displays = placed(&[(0, 0, 1920, 1080), (-2560, 0, 2560, 1440)]);
        let v = Settings::default().video_layout(&displays);
        let webcam = Webcam { x: 1.0, y: 1.0, size: 0.25, ..Default::default() };
        assert_eq!(v.webcam_rect(0, &webcam, 16.0 / 9.0), [1920, 2520, 640, 360]);
        assert_eq!(v.webcam_rect(1, &webcam, 16.0 / 9.0), [1920, 1080, 640, 360]);
        let ids = || displays.iter().map(|m| m.id.as_str());
        let on = |id: &str| Webcam { display: id.into(), ..webcam.clone() };
        assert_eq!([on(""), on(&displays[1].id), on("not chosen")].map(|w| w.home(ids())), [0, 1, 0]);
        for files in Files::ALL {
            let mut cfg = config_of(&displays, files);
            cfg.webcam = on(&displays[0].id);
            assert_eq!(cfg.webcam_rect(16.0 / 9.0), [1440, 810, 480, 270]);
            cfg.webcam = on(&displays[1].id);
            assert_eq!(cfg.webcam_rect(16.0 / 9.0), [-640, 1080, 640, 360]);
        }
        // With one display it moves in the whole video, as before.
        let one = Settings { format: Format::TikTok, ..Default::default() }.video_layout(&displays[..1]);
        assert_eq!((one.webcam_area(0), one.covers()), ([0, 0, 1080, 1920], false));
    }

    #[test]
    fn webcam_can_be_dragged_to_another_display() {
        let aspect = 16.0 / 9.0;
        let displays = placed(&[(0, 0, 1920, 1080), (-2560, 0, 2560, 1440), (1920, 0, 1080, 1920)]);
        for files in Files::ALL {
            let mut cfg = config_of(&displays, files);
            cfg.webcam = Webcam { x: 0.0, y: 0.5, size: 0.25, ..Default::default() };
            let spots = cfg.webcam_spots();
            let grab = WebcamGrab { webcam: cfg.webcam.clone(), rect: cfg.webcam_rect(aspect), corner: None };
            // Both sizes are even in the video, so the screen may differ by a pixel or two.
            let near = |a: [i32; 4], b: [i32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 3);
            assert!(near(grab.rect, [0, 405, 480, 270]), "{:?}", grab.rect);
            let mut drag = |x: i32, y: i32| {
                // Held in the middle.
                let over = spot_at(&spots, (240 + x, 540 + y));
                grab.drag(&mut cfg.webcam, &spots, over, aspect, (x, y));
                (cfg.webcam.display.clone(), cfg.webcam_rect(aspect))
            };
            // Not over the other display yet: stops at the edge.
            assert_eq!(drag(-200, 0), (displays[0].id.clone(), grab.rect));
            // Same size on every display, and exactly below the mouse.
            for (x, y, to) in [(-900, 100, 1), (2100, 600, 2), (700, -50, 0)] {
                let (id, rect) = drag(x, y);
                assert!(id == displays[to].id && near(rect, [x, 405 + y, 480, 270]), "{files:?} {id} {rect:?}");
            }
            assert_eq!(drag(0, 0).1, grab.rect);
            // Outside of all displays it stays on the last one.
            drag(-900, 0);
            assert_eq!(drag(-900, 5000).0, displays[1].id);
            // An unplugged one is no target.
            let mut gone = spots.clone();
            gone[1].connected = false;
            assert_eq!(spot_at(&gone, (-100, 100)), None);
        }
    }

    fn config_of(displays: &[MonitorInfo], files: Files) -> SessionConfig {
        let s = Settings { files, ..Default::default() };
        SessionConfig {
            displays: displays.iter().map(|m| StageDisplay { monitor: m.clone(), wallpaper: Default::default(), gone: false }).collect(),
            label_dark: false,
            label_shadow: false,
            apps: Vec::new(),
            taskbar: false,
            dark_taskbar: false,
            cursor: false,
            hide_notifications: false,
            sound: SoundConfig::new(&s, &[], &[]),
            separate_tracks: false,
            every_app: false,
            webcam: Webcam::default(),
            videos: s.videos(displays),
            fps: 60,
            graphics: None,
            shortcuts: Vec::new(),
            places: Places::new(),
            areas: Vec::new(),
            output: Vec::new(),
        }
    }

    #[test]
    fn outlines_cover_what_they_should() {
        for (w, h) in [(320.0, 180.0), (180.0, 320.0), (200.0, 200.0)] {
            let all = |o: Outline| (0..h as u32).flat_map(move |y| (0..w as u32).map(move |x| o.coverage(w, h, x as f32 + 0.5, y as f32 + 0.5, 0.0)));
            assert!(all(Outline::Rectangle).all(|c| c == 1.0));
            let r = Outline::Rounded.radius(w, h);
            let area: f32 = all(Outline::Rounded).sum();
            assert!((area - (w * h - (4.0 - std::f32::consts::PI) * r * r)).abs() < 5.0, "{area}");
            // Soft: there are pixels that belong to it only in part.
            assert!(all(Outline::Rounded).any(|c| c > 0.2 && c < 0.8));
            for o in Outline::ALL {
                assert!(o.contains(w, h, w / 2.0, h / 2.0) && !o.contains(w, h, -2.0, h / 2.0) && !o.contains(w, h, w / 2.0, h + 2.0));
                assert_eq!(o.contains(w, h, 1.0, 1.0), o == Outline::Rectangle);
                // Every handle is on the edge.
                for corner in [(false, false), (false, true), (true, false), (true, true)] {
                    let (x, y) = o.handle(w, h, corner);
                    assert!((o.coverage(w, h, x, y, 0.0) - 0.5).abs() < 0.01, "{o:?} {corner:?}");
                }
            }
        }
        let area: f32 = (0..200).flat_map(|y| (0..200).map(move |x| Outline::Circle.coverage(200.0, 200.0, x as f32 + 0.5, y as f32 + 0.5, 0.0))).sum();
        assert!((area - std::f32::consts::PI * 1e4).abs() < 20.0, "{area}");
    }

    #[test]
    fn a_circle_shows_the_middle_and_is_never_distorted() {
        let w = Webcam { outline: Outline::Circle, ..Default::default() };
        assert_eq!((w.part(1280, 720), w.part(720, 1280), w.part(641, 480)), ([280, 0, 720, 720], [0, 280, 720, 720], [80, 0, 480, 480]));
        assert_eq!(Webcam::default().part(1280, 720), [0, 0, 1280, 720]);
        for camera in [16.0 / 9.0, 4.0 / 3.0, 9.0 / 16.0] {
            for out in [(1920, 1080), (1080, 1920)] {
                for size in [0.01, 0.2, 0.7, 1.0] {
                    let [x, y, cw, ch] = Webcam { size, ..w.clone() }.rect(camera, out);
                    assert_eq!(cw, ch);
                    assert!(x + cw <= out.0 && y + ch <= out.1);
                }
            }
        }
    }

    #[test]
    fn another_outline_keeps_the_middle() {
        let middle = |w: &Webcam, camera: f32, out| {
            let [x, y, cw, ch] = w.rect(camera, out);
            (x as f32 + cw as f32 / 2.0, y as f32 + ch as f32 / 2.0)
        };
        for camera in [16.0 / 9.0, 4.0 / 3.0, 9.0 / 16.0] {
            for out in [(1920, 1080), (1080, 1920)] {
                for (x, y, size) in [(0.98, 0.96, 0.25), (0.0, 0.0, 0.08), (0.5, 0.3, 0.4), (1.0, 1.0, 0.3)] {
                    let old = Webcam { x, y, size, ..Default::default() };
                    let mut w = old.clone();
                    for to in [Outline::Circle, Outline::Rounded, Outline::Circle, Outline::Rectangle] {
                        w.set_outline(to, camera, out);
                        let (a, b) = (middle(&old, camera, out), middle(&w, camera, out));
                        assert!((a.0 - b.0).abs() <= 2.0 && (a.1 - b.1).abs() <= 2.0, "{to:?} {camera} {out:?} {x} {y} {size}: {a:?} {b:?}");
                    }
                    let (a, b) = (old.rect(camera, out), w.rect(camera, out));
                    assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2), "{a:?} {b:?}");
                }
            }
        }
        // At the edge the rectangle would stick out.
        let mut w = Webcam { outline: Outline::Circle, x: 1.0, y: 0.5, size: 0.2, ..Default::default() };
        w.set_outline(Outline::Rectangle, 16.0 / 9.0, (1920, 1080));
        let [x, _, cw, _] = w.rect(16.0 / 9.0, (1920, 1080));
        assert_eq!(x + cw, 1920);
    }

    #[test]
    fn circles_are_dragged_like_rectangles() {
        let out = (1920, 1080);
        let place = WebcamPlace::in_video([0, 0, out.0, out.1]);
        let mut w = Webcam { outline: Outline::Circle, x: 0.5, y: 0.5, size: 0.2, ..Default::default() };
        let start = place.rect(&w, 16.0 / 9.0);
        place.drag(&mut w, 16.0 / 9.0, start, Some((false, false)), (100, 90));
        let [x, y, cw, ch] = place.rect(&w, 16.0 / 9.0);
        assert_eq!((cw, ch), (start[2] + 100, start[3] + 100));
        assert!((x - start[0]).abs() <= 1 && (y - start[1]).abs() <= 1);
        place.drag(&mut w, 16.0 / 9.0, [x, y, cw, ch], None, (-40, 25));
        let moved = place.rect(&w, 16.0 / 9.0);
        assert!((moved[0] - x + 40).abs() <= 1 && (moved[1] - y - 25).abs() <= 1 && moved[2] == cw);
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
