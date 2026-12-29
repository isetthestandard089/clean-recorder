//! The user interface.

use crate::background::Soon;
use crate::model::*;
use crate::platform::{self, AppEvent, Camera, KeyReader, Session, SoundCheck, Thumbnails};
use crate::theme::{self, Follower, Height, Icon, bold, caption, heading, heavy, line, muted, palette, pill, regular, round, segmented, switch, video};
use std::collections::HashMap;
use crate::wallpaper;
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, StrokeKind, TextureHandle,
    TextureOptions, Ui, UiBuilder, Vec2, ViewportCommand, pos2, vec2,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const ROW: f32 = 46.0;
/// Why the sources of sound cannot be changed for a moment.
const TESTING: &str = "End the test first";
/// Shown for `Tracks::EveryApp` if there is no sound of single apps.
const NO_SINGLE_APPS: &str = "Windows mixes all sound together, so you get Microphone.m4a and PC sound.m4a.";
/// How a display fits into the chosen format.
const FITS: [(Fit, &str); 2] = [(Fit::Whole, "Whole display"), (Fit::Fill, "Fill video")];
/// Why nothing can start yet.
const READING: &str = "Reading your installed apps, just a moment";
/// Size of the control window while recording, and the smallest size of the main window.
const CONTROL: Vec2 = vec2(440.0, 640.0);
const MAIN: Vec2 = vec2(1060.0, 600.0);

/// How large everything is drawn, so that the smallest window fits on a small display and the record button never lies
/// behind the taskbar. `room`: what a window can have inside.
fn fitting_zoom(room: Vec2) -> f32 {
    (room / MAIN).min_elem().clamp(0.5, 1.0)
}
/// Height of the header and of the bar at the bottom, width of the right card, room between the cards and at the
/// edge of the window.
const HEADER: f32 = 62.0;
const BAR: f32 = 112.0;
const SIDE: f32 = 380.0;
const GAP: f32 = 16.0;
/// Displays next to each other in the right card, and the height all of them get before they scroll.
const DISPLAYS: usize = 3;
const DISPLAYS_HEIGHT: f32 = 152.0;
/// Tabs, search, filter and three apps below the displays.
const BELOW_DISPLAYS: f32 = 306.0;
/// How long the check mark is shown after saving.
const SAVED: f32 = 1.6;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    All,
    Desktop,
    Selected,
}

/// Tabs of the right card.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Apps,
    Desktop,
}

/// Categories of the settings.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    General,
    Video,
    Audio,
    Shortcuts,
}

/// Pages of the control window.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Apps,
    /// Only while recording, setting up the desktop needs no sound.
    Sound,
    Blur,
    Settings,
}

/// What a `Scenery` is made for: wallpaper, sizes of the displays, and for each video that needs a background
/// its size and first display.
#[derive(Clone, PartialEq)]
struct SceneryKey {
    wallpaper: Wallpaper,
    displays: Vec<(u32, u32)>,
    backgrounds: Vec<Option<((u32, u32), usize)>>,
}

impl SceneryKey {
    /// Takes a while for large displays.
    fn make(self) -> Result<Scenery, String> {
        let images = wallpaper::render_all(&self.wallpaper, &self.displays)?;
        Ok(Scenery {
            dark: wallpaper::wants_dark_labels(&images[0]),
            backgrounds: self.backgrounds.iter().map(|b| b.map(|((w, h), of)| Arc::new(wallpaper::backdrop(&images[of], w, h)))).collect(),
            images: images.into_iter().map(Arc::new).collect(),
            of: self,
        })
    }
}

/// Wallpaper in full size, to record or to set up the desktop.
struct Scenery {
    of: SceneryKey,
    /// One for each display.
    images: Vec<Arc<image::RgbaImage>>,
    dark: bool,
    /// One for each video.
    backgrounds: Vec<Option<Arc<image::RgbaImage>>>,
}

/// Videos to write at the same time, and the graphics card for it.
type Load = (Vec<VideoSpec>, Option<String>);

#[derive(Clone, PartialEq)]
struct Message {
    text: String,
    error: bool,
    file: Option<PathBuf>,
    /// The graphics card cannot write these: offers one video, until something is changed.
    refused: Option<Load>,
}

impl Message {
    fn info(t: impl Into<String>) -> Self {
        Self { text: t.into(), error: false, file: None, refused: None }
    }
    fn error(t: impl Into<String>) -> Self {
        Self { text: t.into(), error: true, file: None, refused: None }
    }
}

/// What is read again before every start.
struct Fresh {
    /// Records, otherwise only sets up the desktop.
    record: bool,
    monitors: Vec<MonitorInfo>,
    /// Only if a microphone is to be recorded.
    devices: Option<Vec<Device>>,
    scenery: Result<Scenery, String>,
}

/// What a file dialog is open for.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    SaveLocation,
    Program,
    Wallpaper,
}

/// Wallpaper and the chosen displays with the size of their picture.
type PreviewKey = (Wallpaper, Vec<(String, (u32, u32))>);

/// Wallpaper in the preview.
struct Preview {
    of: PreviewKey,
    /// One for each chosen display.
    textures: Vec<TextureHandle>,
    dark: bool,
    images: Vec<image::RgbaImage>,
    /// Background around the displays, and the shape and the display it was made for.
    backdrop: Option<(TextureHandle, ((u32, u32), usize))>,
}

/// Webcam in the preview; it runs only while no recording needs it.
struct LiveCamera {
    device: String,
    /// `None` while a recording takes over; the last picture stays until then.
    camera: Option<Camera>,
    tex: Option<TextureHandle>,
    number: u64,
    reported: bool,
}

/// A display that is being dragged in the preview.
struct Grab {
    display: usize,
    /// Left, top; `None` moves the whole display.
    corner: Option<(bool, bool)>,
    start: egui::Pos2,
    /// Arrangement when it began, and as it is now. The mouse movement counts from the beginning, otherwise
    /// a display could not leave a line it has snapped to.
    from: Arrangement,
    now: Arrangement,
    /// Where the mouse has it, in the same units.
    free: [f64; 4],
    guides: Guides,
    /// What it belongs to. If that changes, the drag is over.
    of: (Vec<MonitorInfo>, Format),
}

/// The page with the shortcuts.
#[derive(Default)]
struct ShortcutEditor {
    /// Waits for new keys for this one.
    reading: Option<(Command, KeyReader)>,
    /// Why the last keys were not taken.
    refused: Option<String>,
    /// Used by another program, and when that was checked.
    taken: Vec<Command>,
    checked: Option<Instant>,
}

/// The webcam while it is being dragged in the preview.
struct WebcamDrag {
    start: egui::Pos2,
    from: WebcamGrab,
    /// Where the mouse has it, in pixels of the video.
    free: [f64; 4],
}

/// The webcam as it is painted in the preview.
struct ShownWebcam {
    rect: Rect,
    /// The mouse is on it.
    active: bool,
    /// Where its handle is: left, top.
    corner: (bool, bool),
}

/// Where dragged things are drawn in the preview, until they have reached their place.
#[derive(Default)]
struct Trails {
    /// By the id of the display.
    displays: HashMap<String, Follower>,
    /// Display that was dragged last; it stays above the others until it is there.
    last: Option<usize>,
    webcam: Follower,
    section: Follower,
    /// The preview has this place in the window. If that changes, everything goes along at once.
    card: Option<Rect>,
}

impl Trails {
    fn moving(&self) -> bool {
        self.displays.values().any(Follower::moving) || self.section.moving()
    }
}

/// Half the length of the square handles at the corners of a display.
const HANDLE: f32 = 5.0;

/// Distance in points at which a display snaps to a line.
const SNAP: f64 = 8.0;
/// Stands below the preview until there is something else to say.
const TIP: &str = "Double-click an icon to start the app in your video.";

pub struct App {
    settings: Settings,
    monitors: Vec<MonitorInfo>,
    /// When `look_around` last did so.
    around_at: Instant,
    apps: Vec<AppEntry>,
    order: Vec<usize>,
    icons: Vec<Option<TextureHandle>>,
    events: Receiver<AppEvent>,
    loading: bool,
    /// The list of apps is complete and keeps its order.
    listed: bool,
    search: String,
    /// Ctrl+F was pressed.
    focus_search: bool,
    /// The X of the control window was clicked during a recording.
    leaving: bool,
    /// When this picture began, a menu or a dialog was open. Esc belongs to it.
    floating: bool,
    tab: Tab,
    side: Side,
    /// What hidden apps were before, by id, to show them the same way again. Only until the program ends.
    shown_before: HashMap<String, WindowMode>,
    wall_thumbs: Vec<TextureHandle>,
    preview: Option<Preview>,
    /// The next one, while it is being drawn.
    preview_soon: Option<(PreviewKey, Soon<Result<Vec<(image::RgbaImage, ColorImage)>, String>>)>,
    live: Vec<LiveWindow>,
    /// When `live` was read. `None` if it does not fit any more.
    live_at: Option<Instant>,
    live_soon: Option<Soon<Vec<LiveWindow>>>,
    /// Apps that are opened when the recording starts.
    opens: Vec<usize>,
    thumbs: Thumbnails,
    /// Id of the display last clicked in the preview.
    picked: Option<String>,
    grab: Option<Grab>,
    /// Earlier arrangements, the latest one last.
    undo: Vec<(CanvasShape, Option<SavedArrangement>)>,
    webcam_drag: Option<WebcamDrag>,
    /// With "Fill": which part was visible when a drag began, and where that was.
    section_drag: Option<(f32, egui::Pos2)>,
    trails: Trails,
    /// Id of the display whose file is in the preview, with a video for each display.
    shown: Option<String>,
    /// Names of the graphics cards.
    cards: Vec<String>,
    cards_soon: Option<Soon<Vec<String>>>,
    /// Before the first recording with several files: running test whether the graphics card can write them.
    trial: Option<(Load, Option<Soon<Trial>>)>,
    /// It can write these.
    writable: Option<Load>,
    /// Display last changed with the keyboard. Several quick steps are undone together.
    nudged: Option<(String, Instant)>,
    session: Option<Session>,
    recording: bool,
    /// "Start" was clicked, the last things are being prepared.
    starting: Option<Soon<Fresh>>,
    /// An open file dialog. While it is there, nothing starts: it would be in the video.
    asking: Option<(Ask, Option<Soon<Option<PathBuf>>>)>,
    /// Belongs to our window, so that it is in front of it.
    file_dialog: rfd::FileDialog,
    devices: Vec<Device>,
    /// `devices` was read at least once.
    devices_known: bool,
    /// A look at which displays and microphones are connected, on its way.
    around: Option<Soon<(Vec<MonitorInfo>, Vec<Device>)>>,
    webcams: Vec<Device>,
    webcams_soon: Option<Soon<Vec<Device>>>,
    /// Switched on before any was chosen: takes the first one as soon as they are known.
    first_microphone: bool,
    first_webcam: bool,
    camera: Option<LiveCamera>,
    /// Width to height of the webcam picture.
    camera_aspect: f32,
    /// Open "save template" dialog with the name typed so far.
    save_as: Option<String>,
    focus_name: bool,
    confirm_delete: bool,
    /// The settings are open, and which category was open last.
    settings_open: bool,
    section: Section,
    shortcuts: ShortcutEditor,
    /// The buttons that open templates, settings and sound check. Dialogs grow out of them.
    templates_at: egui::Pos2,
    gear_at: egui::Pos2,
    check_at: egui::Pos2,
    /// Open sound check, and what it knows already.
    check: Option<(SoundCheck, SoundConfig)>,
    /// Main window before the recording: size, position in desktop pixels, maximized.
    restore: Option<(Vec2, egui::Pos2, bool)>,
    /// Settings and apps before the recording. Changes in the control window are only for one recording.
    before: Option<(Settings, Vec<Choice>)>,
    /// Volumes the recording knows already.
    volumes: Volumes,
    /// Apps just started from the sound page, by id. It takes a moment until they run.
    opening: Vec<(String, Instant)>,
    scenery: Option<Scenery>,
    /// Another wallpaper during a recording, while it is being drawn.
    scenery_soon: Option<(Wallpaper, Option<Soon<Result<Scenery, String>>>)>,
    page: Page,
    /// How the next area covers.
    cover: Cover,
    /// Where the control window was placed, in desktop pixels.
    control_placed: egui::Pos2,
    /// It was dragged somewhere else: cleaned displays and position, kept for the next recording.
    control_at: Option<(Vec<String>, egui::Pos2)>,
    /// Displays with the clean desktop, the one with the icons first. Stays the same during a recording.
    staged: Vec<MonitorInfo>,
    msg: Message,
    dirty: bool,
    /// Countdown as last seen, to move the ring evenly between two seconds.
    countdown: Option<(u32, Instant)>,
    /// A video was just saved, the check mark is shown.
    saved: Option<Instant>,
}

fn color_image(img: &image::RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

fn texture(ctx: &egui::Context, name: &str, img: &image::RgbaImage) -> TextureHandle {
    ctx.load_texture(name, color_image(img), TextureOptions::LINEAR)
}

/// Menu to choose a device. `used`: takes the place of a chosen device that is missing.
fn device_menu(ui: &mut Ui, name: &str, width: f32, chosen: &mut Option<Device>, used: Option<Device>, list: &[Device]) -> bool {
    let text = match &*chosen {
        None => "None chosen".to_string(),
        // First the important part, the end of a long name is cut off.
        Some(d) if !list.iter().any(|x| x.id == d.id) => used.map_or(format!("Not connected: {}", d.name), |u| u.name),
        Some(d) => d.name.clone(),
    };
    let mut changed = false;
    theme::select(ui, name, width, 270.0, &text, |ui| changed = device_options(ui, chosen, list));
    changed
}

fn app_icon(ui: &mut Ui, icon: Option<&TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
    match icon {
        Some(t) => egui::Image::new(t).paint_at(ui, rect),
        None => {
            ui.painter().rect_filled(rect, CornerRadius::same(6), palette(ui).groove);
        }
    }
}

/// Devices to choose from in a menu. Also counts if the device was already chosen but switched off.
fn device_options(ui: &mut Ui, chosen: &mut Option<Device>, list: &[Device]) -> bool {
    let mut changed = false;
    for d in list {
        if theme::option(ui, chosen.as_ref() == Some(d), &d.name).clicked() {
            *chosen = Some(d.clone());
            changed = true;
        }
    }
    if list.is_empty() {
        ui.label(muted(ui, "No device found"));
    }
    changed
}

/// Buttons of a dialog.
fn answers(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        theme::at_right(ui, "answers", content);
    });
}

fn volume(ui: &mut Ui, v: &mut Volume, name: &str) -> bool {
    theme::volume(ui, &mut v.percent, Volume::MAX, &mut v.muted, name)
}

fn size_text(megabytes: f64) -> String {
    if megabytes >= 1000.0 {
        format!("About {:.1} GB per minute", megabytes / 1000.0)
    } else {
        // The last digit would only look exact.
        let step = if megabytes >= 100.0 { 10.0 } else { 5.0 };
        format!("About {:.0} MB per minute", (megabytes / step).ceil() * step)
    }
}

fn time_text(s: u64) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

fn palette_of(ctx: &egui::Context) -> &'static theme::Palette {
    theme::of(ctx.style().visuals.dark_mode)
}

/// Light or dark, also for the title bar.
fn apply_look(ctx: &egui::Context, look: Look) {
    let (theme, bar) = match look {
        Look::System => (egui::ThemePreference::System, egui::SystemTheme::SystemDefault),
        Look::Light => (egui::ThemePreference::Light, egui::SystemTheme::Light),
        Look::Dark => (egui::ThemePreference::Dark, egui::SystemTheme::Dark),
    };
    ctx.set_theme(theme);
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(bar));
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::setup(&cc.egui_ctx);
        theme::animate(&cc.egui_ctx, platform::animations());
        platform::attach(cc);
        cc.egui_ctx.set_zoom_factor(fitting_zoom(platform::room()));
        let mut settings = Settings::load();
        apply_look(&cc.egui_ctx, settings.look);
        if let Wallpaper::File(p) = &settings.wallpaper
            && !p.exists()
        {
            settings.wallpaper = Wallpaper::BuiltIn(wallpaper::FIRST);
        }
        let monitors = platform::monitors();
        settings.adopt_displays(&monitors);
        let ctx = &cc.egui_ctx;
        let wall_thumbs = (0..wallpaper::count())
            .map(|i| texture(&cc.egui_ctx, &format!("wall{i}"), &wallpaper::small(i)))
            .collect();
        Self {
            events: platform::load_apps(settings.extra.clone(), cc.egui_ctx.clone()),
            settings,
            monitors,
            around_at: Instant::now(),
            apps: Vec::new(),
            order: Vec::new(),
            icons: Vec::new(),
            loading: true,
            listed: false,
            search: String::new(),
            focus_search: false,
            leaving: false,
            floating: false,
            tab: Tab::All,
            side: Side::Apps,
            shown_before: HashMap::new(),
            wall_thumbs,
            preview: None,
            preview_soon: None,
            live: Vec::new(),
            live_at: None,
            live_soon: None,
            opens: Vec::new(),
            thumbs: Thumbnails::default(),
            picked: None,
            grab: None,
            undo: Vec::new(),
            nudged: None,
            webcam_drag: None,
            section_drag: None,
            trails: Trails::default(),
            shown: None,
            trial: None,
            writable: None,
            cards: Vec::new(),
            cards_soon: Some(Soon::new(ctx, platform::graphics_cards)),
            session: None,
            recording: false,
            starting: None,
            asking: None,
            file_dialog: rfd::FileDialog::new().set_parent(cc),
            devices: Vec::new(),
            devices_known: false,
            around: Some(Soon::new(ctx, || (platform::monitors(), platform::audio_devices()))),
            webcams: Vec::new(),
            webcams_soon: Some(Soon::new(ctx, platform::webcams)),
            first_microphone: false,
            first_webcam: false,
            camera: None,
            camera_aspect: 16.0 / 9.0,
            save_as: None,
            focus_name: false,
            confirm_delete: false,
            settings_open: false,
            section: Section::General,
            shortcuts: ShortcutEditor::default(),
            templates_at: egui::Pos2::ZERO,
            gear_at: egui::Pos2::ZERO,
            check_at: egui::Pos2::ZERO,
            check: None,
            restore: None,
            before: None,
            volumes: Volumes::default(),
            opening: Vec::new(),
            scenery: None,
            scenery_soon: None,
            page: Page::Apps,
            cover: Cover::Blur,
            control_placed: egui::Pos2::ZERO,
            control_at: None,
            staged: Vec::new(),
            msg: Message::info(TIP),
            dirty: false,
            countdown: None,
            saved: None,
        }
    }

    /// Selected apps come first; only sorted on load so nothing jumps while clicking.
    fn sort(&mut self) {
        self.order = (0..self.apps.len()).collect();
        self.order.sort_by_key(|&i| !self.apps[i].selected());
    }

    /// Copies the selection from the list into the settings.
    fn store_choices(&mut self) {
        for a in &self.apps {
            if a.selected() {
                self.settings.choices.insert(a.id.clone(), a.choice);
            } else {
                self.settings.choices.remove(&a.id);
            }
        }
    }

    fn load_template(&mut self, name: &str) {
        let Some(t) = self.settings.templates.get(name).cloned() else { return };
        self.settings.apply_template(&t);
        self.settings.template = Some(name.to_string());
        self.settings.adopt_displays(&self.monitors);
        self.undo.clear();
        for a in &mut self.apps {
            a.choice = self.settings.choices.get(&a.id).copied().unwrap_or_default();
        }
        self.sort();
        self.look_again();
        self.dirty = true;
        let gone = self.settings.choices.keys().filter(|id| !self.apps.iter().any(|a| a.id == **id)).count();
        self.msg = Message::info(match gone {
            0 => format!("Template “{name}” loaded."),
            1 => format!("Template “{name}” loaded. One of its apps is not installed."),
            n => format!("Template “{name}” loaded. {n} of its apps are not installed."),
        });
    }

    fn save_template(&mut self, name: String) {
        self.store_choices();
        self.settings.templates.insert(name.clone(), self.settings.to_template());
        self.msg = Message::info(format!("Template “{name}” saved."));
        self.settings.template = Some(name);
        self.dirty = true;
    }

    fn template_menu(&mut self, ui: &mut Ui) {
        let current = self.settings.template.clone().filter(|n| self.settings.templates.contains_key(n));
        let changed = current.as_ref().is_some_and(|n| !self.settings.matches(&self.settings.templates[n]));
        let title = match &current {
            Some(n) if changed => format!("Template: {n} (edited)"),
            Some(n) => format!("Template: {n}"),
            None => "Templates".to_string(),
        };
        let button = ui.add(pill(&title).menu().limit((ui.available_width() - 200.0).min(520.0)));
        let button = button.on_hover_text("Everything you set up here under a name (Ctrl+S saves)");
        self.templates_at = button.rect.center();
        theme::menu_with_room(&button, 250.0, |ui, room| {
            if self.settings.templates.is_empty() {
                ui.label(muted(ui, "No templates saved yet"));
            }
            // Only the names scroll, everything below stays in reach.
            theme::scroll(ui, room - 120.0, |ui| {
                let names: Vec<String> = self.settings.templates.keys().cloned().collect();
                for n in names {
                    if theme::option(ui, current.as_deref() == Some(&n), &n).clicked() {
                        self.load_template(&n);
                    }
                }
            });
            ui.separator();
            if let Some(n) = &current
                && changed
                && theme::option(ui, false, &format!("Save changes to “{n}”")).clicked()
            {
                self.save_template(n.clone());
            }
            if theme::option(ui, false, "Save as new template").clicked() {
                self.save_as = Some(String::new());
                self.focus_name = true;
            }
            if let Some(n) = &current
                && theme::option(ui, false, &format!("Delete “{n}”")).clicked()
            {
                self.confirm_delete = true;
            }
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(mut name) = self.save_as.take() {
            let (mut keep, mut save) = (true, false);
            let close = theme::dialog(ctx, "save-template", Some(self.templates_at), 24, |ui| {
                ui.set_width(340.0);
                let r = theme::text_field(ui, Icon::File, "Template name", "", ui.available_width(), &mut name);
                if let Some((end, _)) = name.char_indices().nth(60) {
                    name.truncate(end);
                }
                if std::mem::take(&mut self.focus_name) {
                    r.request_focus();
                }
                let trimmed = name.trim().to_string();
                let exists = self.settings.templates.contains_key(&trimmed);
                if exists {
                    theme::warning(ui, "This template already exists and will be replaced.");
                } else {
                    ui.label(muted(ui, "Saves everything except file name and save location."));
                }
                ui.add_space(4.0);
                answers(ui, |ui| {
                    if ui.add(pill("Cancel")).clicked() {
                        keep = false;
                    }
                    let ok = ui.add_enabled(!trimmed.is_empty(), pill(if exists { "Replace" } else { "Save" }));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !trimmed.is_empty();
                    save = ok.on_disabled_hover_text("Type a name first").clicked() || enter;
                });
            });
            if save {
                self.save_template(name.trim().to_string());
            } else if keep && !close {
                self.save_as = Some(name);
            }
        }
        if self.confirm_delete {
            let name = self.settings.template.clone().unwrap_or_default();
            let close = theme::dialog(ctx, "delete-template", Some(self.templates_at), 24, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new(format!("Delete template “{name}”?")).font(bold(16.0)));
                ui.label(muted(ui, "Your current setup stays as it is."));
                ui.add_space(4.0);
                answers(ui, |ui| {
                    if ui.add(pill("Cancel")).clicked() {
                        self.confirm_delete = false;
                    }
                    if ui.add(pill("Delete")).clicked() {
                        self.settings.templates.remove(&name);
                        self.settings.template = None;
                        self.msg = Message::info(format!("Template “{name}” deleted."));
                        self.dirty = true;
                        self.confirm_delete = false;
                    }
                });
            });
            if close {
                self.confirm_delete = false;
            }
        }
    }

    /// Click a shortcut, press the new keys, done.
    fn shortcut_editor(&mut self, ui: &mut Ui) {
        let ctx = &ui.ctx().clone();
        let edit = &mut self.shortcuts;
        let now = &mut self.settings.shortcuts;
        while let Some((command, pressed)) = edit.reading.as_ref().and_then(|(c, r)| Some((*c, r.next()?))) {
            let result = match pressed {
                Pressed::Cancel => Ok(()),
                Pressed::WindowsKey => Err("The Windows key cannot be part of a shortcut.".to_string()),
                Pressed::Keys(k) => {
                    let mut changed = now.clone();
                    changed.set(command, k).and_then(|_| {
                        if !platform::shortcut_free(&k) {
                            return Err(format!("Another program uses {}.", shortcut_text(&k)));
                        }
                        self.dirty |= changed != *now;
                        *now = changed;
                        Ok(())
                    })
                }
            };
            // After a mistake it waits for other keys.
            edit.refused = result.err().map(|e| format!("{e} Press other keys, or Esc to cancel."));
            if edit.refused.is_none() {
                edit.reading = None;
                edit.checked = None;
            }
        }
        if !ctx.input(|i| i.viewport().focused.unwrap_or(true)) && edit.reading.is_some() {
            (edit.reading, edit.refused) = (None, None);
        }
        // Another program can start or end at any time.
        if edit.reading.is_none() && edit.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            edit.taken = Command::ALL.into_iter().filter(|&c| now.get(c).is_some_and(|k| !platform::shortcut_free(&k))).collect();
            edit.checked = Some(Instant::now());
        }

        {
            ui.label(muted(ui, "They work while recording, in every program. Click one, then press the new keys."));
            ui.add_space(4.0);
            for c in Command::ALL {
                let keys = now.get(c);
                let reading = edit.reading.as_ref().is_some_and(|r| r.0 == c);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(c.label()).font(bold(14.0)));
                    ui.spacing_mut().item_spacing.x = 10.0;
                    theme::at_right(ui, c.label(), |ui| {
                        let text = if reading { "Press keys".to_string() } else { keys.map_or("None".into(), |k| shortcut_text(&k)) };
                        let button = ui.add(pill(&text).small().toggle(reading).width(190.0));
                        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{}: {text}", c.label())));
                        if button.clicked() {
                            edit.reading = (!reading).then(|| (c, KeyReader::new(ctx.clone())));
                            edit.refused = None;
                        }
                        let remove = ui.add_enabled(now.can_remove(c), pill("Remove").small());
                        remove.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, now.can_remove(c), format!("Remove: {}", c.label())));
                        let why = "The control window or “Stop” needs a shortcut, otherwise a hidden control window cannot be reached.";
                        if remove.on_disabled_hover_text(if keys.is_some() { why } else { "There is none" }).clicked() {
                            now.remove(c);
                            (edit.reading, edit.refused) = (None, None);
                            self.dirty = true;
                        }
                    });
                });
                if edit.taken.contains(&c) && !reading {
                    theme::warning(ui, "Another program uses it, so it does not work here.");
                } else if let Some(typed) = keys.and_then(|k| platform::types_character(&k)) {
                    ui.label(muted(ui, format!("Types “{typed}” on your keyboard. While recording it does not.")));
                }
            }
            ui.add_space(2.0);
            match &edit.refused {
                Some(text) => theme::warning(ui, text),
                None if edit.reading.is_some() => drop(ui.label(muted(ui, "A key with Ctrl or Alt, or F1 to F24. Esc cancels."))),
                // Keeps its place, so that nothing jumps.
                None => drop(ui.label(muted(ui, " "))),
            }
            ui.add_space(2.0);
            let reset = ui.add_enabled(*now != Shortcuts::default(), pill("Reset").small()).on_hover_text("Back to Ctrl+Shift+F6 to F9");
            if reset.on_disabled_hover_text("These are the usual shortcuts already").clicked() {
                *now = Shortcuts::default();
                (edit.reading, edit.refused, edit.checked) = (None, None, None);
                self.dirty = true;
            }
        }
    }

    fn open_settings(&mut self) {
        self.settings_open = true;
        self.shortcuts = ShortcutEditor::default();
    }

    /// Categories on the left, what belongs to them on the right. Everything counts at once.
    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        // While keys are read, Escape belongs to them.
        let reading = self.shortcuts.reading.is_some();
        let mut done = false;
        let close = theme::dialog(ctx, "settings", Some(self.gear_at), 20, |ui| {
            let size = vec2(780.0, 470.0).min(ctx.content_rect().size() - Vec2::splat(80.0));
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            const LEFT: f32 = 180.0;
            let left = Rect::from_min_size(rect.min, vec2(LEFT, rect.height()));
            let right = Rect::from_min_max(pos2(left.right() + 28.0, rect.top()), rect.max);
            let before = self.section;
            let mut nav = theme::inside(ui, left, Vec2::ZERO, "categories");
            nav.add_space(4.0);
            nav.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new("Settings").font(heavy(20.0)));
            });
            nav.add_space(10.0);
            let all = [
                (Section::General, Icon::Gear, "General"),
                (Section::Video, Icon::Display, "Video"),
                (Section::Audio, Icon::Speaker, "Audio"),
                (Section::Shortcuts, Icon::Keyboard, "Shortcuts"),
            ];
            theme::sections(&mut nav, &all, &mut self.section, LEFT);
            if self.section != before {
                self.shortcuts = ShortcutEditor::default();
            }
            let at = all.iter().position(|s| s.0 == self.section).unwrap_or(0);
            let ui = &mut theme::inside(ui, right, Vec2::ZERO, "content");
            ui.horizontal(|ui| {
                ui.set_min_height(40.0);
                ui.label(RichText::new(all[at].2).font(bold(17.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    done = ui.add(round(Icon::Close, "Close settings", 34.0).quiet()).on_hover_text("Close").clicked();
                });
            });
            ui.add_space(6.0);
            theme::page(ui, "settings-page", at, true, |ui| {
                theme::list(ui).id_salt(at).auto_shrink([false, false]).show(ui, |ui| {
                    // Room for the shadows, the list cuts them off otherwise.
                    Frame::new().inner_margin(Margin { left: 6, right: 14, top: 4, bottom: 10 }).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        match self.section {
                            Section::General => self.general_settings(ui),
                            Section::Video => self.video_settings(ui),
                            Section::Audio => self.audio_settings(ui),
                            Section::Shortcuts => self.shortcut_editor(ui),
                        }
                    });
                });
            });
        });
        if done || close && !reading {
            self.settings_open = false;
            self.shortcuts = ShortcutEditor::default();
        }
    }

    fn general_settings(&mut self, ui: &mut Ui) {
        caption(ui, "Look");
        let looks = [(Look::System, "System"), (Look::Light, "Light"), (Look::Dark, "Dark")].map(|(l, t)| (l, t.to_string()));
        if segmented(ui, &looks, &mut self.settings.look, 18.0) {
            apply_look(ui.ctx(), self.settings.look);
            self.dirty = true;
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let folder = self.settings.output_dir();
            let width = (ui.available_width() - 90.0).max(120.0);
            theme::value_field(ui, Icon::Folder, "Save location", width, &folder.display().to_string());
            if ui.add(pill("Change").small()).on_hover_text("Choose another folder for your recordings").clicked() {
                self.ask(ui.ctx(), Ask::SaveLocation);
            }
        });
    }

    /// What is seldom changed about the video. The format is in the bar at the bottom.
    fn video_settings(&mut self, ui: &mut Ui) {
        if let Some((w, h)) = self.settings.format.size() {
            ui.vertical(|ui| {
                caption(ui, "Resolution");
                ui.label(format!("{w} × {h}, set by the format {}", self.settings.format.label()));
            });
        }
        self.size_picker(ui);
        ui.vertical(|ui| {
            caption(ui, "Frames per second");
            self.dirty |= segmented(ui, &[30u32, 60].map(|f| (f, format!("  {f}  "))), &mut self.settings.fps, 18.0);
        });
        self.quality_picker(ui);
        self.graphics_picker(ui, 290.0);
    }

    fn audio_settings(&mut self, ui: &mut Ui) {
        caption(ui, "Separate audio tracks");
        self.tracks_picker(ui);
        let s = &self.settings;
        let what = match s.tracks() {
            Tracks::Off => "One track with everything.",
            Tracks::MicAndApps => "1 everything, 2 microphone, 3 apps, 4 like 1 for Windows players. When you edit, mute 1 and 4.",
            Tracks::EveryApp if s.system_audio && s.sound_from == SoundFrom::All => NO_SINGLE_APPS,
            Tracks::EveryApp => "A folder next to the video has a file for the microphone and for each app. When you edit, mute the video.",
        };
        ui.add(egui::Label::new(muted(ui, what)).wrap());
        ui.add_space(8.0);
        caption(ui, "Volume of every app, live levels and a test");
        let r = ui.add_enabled(self.listed, pill("Sound check")).on_disabled_hover_text(READING);
        if r.clicked() {
            self.check_at = r.rect.center();
            self.open_sound_check();
        }
    }

    fn open_sound_check(&mut self) {
        let cfg = SoundConfig::new(&self.settings, &self.devices, &self.apps);
        self.opening.clear();
        self.msg = Message::info("");
        self.check = Some((SoundCheck::open(cfg.clone(), self.apps.clone()), cfg));
    }

    /// The same rows as in the control window, and a test that can be listened to.
    fn sound_check(&mut self, ctx: &egui::Context) {
        let Some((mut check, known)) = self.check.take() else { return };
        let state = check.state();
        let mut done = false;
        let close = theme::dialog(ctx, "sound-check", Some(self.check_at), 24, |ui| {
            ui.set_width(420.0);
            heading(ui, "Sound check");
            let live = state.phase == CheckPhase::Live;
            let what = match state.phase {
                CheckPhase::Live => "Set the volumes, then click “Test sound” to hear how your video will sound.".to_string(),
                CheckPhase::Recording(1) => "Recording the test, 1 second left. Talk and let your apps play.".into(),
                CheckPhase::Recording(n) => format!("Recording the test, {n} seconds left. Talk and let your apps play."),
                CheckPhase::Playing => "Your test plays in a loop. Move the sliders to hear the difference.".into(),
            };
            ui.add(egui::Label::new(muted(ui, what)).wrap());
            if state.phase == CheckPhase::Playing {
                // The apps go on playing, and nobody could tell them from the test.
                ui.add(egui::Label::new(RichText::new("Pause the sound in your apps now, so that you hear only the test.").font(bold(14.0))).wrap());
            }
            if let Some(e) = state.error.as_ref().or(Some(&self.msg.text).filter(|_| self.msg.error)) {
                theme::warning(ui, e);
            }
            ui.add_space(2.0);
            let height = (ctx.content_rect().height() - 300.0).clamp(200.0, 560.0);
            theme::list(ui).max_height(height).min_scrolled_height(height).show(ui, |ui| {
                Frame::new().inner_margin(Margin { left: 6, right: 14, top: 4, bottom: 10 }).show(ui, |ui| {
                    if let Some(app) = self.sound_settings(ui, state.levels.as_ref(), live) {
                        check.open_app(app);
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let sound = self.settings.microphone_among(&self.devices).is_some() || self.settings.system_audio;
                if live {
                    let r = ui.add_enabled(sound, pill("Test sound"));
                    let r = r.on_disabled_hover_text("Switch on the microphone or PC sound first");
                    if r.on_hover_text(format!("{CHECK_SECONDS} seconds, only kept until you close this window")).clicked() {
                        check.test();
                    }
                } else if ui.add(pill(if state.phase == CheckPhase::Playing { "Stop" } else { "Cancel" })).clicked() {
                    check.stop();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| done = ui.add(pill("Done")).clicked());
            });
        });
        let cfg = SoundConfig::new(&self.settings, &self.devices, &self.apps);
        if cfg != known {
            self.dirty = true;
            if cfg.volumes != known.volumes {
                check.set_volumes(cfg.volumes.clone());
            }
            if (&cfg.microphone, cfg.system_audio, cfg.sound_from) != (&known.microphone, known.system_audio, known.sound_from) {
                check.update(cfg.clone());
            }
        }
        // Closing releases microphone and apps, and that takes a moment.
        if done || close {
            std::thread::spawn(move || drop(check));
        } else {
            self.check = Some((check, cfg));
            if ctx.input(|i| i.viewport().minimized != Some(true)) {
                ctx.request_repaint_after(Duration::from_millis(33));
            }
        }
    }

    /// Format and resolution in one menu.
    fn format_menu(&mut self, ui: &mut Ui, width: f32) {
        let before = (self.settings.format, self.settings.resolution, self.settings.fit);
        let several = self.arranged();
        let label = |f: Format| if several && f == Format::Display { "Same as displays" } else { f.label() };
        let now = before.0;
        let text = match now.size() {
            Some((w, h)) => format!("{} {}p", label(now), w.min(h)),
            None if before.1 == Resolution::Original => label(now).to_string(),
            None => format!("{}, {}", label(now), before.1.label()),
        };
        let button = ui.add(pill(&text).small().menu().width(width));
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, format!("Format and resolution: {text}")));
        theme::menu_with_room(&button, 380.0, |ui, room| {
            // Only the formats scroll, the rest stays in reach.
            let rest = if now == Format::Display || !several { 84.0 } else { 0.0 };
            theme::scroll(ui, room - rest, |ui| {
                if theme::option(ui, now == Format::Display, label(Format::Display)).clicked() {
                    self.settings.format = Format::Display;
                }
                // Vertical ones on the left, all others on the right, so that nobody has to scroll for YouTube.
                let (left, right) = Format::GROUPS.split_at(1);
                ui.columns(2, |columns| {
                    for (ui, groups) in columns.iter_mut().zip([left, right]) {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (name, list) in groups {
                            ui.add_space(8.0);
                            caption(ui, name);
                            for f in *list {
                                let mut r = theme::option(ui, now == *f, f.label());
                                if let Some((w, h)) = f.size() {
                                    r = r.on_hover_text(format!("{w} × {h}"));
                                }
                                if r.clicked() {
                                    self.settings.format = *f;
                                }
                            }
                        }
                    }
                });
            });
            if now == Format::Display {
                ui.separator();
                caption(ui, "Resolution");
                segmented(ui, &Resolution::ALL.map(|r| (r, r.label().to_string())), &mut self.settings.resolution, 13.0);
            } else if !several {
                ui.separator();
                caption(ui, "Picture");
                segmented(ui, &FITS.map(|(fit, name)| (fit, name.to_string())), &mut self.settings.fit, 13.0);
            }
        });
        button.on_hover_text("Format and resolution");
        self.dirty |= (self.settings.format, self.settings.resolution, self.settings.fit) != before;
    }

    /// Resolution, or how the display fits into the chosen format. Several displays in one video are always whole.
    fn size_picker(&mut self, ui: &mut Ui) {
        if self.settings.format != Format::Display && self.arranged() {
            return;
        }
        ui.vertical(|ui| {
            if self.settings.format == Format::Display {
                caption(ui, "Resolution");
                self.dirty |= segmented(ui, &Resolution::ALL.map(|r| (r, r.label().to_string())), &mut self.settings.resolution, 13.0);
            } else {
                caption(ui, "Picture");
                self.dirty |= segmented(ui, &FITS.map(|(f, t)| (f, t.to_string())), &mut self.settings.fit, 13.0);
            }
        });
    }

    fn quality_picker(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            caption(ui, "Quality");
            self.dirty |= segmented(ui, &Quality::ALL.map(|q| (q, q.label().to_string())), &mut self.settings.quality, 13.0);
        });
    }

    fn switch_microphone(&mut self, on: bool) {
        self.settings.mic = on;
        self.first_microphone = on && self.settings.audio.is_none();
        if self.devices_known {
            self.take_first_microphone();
        }
        self.dirty = true;
    }

    fn take_first_microphone(&mut self) {
        if std::mem::take(&mut self.first_microphone) {
            self.settings.audio = self.devices.first().cloned();
            if self.settings.audio.is_none() {
                self.msg = Message::error("No microphone found.");
            }
            self.dirty = true;
        }
    }

    fn switch_webcam(&mut self, ctx: &egui::Context, on: bool) {
        let w = &mut self.settings.webcam;
        w.on = on;
        self.first_webcam = on && w.device.is_none();
        if self.first_webcam {
            self.read_webcams(ctx);
        } else if on {
            self.webcam_hint();
        }
        self.dirty = true;
    }

    fn webcam_hint(&mut self) {
        self.msg = Message::info("Drag the webcam to move it, drag its round handle to resize it.");
    }

    /// In case one was just plugged in.
    fn read_webcams(&mut self, ctx: &egui::Context) {
        self.webcams_soon = Some(Soon::new(ctx, platform::webcams));
    }

    fn take_first_webcam(&mut self) {
        if !std::mem::take(&mut self.first_webcam) {
            return;
        }
        let w = &mut self.settings.webcam;
        w.device = self.webcams.first().cloned();
        if w.device.is_none() {
            w.on = false;
            self.msg = Message::error("No webcam found.");
        } else {
            self.webcam_hint();
        }
        self.dirty = true;
    }

    /// Microphone, PC sound and webcam, as in video calls.
    fn sources(&mut self, ui: &mut Ui) {
        let used = self.settings.microphone_among(&self.devices).cloned();
        let on = self.settings.microphone().is_some();
        let name = |d: &Option<Device>| d.as_ref().map_or("none chosen".to_string(), |d| d.name.clone());
        let mut check = None;
        let mut sound_check = |ui: &mut Ui, ready: bool, at: egui::Pos2| {
            ui.separator();
            let r = ui.add_enabled_ui(ready, |ui| theme::option(ui, false, "Sound check")).inner;
            if r.on_hover_text("Volume of every app, live levels and a test").on_disabled_hover_text(READING).clicked() {
                check = Some(at);
            }
        };

        let (switched, arrow) = theme::source(ui, Icon::Microphone, "Microphone", on, &name(&used));
        if switched {
            self.switch_microphone(!on);
        }
        theme::menu(&arrow, 270.0, |ui| {
            if device_options(ui, &mut self.settings.audio, &self.devices) {
                self.settings.mic = true;
                self.dirty = true;
            }
            if let Some(note) = self.settings.microphone_note(&self.devices) {
                ui.add(egui::Label::new(muted(ui, note)).wrap());
            }
            sound_check(ui, self.listed, arrow.rect.center());
        });

        let s = &mut self.settings;
        let (switched, arrow) = theme::source(ui, Icon::Speaker, "PC sound", s.system_audio, s.sound_from.label());
        if switched {
            s.system_audio = !s.system_audio;
            self.dirty = true;
        }
        theme::menu(&arrow, 230.0, |ui| {
            for from in SoundFrom::ALL {
                // Choosing something also switches it on, as with the microphone.
                if theme::option(ui, s.sound_from == from, from.label()).clicked() {
                    s.sound_from = from;
                    s.system_audio = true;
                    self.dirty = true;
                }
            }
            sound_check(ui, self.listed, arrow.rect.center());
        });

        let w = &self.settings.webcam;
        let on = w.on;
        let (switched, arrow) = theme::source(ui, Icon::Webcam, "Webcam", on, &name(&w.device));
        if switched {
            self.switch_webcam(ui.ctx(), !on);
        }
        if arrow.clicked() {
            self.read_webcams(ui.ctx());
        }
        let w = &mut self.settings.webcam;
        let (mut outline, mirror) = (w.outline, w.mirror);
        theme::menu(&arrow, 270.0, |ui| {
            self.dirty |= device_options(ui, &mut w.device, &self.webcams);
            ui.separator();
            caption(ui, "Shape");
            for o in Outline::ALL {
                if theme::option(ui, outline == o, o.label()).clicked() {
                    outline = o;
                }
            }
            ui.separator();
            theme::switch_row(ui, &mut w.mirror, "Mirror");
        });
        self.dirty |= w.mirror != mirror;
        self.set_outline(outline);

        if let Some(at) = check {
            self.check_at = at;
            self.open_sound_check();
        }
    }

    fn microphone_picker(&mut self, ui: &mut Ui, width: f32) {
        ui.vertical(|ui| {
            caption(ui, "Microphone");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mut on = self.settings.microphone().is_some();
                if switch(ui, &mut on, "Record microphone") {
                    self.switch_microphone(on);
                }
                let used = self.settings.microphone_among(&self.devices).cloned();
                if device_menu(ui, "Microphone device", width, &mut self.settings.audio, used, &self.devices) {
                    self.settings.mic = true;
                    self.dirty = true;
                }
            });
        });
    }

    /// For the control window. In the main window it is one of the `sources`.
    fn webcam_picker(&mut self, ui: &mut Ui, width: f32) {
        ui.vertical(|ui| {
            caption(ui, "Webcam");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mut on = self.settings.webcam.on;
                if switch(ui, &mut on, "Show webcam") {
                    self.switch_webcam(ui.ctx(), on);
                }
                let w = &mut self.settings.webcam;
                self.dirty |= device_menu(ui, "Webcam device", width, &mut w.device, None, &self.webcams);
            });
            let mut outline = self.settings.webcam.outline;
            segmented(ui, &Outline::ALL.map(|o| (o, o.label().to_string())), &mut outline, 14.0);
            self.set_outline(outline);
            self.dirty |= theme::switch_row(ui, &mut self.settings.webcam.mirror, "Mirror webcam");
        });
    }

    /// Takes over another shape, the middle of the webcam stays where it is.
    fn set_outline(&mut self, to: Outline) {
        if to != self.settings.webcam.outline {
            let displays = if self.session.is_some() { self.staged.clone() } else { self.chosen() };
            self.settings.set_outline(to, self.camera_aspect, &displays);
            self.dirty = true;
        }
    }

    /// Which graphics card records. Only there if there is a choice.
    fn graphics_picker(&mut self, ui: &mut Ui, width: f32) {
        if self.cards.len() < 2 {
            return;
        }
        ui.vertical(|ui| {
            caption(ui, "Graphics card");
            let now = self.settings.graphics.clone().filter(|g| self.cards.contains(g));
            let automatic = format!("Automatic: {}", self.cards[0]);
            let mut chosen = now.clone();
            // The maker is enough on the button, unless both cards have the same.
            let maker = |name: &str| name.split(' ').next().unwrap_or_default().to_string();
            let short = |name: &String| if self.cards.iter().filter(|c| maker(c) == maker(name)).count() > 1 { name.clone() } else { maker(name) };
            let text = now.as_ref().map_or("Automatic".to_string(), short);
            ui.horizontal(|ui| {
                theme::select(ui, "Graphics card", width, 290.0, &text, |ui| {
                    if theme::option(ui, now.is_none(), &automatic).clicked() {
                        chosen = None;
                    }
                    for card in &self.cards {
                        if theme::option(ui, now.as_ref() == Some(card), card).clicked() {
                            chosen = Some(card.clone());
                        }
                    }
                })
                .on_hover_text(format!("Records and writes the video. Now: {}", now.as_ref().unwrap_or(&self.cards[0])));
            });
            if chosen != now {
                self.settings.graphics = chosen;
                self.dirty = true;
            }
        });
    }

    /// Opens, switches or closes the webcam for the preview and fetches new pictures.
    fn update_camera(&mut self, ctx: &egui::Context) {
        let wanted = self.settings.webcam.device.as_ref().filter(|_| self.settings.webcam.on);
        if self.starting.is_some() {
            return;
        }
        if self.camera.as_ref().map(|c| &c.device) != wanted.map(|d| &d.id) {
            // Closing one takes a moment.
            let old = self.camera.take().and_then(|c| c.camera);
            std::thread::spawn(move || drop(old));
            self.camera = wanted.map(|d| LiveCamera { device: d.id.clone(), camera: Some(Camera::open(d)), tex: None, number: 0, reported: false });
        }
        let Some(c) = &mut self.camera else { return };
        let Some(camera) = &c.camera else { return };
        if let Some(e) = camera.error() {
            c.tex = None;
            if !std::mem::replace(&mut c.reported, true) {
                self.msg = Message::error(e);
            }
            return;
        }
        if let Some(f) = camera.frame()
            && f.number != c.number
        {
            c.number = f.number;
            self.camera_aspect = f.w as f32 / f.h as f32;
            // Every few pixels are enough for the small preview.
            let step = (f.w / 480).max(1);
            let (w, h) = (f.w / step, f.h / step);
            let mut px = Vec::with_capacity(w * h);
            for y in 0..h {
                let line = &f.bgra[y * step * f.w * 4..][..f.w * 4];
                px.extend((0..w).map(|x| {
                    let p = &line[x * step * 4..][..4];
                    Color32::from_rgb(p[2], p[1], p[0])
                }));
            }
            let img = ColorImage::new([w, h], px);
            match &mut c.tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => c.tex = Some(ctx.load_texture("webcam", img, TextureOptions::LINEAR)),
            }
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                AppEvent::List(list) => {
                    self.listed = true;
                    self.apps = list;
                    // Both count places in the list before.
                    self.live.clear();
                    self.opens.clear();
                    self.look_again();
                    for a in &mut self.apps {
                        if let Some(c) = self.settings.choices.get(&a.id) {
                            a.choice = *c;
                        }
                    }
                    self.icons = vec![None; self.apps.len()];
                    self.sort();
                }
                AppEvent::Icon(i, img) => {
                    if i < self.apps.len() {
                        let ci = ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.rgba);
                        let opts = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
                        self.icons[i] = Some(ctx.load_texture(format!("icon{i}"), ci, opts));
                        self.apps[i].icon = Some(img);
                        // A recording that began right after the start of the program still waits for it.
                        self.dirty |= self.session.is_some() && self.apps[i].selected();
                    }
                }
                AppEvent::Finished => self.loading = false,
            }
        }
    }

    fn reload_apps(&mut self, ctx: &egui::Context) {
        self.loading = true;
        self.listed = false;
        self.events = platform::load_apps(self.settings.extra.clone(), ctx.clone());
    }

    /// Several displays are in one video, so they are arranged instead of filling it.
    fn arranged(&self) -> bool {
        self.settings.files == Files::OneVideo && self.settings.chosen_displays(&self.monitors).len() > 1
    }

    /// The chosen displays; the main one is the first if it is among them.
    fn chosen(&self) -> Vec<MonitorInfo> {
        self.settings.chosen_displays(&self.monitors).into_iter().map(|i| self.monitors[i].clone()).collect()
    }

    /// Notices displays that were plugged in, unplugged or changed in the Windows settings.
    fn take_monitors(&mut self, list: Vec<MonitorInfo>) {
        // While Windows switches over there may be none at all for a moment.
        if list.is_empty() || list == self.monitors {
            return;
        }
        self.monitors = list;
        self.settings.adopt_displays(&self.monitors);
        self.displays_changed();
    }

    /// Looks every second which displays and microphones are connected.
    fn look_around(&mut self, ctx: &egui::Context) {
        if self.around.is_some() || self.around_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.around_at = Instant::now();
        let known = (self.monitors.clone(), self.devices.clone());
        self.around = Some(Soon::quiet(ctx, move || {
            let now = (platform::monitors(), platform::audio_devices());
            let new = now != known;
            (now, new)
        }));
    }

    /// Takes over what other threads have finished meanwhile.
    fn collect(&mut self, ctx: &egui::Context) {
        if let Some((monitors, devices)) = Soon::take(&mut self.around) {
            self.take_monitors(monitors);
            self.devices = devices;
            self.devices_known = true;
            self.take_first_microphone();
        }
        if let Some(list) = Soon::take(&mut self.webcams_soon) {
            self.webcams = list;
            self.take_first_webcam();
        }
        if let Some(list) = Soon::take(&mut self.cards_soon) {
            self.cards = list;
        }
        if let Some((what, soon)) = &mut self.asking {
            let (what, answer) = (*what, Soon::take(soon));
            if soon.is_none() {
                self.asking = None;
            }
            if let Some(Some(path)) = answer {
                self.answered(ctx, what, path);
            }
        }
    }

    /// Opens a file dialog. The window goes on moving meanwhile, but Windows gives it no clicks.
    fn ask(&mut self, ctx: &egui::Context, what: Ask) {
        if self.asking.is_some() || self.starting.is_some() {
            return;
        }
        let d = self.file_dialog.clone();
        let folder = self.settings.output_dir();
        let soon = Soon::new(ctx, move || match what {
            Ask::SaveLocation => d.set_title("Choose save location").set_directory(folder).pick_folder(),
            Ask::Program => d.set_title("Choose program").add_filter("Programs", &["exe"]).pick_file(),
            Ask::Wallpaper => d.set_title("Choose wallpaper").add_filter("Images", &["jpg", "jpeg", "png", "webp", "bmp"]).pick_file(),
        });
        self.asking = Some((what, Some(soon)));
    }

    fn answered(&mut self, ctx: &egui::Context, what: Ask, path: PathBuf) {
        match what {
            Ask::SaveLocation => self.settings.folder = Some(path),
            Ask::Wallpaper => return self.set_wallpaper(Wallpaper::File(path)),
            Ask::Program if self.settings.extra.contains(&path) => return,
            Ask::Program => {
                self.settings.extra.push(path);
                self.reload_apps(ctx);
            }
        }
        self.dirty = true;
    }

    /// The open windows have to be read again, what is on its way does not fit any more.
    fn look_again(&mut self) {
        (self.live_at, self.live_soon) = (None, None);
    }

    fn displays_changed(&mut self) {
        self.look_again();
        self.dirty = true;
    }

    fn set_wallpaper(&mut self, wp: Wallpaper) {
        if self.settings.wallpaper != wp {
            self.settings.wallpaper = wp;
            self.dirty = true;
        }
    }

    fn scenery_key(&self) -> SceneryKey {
        let of = |v: &Video| (!v.layout.covers()).then_some((v.layout.out, v.displays[0]));
        SceneryKey {
            wallpaper: self.settings.wallpaper.clone(),
            displays: self.staged.iter().map(|m| (m.w as u32, m.h as u32)).collect(),
            backgrounds: self.settings.videos(&self.staged).iter().map(of).collect(),
        }
    }

    /// Everything a recording needs, from the current settings and `scenery`.
    fn config(&self, output: Vec<PathBuf>) -> Result<SessionConfig, String> {
        let s = &self.settings;
        if self.staged.is_empty() {
            return Err("No display found.".into());
        }
        let mut videos = s.videos(&self.staged);
        let scenery = self.scenery.as_ref().ok_or("The wallpaper is missing.")?;
        for (v, background) in videos.iter_mut().zip(&scenery.backgrounds) {
            v.background = background.clone();
        }
        Ok(SessionConfig {
            videos,
            sound: SoundConfig::new(s, &self.devices, &self.apps),
            separate_tracks: s.tracks() == Tracks::MicAndApps,
            every_app: s.tracks() == Tracks::EveryApp,
            graphics: s.graphics.clone(),
            shortcuts: Command::ALL.into_iter().filter_map(|c| s.shortcuts.get(c).map(|k| (c, k, shortcut_text(&k)))).collect(),
            webcam: s.webcam.clone(),
            label_dark: scenery.dark,
            label_shadow: wallpaper::lively(&scenery.of.wallpaper),
            apps: self.apps.clone(),
            taskbar: s.taskbar,
            dark_taskbar: s.dark_taskbar,
            cursor: s.cursor,
            hide_notifications: s.hide_notifications,
            fps: s.fps,
            places: s.places.clone(),
            areas: s.areas.clone(),
            output,
            displays: self
                .staged
                .iter()
                .zip(&scenery.images)
                .map(|(m, image)| StageDisplay { monitor: m.clone(), wallpaper: image.clone(), gone: false })
                .collect(),
        })
    }

    fn load(&self) -> Load {
        (self.settings.videos(&self.chosen()).iter().map(|v| v.spec).collect(), self.settings.graphics.clone())
    }

    /// Whether the graphics card can write all files at the same time. If this is not known yet, it is tried
    /// out in the background and `follow_trial` starts the recording.
    fn can_write(&mut self, ctx: &egui::Context) -> bool {
        let load = self.load();
        let count = load.0.len();
        if count < 2 || self.writable.as_ref() == Some(&load) {
            return true;
        }
        if self.trial.is_none() {
            self.msg = Message::info(format!("Checking whether your graphics card can write {} videos at once…", count));
            let (specs, card) = load.clone();
            self.trial = Some((load, Some(Soon::new(ctx, move || platform::try_writing(&specs, card.as_deref())))));
        }
        false
    }

    fn follow_trial(&mut self, ctx: &egui::Context) {
        let Some((load, soon)) = &mut self.trial else { return };
        let result = match Soon::take(soon) {
            None if soon.is_some() => return,
            answer => answer.unwrap_or(Trial::TooMany),
        };
        let load = load.clone();
        self.trial = None;
        self.msg = Message::info("");
        // Something was changed or opened meanwhile, so nobody waits for the start any more.
        let waiting = load == self.load() && !theme::covered(ctx);
        if result == Trial::Works {
            self.writable = Some(load);
            if waiting {
                self.start(ctx, true);
            }
        } else if waiting {
            let text = match result {
                Trial::TooMany => format!("Your graphics card cannot write {} videos at once. Choose fewer displays.", load.0.len()),
                _ => format!("Your graphics card is too slow for {} videos of this size. Try a lower resolution or 30 fps.", load.0.len()),
            };
            self.msg = Message { refused: Some(load), ..Message::error(text) };
        }
    }

    /// Prepares a recording in the background; `begin` goes on when everything is there.
    fn start(&mut self, ctx: &egui::Context, record: bool) {
        if self.starting.is_some() || self.asking.is_some() {
            return;
        }
        self.staged = self.chosen();
        if self.staged.is_empty() {
            self.msg = Message::error("No display found.");
            return;
        }
        if self.settings.webcam.on && self.settings.webcam.device.is_none() {
            self.msg = Message::error("Choose a webcam or switch it off.");
            return;
        }
        if record && !self.can_write(ctx) {
            return;
        }
        // The recording needs the webcam, the microphone and the apps for itself.
        let used = (self.camera.as_mut().and_then(|c| c.camera.take()), self.check.take());
        let (key, microphone) = (self.scenery_key(), self.settings.microphone().is_some());
        self.starting = Some(Soon::new(ctx, move || {
            // Returns only after they are free.
            drop(used);
            Fresh { record, monitors: platform::monitors(), devices: microphone.then(platform::audio_devices), scenery: key.make() }
        }));
    }

    fn follow_start(&mut self, ctx: &egui::Context) {
        let Some(fresh) = Soon::take(&mut self.starting) else { return };
        self.take_monitors(fresh.monitors);
        if let Some(list) = fresh.devices {
            (self.devices, self.devices_known, self.around) = (list, true, None);
        }
        self.staged = self.chosen();
        match fresh.scenery {
            // A display, the format or the wallpaper was changed meanwhile.
            Ok(s) if s.of != self.scenery_key() => self.start(ctx, fresh.record),
            Ok(s) => {
                self.scenery = Some(s);
                self.begin(ctx, fresh.record);
            }
            Err(e) => {
                self.camera = None;
                self.msg = Message::error(e);
            }
        }
    }

    fn begin(&mut self, ctx: &egui::Context, record: bool) {
        let Some(m) = self.staged.first().cloned() else { return };
        let names: Vec<&str> = match self.settings.files {
            Files::PerDisplay if self.staged.len() > 1 => self.staged.iter().map(|m| m.name.as_str()).collect(),
            _ => Vec::new(),
        };
        let output = if record { self.settings.next_output(&names) } else { Ok(Vec::new()) };
        self.camera = None;
        let cfg = match output.and_then(|o| self.config(o)) {
            Ok(c) => c,
            Err(e) => {
                self.msg = Message::error(e);
                return;
            }
        };
        self.thumbs.clear();
        self.look_again();
        self.around = None;
        self.recording = record;
        self.volumes = cfg.sound.volumes.clone();
        self.before = Some((self.settings.clone(), self.apps.iter().map(|a| a.choice).collect()));
        self.page = Page::Apps;
        self.opening.clear();
        self.search.clear();
        // Without any microphone the control window says so all the time, another one is mentioned at the sound.
        let silent = record && self.settings.microphone().is_some() && cfg.sound.microphone.is_none();
        self.msg = self.settings.microphone_note(&self.devices).filter(|_| silent).map_or(Message::info(""), Message::error);

        // The main window becomes the control window, which does not appear in the video.
        let ppp = ctx.pixels_per_point();
        let (size, pos, max) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.inner_rect.map_or(vec2(1360.0, 880.0), |r| r.size()),
                v.outer_rect.map_or(pos2(60.0, 60.0), |r| r.min) * ppp,
                v.maximized.unwrap_or(false),
            )
        });
        self.restore = Some((size, pos, max));
        platform::exclude_from_capture(true);
        let webcam = cfg.webcam.on.then(|| {
            let [x, y, w, h] = cfg.webcam_rect(self.camera_aspect).map(|v| v as f32);
            Rect::from_min_size(pos2(x, y), vec2(w, h))
        });
        let other = self.monitors.iter().find(|x| self.staged.iter().all(|s| s.id != x.id));
        // The display it was dragged to may be gone by now.
        let reachable = |p: egui::Pos2| self.monitors.iter().any(|m| display_rect(m).contains(p + vec2(40.0, 20.0)));
        self.control_placed = match &self.control_at {
            Some((ids, p)) if self.staged.iter().map(|m| &m.id).eq(ids) && reachable(*p) => *p,
            _ => control_place(&m, other, self.settings.taskbar, webcam),
        };
        for c in [
            ViewportCommand::Maximized(false),
            ViewportCommand::EnableButtons { close: true, minimized: true, maximize: false },
            ViewportCommand::MinInnerSize(vec2(CONTROL.x, 440.0)),
            ViewportCommand::MaxInnerSize(vec2(640.0, 1200.0)),
            ViewportCommand::InnerSize(vec2(CONTROL.x, control_height(other.unwrap_or(&m)))),
            ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop),
            ViewportCommand::OuterPosition(self.control_placed / ppp),
        ] {
            ctx.send_viewport_cmd(c);
        }
        self.leaving = false;
        self.session = Some(Session::start(cfg, ctx.clone()));
    }

    fn finish(&mut self, ctx: &egui::Context, result: Result<Saved, String>) {
        let areas = self.session.as_ref().map(|s| s.areas().areas);
        let webcam = self.session.take().map(|s| s.webcam());
        if let Some((settings, choices)) = self.before.take() {
            self.settings = settings;
            for (a, c) in self.apps.iter_mut().zip(choices) {
                a.choice = c;
            }
        }
        // Keep the place the webcam was dragged to, but not the shape: the middle stays where it is.
        if let Some(w) = webcam {
            let old = self.settings.webcam.clone();
            self.settings.webcam = Webcam { on: old.on, device: old.device.clone(), mirror: old.mirror, ..w };
            self.settings.set_outline(old.outline, self.camera_aspect, &self.staged);
            self.dirty |= self.settings.webcam != old;
        }
        // Areas are kept after a recording too: whoever covers something then wants it covered the next time.
        let mut changed = false;
        if let Some(a) = areas.filter(|a| *a != self.settings.areas) {
            self.settings.areas = a;
            changed = true;
        }
        self.dirty |= changed;
        (self.scenery, self.scenery_soon) = (None, None);
        self.search.clear();
        self.msg = match result {
            Ok(saved) if saved.files.is_empty() => {
                changed |= self.settings.take_places(&saved.places);
                self.dirty |= changed;
                // Only what the next recording really uses: hidden apps and missing displays keep their places as well.
                let usable = |a: &&AppEntry| {
                    let on = |p: &WindowPlace| self.staged.iter().any(|m| m.id == p.display);
                    a.selected() && self.settings.places.get(&a.id).is_some_and(|l| l.iter().any(on))
                };
                let covers = |a: &&Area| match &a.home {
                    AreaHome::App { id, .. } => self.apps.iter().any(|a| a.id == *id && a.selected()),
                    AreaHome::Display(p) => self.staged.iter().any(|m| m.id == p.display),
                };
                let areas = self.settings.areas.iter().filter(covers).count();
                Message::info(setup_message(self.apps.iter().filter(usable).count(), areas, changed))
            }
            Ok(Saved { mut files, note, .. }) => {
                let names: Vec<_> = files.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy()).collect();
                let folder = audio_folder(&files);
                let side = if side_files(&files[0]).iter().all(|f| f.exists()) {
                    ", microphone and apps as .m4a files next to it".to_string()
                } else if folder.exists() {
                    format!(", audio files in the folder {}", folder.file_name().unwrap_or_default().to_string_lossy())
                } else {
                    String::new()
                };
                let text = match &names[..] {
                    [one] => format!("Saved: {one}{side}"),
                    [first, rest @ ..] => format!("Saved {} videos: {first} and {} more{side}", names.len(), rest.len()),
                    [] => String::new(),
                };
                let text = [Some(text), note].into_iter().flatten().collect::<Vec<_>>().join(". ");
                Message { file: Some(files.swap_remove(0)), ..Message::info(text) }
            }
            Err(e) => Message::error(e),
        };
        self.saved = self.msg.file.is_some().then(Instant::now);
        self.countdown = None;
        platform::exclude_from_capture(false);
        let ppp = ctx.pixels_per_point();
        if let Some(r) = ctx.input(|i| i.viewport().outer_rect.filter(|_| i.viewport().minimized != Some(true))) {
            let at = r.min * ppp;
            if (at - self.control_placed).length() > 4.0 {
                self.control_at = Some((self.staged.iter().map(|m| m.id.clone()).collect(), at));
            }
        }
        let (size, pos, max) = self.restore.take().unwrap_or((vec2(1360.0, 880.0), pos2(60.0, 60.0), false));
        for c in [
            ViewportCommand::WindowLevel(egui::WindowLevel::Normal),
            ViewportCommand::EnableButtons { close: true, minimized: true, maximize: true },
            ViewportCommand::MaxInnerSize(Vec2::INFINITY),
            ViewportCommand::MinInnerSize(MAIN),
            ViewportCommand::InnerSize(size),
            ViewportCommand::OuterPosition(pos / ppp),
            ViewportCommand::Maximized(max),
            ViewportCommand::Focus,
        ] {
            ctx.send_viewport_cmd(c);
        }
        self.look_again();
    }

    /// Another wallpaper during a recording. The old one stays until the new one is drawn.
    fn update_scenery(&mut self, ctx: &egui::Context) {
        let wanted = &self.settings.wallpaper;
        let Some(now) = self.scenery.as_ref().map(|s| &s.of.wallpaper) else { return };
        if wanted == now {
            self.scenery_soon = None;
            return;
        }
        if self.scenery_soon.as_ref().is_none_or(|s| s.0 != *wanted) {
            let key = self.scenery_key();
            self.scenery_soon = Some((key.wallpaper.clone(), Some(Soon::new(ctx, move || key.make()))));
        }
        let Some((_, soon)) = &mut self.scenery_soon else { return };
        match Soon::take(soon) {
            None if soon.is_some() => {}
            Some(Ok(s)) => (self.scenery, self.scenery_soon, self.dirty) = (Some(s), None, true),
            answer => {
                self.settings.wallpaper = now.clone();
                self.scenery_soon = None;
                self.msg = Message::error(answer.and_then(|a| a.err()).unwrap_or("Cannot open image.".into()));
            }
        }
    }

    /// Passes on what was changed in the control window.
    fn update_session(&mut self, shown: &Webcam) {
        if self.settings.webcam != *shown
            && let Some(s) = &mut self.session
        {
            s.set_webcam(self.settings.webcam.clone());
        }
        let volumes = Volumes::new(&self.settings, &self.apps);
        if self.volumes != volumes
            && let Some(s) = &mut self.session
        {
            s.set_volumes(volumes.clone());
            self.volumes = volumes;
        }
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        match self.config(Vec::new()) {
            Ok(cfg) => {
                if let Some(s) = &mut self.session {
                    s.update(cfg);
                }
            }
            Err(e) => self.msg = Message::error(e),
        }
    }

    /// Share of the countdown that has passed.
    fn counted(&mut self, ctx: &egui::Context, left: u32) -> f32 {
        let since = match self.countdown {
            Some((n, t)) if n == left => t,
            _ => {
                let now = Instant::now();
                self.countdown = Some((left, now));
                now
            }
        };
        let mut done = 3.0 - left as f32;
        if theme::animated(ctx) {
            done += since.elapsed().as_secs_f32().min(1.0);
            ctx.request_repaint();
        }
        done / 3.0
    }

    /// The window while recording: duration, pause, stop, apps and settings.
    fn control(&mut self, ctx: &egui::Context, state: &SessionState) {
        let busy = !matches!(state, SessionState::Countdown(_) | SessionState::Running { .. });
        let ground = palette_of(ctx).ground;
        let frame = Frame::new().fill(ground).inner_margin(Margin { left: 20, right: 20, top: 14, bottom: 2 });
        egui::TopBottomPanel::top("control-state").frame(frame).show_separator_line(false).show(ctx, |ui| {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
            let c = palette(ui);
            // The buttons first, the rest gets what they leave free.
            let running = match state {
                SessionState::Running { paused, .. } if self.recording => Some(*paused),
                _ => None,
            };
            let width = if running.is_some() { 2.0 * 58.0 + 14.0 } else { 58.0 };
            let place = Rect::from_min_max(pos2(row.right() - width, row.top()), row.max);
            let mut buttons = ui.new_child(UiBuilder::new().max_rect(place).id_salt("buttons").layout(Layout::left_to_right(Align::Center)));
            buttons.spacing_mut().item_spacing.x = 0.0;
            let keys = |c: Command| self.settings.shortcuts.get(c).map(|k| shortcut_text(&k));
            let hint = |r: egui::Response, c: Command| if let Some(k) = keys(c) { r.on_hover_text(k) } else { r };
            let button = |ui: &mut Ui, r: theme::Round<'_>| {
                ui.allocate_ui_with_layout(vec2(58.0, row.height()), Layout::top_down(Align::Center), |ui| {
                    ui.add_space((row.height() - 76.0) / 2.0);
                    ui.add_enabled(!busy, r)
                })
                .inner
            };
            if let Some(paused) = running {
                let (icon, text) = if paused { (Icon::Play, "Resume") } else { (Icon::Pause, "Pause") };
                let pause = button(&mut buttons, round(icon, text, 52.0).below()).on_disabled_hover_text("Your video is being saved");
                if hint(pause, Command::Pause).clicked()
                    && let Some(s) = &mut self.session
                {
                    s.toggle_pause();
                }
                buttons.add_space(14.0);
            }
            let stop = if self.recording { round(Icon::Stop, "Stop", 52.0).red() } else { round(Icon::Check, "Done", 52.0) }.below();
            let stop = button(&mut buttons, stop).on_disabled_hover_text(if self.recording { "Your video is being saved" } else { "Your desktop is being restored" });
            if hint(stop, Command::Stop).clicked()
                && let Some(s) = &mut self.session
            {
                s.stop();
            }

            let center = pos2(row.left() + 46.0, row.center().y);
            // One turn is the countdown or a minute of the video.
            let (share, sign, color) = match state {
                _ if !self.recording => (0.0, Icon::Display, c.ink),
                SessionState::Countdown(n) => (self.counted(ctx, *n), Icon::Record, c.accent),
                SessionState::Running { seconds, paused: false, .. } => ((seconds % 60) as f32 / 60.0, Icon::Record, c.accent),
                SessionState::Running { seconds, .. } => ((seconds % 60) as f32 / 60.0, Icon::Pause, c.ink),
                _ => (1.0, Icon::Record, c.muted),
            };
            let middle = theme::dial(ui.painter(), center, 44.0, share, self.recording && matches!(state, SessionState::Running { .. }));
            theme::icon(ui.painter(), sign, middle.center(), 26.0, color);

            let left = center.x + 44.0 + 16.0;
            let place = Rect::from_min_max(pos2(left, row.top()), pos2(place.left().max(left + 60.0), row.bottom()));
            // Small text above or below the large one; together they are one line for screen readers.
            let (above, big, size, below) = match state {
                _ if !self.recording => ("Set up desktop", if busy { "Closing" } else { "Not recording" }.into(), 26.0, ""),
                SessionState::Countdown(n) => ("Starting in", n.to_string(), 44.0, ""),
                SessionState::Running { seconds, paused, .. } => {
                    let size = if *seconds >= 3600 { 33.0 } else { 42.0 };
                    ("", time_text(*seconds), size, if *paused { "paused" } else { "" })
                }
                _ => ("", "Saving".into(), 28.0, ""),
            };
            let mut text = ui.new_child(UiBuilder::new().max_rect(place).id_salt("time").layout(Layout::top_down(Align::Min)));
            text.spacing_mut().item_spacing.y = 0.0;
            let big = text.painter().layout_no_wrap(big, heavy(size), c.ink);
            let small = 17.0 * (!above.is_empty() || !below.is_empty()) as u8 as f32;
            text.add_space((row.height() - big.size().y - small) / 2.0);
            if !above.is_empty() {
                text.label(muted(&text, above));
            }
            text.label(big);
            if !below.is_empty() {
                text.label(muted(&text, below));
            }

            let note = if let SessionState::Running { note, .. } = state { note.clone() } else { None };
            let error = Some(&self.msg.text).filter(|_| self.msg.error).cloned();
            if let Some(text) = note.or(error) {
                theme::warning(ui, &text);
            }
        });
        let frame = Frame::new().fill(ground).inner_margin(Margin { left: 24, right: 24, top: 0, bottom: 10 });
        egui::TopBottomPanel::bottom("control-hint").frame(frame).show_separator_line(false).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            caption(ui, if self.recording {
                "Not in the video. Only blur areas are kept after the recording."
            } else {
                "“Done” saves places and blur areas, but no other changes."
            });
            let keys = |c: Command| self.settings.shortcuts.get(c).map(|k| shortcut_text(&k));
            if let Some(k) = keys(Command::Window) {
                caption(ui, &format!("Hide or show it: {k}"));
            } else if let Some(k) = keys(Command::Stop) {
                caption(ui, &format!("{}: {k}", if self.recording { "Stop" } else { "Done" }));
            }
        });
        egui::CentralPanel::default().frame(Frame::new().fill(ground)).show(ctx, |ui| {
            let card = ui.max_rect().shrink2(vec2(14.0, 16.0));
            theme::raised(ui.painter(), card, theme::CARD, Height::Card, ground);
            let ui = &mut theme::inside(ui, card, vec2(16.0, 14.0), "control");
            ui.set_clip_rect(card);
            if busy {
                ui.disable();
            }
            let mut pages = vec![
                (Page::Apps, Icon::Apps, "Apps"),
                (Page::Sound, Icon::Speaker, "Sound"),
                (Page::Blur, Icon::Blur, "Blur"),
                (Page::Settings, Icon::Gear, "Settings"),
            ];
            pages.retain(|p| self.recording || p.0 != Page::Sound);
            theme::tabs(ui, &pages, &mut self.page, 10.0);
            // While setting up they can always be changed on the screen, during a recording only on their page.
            let edit = !self.recording || self.page == Page::Blur;
            if let Some(s) = &mut self.session
                && s.areas().editing != edit
            {
                s.area(AreaCommand::Edit(edit));
            }
            ui.add_space(2.0);
            match self.page {
                Page::Apps => self.app_list(ui),
                page => {
                    theme::list(ui).id_salt(page as u8).auto_shrink([false, false]).show(ui, |ui| {
                        // Room for the shadows, the list cuts them off otherwise.
                        Frame::new().inner_margin(Margin { left: 6, right: 14, top: 4, bottom: 10 }).show(ui, |ui| match page {
                            Page::Sound => {
                                let running = matches!(state, SessionState::Running { paused: false, .. });
                                let levels = self.session.as_ref().filter(|_| running).and_then(|s| s.levels());
                                if let Some(app) = self.sound_settings(ui, levels.as_ref(), true)
                                    && let Some(s) = &mut self.session
                                {
                                    s.open_app(app);
                                }
                                ui.separator();
                                caption(ui, "Separate audio tracks");
                                theme::group(ui, false, "Cannot change during a recording", |ui| self.tracks_picker(ui));
                                ui.label(muted(ui, "Cannot change during a recording"));
                                if self.settings.tracks() == Tracks::EveryApp
                                    && self.settings.system_audio
                                    && (self.settings.sound_from == SoundFrom::All || levels.as_ref().is_some_and(|l| l.all_sound))
                                {
                                    ui.add(egui::Label::new(muted(ui, NO_SINGLE_APPS)).wrap());
                                }
                                if running && ctx.input(|i| i.viewport().minimized != Some(true)) {
                                    ctx.request_repaint_after(Duration::from_millis(33));
                                }
                            }
                            Page::Blur => self.blur_settings(ui),
                            _ => self.control_settings(ui),
                        });
                    });
                }
            }
        });
    }

    /// After a click on the X: the recording goes on until "Stop and save" is clicked.
    fn ask_to_stop(&mut self, ctx: &egui::Context, state: &SessionState) {
        self.leaving &= matches!(state, SessionState::Countdown(_) | SessionState::Running { .. });
        if !self.leaving {
            return;
        }
        let mut stop = false;
        let close = theme::dialog(ctx, "stop", None, 24, |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new("Stop and save?").font(bold(16.0)));
            ui.label(muted(ui, "Your recording is still running."));
            ui.add_space(4.0);
            answers(ui, |ui| {
                if ui.add(pill("Keep recording")).clicked() {
                    self.leaving = false;
                }
                stop = ui.add(pill("Stop and save")).clicked();
            });
        });
        if stop && let Some(s) = &mut self.session {
            s.stop();
        }
        self.leaving &= !stop && !close;
    }

    /// Ctrl+F searches the apps, Ctrl+S saves the template, Ctrl+Comma opens the settings.
    fn keys(&mut self, ctx: &egui::Context) {
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key));
        if self.floating || self.starting.is_some() {
            return;
        }
        if pressed(egui::Key::F) {
            (self.side, self.page, self.focus_search) = (Side::Apps, Page::Apps, true);
        }
        if self.session.is_some() {
            return;
        }
        if pressed(egui::Key::Comma) {
            self.open_settings();
        } else if pressed(egui::Key::S) {
            match self.settings.template.clone().filter(|n| self.settings.templates.contains_key(n)) {
                Some(name) => self.save_template(name),
                None => (self.save_as, self.focus_name) = (Some(String::new()), true),
            }
        }
    }

    /// Parts of the screen that nobody may see in the video.
    fn blur_settings(&mut self, ui: &mut Ui) {
        let Some(board) = self.session.as_ref().map(|s| s.areas()) else { return };
        let mut commands = Vec::new();
        if board.drawing.is_some() {
            ui.horizontal(|ui| {
                if ui.add(pill("Cancel").small()).clicked() {
                    commands.push(AreaCommand::Cancel);
                }
                ui.label(muted(ui, "Drag over a private area"));
            });
        } else {
            ui.horizontal(|ui| {
                let add = ui.add(pill("Add area").small()).on_hover_text("Then drag over what nobody may see. Esc cancels.");
                if add.clicked() {
                    // Without a mouse there is nothing to draw with.
                    let keys = ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
                    commands.push(if keys { AreaCommand::Middle(self.cover) } else { AreaCommand::Draw(self.cover) });
                }
                segmented(ui, &Cover::ALL.map(|c| (c, c.label().to_string())), &mut self.cover, 14.0);
            });
        }
        ui.add(egui::Label::new(muted(ui, "Use Solid for passwords and account numbers.")).wrap());
        if board.invisible {
            theme::warning(ui, "Windows cannot show the areas on your screen. They are covered in the video.");
        }
        ui.add_space(4.0);
        let name = |a: &Area| match &a.home {
            AreaHome::App { id, .. } => match self.apps.iter().position(|a| a.id == *id) {
                Some(i) => (self.apps[i].name.clone(), Some(i)),
                None => ("Removed app".into(), None),
            },
            AreaHome::Display(p) => (self.monitors.iter().find(|m| m.id == p.display).map_or("Missing display".into(), |m| m.name.clone()), None),
        };
        for (i, a) in board.areas.iter().enumerate() {
            let (name, app) = name(a);
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let width = (ui.available_width() - 172.0).max(90.0);
                    let r = theme::tile(ui, vec2(width, 40.0), board.picked == Some(i), &format!("{name}, area {}", i + 1));
                    let mut inner = theme::inside(ui, r.rect.with_max_x(r.rect.right() - 24.0), vec2(9.0, 0.0), "name");
                    inner.horizontal_centered(|ui| {
                        if let Some(app) = app {
                            app_icon(ui, self.icons[app].as_ref());
                        }
                        ui.add(egui::Label::new(&name).truncate().selectable(false).sense(Sense::empty()));
                    });
                    if r.clicked() || r.gained_focus() {
                        commands.push(AreaCommand::Pick(Some(i)));
                    }
                    if r.has_focus() {
                        let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                        ui.memory_mut(|m| m.set_focus_lock_filter(r.id, arrows));
                        commands.extend(area_keys(ui, i));
                    }
                    let mut cover = a.cover;
                    if segmented(ui, &Cover::ALL.map(|c| (c, c.label().to_string())), &mut cover, 9.0) {
                        commands.push(AreaCommand::Cover(i, cover));
                    }
                    if ui.add(round(Icon::Delete, "Delete area", 32.0).quiet()).on_hover_text("Delete area").clicked() {
                        commands.push(AreaCommand::Remove(i));
                    }
                });
            });
        }
        ui.add(egui::Label::new(muted(ui, if board.areas.is_empty() {
            "No areas yet. An area moves with its window, but not when you scroll."
        } else {
            "Drag areas on your screen, or use the arrow keys: with Shift they change the size. An area moves with its window, but not when you scroll."
        })).wrap());
        if let Some(s) = &mut self.session {
            commands.into_iter().for_each(|c| s.area(c));
        }
    }

    fn control_settings(&mut self, ui: &mut Ui) {
        let width = 230.0;
        self.webcam_picker(ui, width);
        ui.add_space(4.0);
        self.wallpaper_picker(ui);
        ui.add_space(4.0);
        self.desktop_switches(ui);
    }

    /// Volume and level of every sound source. `levels`: `None` while nothing is recorded.
    /// `free`: other sources can be chosen. Returns an app that is to be started.
    fn sound_settings(&mut self, ui: &mut Ui, levels: Option<&Levels>, free: bool) -> Option<usize> {
        let meter = |ui: &mut Ui, name: &str, level: Option<Level>| {
            let l = level.unwrap_or_default();
            theme::meter(ui, l.peak, l.loud, name);
        };
        ui.spacing_mut().item_spacing.y = 6.0;
        caption(ui, "Everything together");
        meter(ui, "Everything together", levels.map(|l| l.mix));
        ui.add_space(4.0);
        theme::group(ui, free, TESTING, |ui| self.microphone_picker(ui, 230.0));
        if self.settings.microphone().is_some() {
            if let Some(note) = self.settings.microphone_note(&self.devices) {
                ui.label(muted(ui, note));
            }
            volume(ui, &mut self.settings.mic_volume, "Microphone");
            meter(ui, "Microphone", levels.map(|l| l.microphone));
        }
        ui.add_space(4.0);
        theme::group(ui, free, TESTING, |ui| self.dirty |= theme::switch_row(ui, &mut self.settings.system_audio, "PC sound"));
        if !self.settings.system_audio {
            return None;
        }
        let from = SoundFrom::ALL.map(|s| (s, s.label().to_string()));
        theme::group(ui, free, TESTING, |ui| self.dirty |= segmented(ui, &from, &mut self.settings.sound_from, 13.0));
        volume(ui, &mut self.settings.pc_volume, "PC sound");
        meter(ui, "PC sound", levels.map(|l| l.pc));

        let why = if self.settings.sound_from == SoundFrom::All {
            "Windows mixes all sound together. For a volume per app, choose “Only apps in the video”."
        } else if levels.is_some_and(|l| l.all_sound) {
            ALL_SOUND_HINT
        } else if !self.apps.iter().any(|a| a.audible()) {
            "No app is in the video yet."
        } else {
            ""
        };
        if !why.is_empty() {
            ui.add(egui::Label::new(muted(ui, why)).wrap());
            return None;
        }
        self.opening.retain(|(_, t)| t.elapsed() < Duration::from_secs(8));
        let mut open = None;
        for &i in &self.order {
            let a = &mut self.apps[i];
            if !a.audible() {
                continue;
            }
            let (state, level) = levels.and_then(|l| l.apps.get(&a.id)).cloned().unzip();
            ui.push_id(("sound", i), |ui| {
                ui.separator();
                ui.horizontal(|ui| {
                    app_icon(ui, self.icons[i].as_ref());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        match &state {
                            Some(AppSound::NotRunning) if self.opening.iter().any(|(id, _)| *id == a.id) => {
                                ui.label(muted(ui, "Opening"));
                            }
                            Some(AppSound::NotRunning) => {
                                if ui.add(pill("Open").small()).on_hover_text(format!("Opens {} in the video", a.name)).clicked() {
                                    self.opening.push((a.id.clone(), Instant::now()));
                                    open = Some(i);
                                }
                                ui.label(muted(ui, "Not running"));
                            }
                            Some(AppSound::Running) if level.is_some_and(|l| l.quiet) => {
                                ui.label(muted(ui, "No sound right now"));
                            }
                            _ => {}
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(&a.name).truncate()).on_hover_text(&a.name);
                        });
                    });
                });
                match &state {
                    Some(AppSound::With(other)) => {
                        ui.label(muted(ui, format!("Plays through {other} and uses its volume")));
                    }
                    Some(AppSound::Blocked) => {
                        ui.label(muted(ui, "Cannot be heard: Windows cannot separate it from a hidden app"));
                    }
                    _ => {}
                }
                let own = !matches!(state, Some(AppSound::With(_) | AppSound::Blocked));
                let why = if matches!(state, Some(AppSound::Blocked)) { "This app cannot be heard" } else { "Change the volume of the other app" };
                theme::group(ui, own, why, |ui| volume(ui, &mut a.choice.volume, &a.name));
                if own {
                    meter(ui, &a.name, level);
                }
            });
        }
        open
    }

    /// Header, preview, on the right displays, apps and desktop, and below everything for the recording itself.
    fn main_window(&mut self, ui: &mut Ui) {
        let all = ui.max_rect();
        let header = Rect::from_min_size(all.min, vec2(all.width(), HEADER)).shrink2(vec2(24.0, 0.0));
        self.header(ui, header);
        let area = Rect::from_min_max(pos2(all.left() + GAP, header.bottom()), all.max - Vec2::splat(GAP));
        let bar = Rect::from_min_max(pos2(area.left(), area.bottom() - BAR), area.max);
        let side = Rect::from_min_max(pos2(area.right() - SIDE, area.top()), pos2(area.right(), bar.top() - GAP));
        let preview = Rect::from_min_max(area.min, pos2(side.left() - GAP, side.bottom()));
        let ground = palette(ui).ground;
        for card in [preview, side, bar] {
            theme::raised(ui.painter(), card, theme::CARD, Height::Card, ground);
        }
        let mut inner = theme::inside(ui, preview, vec2(12.0, 14.0), "preview");
        inner.set_clip_rect(preview);
        self.center(&mut inner);
        let mut inner = theme::inside(ui, side, vec2(16.0, 14.0), "side");
        inner.set_clip_rect(side);
        self.side(&mut inner);
        self.bar(ui, bar);
    }

    fn header(&mut self, ui: &mut Ui, rect: Rect) {
        let mut left = ui.new_child(UiBuilder::new().max_rect(rect).id_salt("header").layout(Layout::left_to_right(Align::Center)));
        self.template_menu(&mut left);
        let mut right = ui.new_child(UiBuilder::new().max_rect(rect).id_salt("settings").layout(Layout::right_to_left(Align::Center)));
        let gear = right.add(pill("Settings").sign(Icon::Gear));
        self.gear_at = gear.rect.center();
        if gear.on_hover_text("Look, save location, video, audio and shortcuts (Ctrl+,)").clicked() {
            self.open_settings();
        }
    }

    /// What is needed for every recording: format, name, sources and the start.
    fn bar(&mut self, ui: &mut Ui, card: Rect) {
        const LEFT: f32 = 356.0;
        const RIGHT: f32 = 268.0;
        let inner = card.shrink2(vec2(20.0, 11.0));
        let left = Rect::from_min_size(inner.min, vec2(LEFT, inner.height()));
        let right = Rect::from_min_max(pos2(inner.right() - RIGHT, inner.top()), inner.max);

        let place = &mut theme::inside(ui, left, Vec2::ZERO, "target");
        place.spacing_mut().item_spacing.y = 8.0;
        self.format_menu(place, 270.0);
        place.horizontal(|ui| {
            let r = theme::text_field(ui, Icon::File, "File name", "Recording with date and time", 270.0, &mut self.settings.file_name);
            self.dirty |= r.changed();
            ui.label(muted(ui, ".mp4"));
            if ui.add(round(Icon::Folder, "Open recordings folder", 36.0).quiet()).on_hover_text("Open the folder with your recordings").clicked() {
                platform::open_folder(&self.settings.output_dir());
            }
        });

        const SOURCES: f32 = 3.0 * 84.0 + 2.0 * 22.0;
        let middle = Rect::from_min_max(pos2(left.right(), inner.top()), pos2(right.left(), inner.bottom()));
        let middle = Rect::from_center_size(middle.center(), vec2(SOURCES, 72.0));
        let place = UiBuilder::new().max_rect(middle).id_salt("sources").layout(Layout::left_to_right(Align::Min));
        let place = &mut ui.new_child(place);
        place.spacing_mut().item_spacing.x = 22.0;
        self.sources(place);

        let ctx = ui.ctx().clone();
        // After a click it says at once that something happens.
        let waiting = self.starting.is_some() || self.trial.is_some();
        let ready = self.listed && !waiting;
        let why = if waiting { "Getting everything ready" } else { READING };
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(right).id_salt("start").layout(Layout::left_to_right(Align::Center)));
        ui.spacing_mut().item_spacing.x = 0.0;
        let setup = ui.add_enabled(ready, pill("Set up desktop")).on_disabled_hover_text(why);
        let setup = setup.on_hover_text("Place your apps and blur private areas. Nothing is recorded.").clicked();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let start = ui.add_enabled_ui(ready, |ui| theme::record(ui, if waiting { "Starting" } else { "Start recording" })).inner;
            if start.on_disabled_hover_text(why).clicked() {
                self.start(&ctx, true);
            }
        });
        if setup {
            self.start(&ctx, false);
        }
    }

    fn side(&mut self, ui: &mut Ui) {
        self.display_picker(ui);
        ui.add_space(4.0);
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            theme::tabs(ui, &[(Side::Apps, Icon::Apps, "Apps"), (Side::Desktop, Icon::Display, "Desktop")], &mut self.side, 15.0);
            if self.loading {
                theme::busy(ui);
            }
            if self.side == Side::Desktop {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(pill("Add program").small()).on_hover_text("For programs that are not in the Start menu").clicked() {
                    self.ask(&ctx, Ask::Program);
                }
            });
        });
        ui.add_space(2.0);
        let side = self.side;
        theme::page(ui, "side-page", side as usize, false, |ui| match side {
            Side::Apps => self.app_list(ui),
            Side::Desktop => {
                theme::list(ui).auto_shrink([false, false]).show(ui, |ui| {
                    Frame::new().inner_margin(Margin { left: 6, right: 14, top: 4, bottom: 10 }).show(ui, |ui| {
                        self.wallpaper_picker(ui);
                        ui.add_space(6.0);
                        self.desktop_switches(ui);
                    });
                });
            }
        });
    }

    /// All connected displays. Any number of them can be chosen, at least one.
    fn display_picker(&mut self, ui: &mut Ui) {
        let count = self.monitors.len();
        let chosen = self.settings.chosen_displays(&self.monitors);
        if count > 1 {
            ui.horizontal(|ui| {
                caption(ui, "Displays");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let all = chosen.len() == count;
                    if ui.add(pill("All displays").small().toggle(all)).clicked() {
                        // Once more goes back to the main display.
                        let list: Vec<usize> = (0..if all { 1 } else { count }).collect();
                        self.settings.choose_displays(&self.monitors, &list);
                        self.displays_changed();
                    }
                });
            });
        } else {
            caption(ui, "Display");
        }

        // Many displays get lower tiles, so that there is room for the apps, above all in a small window.
        let low = count > 2 * DISPLAYS || count > DISPLAYS && ui.ctx().viewport_rect().height() < 800.0;
        let height = if low { 32.0 } else { 52.0 };
        let gap = 8.0;
        let rows = count.div_ceil(DISPLAYS);
        let mut clicked = None;
        let mut tiles = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(gap);
            let columns = count.clamp(1, DISPLAYS) as f32;
            let width = (ui.available_width() - (columns - 1.0) * gap) / columns;
            for row in 0..rows {
                ui.horizontal(|ui| {
                    for (i, m) in self.monitors.iter().enumerate().skip(row * DISPLAYS).take(DISPLAYS) {
                        let size = format!("{} × {}", m.w, m.h);
                        let r = theme::tile(ui, vec2(width, height), chosen.contains(&i), &format!("{}, {size}", m.name));
                        let c = palette(ui);
                        if low {
                            ui.painter().text(r.rect.left_center() + vec2(14.0, 0.0), Align2::LEFT_CENTER, &m.name, bold(14.0), c.ink);
                        } else {
                            ui.painter().text(r.rect.left_top() + vec2(14.0, 8.0), Align2::LEFT_TOP, &m.name, bold(14.0), c.ink);
                            ui.painter().text(r.rect.left_bottom() + vec2(14.0, -8.0), Align2::LEFT_BOTTOM, &size, regular(12.5), c.muted);
                        }
                        let r = if low { r.on_hover_text(size) } else { r };
                        if r.clicked() {
                            clicked = Some(i);
                        }
                    }
                });
            }
        };
        // In a low window the apps below need the room more.
        let most = (ui.available_height() - BELOW_DISPLAYS).clamp(74.0, DISPLAYS_HEIGHT);
        if rows as f32 * (height + gap) - gap > most {
            theme::list(ui).id_salt("displays").max_height(most).show(ui, |ui| {
                // Room for the shadows, the list cuts them off otherwise.
                Frame::new().inner_margin(Margin { left: 6, right: 14, top: 4, bottom: 6 }).show(ui, tiles);
            });
        } else {
            ui.scope(&mut tiles);
        }
        if let Some(i) = clicked {
            self.settings.toggle_display(&self.monitors, i);
            self.displays_changed();
        }

        let first = chosen.first().map(|&i| self.monitors[i].name.clone()).unwrap_or_default();
        let missing = self.settings.missing_displays(&self.monitors);
        if missing > 0 && count > 0 {
            let connected = self.monitors.iter().any(|m| self.settings.displays.contains(&m.id));
            ui.label(muted(ui, match missing {
                1 if connected => "1 chosen display is not connected.".to_string(),
                n if connected => format!("{n} chosen displays are not connected."),
                1 => format!("The chosen display is not connected. {first} is used instead."),
                _ => format!("None of the chosen displays is connected. {first} is used instead."),
            }));
        }
    }

    fn wallpaper_picker(&mut self, ui: &mut Ui) {
        // While recording there is no file dialog, it would be in the video. Only the own image from before is offered.
        let kept = self.before.as_ref().map(|(s, _)| s.wallpaper.clone());
        let own_button = kept.as_ref().is_none_or(|w| matches!(w, Wallpaper::File(_)));
        ui.horizontal(|ui| {
            caption(ui, "Wallpaper");
            let own = matches!(self.settings.wallpaper, Wallpaper::File(_));
            let clicked = own_button && theme::at_right(ui, "own", |ui| ui.add(pill("Your image").small().chosen(own)).clicked());
            if clicked {
                match kept {
                    Some(w) => self.set_wallpaper(w),
                    None => self.ask(ui.ctx(), Ask::Wallpaper),
                }
            }
        });
        for row in wallpaper::OFFERED.chunks(4) {
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 3.0 * 8.0) / 4.0;
                for &i in row {
                    let on = self.settings.wallpaper == Wallpaper::BuiltIn(i);
                    let r = theme::picture(ui, vec2(w, 44.0), on, wallpaper::name(i), &self.wall_thumbs[i]);
                    if r.on_hover_text(wallpaper::name(i)).clicked() {
                        self.set_wallpaper(Wallpaper::BuiltIn(i));
                    }
                }
            });
        }
    }

    fn desktop_switches(&mut self, ui: &mut Ui) {
        let s = &mut self.settings;
        self.dirty |= theme::switch_row(ui, &mut s.taskbar, "Show taskbar");
        theme::group(ui, s.taskbar, "Turn on \u{201c}Show taskbar\u{201d} first", |ui| {
            ui.horizontal(|ui| {
                theme::heading(ui, "Taskbar color");
                let colors = [(false, "Light".to_string()), (true, "Dark".to_string())];
                self.dirty |= theme::at_right(ui, "color", |ui| segmented(ui, &colors, &mut s.dark_taskbar, 14.0));
            });
        });
        for (name, on) in [("Show mouse pointer", &mut s.cursor), ("Hide notifications", &mut s.hide_notifications)] {
            self.dirty |= theme::switch_row(ui, on, name);
        }
    }

    fn app_list(&mut self, ui: &mut Ui) {
        let search = theme::search_field(ui, "Search apps", ui.available_width(), &mut self.search);
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        search.on_hover_text("Ctrl+F");

        let n_desk = self.apps.iter().filter(|a| a.on_desktop).count();
        let n_sel = self.apps.iter().filter(|a| a.selected()).count();
        ui.horizontal(|ui| {
            segmented(
                ui,
                &[
                    (Tab::All, format!("All {}", self.apps.len())),
                    (Tab::Desktop, format!("On desktop {n_desk}")),
                    (Tab::Selected, format!("Selected {n_sel}")),
                ],
                &mut self.tab,
                11.0,
            );
        });

        let needle = self.search.trim().to_lowercase();
        let visible: Vec<usize> = self
            .order
            .iter()
            .copied()
            .filter(|&i| {
                let a = &self.apps[i];
                (match self.tab {
                    Tab::All => true,
                    Tab::Desktop => a.on_desktop,
                    Tab::Selected => a.selected(),
                }) && (needle.is_empty() || a.name.to_lowercase().contains(&needle))
            })
            .collect();

        // Column header with bulk change
        ui.horizontal(|ui| {
            let button = ui.add(pill(if needle.is_empty() { "Change all" } else { "Change results" }).small().menu());
            theme::menu(&button, 190.0, |ui| {
                let mut apply: Option<Box<dyn Fn(&mut Choice)>> = None;
                for m in [WindowMode::Launchable, WindowMode::Off] {
                    if theme::option(ui, false, &format!("Window: {}", m.label())).clicked() {
                        apply = Some(Box::new(move |c| c.window = m));
                    }
                }
                if let Some(f) = apply {
                    for &i in &visible {
                        f(&mut self.apps[i].choice);
                    }
                    self.dirty = true;
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                ui.allocate_ui_with_layout(vec2(112.0, 20.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(112.0);
                    ui.label(muted(ui, "Window"));
                });
            });
        });

        if visible.is_empty() {
            ui.add_space(12.0);
            let color = palette(ui).muted;
            ui.label(
                RichText::new(if self.loading {
                    "Reading installed apps."
                } else if needle.is_empty() && self.tab == Tab::Selected {
                    "Nothing selected yet."
                } else if needle.is_empty() {
                    "No apps found."
                } else {
                    "No app with this name found."
                })
                .color(color),
            );
            return;
        }

        theme::list(ui).auto_shrink([false, false]).show_rows(ui, ROW - 8.0, visible.len(), |ui, range| {
            for &i in &visible[range] {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW - 8.0), Sense::hover());
                ui.painter().hline(rect.x_range(), rect.bottom() + 4.0, line(1.0, palette(ui).muted.gamma_multiply(0.18)));
                // An id of its own: otherwise it changes while scrolling, and the row loses the keyboard focus and its menu.
                let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect).id(("app", i)).layout(Layout::left_to_right(Align::Center)));
                let ui = &mut row;
                let a = &mut self.apps[i];
                let before = a.choice;
                if theme::eye(ui, a.selected(), &a.name) {
                    a.choice.window = match a.choice.window {
                        WindowMode::Off => self.shown_before.get(&a.id).copied().unwrap_or(WindowMode::Launchable),
                        shown => {
                            self.shown_before.insert(a.id.clone(), shown);
                            WindowMode::Off
                        }
                    };
                }
                app_icon(ui, self.icons[i].as_ref());
                // Changing a running recording would have no effect.
                let placed = self.session.is_none() && self.settings.places.contains_key(&a.id);
                let mut forget = false;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(12.0);
                    let window = a.choice.window;
                    theme::select(ui, &format!("{}: window", a.name), 112.0, 150.0, window.label(), |ui| {
                        for m in WindowMode::ALL {
                            if theme::option(ui, window == m, m.label()).on_hover_text(m.help()).clicked() {
                                a.choice.window = m;
                            }
                        }
                        if placed {
                            ui.separator();
                            forget = theme::option(ui, false, "Forget place").on_hover_text("The app opens wherever it likes again").clicked();
                        }
                    });
                    if placed {
                        let (rect, r) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        theme::icon(ui.painter(), Icon::Placed, rect.center(), 15.0, palette(ui).muted);
                        r.on_hover_text("Opens at its saved place");
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(&a.name).truncate()).on_hover_text(&a.name);
                    });
                });
                if forget {
                    self.settings.places.remove(&a.id);
                }
                if a.choice != before || forget {
                    self.dirty = true;
                    self.look_again();
                }
                // Only visible lines are there, so the Tab key needs the next one in time.
                if theme::new_focus_in(ui.ctx(), rect) {
                    ui.scroll_to_rect(rect.expand2(vec2(0.0, ROW)), None);
                }
            }
        });
    }

    fn tracks_picker(&mut self, ui: &mut Ui) {
        let mut now = self.settings.tracks();
        if segmented(ui, &Tracks::ALL.map(|t| (t, t.label().to_string())), &mut now, 14.0) {
            self.settings.set_tracks(now);
            self.dirty = true;
        }
    }

    /// Preview of the video with messages and details below.
    fn center(&mut self, ui: &mut Ui) {
        let displays = self.chosen();
        if displays.is_empty() {
            ui.label("No display found.");
            return;
        }
        let avail = ui.available_size() - vec2(0.0, 84.0);
        if self.msg.refused.as_ref().is_some_and(|l| *l != self.load()) {
            self.msg = Message::info("");
        }
        let videos = self.settings.videos(&displays);
        // With a file for each display, one of them is shown.
        let at = displays.iter().position(|m| Some(&m.id) == self.shown.as_ref()).unwrap_or(0).min(videos.len() - 1);
        let video = &videos[at];
        let (ow, oh) = video.layout.out;
        let aspect = ow as f32 / oh as f32;
        let w = avail.x.min(avail.y * aspect);
        let size = vec2(w, w / aspect);
        let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
        let rect = Rect::from_center_size(outer.center(), size);
        self.paint_preview(ui, rect, &displays, video);
        self.paint_saved(ui, rect.center());

        // Set in a little, the corners of the card are round.
        let below = Rect::from_min_max(pos2(ui.max_rect().left() + 10.0, outer.bottom() + 10.0), ui.max_rect().max);
        let mut text = below;
        if displays.len() > 1 {
            let place = Rect::from_min_max(pos2(below.right() - 194.0, below.top()), below.right_bottom());
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(place).id_salt("layout").layout(Layout::top_down(Align::Max)));
            ui.spacing_mut().item_spacing.y = 8.0;
            self.files_menu(ui);
            if videos.len() > 1 {
                self.shown_menu(ui, &displays, at);
            } else {
                self.layout_menu(ui, &displays);
            }
            text.max.x = place.left() - 8.0;
        }
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(text).id_salt("details").layout(Layout::top_down(Align::Min)));
        ui.spacing_mut().item_spacing.y = 3.0;
        // As high as the button, so that the text next to it is centered.
        ui.spacing_mut().interact_size.y = if self.msg.file.is_some() { 30.0 } else { 18.0 };
        let mut one_video = false;
        let microphone = self.settings.microphone_note(&self.devices).filter(|_| self.devices_known);
        let now = self.msg.clone();
        theme::turn(ui, "message", &now, |ui, msg| ui.horizontal_wrapped(|ui| {
            let opens = self.opens.iter().map(|&i| &self.apps[i]).filter(|a| a.choice.window == WindowMode::Open);
            let missing: Vec<&str> = opens.map(|a| a.name.as_str()).take(3).collect();
            if msg.error {
                theme::warning_sign(ui);
                ui.label(RichText::new(&msg.text).font(bold(14.5)));
            } else if microphone.is_none() || msg.text != TIP {
                ui.label(&msg.text);
            }
            if let Some(p) = &msg.file
                && ui.add(pill("Show in folder").small()).clicked()
            {
                platform::show_file(p);
            }
            one_video = msg.refused.is_some() && ui.add(pill("One video").small()).clicked();
            let tiny = |(p, m): (&FrameLayout, &MonitorInfo)| p.dst[2] * 3 < m.w as u32;
            if video.displays.len() > 1 && video.layout.places.iter().zip(&displays).any(tiny) {
                ui.label(muted(ui, "Very small displays: try “One video per display”."));
            }
            if let Some(note) = &microphone {
                ui.label(muted(ui, note));
            }
            if !missing.is_empty() {
                ui.label(muted(ui, format!("Opens when you start: {}", missing.join(", "))));
            }
        }).inner);
        if one_video {
            self.choose_files(Files::OneVideo);
        }
        let format = match self.settings.format {
            Format::Display => String::new(),
            f => format!("{}, ", f.label()),
        };
        let sound = match (self.settings.microphone_among(&self.devices).is_some(), self.settings.system_audio) {
            (true, true) => "with microphone and PC sound",
            (true, false) => "with microphone",
            (false, true) => "with PC sound",
            (false, false) => "without sound",
        };
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            let sizes: Vec<(u32, u32)> = videos.iter().map(|v| v.layout.out).collect();
            let files = if sizes.len() > 1 { format!(" in {} files", sizes.len()) } else { String::new() };
            let size = self.settings.megabytes_per_minute(&sizes) + self.settings.audio_megabytes_per_minute(&self.apps);
            let text = size_text(size) + &files;
            ui.label(RichText::new(text).font(bold(13.0))).on_hover_text("Estimated for a lot of motion");
            ui.label(muted(ui, "Less with little motion"));
        });
        let tracks = match self.settings.tracks() {
            Tracks::Off => "",
            Tracks::MicAndApps => ", separate audio tracks",
            Tracks::EveryApp => ", audio files for every app",
        };
        let what = if let [i] = video.displays[..] { displays[i].name.clone() } else { format!("{} displays", displays.len()) };
        let details = format!("{what}, {format}{ow} × {oh}, {} fps, MP4 {sound}{tracks}", self.settings.fps);
        let details = muted(ui, details);
        // The offer above needs the room.
        if self.msg.refused.is_none() {
            ui.add(egui::Label::new(details).truncate());
        }
    }

    fn choose_files(&mut self, files: Files) {
        self.settings.files = files;
        self.picked = None;
        self.look_again();
        self.dirty = true;
    }

    /// One video with all displays, or one for each.
    fn files_menu(&mut self, ui: &mut Ui) {
        let now = self.settings.files;
        let button = ui.add(pill(now.label()).small().menu());
        theme::menu(&button, 210.0, |ui| {
            for files in Files::ALL {
                if theme::option(ui, files == now, files.label()).clicked() {
                    self.choose_files(files);
                }
            }
        });
    }

    /// Which file is in the preview, with a video for each display.
    fn shown_menu(&mut self, ui: &mut Ui, displays: &[MonitorInfo], at: usize) {
        let button = ui.add(pill(&displays[at].name).small().menu()).on_hover_text("The video in the preview");
        theme::menu(&button, 190.0, |ui| {
            for (i, m) in displays.iter().enumerate() {
                if theme::option(ui, i == at, &m.name).clicked() {
                    self.shown = Some(m.id.clone());
                }
            }
            if self.settings.webcam.on {
                ui.separator();
                let here = self.settings.webcam.home(displays.iter().map(|m| m.id.as_str())) == at;
                let option = theme::option(ui, here, "Webcam in this video").on_hover_text("While recording you can also drag it to another display");
                if option.clicked() {
                    self.settings.webcam.display = displays[at].id.clone();
                    self.dirty = true;
                }
            }
        });
    }

    /// Ready-made layouts, and what can be done with the display that was clicked.
    fn layout_menu(&mut self, ui: &mut Ui, displays: &[MonitorInfo]) {
        let button = ui.add(pill("Layout").small().menu()).on_hover_text("Drag the displays in the preview, or choose a layout");
        let picked = displays.iter().position(|m| Some(&m.id) == self.picked.as_ref());
        let canvas = self.settings.format.size();
        theme::menu(&button, 210.0, |ui| {
            for preset in Preset::ALL {
                if theme::option(ui, false, preset.label()).clicked() {
                    let a = Arrangement::preset(preset, displays, canvas, picked.unwrap_or(0));
                    self.rearrange(displays, &a);
                }
            }
            if let Some(i) = picked {
                ui.separator();
                let mut a = self.settings.arrangement(displays);
                let name = &displays[i].name;
                let front = theme::option(ui, false, &format!("{name} to front")).clicked();
                if front {
                    a.to_front(i);
                }
                let back = theme::option(ui, false, &format!("{name} to back")).clicked();
                if back {
                    a.to_back(i);
                }
                if front || back {
                    self.rearrange(displays, &a);
                }
            }
            let shape = self.settings.format.shape();
            if self.settings.arrangements.contains_key(&shape) {
                ui.separator();
                if theme::option(ui, false, "Reset layout").clicked() {
                    self.remember();
                    self.settings.arrangements.remove(&shape);
                    self.dirty = true;
                }
            }
        });
    }

    /// Takes over a new arrangement; Ctrl+Z goes back to the one before.
    fn rearrange(&mut self, displays: &[MonitorInfo], a: &Arrangement) {
        if *a != self.settings.arrangement(displays) {
            self.remember();
            self.settings.arrange(displays, a);
            self.dirty = true;
        }
    }

    fn remember(&mut self) {
        let shape = self.settings.format.shape();
        self.undo.push((shape, self.settings.arrangements.get(&shape).cloned()));
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.nudged = None;
    }

    /// Goes back one step in the shape that is visible.
    fn undo_layout(&mut self) {
        let shape = self.settings.format.shape();
        let Some(at) = self.undo.iter().rposition(|u| u.0 == shape) else { return };
        match self.undo.remove(at).1 {
            Some(a) => drop(self.settings.arrangements.insert(shape, a)),
            None => drop(self.settings.arrangements.remove(&shape)),
        }
        self.nudged = None;
        self.dirty = true;
    }

    /// Mouse and keyboard on the displays in the preview. `places`: where they are, `per_point`: units of the
    /// arrangement for one point on the screen.
    fn arrange_displays(&mut self, ui: &mut Ui, canvas: Rect, displays: &[MonitorInfo], order: &[usize], places: &[Rect], per_point: f64) {
        // Without the focus: a click next to the displays.
        let escape = !self.floating && ui.input(|i| i.key_pressed(egui::Key::Escape));
        if ui.interact(canvas, ui.id().with("beside"), Sense::CLICK).clicked() || escape {
            self.picked = None;
            self.grab = None;
        }
        let typing = ui.ctx().memory(|m| m.focused()).is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
        if !typing && !self.floating && self.grab.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            self.undo_layout();
        }
        let mut parts = Vec::new();
        for &i in order {
            let m = &displays[i];
            let r = ui.interact(places[i], ui.id().with(("place", &m.id)), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Move);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} in the video", m.name)));
            if r.clicked() || r.drag_started() {
                r.request_focus();
            }
            if r.clicked() || r.drag_started() || r.gained_focus() {
                self.picked = Some(m.id.clone());
            }
            if r.has_focus() {
                let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                ui.memory_mut(|mem| mem.set_focus_lock_filter(r.id, filter));
                self.nudge(ui, displays, i);
            }
            parts.push((i, None, r));
        }
        // The handles are above all displays, also if another one covers the corner.
        if let Some(i) = displays.iter().position(|m| Some(&m.id) == self.picked.as_ref()) {
            let hit = places[i].size().min_elem().min(48.0) / 2.0;
            for (left, top) in [(true, true), (false, true), (true, false), (false, false)] {
                let at = Rect::from_center_size(corner(places[i], left, top), Vec2::splat(hit));
                let cursor = if left == top { egui::CursorIcon::ResizeNwSe } else { egui::CursorIcon::ResizeNeSw };
                let r = ui.interact(at, ui.id().with(("corner", left, top)), Sense::DRAG).on_hover_cursor(cursor);
                parts.push((i, Some((left, top)), r));
            }
        }
        for (i, corner, r) in parts {
            if r.drag_started()
                && let Some(start) = ui.input(|i| i.pointer.press_origin())
            {
                let from = self.settings.arrangement(displays);
                let of = (displays.to_vec(), self.settings.format);
                self.grab = Some(Grab { display: i, corner, start, free: from.places[i], now: from.clone(), from, guides: [None, None], of });
            }
            let Some(grab) = self.grab.as_mut().filter(|g| g.display == i && g.corner == corner) else { continue };
            if r.dragged() || r.drag_stopped() {
                let (to, alt) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers.alt));
                if let Some(to) = to {
                    let by = ((to.x - grab.start.x) as f64 * per_point, (to.y - grab.start.y) as f64 * per_point);
                    let reach = (!alt).then_some(SNAP * per_point);
                    grab.now = grab.from.clone();
                    grab.free = grab.from.unbound(i, corner, by);
                    grab.guides = match corner {
                        Some(c) => grab.now.resize(i, c, by, reach),
                        None => grab.now.shift(i, by, reach),
                    };
                }
            }
            if r.drag_stopped()
                && let Some(mut grab) = self.grab.take()
            {
                grab.now.settle();
                self.rearrange(displays, &grab.now);
            }
        }
        // For example if the window lost the mouse.
        if self.grab.as_ref().is_some_and(|g| g.of.0 != displays || g.of.1 != self.settings.format) || !ui.input(|i| i.pointer.any_down()) {
            self.grab = None;
        }
    }

    /// Arrow keys move a display, plus and minus change its size.
    fn nudge(&mut self, ui: &Ui, displays: &[MonitorInfo], i: usize) {
        use egui::Key;
        let (x, y, size) = ui.input(|input| {
            if input.modifiers.command || input.modifiers.alt {
                return (0, 0, 0);
            }
            let n = |key: Key| input.num_presses(key) as i32;
            (n(Key::ArrowRight) - n(Key::ArrowLeft), n(Key::ArrowDown) - n(Key::ArrowUp), n(Key::Plus) + n(Key::Equals) - n(Key::Minus))
        });
        if (x, y, size) == (0, 0, 0) || self.grab.is_some() {
            return;
        }
        let mut a = self.settings.arrangement(displays);
        let before = a.clone();
        let step = a.size.0.max(a.size.1) / 100.0;
        a.shift(i, (x as f64 * step, y as f64 * step), None);
        if size != 0 {
            a.scale(i, 1.03f64.powi(size));
        }
        a.settle();
        if a == before {
            return;
        }
        let id = &displays[i].id;
        if self.nudged.as_ref().is_some_and(|(last, at)| last == id && at.elapsed() < Duration::from_secs(1)) {
            self.settings.arrange(displays, &a);
            self.dirty = true;
        } else {
            self.rearrange(displays, &a);
        }
        self.nudged = Some((id.clone(), Instant::now()));
    }

    /// Frame, handles and name of the display that was clicked, a thin frame around the one below the mouse, and the lines it has snapped to.
    /// `id`: the one `arrange_displays` works with.
    fn paint_handles(&self, ui: &Ui, id: egui::Id, canvas: Rect, displays: &[MonitorInfo], places: &[Rect], per_point: f64) {
        let p = ui.painter();
        if let Some(g) = &self.grab {
            for (axis, at) in g.guides.iter().enumerate().filter_map(|(axis, g)| g.map(|at| (axis, (at / per_point) as f32))) {
                let line_at = |stroke| match axis {
                    0 => p.vline(canvas.left() + at, canvas.y_range(), stroke),
                    _ => p.hline(canvas.x_range(), canvas.top() + at, stroke),
                };
                line_at(line(3.0, video::INK));
                line_at(line(1.0, video::PAPER));
            }
        }
        let picked = displays.iter().position(|m| Some(&m.id) == self.picked.as_ref());
        let hovered = |m: &MonitorInfo| ui.ctx().read_response(id.with(("place", &m.id))).is_some_and(|r| r.hovered());
        if let Some(i) = displays.iter().position(hovered).filter(|i| Some(*i) != picked) {
            p.rect_stroke(places[i], CornerRadius::ZERO, line(2.0, video::PAPER), StrokeKind::Inside);
        }
        let Some(i) = picked else { return };
        let rect = places[i];
        p.rect_stroke(rect, CornerRadius::ZERO, line(2.0, video::PAPER), StrokeKind::Inside);
        if ui.ctx().memory(|m| m.has_focus(id.with(("place", &displays[i].id)))) {
            theme::focus(p, rect, 0.0);
        }
        for (left, top) in [(true, true), (false, true), (true, false), (false, false)] {
            let handle = Rect::from_center_size(corner(rect, left, top), Vec2::splat(2.0 * HANDLE));
            p.rect(handle, CornerRadius::same(1), video::PAPER, line(1.5, video::INK), StrokeKind::Inside);
        }
        let name = p.layout_no_wrap(displays[i].name.clone(), bold(12.0), video::PAPER);
        let tag = name_tag(rect);
        if name.size().x + 12.0 <= tag.width() {
            let tag = Rect::from_min_size(tag.min, vec2(name.size().x + 12.0, tag.height()));
            p.rect_filled(tag, CornerRadius::same(4), video::INK);
            p.galley(tag.center() - name.size() / 2.0, name, video::PAPER);
        }
    }

    /// Red check mark in a ring for a moment after saving.
    fn paint_saved(&mut self, ui: &mut Ui, center: egui::Pos2) {
        let Some(since) = self.saved else { return };
        let t = since.elapsed().as_secs_f32();
        if t >= SAVED {
            self.saved = None;
            return;
        }
        // It comes and goes with springs, one after the other for every recording.
        let going = t > SAVED - 0.3;
        let seen = theme::glide_from(ui.ctx(), ui.id().with(("saved", since)), 0.0, if going { 0.0 } else { 1.0 }, theme::MENU);
        let share = theme::glide_from(ui.ctx(), ui.id().with(("ring", since)), 0.0, 1.0, theme::PANEL);
        let mut p = ui.painter().clone();
        p.multiply_opacity(seen.clamp(0.0, 1.0));
        ui.ctx().request_repaint_after(Duration::from_secs_f32(if going { SAVED - t } else { SAVED - 0.3 - t }));
        let c = palette(ui);
        p.circle_filled(center, 70.0, c.ground);
        let middle = theme::dial(&p, center, 60.0, share, false);
        theme::icon(&p, Icon::Check, middle.center(), 42.0, c.accent);
    }

    /// Has the wallpaper drawn for the chosen displays. The old one stays until the new one is there.
    fn update_preview(&mut self, ctx: &egui::Context, all: &[MonitorInfo]) {
        // Longer side 1280, and less for many displays.
        let longest = if all.len() > 2 { 800.0 } else { 1280.0 };
        let size = |m: &MonitorInfo| {
            let k = longest / m.w.max(m.h) as f32;
            ((m.w as f32 * k) as u32, (m.h as f32 * k) as u32)
        };
        let key: PreviewKey = (self.settings.wallpaper.clone(), all.iter().map(|m| (m.id.clone(), size(m))).collect());
        if self.preview.as_ref().is_some_and(|p| p.of == key) {
            self.preview_soon = None;
            return;
        }
        if self.preview_soon.as_ref().is_none_or(|p| p.0 != key) {
            let (wallpaper, sizes) = (key.0.clone(), key.1.iter().map(|d| d.1).collect::<Vec<_>>());
            let draw = move || {
                let images = wallpaper::render_all(&wallpaper, &sizes)?;
                Ok(images.into_iter().map(|i| { let c = color_image(&i); (i, c) }).collect())
            };
            self.preview_soon = Some((key.clone(), Soon::new(ctx, draw)));
        }
        let Some((_, soon)) = self.preview_soon.take() else { return };
        let mut soon = Some(soon);
        match Soon::take(&mut soon) {
            Some(Ok(list)) => {
                let (images, pictures): (Vec<_>, Vec<_>) = list.into_iter().unzip();
                let load = |(i, c)| ctx.load_texture(format!("preview{i}"), c, TextureOptions::LINEAR);
                let textures = pictures.into_iter().enumerate().map(load).collect();
                self.preview = Some(Preview { of: key, textures, dark: wallpaper::wants_dark_labels(&images[0]), images, backdrop: None });
            }
            Some(Err(e)) => {
                self.msg = Message::error(e);
                self.settings.wallpaper = Wallpaper::BuiltIn(wallpaper::FIRST);
                ctx.request_repaint();
            }
            None => self.preview_soon = soon.map(|s| (key, s)),
        }
    }

    /// Shows a finished video; `canvas` has its shape. `all`: the chosen displays.
    fn paint_preview(&mut self, ui: &mut Ui, canvas: Rect, all: &[MonitorInfo], video: &Video) {
        let layout = &video.layout;
        let displays: Vec<MonitorInfo> = video.displays.iter().map(|&i| all[i].clone()).collect();
        let displays = &displays[..];
        self.update_preview(ui.ctx(), all);
        let out = layout.out;
        ui.painter().rect_filled(canvas, CornerRadius::ZERO, video::EMPTY);
        if let Some(preview) = self.preview.as_mut().filter(|p| video.displays[0] < p.images.len())
            && (!layout.covers() || self.grab.is_some())
        {
            let (shape, of) = ((out.0 / 8, out.1 / 8), video.displays[0]);
            if preview.backdrop.as_ref().is_none_or(|b| b.1 != (shape, of)) {
                let img = wallpaper::backdrop(&preview.images[of], shape.0, shape.1);
                preview.backdrop = Some((texture(ui.ctx(), "backdrop", &img), (shape, of)));
            }
            if let Some((t, _)) = &preview.backdrop {
                egui::Image::new(t).paint_at(ui, canvas);
            }
        }
        // Each whole display in preview coordinates; with "Fill" it sticks out of the video.
        let to_canvas = canvas.width() / out.0 as f32;
        let mut places: Vec<(Rect, Rect)> = displays
            .iter()
            .zip(&layout.places)
            .map(|(m, place)| {
                let (src, dst) = (place.src.map(|v| v as f32), place.dst.map(|v| v as f32));
                let scale = dst[2] / src[2];
                let whole = Rect::from_min_size(
                    canvas.min + vec2(dst[0] - src[0] * scale, dst[1] - src[1] * scale) * to_canvas,
                    vec2(m.w as f32, m.h as f32) * scale * to_canvas,
                );
                (whole, whole.intersect(canvas))
            })
            .collect();
        if let ([m], [place]) = (displays, &layout.places[..]) {
            places[0].0 = self.drag_section(ui, canvas, place, m, places[0].0, all.len() > 1);
        }
        let several = displays.len() > 1;
        if !several {
            self.grab = None;
        }
        let per_point = self.settings.arrangement(displays).size.0 / canvas.width() as f64;
        if several {
            let visible: Vec<Rect> = places.iter().map(|p| p.1).collect();
            self.arrange_displays(ui, canvas, displays, &layout.order, &visible, per_point);
        }
        // While it is dragged it follows the mouse, afterwards it glides to its place.
        let card = Some(ui.max_rect());
        let glide = std::mem::replace(&mut self.trails.card, card) == card;
        if !several {
            self.trails.displays.clear();
        } else {
            self.trails.displays.retain(|id, _| displays.iter().any(|m| m.id == *id));
        }
        for (i, m) in displays.iter().enumerate().filter(|_| several) {
            let follower = self.trails.displays.entry(m.id.clone()).or_default();
            let on_canvas = |v: [f64; 4]| {
                let [x, y, w, h] = v.map(|v| (v / per_point) as f32);
                Rect::from_min_size(canvas.min + vec2(x, y), vec2(w, h))
            };
            let drawn = match self.grab.as_ref().filter(|g| g.display == i) {
                Some(g) => {
                    self.trails.last = Some(i);
                    let [x, y] = g.guides.map(|g| g.is_some());
                    // The shape stays the same, so a corner snaps with both edges.
                    let snapped = if g.corner.is_some() { [x || y; 4] } else { [x, y, x, y] };
                    follower.drag(ui.ctx(), on_canvas(g.free), on_canvas(g.now.places[i]), snapped)
                }
                None => follower.rest(ui.ctx(), places[i].0, glide),
            };
            if self.grab.as_ref().is_some_and(|g| g.display == i) || follower.moving() {
                places[i] = (drawn, drawn);
            } else if self.trails.last == Some(i) {
                self.trails.last = None;
            }
        }
        // The webcam moves on its display, or in the whole video if there is only one.
        let webcam = video.place_of(self.settings.webcam.home(all.iter().map(|m| m.id.as_str()))).map(|at| {
            let [_, _, w, h] = layout.webcam_area(at);
            (if several { places[at].1 } else { canvas }, (w, h))
        });
        // Above everything for the mouse, painted further below.
        let webcam = webcam.and_then(|(area, out)| self.drag_webcam(ui, area, out, canvas, displays, layout));
        // Windows draws live thumbnails on top of everything, so they must not touch any of this.
        let mut above: Vec<Rect> = webcam.as_ref().map(|w| w.rect).into_iter().collect();
        if let Some(i) = displays.iter().position(|m| several && Some(&m.id) == self.picked.as_ref()) {
            let handle = |(left, top)| Rect::from_center_size(corner(places[i].1, left, top), Vec2::splat(2.0 * HANDLE));
            above.extend([(true, true), (false, true), (true, false), (false, false)].map(handle));
            above.push(name_tag(places[i].1));
        }
        // By their place in the list of all displays. Of those in other videos nothing is visible.
        let mut everywhere = vec![(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(1.0)), Rect::from_min_size(egui::Pos2::ZERO, Vec2::ZERO)); all.len()];
        for (&i, place) in video.displays.iter().zip(&places) {
            everywhere[i] = *place;
        }
        let order: Vec<usize> = layout.order.iter().map(|&k| video.displays[k]).collect();
        let live = self.update_live(ui, &everywhere, &order, &above, all);
        // If the video adapts, a display can be dragged out of it and is then above everything else.
        let outside = self.trails.last.filter(|&i| i < places.len() && !canvas.expand(1.0).contains_rect(places[i].1));
        let id = ui.id();
        let mut above = outside.map(|_| {
            let layer = egui::LayerId::new(egui::Order::Foreground, id.with("dragged"));
            let mut above = ui.new_child(UiBuilder::new().max_rect(canvas).id_salt("dragged").layer_id(layer));
            above.set_clip_rect(ui.ctx().viewport_rect());
            above
        });
        for &i in &layout.order {
            let (whole, visible) = places[i];
            let on = above.as_mut().filter(|_| outside == Some(i)).unwrap_or(&mut *ui);
            let mut child = on.new_child(UiBuilder::new().max_rect(canvas).id_salt(("display", i)));
            child.set_clip_rect(on.clip_rect().intersect(visible));
            self.paint_display(&mut child, video.displays[i], whole, &displays[i], live);
        }
        let on = above.as_mut().unwrap_or(&mut *ui);
        if several {
            let visible: Vec<Rect> = places.iter().map(|p| p.1).collect();
            self.paint_handles(on, id, canvas, displays, &visible, per_point);
        }
        if let Some(webcam) = webcam {
            self.paint_webcam(on, webcam);
        }
        ui.painter().rect_stroke(canvas, CornerRadius::ZERO, line(1.0, palette(ui).muted.gamma_multiply(0.5)), StrokeKind::Outside);
    }

    /// With "Fill", dragging the preview chooses which part of the display is visible. `whole`: the display as it is
    /// now, returns where to draw it. `own`: only for this display, the others have files of their own.
    fn drag_section(&mut self, ui: &mut Ui, canvas: Rect, layout: &FrameLayout, m: &MonitorInfo, whole: Rect, own: bool) -> Rect {
        let free = whole.size() - vec2(layout.src[2] as f32, layout.src[3] as f32) * (whole.width() / m.w as f32);
        if free.max_elem() < 1.0 {
            (self.section_drag, self.trails.section) = (None, Follower::default());
            return whole;
        }
        let across = free.x >= free.y;
        let r = ui.interact(canvas, ui.id().with("section"), Sense::DRAG).on_hover_cursor(egui::CursorIcon::Grab);
        let r = r.on_hover_text("Drag to choose the visible part");
        let all = self.settings.section;
        let own_one = self.settings.sections.get(&m.id).copied().filter(|_| own);
        let before = own_one.unwrap_or(all);
        if r.drag_started()
            && let Some(start) = ui.input(|i| i.pointer.press_origin())
        {
            self.section_drag = Some((before, start));
        }
        // How far the display moves in the preview for another section.
        let moved = |by: f32| whole.translate(if across { vec2(by * free.x, 0.0) } else { vec2(0.0, by * free.y) });
        let drag = self.section_drag.zip(ui.input(|i| i.pointer.latest_pos()));
        if r.dragged() && let Some(((from, start), to)) = drag {
            let by = if across { (to.x - start.x) / free.x } else { (to.y - start.y) / free.y };
            let section = (from - by).clamp(0.0, 1.0);
            if own {
                self.settings.sections.insert(m.id.clone(), section);
            } else {
                self.settings.section = section;
            }
            return self.trails.section.drag(ui.ctx(), moved(before - from + by), moved(before - section), [false; 4]);
        }
        self.section_drag = None;
        self.dirty |= r.drag_stopped();
        self.trails.section.rest(ui.ctx(), whole, false)
    }

    /// Webcam in preview coordinates.
    fn webcam_rect(&self, canvas: Rect, out: (u32, u32)) -> Option<Rect> {
        let w = &self.settings.webcam;
        w.on.then(|| {
            let k = canvas.width() / out.0 as f32;
            let [x, y, w, h] = w.rect(self.camera_aspect, out).map(|v| v as f32 * k);
            Rect::from_min_size(canvas.min + vec2(x, y), vec2(w, h))
        })
    }

    /// The webcam can be dragged to every display of the preview; `area` is where it is now. Only for the
    /// mouse, so nothing here takes the keyboard focus. Returns where to paint it.
    fn drag_webcam(&mut self, ui: &mut Ui, area: Rect, out: (u32, u32), canvas: Rect, displays: &[MonitorInfo], layout: &VideoLayout) -> Option<ShownWebcam> {
        let Some(rect) = self.webcam_rect(area, out) else {
            self.trails.webcam = Follower::default();
            return None;
        };
        let outline = self.settings.webcam.outline;
        // Only the visible shape can be grabbed, next to it are the displays.
        let over = ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| {
            let at = p - rect.min;
            outline.contains(rect.width(), rect.height(), at.x, at.y)
        });
        let area_of_body = if over || self.webcam_drag.is_some() { rect } else { Rect::NOTHING };
        let body = ui.interact(area_of_body, ui.id().with("webcam"), Sense::DRAG).on_hover_cursor(egui::CursorIcon::Move);
        // The handle sits at the corner facing the middle, the opposite corner stays in place.
        let facing = |w: &Webcam| (w.x > 0.5, w.y > 0.5);
        let (left, top) = match &self.webcam_drag {
            Some(WebcamDrag { from: WebcamGrab { corner: Some(c), .. }, .. }) => *c,
            _ => facing(&self.settings.webcam),
        };
        let cursor = if left == top { egui::CursorIcon::ResizeNwSe } else { egui::CursorIcon::ResizeNeSw };
        let handle = ui.interact(Rect::from_center_size(handle_of(rect, outline, left, top), Vec2::splat(24.0)), ui.id().with("webcam-size"), Sense::DRAG);
        let handle = handle.on_hover_cursor(cursor);

        // In pixels of the video.
        let k = out.0 as f32 / area.width();
        for (r, corner) in [(&body, None), (&handle, Some((left, top)))] {
            if r.drag_started()
                && let Some(start) = ui.input(|i| i.pointer.press_origin())
            {
                let at = ((rect.min - canvas.min) * k).round();
                let size = (rect.size() * k).round();
                let from = WebcamGrab { webcam: self.settings.webcam.clone(), rect: [at.x as i32, at.y as i32, size.x as i32, size.y as i32], corner };
                self.webcam_drag = Some(WebcamDrag { start, free: from.unbound((0.0, 0.0)), from });
            }
        }
        if let (Some(d), Some(to)) = (&mut self.webcam_drag, ui.input(|i| i.pointer.latest_pos())) {
            let spots: Vec<WebcamSpot> = displays
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let place = layout.webcam_area(i);
                    WebcamSpot { id: m.id.clone(), place: WebcamPlace::in_video(place), display: place.map(|v| v as i32), scale: 1.0, connected: true }
                })
                .collect();
            let (at, by) = ((to - canvas.min) * k, (to - d.start) * k);
            // The one in front, where displays overlap.
            let over = layout.order.iter().rev().copied().find(|&i| spot_at(&spots[i..=i], (at.x as i32, at.y as i32)).is_some());
            d.from.drag(&mut self.settings.webcam, &spots, over, self.camera_aspect, (by.x.round() as i32, by.y.round() as i32));
            d.free = d.from.unbound((by.x as f64, by.y as f64));
        }
        // It may be on another display by now.
        let home = self.settings.webcam.home(displays.iter().map(|m| m.id.as_str()));
        let [x, y, w, h] = layout.webcam_area(home).map(|v| v as f32 / k);
        let now = if self.webcam_drag.is_some() { Rect::from_min_size(canvas.min + vec2(x, y), vec2(w, h)) } else { area };
        let real = self.webcam_rect(now, ((w * k).round() as u32, (h * k).round() as u32)).unwrap_or(rect);
        let rect = match &self.webcam_drag {
            Some(d) => {
                let [x, y, w, h] = d.free.map(|v| v as f32 / k);
                self.trails.webcam.drag(ui.ctx(), Rect::from_min_size(canvas.min + vec2(x, y), vec2(w, h)), real, [false; 4])
            }
            None => self.trails.webcam.rest(ui.ctx(), real, false),
        };
        if self.webcam_drag.is_some() && !ui.input(|i| i.pointer.any_down()) {
            self.webcam_drag = None;
            self.dirty = true;
        }
        let active = body.hovered() || body.dragged() || handle.hovered() || handle.dragged();
        Some(ShownWebcam { rect, active, corner: (left, top) })
    }

    fn paint_webcam(&mut self, ui: &mut Ui, ShownWebcam { rect, active, corner: (left, top) }: ShownWebcam) {
        let outline = self.settings.webcam.outline;
        let radius = outline.radius(rect.width(), rect.height());

        match self.camera.as_ref().and_then(|c| c.tex.as_ref()) {
            Some(t) => {
                // Any size will do, only the share counts.
                const LARGE: f32 = 10000.0;
                let (w, h) = (LARGE * self.camera_aspect, LARGE);
                let [x, y, pw, ph] = self.settings.webcam.part(w as u32, h as u32).map(|v| v as f32);
                let mut part = Rect::from_min_max(pos2(x / w, y / h), pos2((x + pw) / w, (y + ph) / h));
                if self.settings.webcam.mirror {
                    (part.min.x, part.max.x) = (part.max.x, part.min.x);
                }
                theme::cutout(ui.painter(), rect, radius, Some(t), part, video::PAPER);
            }
            None => {
                theme::cutout(ui.painter(), rect, radius, None, Rect::ZERO, video::INK);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Webcam", bold((rect.width() / 5.0).min(13.0)), video::PAPER);
            }
        }
        if active {
            ui.painter().add(egui::Shape::closed_line(theme::outline(rect.expand(1.0), if radius > 0.0 { radius + 1.0 } else { 0.0 }), line(2.0, video::PAPER)));
        }
        ui.painter().circle(handle_of(rect, outline, left, top), 6.0, video::PAPER, line(1.5, video::INK));
    }

    /// Reads every now and then which windows are open. In the background, there may be hundreds of them.
    fn read_windows(&mut self, ctx: &egui::Context, displays: &[MonitorInfo]) {
        if let Some(list) = Soon::take(&mut self.live_soon) {
            self.live = list;
            self.live_at = Some(Instant::now());
            let missing = |i: &usize| self.apps[*i].choice.window == WindowMode::Open && !self.live.iter().any(|l| l.app == *i);
            self.opens = (0..self.apps.len()).filter(missing).collect();
        }
        // Until then, nothing of what was just hidden.
        self.live.retain(|l| self.apps[l.app].selected() && l.display < displays.len());
        if self.live_soon.is_none() && self.live_at.is_none_or(|t| t.elapsed() > Duration::from_millis(400)) {
            let light = |a: &AppEntry| AppEntry { icon: None, id: a.id.clone(), name: a.name.clone(), target: a.target.clone(), ..*a };
            let apps: Vec<AppEntry> = self.apps.iter().map(light).collect();
            let (displays, places, known) = (displays.to_vec(), self.settings.places.clone(), self.live.clone());
            let first = self.live_at.is_none();
            self.live_soon = Some(Soon::quiet(ctx, move || {
                let now = platform::live_windows(&apps, &displays, &places);
                let new = first || now != known;
                (now, new)
            }));
        }
    }

    /// Updates the live thumbnails of the open windows. Returns whether those are visible.
    /// `places`: each display as a whole and the part of it that is in the video. `order`: from back to front.
    /// `above`: what is drawn on top of the windows.
    fn update_live(&mut self, ui: &Ui, places: &[(Rect, Rect)], order: &[usize], above: &[Rect], displays: &[MonitorInfo]) -> bool {
        self.read_windows(ui.ctx(), displays);
        // Apps that are not open yet are painted here, and live thumbnails would be on top of them.
        // The same for windows with an area on them, and for areas on the desktop.
        let (here, windows): (Vec<LiveWindow>, Vec<LiveWindow>) = self.live.iter().cloned().partition(|l| l.hwnd == 0 || self.has_area(l));
        let mut painted: Vec<Rect> = here.iter().filter_map(|l| Some(live_rect(places.get(l.display)?.0, l))).collect();
        for (m, (whole, _)) in displays.iter().zip(places) {
            painted.extend(self.settings.areas.iter().filter_map(|a| Some(area_rect(*whole, m, a.on_desktop(std::slice::from_ref(m))?))));
        }
        let covered = |l: &LiveWindow| {
            let Some((whole, visible)) = places.get(l.display) else { return false };
            // A little smaller: displays next to each other share an edge.
            let r = live_rect(*whole, l).intersect(*visible).shrink(1.0);
            let in_front = order.iter().skip_while(|&&i| i != l.display).skip(1).map(|&i| places[i].1);
            r.is_positive() && above.iter().copied().chain(in_front).chain(painted.iter().copied()).any(|other| r.intersects(other))
        };
        // A tooltip can be anywhere, and it is above everything too.
        let tooltip = ui.ctx().memory(|m| m.layer_ids().any(|l| l.order == egui::Order::Tooltip && m.areas().is_visible(&l)));
        let blocked = theme::covered(ui.ctx())
            || self.saved.is_some()
            || self.grab.is_some()
            || self.trails.moving()
            || egui::Popup::is_any_open(ui.ctx())
            || tooltip
            || windows.iter().any(covered);
        if blocked {
            self.thumbs.clear();
            return false;
        }
        self.thumbs.update(&windows, places, ui.ctx().pixels_per_point())
    }

    fn has_area(&self, l: &LiveWindow) -> bool {
        self.settings.areas.iter().any(|a| a.app() == Some(&self.apps[l.app].id))
    }

    /// `i`: which of the chosen displays; the icons are on the first one. `live`: Windows draws the open windows.
    fn paint_display(&mut self, ui: &mut Ui, i: usize, rect: Rect, m: &MonitorInfo, live: bool) {
        let dark = self.preview.as_ref().is_none_or(|p| p.dark);
        // Until a wallpaper is drawn, its small picture takes its place.
        let small = match &self.settings.wallpaper {
            Wallpaper::BuiltIn(n) => self.wall_thumbs.get(*n),
            Wallpaper::File(_) => None,
        };
        let drawn = self.preview.as_ref().and_then(|p| {
            let at = p.of.1.iter().position(|d| d.0 == m.id)?;
            (p.of.0 == self.settings.wallpaper || small.is_none()).then(|| &p.textures[at])
        });
        match drawn.or(small) {
            Some(t) => egui::Image::new(t).paint_at(ui, rect),
            None => drop(ui.painter().rect_filled(rect, CornerRadius::ZERO, video::EMPTY)),
        }
        let p = ui.painter().clone();
        let k = rect.width() / m.w as f32;
        let bar_h = if self.settings.taskbar { 48.0 * m.scale } else { 0.0 };
        let ink = if dark { video::INK } else { video::PAPER };

        let shown: Vec<usize> = (0..self.apps.len()).filter(|&a| i == 0 && self.apps[a].selected()).collect();
        for (c, &i) in icon_cells(shown.len(), m.w as f32, m.h as f32, m.scale, bar_h).iter().zip(&shown) {
            let icon = Rect::from_min_size(
                rect.min + vec2(c.x + (c.w - c.icon) / 2.0, c.y + 6.0 * m.scale) * k,
                Vec2::splat(c.icon * k),
            );
            match &self.icons[i] {
                Some(t) => egui::Image::new(t).paint_at(ui, icon),
                None => {
                    p.rect_filled(icon, CornerRadius::same(4), video::EMPTY);
                }
            }
            let mut job = egui::text::LayoutJob::simple(self.apps[i].name.clone(), regular((12.0 * m.scale * k).max(5.0)), ink, (c.w - 4.0 * m.scale) * k);
            job.halign = Align::Center;
            job.wrap.max_rows = 2;
            let g = ui.fonts_mut(|f| f.layout_job(job));
            p.galley(pos2(icon.center().x, icon.bottom() + 5.0 * m.scale * k), g, ink);
        }

        for a in &self.settings.areas {
            if let Some(r) = a.on_desktop(std::slice::from_ref(m)) {
                theme::veil(&p, area_rect(rect, m, r), a.cover == Cover::Solid);
            }
        }
        for l in self.live.iter().filter(|l| l.display == i && (!live || l.hwnd == 0 || self.has_area(l))) {
            let r = live_rect(rect, l);
            let fill = if l.later { video::LATER } else { video::PAPER };
            p.rect(r, CornerRadius::same(5), fill, line(1.0, video::WINDOW_EDGE), StrokeKind::Outside);
            let of = [l.rect[0] * m.w as f32, l.rect[1] * m.h as f32, l.rect[2] * m.w as f32, l.rect[3] * m.h as f32].map(|v| v.round() as i32);
            for a in self.settings.areas.iter().filter(|a| a.app() == Some(&self.apps[l.app].id)) {
                if let Some([x, y, w, h]) = a.in_window(of, m.scale) {
                    theme::veil(&p, area_rect(rect, m, [x + m.x, y + m.y, w, h]), a.cover == Cover::Solid);
                }
            }
            // At the top left, like a title: windows on top of each other rarely hide it.
            let p = p.with_clip_rect(p.clip_rect().intersect(r));
            let mut at = r.min + vec2(9.0, 7.0);
            if let Some(t) = &self.icons[l.app] {
                let whole = Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(1.0));
                p.image(t.id(), Rect::from_min_size(at + vec2(0.0, 2.0), Vec2::splat(16.0)), whole, video::PAPER);
                at.x += 22.0;
            }
            let name = p.text(at, Align2::LEFT_TOP, &self.apps[l.app].name, bold(14.0), video::WINDOW_NAME);
            if l.later {
                p.text(name.left_bottom(), Align2::LEFT_TOP, "once you open it", regular(12.0), video::WINDOW_NAME);
            }
        }

        if self.settings.taskbar {
            let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - bar_h * k), rect.max);
            p.rect_filled(bar, CornerRadius::ZERO, if self.settings.dark_taskbar { video::DARK_TASKBAR } else { video::TASKBAR });
            let items: Vec<usize> = bar_items(&self.apps, m.w as f32, m.scale);
            let step = 44.0 * m.scale * k;
            let mut x = bar.center().x - step * items.len() as f32 / 2.0;
            for i in items {
                let r = Rect::from_center_size(pos2(x + step / 2.0, bar.center().y), Vec2::splat(26.0 * m.scale * k));
                if let Some(t) = &self.icons[i] {
                    egui::Image::new(t).paint_at(ui, r);
                }
                x += step;
            }
        }
    }
}

fn corner(r: Rect, left: bool, top: bool) -> egui::Pos2 {
    pos2(if left { r.left() } else { r.right() }, if top { r.top() } else { r.bottom() })
}

/// Room for the name of a display in the preview.
fn name_tag(r: Rect) -> Rect {
    Rect::from_min_size(r.min + vec2(9.0, 9.0), vec2((r.width() - 18.0).clamp(0.0, 90.0), 18.0))
}

/// An open window in the preview; `display` is its whole display there.
fn live_rect(display: Rect, l: &LiveWindow) -> Rect {
    Rect::from_min_size(display.min + vec2(l.rect[0], l.rect[1]) * display.size(), vec2(l.rect[2], l.rect[3]) * display.size())
}

/// A place on the desktop in the preview; `display` is its whole display there.
fn area_rect(display: Rect, m: &MonitorInfo, [x, y, w, h]: [i32; 4]) -> Rect {
    let k = display.width() / m.w as f32;
    Rect::from_min_size(display.min + vec2((x - m.x) as f32, (y - m.y) as f32) * k, vec2(w as f32, h as f32) * k)
}

/// The arrow keys move an area, with Shift they change its size. Delete removes it.
fn area_keys(ui: &Ui, i: usize) -> Option<AreaCommand> {
    use egui::Key;
    let (x, y, shift, delete) = ui.input(|input| {
        let n = |key: Key| input.num_presses(key) as i32;
        (n(Key::ArrowRight) - n(Key::ArrowLeft), n(Key::ArrowDown) - n(Key::ArrowUp), input.modifiers.shift, input.key_pressed(Key::Delete))
    });
    const STEP: i32 = 6;
    match (x, y) {
        _ if delete => Some(AreaCommand::Remove(i)),
        (0, 0) => None,
        _ if shift => Some(AreaCommand::Move(i, [0, 0, x * STEP, y * STEP])),
        _ => Some(AreaCommand::Move(i, [x * STEP, y * STEP, 0, 0])),
    }
}

/// Height of the control window in points; small displays have less room.
fn control_height(m: &MonitorInfo) -> f32 {
    CONTROL.y.min(m.h as f32 / m.scale - 120.0)
}

/// With the name the key has on this keyboard.
fn shortcut_text(s: &Shortcut) -> String {
    s.text(&platform::key_name(s.key))
}

/// The handle of the webcam for a corner.
fn handle_of(r: Rect, outline: Outline, left: bool, top: bool) -> egui::Pos2 {
    let (x, y) = outline.handle(r.width(), r.height(), (left, top));
    r.min + vec2(x, y)
}

/// In desktop pixels.
fn display_rect(m: &MonitorInfo) -> Rect {
    Rect::from_min_size(pos2(m.x as f32, m.y as f32), vec2(m.w as f32, m.h as f32))
}

/// Place of the control window in desktop pixels: on another display if there is one. Otherwise in the
/// first corner where it does not cover the webcam.
fn control_place(m: &MonitorInfo, other: Option<&MonitorInfo>, taskbar: bool, webcam: Option<Rect>) -> egui::Pos2 {
    let at = other.unwrap_or(m);
    // Including title bar and borders.
    let size = vec2(CONTROL.x + 16.0, control_height(at) + 40.0) * at.scale;
    let area = display_rect(at);
    if other.is_some() {
        return (area.center() - size / 2.0).round();
    }
    let gap = 16.0 * m.scale;
    let (left, top) = (area.left() + gap, area.top() + gap);
    let right = area.right() - gap - size.x;
    let bottom = area.bottom() - gap - size.y - if taskbar { 48.0 * m.scale } else { 0.0 };
    let corners = [pos2(right, bottom), pos2(left, bottom), pos2(right, top), pos2(left, top)];
    let free = corners.into_iter().find(|c| webcam.is_none_or(|w| !w.intersects(Rect::from_min_size(*c, size))));
    free.unwrap_or(corners[0]).round()
}

/// Apps shown in our own taskbar: all that are not hidden, as far as there is room.
pub fn bar_items(apps: &[AppEntry], monitor_w: f32, scale: f32) -> Vec<usize> {
    let max = ((monitor_w / (44.0 * scale)) as usize).saturating_sub(2);
    (0..apps.len())
        .filter(|&i| apps[i].selected())
        .take(max)
        .collect()
}

/// For measurements: writes when every picture began and how long the one before took, in milliseconds.
#[cfg(feature = "check")]
fn note_time(ctx: &egui::Context, frame: &eframe::Frame) {
    use std::io::Write;
    static FILE: std::sync::OnceLock<Option<std::sync::Mutex<std::io::BufWriter<std::fs::File>>>> = std::sync::OnceLock::new();
    let file = FILE.get_or_init(|| Some(std::io::BufWriter::new(std::fs::File::create(std::env::var_os("CLEAN_RECORDER_TIMES")?).ok()?).into()));
    if let Some(f) = file {
        let mut f = f.lock().unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64() * 1000.0;
        let _ = writeln!(f, "{now:.2} {:.2} {}", frame.info().cpu_usage.unwrap_or(0.0) * 1000.0, ctx.cumulative_pass_nr());
        let _ = f.flush();
    }
}

/// For tests: writes which control has the keyboard focus, also while another program is in front.
#[cfg(feature = "check")]
fn note_focus(ctx: &egui::Context) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = ctx.memory(|m| m.focused()).map_or(0, |id| id.value());
    if LAST.swap(now, Ordering::Relaxed) != now
        && let Some(path) = std::env::var_os("CLEAN_RECORDER_FOCUS")
    {
        let _ = std::fs::write(path, now.to_string());
    }
}

/// For tests: keys from a file, one per line such as "Ctrl+F" or "text abc", so that none of them can reach another program.
#[cfg(feature = "check")]
fn test_keys(raw: &mut egui::RawInput) {
    let Some(path) = std::env::var_os("CLEAN_RECORDER_KEYS") else { return };
    let Ok(list) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    for l in list.lines() {
        if let Some(text) = l.strip_prefix("text ") {
            raw.events.push(egui::Event::Text(text.into()));
            continue;
        }
        let modifiers = egui::Modifiers { ctrl: l.contains("Ctrl+"), command: l.contains("Ctrl+"), shift: l.contains("Shift+"), ..Default::default() };
        let Some(key) = l.rsplit('+').next().and_then(egui::Key::from_name) else { continue };
        raw.modifiers = modifiers;
        for pressed in [true, false] {
            raw.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
        }
    }
}

impl eframe::App for App {
    #[cfg(feature = "check")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        test_keys(raw);
        note_focus(ctx);
        if let Some(zoom) = std::env::var("CLEAN_RECORDER_ZOOM").ok().and_then(|z| z.parse().ok()) {
            ctx.set_zoom_factor(zoom);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(feature = "check")]
        note_time(ctx, _frame);
        match ctx.cumulative_frame_nr() {
            0 => ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(MAIN)),
            1 => platform::keep_on_screen(),
            _ => {}
        }
        self.poll_events(ctx);
        self.collect(ctx);
        if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            // Perhaps changed in the Windows settings meanwhile.
            theme::animate(ctx, platform::animations());
        }

        self.floating = theme::open(ctx);
        self.keys(ctx);
        if let Some(state) = self.session.as_ref().map(|s| s.state()) {
            if ctx.input(|i| i.viewport().close_requested()) {
                // Finish cleanly first so the video and the desktop are intact.
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if self.recording {
                    // Nobody loses or ends a recording by mistake. It goes on until there is an answer.
                    self.leaving = true;
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                } else if let Some(s) = &mut self.session {
                    s.stop();
                }
            }
            if let SessionState::Done(result) = state {
                self.finish(ctx, result);
            } else {
                let shown = self.session.as_ref().map(|s| s.webcam()).unwrap_or_default();
                self.settings.webcam = shown.clone();
                self.camera_aspect = self.session.as_ref().and_then(|s| s.camera_aspect()).unwrap_or(self.camera_aspect);
                self.control(ctx, &state);
                self.ask_to_stop(ctx, &state);
                theme::leave(ctx);
                self.update_scenery(ctx);
                self.update_session(&shown);
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
        }

        // After a recording the window keeps the size of the control window until the new size takes effect.
        // The full layout does not fit in there, egui panics on negative sizes.
        if ctx.viewport_rect().width() < 700.0 {
            egui::CentralPanel::default().frame(Frame::new().fill(palette_of(ctx).ground)).show(ctx, |_| {});
            self.saved = self.saved.map(|_| Instant::now());
            ctx.request_repaint();
            return;
        }

        self.look_around(ctx);
        self.follow_trial(ctx);
        self.follow_start(ctx);
        if self.session.is_some() {
            ctx.request_repaint();
            return;
        }
        self.update_camera(ctx);
        let frame = Frame::new().fill(palette_of(ctx).ground);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| self.main_window(ui));
        self.dialogs(ctx);
        self.settings_window(ctx);
        self.sound_check(ctx);
        theme::leave(ctx);

        if self.dirty {
            self.dirty = false;
            self.store_choices();
            self.settings.save();
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    /// Wherever nothing is drawn, for one picture while the window changes its size. Black would flash.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        theme::of(visuals.dark_mode).ground.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.thumbs.clear();
        self.session = None;
        self.check = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smallest_window_fits_on_small_displays() {
        // Work areas in points of Windows, less the title bar: 1080p at 150 % and 200 %, 1366 × 768 at 125 %.
        for (w, h, all) in [(1920.0, 1000.0, true), (1280.0, 640.0, true), (960.0, 460.0, false), (1093.0, 534.0, false)] {
            let zoom = fitting_zoom(vec2(w, h));
            assert_eq!(zoom == 1.0, all, "{w} × {h}: {zoom}");
            assert!(MAIN.x * zoom <= w + 0.01 && MAIN.y * zoom <= h + 0.01, "{w} × {h}: {zoom}");
        }
        assert_eq!(fitting_zoom(Vec2::INFINITY), 1.0);
    }

    #[test]
    fn control_window_stays_clear_of_the_webcam() {
        let m = MonitorInfo { x: 1920, y: 0, w: 1920, h: 1080, scale: 1.0, ..Default::default() };
        let at = |x: f32, y: f32, w: f32, h: f32| Some(Rect::from_min_size(pos2(x, y), vec2(w, h)));
        assert_eq!(control_place(&m, None, false, None), pos2(3368.0, 384.0));
        assert_eq!(control_place(&m, None, true, None), pos2(3368.0, 336.0));
        assert_eq!(control_place(&m, None, false, at(3331.0, 778.0, 480.0, 270.0)), pos2(1936.0, 384.0));
        // Nowhere is enough room: the usual place, in front of the webcam.
        assert_eq!(control_place(&m, None, false, at(1920.0, 0.0, 1920.0, 1080.0)), pos2(3368.0, 384.0));
        // Another display is always better, even if it is small.
        let other = MonitorInfo { x: 0, y: 0, w: 1280, h: 720, scale: 1.25, ..Default::default() };
        let p = control_place(&m, Some(&other), false, None);
        assert_eq!(p, pos2(355.0, 50.0));
    }
}
