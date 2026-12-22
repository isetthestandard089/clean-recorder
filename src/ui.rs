//! The user interface.

use crate::model::*;
use crate::platform::{self, AppEvent, Camera, Session, Thumbnails};
use crate::wallpaper;
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Layout, Margin, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
    ViewportCommand, pos2, vec2,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const GROUND: Color32 = Color32::from_rgb(0xF1, 0xF3, 0xF5);
const INK: Color32 = Color32::from_rgb(0x16, 0x20, 0x2B);
const MUTED: Color32 = Color32::from_rgb(0x55, 0x61, 0x6E);
const LINE: Color32 = Color32::from_rgb(0xDC, 0xE1, 0xE6);
const TRACK: Color32 = Color32::from_rgb(0xE2, 0xE7, 0xEB);
const RED: Color32 = Color32::from_rgb(0xC4, 0x2F, 0x1D);

const ROW: f32 = 46.0;
/// Size of the control window while recording, and the smallest size of the main window.
const CONTROL: Vec2 = vec2(440.0, 640.0);
const MAIN: Vec2 = vec2(1060.0, 700.0);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    All,
    Desktop,
    Selected,
}

/// Pages of the control window.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Apps,
    Settings,
}

/// Wallpaper in full size for a recording or test run.
struct Scenery {
    of: Wallpaper,
    image: Arc<image::RgbaImage>,
    dark: bool,
    background: Option<Arc<image::RgbaImage>>,
}

struct Message {
    text: String,
    error: bool,
    file: Option<PathBuf>,
}

impl Message {
    fn info(t: impl Into<String>) -> Self {
        Self { text: t.into(), error: false, file: None }
    }
    fn error(t: impl Into<String>) -> Self {
        Self { text: t.into(), error: true, file: None }
    }
}

/// Wallpaper in the preview.
struct Preview {
    tex: TextureHandle,
    dark: bool,
    image: image::RgbaImage,
    /// Background around the display and the shape it was made for.
    backdrop: Option<(TextureHandle, (u32, u32))>,
}

/// Webcam in the preview; it runs only while no recording needs it.
struct LiveCamera {
    device: String,
    camera: Camera,
    tex: Option<TextureHandle>,
    number: u64,
    reported: bool,
}

pub struct App {
    settings: Settings,
    monitors: Vec<MonitorInfo>,
    apps: Vec<AppEntry>,
    order: Vec<usize>,
    icons: Vec<Option<TextureHandle>>,
    events: Receiver<AppEvent>,
    loading: bool,
    /// The list of apps is complete and keeps its order.
    listed: bool,
    search: String,
    tab: Tab,
    wall_thumbs: Vec<TextureHandle>,
    preview: Option<Preview>,
    live: Vec<LiveWindow>,
    live_at: Option<Instant>,
    thumbs: Thumbnails,
    session: Option<Session>,
    recording: bool,
    devices: Vec<Device>,
    webcams: Vec<Device>,
    camera: Option<LiveCamera>,
    /// Width to height of the webcam picture.
    camera_aspect: f32,
    /// Open "save template" dialog with the name typed so far.
    save_as: Option<String>,
    focus_name: bool,
    confirm_delete: bool,
    /// A menu covers the preview; live thumbnails would be drawn on top of it.
    overlay: bool,
    /// Main window before the recording: size, position in desktop pixels, maximized.
    restore: Option<(Vec2, egui::Pos2, bool)>,
    /// Settings and apps before the recording. Changes in the control window are only for one recording.
    before: Option<(Settings, Vec<Choice>)>,
    scenery: Option<Scenery>,
    page: Page,
    /// Where the control window was placed, in desktop pixels.
    control_placed: egui::Pos2,
    /// It was dragged somewhere else: recorded display and position, kept for the next recording.
    control_at: Option<(usize, egui::Pos2)>,
    msg: Message,
    dirty: bool,
}

fn line(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn setup_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let base = fonts.families[&FontFamily::Proportional].clone();
    let mut load = |key: &str, paths: &[&str]| -> bool {
        for p in paths {
            if let Ok(bytes) = std::fs::read(p) {
                fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let reg = load("ui", &[&format!("{win}\\Fonts\\segoeui.ttf"), "/usr/share/fonts/truetype/open-sans/OpenSans-Regular.ttf"]);
    let semi = load("ui-bold", &[&format!("{win}\\Fonts\\seguisb.ttf"), "/usr/share/fonts/truetype/open-sans/OpenSans-Semibold.ttf"]);
    let mut normal = base.clone();
    if reg {
        normal.insert(0, "ui".into());
    }
    let mut strong = normal.clone();
    if semi {
        strong.insert(0, "ui-bold".into());
    }
    fonts.families.insert(FontFamily::Proportional, normal);
    fonts.families.insert(FontFamily::Name("bold".into()), strong);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles = [
            (Small, FontId::proportional(12.5)),
            (Body, FontId::proportional(14.5)),
            (Button, FontId::proportional(14.5)),
            (Heading, bold(19.0)),
            (Monospace, FontId::monospace(13.0)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.icon_width = 19.0;
        s.spacing.icon_width_inner = 11.0;
        let v = &mut s.visuals;
        v.override_text_color = Some(INK);
        v.panel_fill = GROUND;
        v.window_fill = Color32::WHITE;
        v.extreme_bg_color = Color32::WHITE;
        v.selection.bg_fill = Color32::from_rgb(0xCF, 0xDD, 0xF3);
        v.selection.stroke = line(1.5, INK);
        let r = CornerRadius::same(8);
        for (w, fill, border) in [
            (&mut v.widgets.inactive, Color32::WHITE, Color32::from_rgb(0xB4, 0xBE, 0xC8)),
            (&mut v.widgets.hovered, Color32::from_rgb(0xF4, 0xF6, 0xF8), Color32::from_rgb(0x7E, 0x8A, 0x96)),
            (&mut v.widgets.active, TRACK, INK),
            (&mut v.widgets.open, Color32::WHITE, INK),
        ] {
            w.corner_radius = r;
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = line(1.0, border);
            w.fg_stroke = line(1.8, INK);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = line(1.0, LINE);
    });
}

fn texture(ctx: &egui::Context, name: &str, img: &image::RgbaImage) -> TextureHandle {
    let size = [img.width() as usize, img.height() as usize];
    ctx.load_texture(name, ColorImage::from_rgba_unmultiplied(size, img.as_raw()), TextureOptions::LINEAR)
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(bold(15.5)));
}

/// On/off switch.
fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> bool {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(44.0, 32.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let state = *on;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, state, name));
    let track = Rect::from_center_size(rect.center(), vec2(44.0, 24.0));
    let p = ui.painter();
    p.rect_filled(track, CornerRadius::same(12), if state { INK } else { Color32::from_rgb(0x7E, 0x8A, 0x96) });
    let t = ui.ctx().animate_bool(resp.id, state);
    p.circle_filled(pos2(egui::lerp(track.left() + 12.0..=track.right() - 12.0, t), track.center().y), 9.0, Color32::WHITE);
    if resp.has_focus() {
        p.rect_stroke(track.expand(2.0), CornerRadius::same(14), line(2.0, INK), StrokeKind::Outside);
    }
    resp.changed()
}

/// Name on the left, switch on the right.
fn switch_row(ui: &mut Ui, on: &mut bool, name: &str) -> bool {
    ui.horizontal(|ui| {
        heading(ui, name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| switch(ui, on, name)).inner
    })
    .inner
}

/// Checkbox.
fn check(ui: &mut Ui, on: &mut bool, name: &str) {
    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 32.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let state = *on;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, state, name));
    let b = Rect::from_center_size(rect.center(), vec2(19.0, 19.0));
    let border = if state || resp.hovered() || resp.has_focus() { INK } else { Color32::from_rgb(0x7E, 0x8A, 0x96) };
    ui.painter().rect(b, CornerRadius::same(4), if state { INK } else { Color32::WHITE }, line(1.3, border), StrokeKind::Inside);
    if state {
        let c = b.center();
        ui.painter().line(vec![c + vec2(-4.5, 0.2), c + vec2(-1.3, 3.4), c + vec2(4.6, -3.2)], line(2.0, Color32::WHITE));
    }
}

/// Segmented buttons.
fn segmented<T: PartialEq + Copy>(ui: &mut Ui, options: &[(T, String)], value: &mut T, pad: f32) -> bool {
    let before = *value;
    Frame::new().fill(TRACK).corner_radius(CornerRadius::same(9)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().button_padding = vec2(pad, 5.0);
        ui.horizontal(|ui| {
            for (v, label) in options {
                let on = *v == *value;
                let text = RichText::new(label).font(bold(13.5)).color(if on { Color32::WHITE } else { Color32::from_rgb(0x3C, 0x48, 0x55) });
                let b = egui::Button::new(text)
                    .fill(if on { INK } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7))
                    .selected(false);
                if ui.add(b).clicked() {
                    *value = *v;
                }
            }
        });
    });
    before != *value
}

/// Menu to choose a device. The list is refreshed on opening in case something was just plugged in.
fn device_menu(ui: &mut Ui, name: &str, width: f32, chosen: &mut Option<Device>, list: &mut Vec<Device>, refresh: fn() -> Vec<Device>) -> bool {
    let text = match &*chosen {
        None => "None chosen".to_string(),
        Some(d) if !list.iter().any(|x| x.id == d.id) => format!("{} (not connected)", d.name),
        Some(d) => d.name.clone(),
    };
    let mut changed = false;
    let r = egui::ComboBox::from_id_salt(name).width(width).truncate().selected_text(text).show_ui(ui, |ui| {
        ui.set_min_width(260.0);
        for d in list.iter() {
            // Also counts if the device was already chosen but switched off.
            changed |= ui.selectable_value(chosen, Some(d.clone()), &d.name).clicked();
        }
        if list.is_empty() {
            ui.label(RichText::new("No device found").color(MUTED));
        }
    });
    if r.response.clicked() {
        *list = refresh();
    }
    r.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name));
    changed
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

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);
        platform::attach(cc);
        let mut settings = Settings::load();
        if let Wallpaper::File(p) = &settings.wallpaper
            && !p.exists()
        {
            settings.wallpaper = Wallpaper::BuiltIn(0);
        }
        let monitors = platform::monitors();
        settings.monitor = settings.monitor.min(monitors.len().saturating_sub(1));
        let wall_thumbs = (0..wallpaper::count())
            .map(|i| {
                let img = wallpaper::render(&Wallpaper::BuiltIn(i), 240, 150).expect("built-in wallpaper");
                texture(&cc.egui_ctx, &format!("wall{i}"), &img)
            })
            .collect();
        Self {
            events: platform::load_apps(settings.extra.clone(), cc.egui_ctx.clone()),
            settings,
            monitors,
            apps: Vec::new(),
            order: Vec::new(),
            icons: Vec::new(),
            loading: true,
            listed: false,
            search: String::new(),
            tab: Tab::All,
            wall_thumbs,
            preview: None,
            live: Vec::new(),
            live_at: None,
            thumbs: Thumbnails::default(),
            session: None,
            recording: false,
            devices: platform::audio_devices(),
            webcams: platform::webcams(),
            camera: None,
            camera_aspect: 16.0 / 9.0,
            save_as: None,
            focus_name: false,
            confirm_delete: false,
            overlay: false,
            restore: None,
            before: None,
            scenery: None,
            page: Page::Apps,
            control_placed: egui::Pos2::ZERO,
            control_at: None,
            msg: Message::info("Double-click an icon to start the app in your video."),
            dirty: false,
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
        self.settings.monitor = self.settings.monitor.min(self.monitors.len().saturating_sub(1));
        for a in &mut self.apps {
            a.choice = self.settings.choices.get(&a.id).copied().unwrap_or_default();
        }
        self.sort();
        self.preview = None;
        self.live_at = None;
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
        let changed = current.as_ref().is_some_and(|n| self.settings.templates[n] != self.settings.to_template());
        let title = match &current {
            Some(n) if changed => format!("Template: {n} (edited)"),
            Some(n) => format!("Template: {n}"),
            None => "Templates".to_string(),
        };
        let menu = ui.menu_button(RichText::new(title).font(bold(14.5)), |ui| {
            ui.set_min_width(240.0);
            if self.settings.templates.is_empty() {
                ui.label(RichText::new("No templates saved yet").color(MUTED));
            }
            let names: Vec<String> = self.settings.templates.keys().cloned().collect();
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for n in names {
                    if ui.selectable_label(current.as_deref() == Some(&n), &n).clicked() {
                        self.load_template(&n);
                        ui.close();
                    }
                }
            });
            ui.separator();
            if let Some(n) = &current
                && changed
                && ui.button(format!("Save changes to “{n}”")).clicked()
            {
                self.save_template(n.clone());
                ui.close();
            }
            if ui.button("Save as new template").clicked() {
                self.save_as = Some(String::new());
                self.focus_name = true;
                ui.close();
            }
            if let Some(n) = &current
                && ui.button(format!("Delete “{n}”")).clicked()
            {
                self.confirm_delete = true;
                ui.close();
            }
        });
        self.overlay = menu.inner.is_some() || self.save_as.is_some() || self.confirm_delete;
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let style = Frame::popup(&ctx.style()).inner_margin(Margin::same(20)).corner_radius(CornerRadius::same(12));
        if let Some(mut name) = self.save_as.take() {
            let (mut keep, mut save) = (true, false);
            let modal = egui::Modal::new("save-template".into()).frame(style).show(ctx, |ui| {
                ui.set_width(340.0);
                let l = ui.label(RichText::new("Template name").font(bold(16.0)));
                let r = ui
                    .add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY).char_limit(60).margin(Margin::symmetric(10, 8)))
                    .labelled_by(l.id);
                if std::mem::take(&mut self.focus_name) {
                    r.request_focus();
                }
                let trimmed = name.trim().to_string();
                let exists = self.settings.templates.contains_key(&trimmed);
                ui.label(
                    RichText::new(if exists {
                        "This template already exists and will be replaced."
                    } else {
                        "Saves everything except file name and save location."
                    })
                    .size(13.0)
                    .color(if exists { RED } else { MUTED }),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = RichText::new(if exists { "Replace" } else { "Save" }).font(bold(14.5)).color(Color32::WHITE);
                    let ok = ui.add_enabled(!trimmed.is_empty(), egui::Button::new(text).fill(INK).stroke(Stroke::NONE)).clicked();
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !trimmed.is_empty();
                    save = ok || enter;
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                });
            });
            if save {
                self.save_template(name.trim().to_string());
            } else if keep && !modal.should_close() {
                self.save_as = Some(name);
            }
        }
        if self.confirm_delete {
            let name = self.settings.template.clone().unwrap_or_default();
            let modal = egui::Modal::new("delete-template".into()).frame(style).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new(format!("Delete template “{name}”?")).font(bold(16.0)));
                ui.label(RichText::new("Your current setup stays as it is.").size(13.0).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = RichText::new("Delete").font(bold(14.5)).color(Color32::WHITE);
                    if ui.add(egui::Button::new(text).fill(RED).stroke(Stroke::NONE)).clicked() {
                        self.settings.templates.remove(&name);
                        self.settings.template = None;
                        self.msg = Message::info(format!("Template “{name}” deleted."));
                        self.dirty = true;
                        self.confirm_delete = false;
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_delete = false;
                    }
                });
            });
            if modal.should_close() {
                self.confirm_delete = false;
            }
        }
    }

    fn format_picker(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            heading(ui, "Format");
            let before = self.settings.format;
            let r = egui::ComboBox::from_id_salt("format").width(170.0).height(420.0).selected_text(before.label()).show_ui(ui, |ui| {
                ui.set_min_width(220.0);
                ui.selectable_value(&mut self.settings.format, Format::Display, Format::Display.label());
                for (name, list) in Format::GROUPS {
                    ui.add_space(6.0);
                    ui.label(RichText::new(name).size(12.5).color(MUTED));
                    for f in list {
                        let r = ui.selectable_value(&mut self.settings.format, *f, f.label());
                        if let Some((w, h)) = f.size() {
                            r.on_hover_text(format!("{w} × {h}"));
                        }
                    }
                }
            });
            r.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Video format"));
            self.dirty |= self.settings.format != before;
        });
    }

    /// Resolution, or how the display fits into the chosen format.
    fn size_picker(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            if self.settings.format == Format::Display {
                heading(ui, "Resolution");
                self.dirty |= segmented(ui, &Resolution::ALL.map(|r| (r, r.label().to_string())), &mut self.settings.resolution, 13.0);
            } else {
                heading(ui, "Picture");
                let options = [(Fit::Whole, "Whole display".to_string()), (Fit::Fill, "Fill video".to_string())];
                self.dirty |= segmented(ui, &options, &mut self.settings.fit, 13.0);
            }
        });
    }

    fn quality_picker(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            heading(ui, "Quality");
            self.dirty |= segmented(ui, &Quality::ALL.map(|q| (q, q.label().to_string())), &mut self.settings.quality, 13.0);
        });
    }

    fn microphone_picker(&mut self, ui: &mut Ui, width: f32) {
        ui.vertical(|ui| {
            heading(ui, "Microphone");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mut on = self.settings.microphone().is_some();
                if switch(ui, &mut on, "Record microphone") {
                    self.settings.mic = on;
                    if on && self.settings.audio.is_none() {
                        self.devices = platform::audio_devices();
                        self.settings.audio = self.devices.first().cloned();
                        if self.settings.audio.is_none() {
                            self.msg = Message::error("No microphone found.");
                        }
                    }
                    self.dirty = true;
                }
                if device_menu(ui, "Microphone device", width, &mut self.settings.audio, &mut self.devices, platform::audio_devices) {
                    self.settings.mic = true;
                    self.dirty = true;
                }
            });
        });
    }

    fn pc_sound_picker(&mut self, ui: &mut Ui, width: f32) {
        ui.vertical(|ui| {
            heading(ui, "PC sound");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let s = &mut self.settings;
                self.dirty |= switch(ui, &mut s.system_audio, "Record PC sound");
                let r = egui::ComboBox::from_id_salt("pc-sound").width(width).truncate().selected_text(s.sound_from.label()).show_ui(ui, |ui| {
                    for from in SoundFrom::ALL {
                        // Choosing something also switches it on, as with the microphone.
                        if ui.selectable_value(&mut s.sound_from, from, from.label()).clicked() {
                            s.system_audio = true;
                            self.dirty = true;
                        }
                    }
                });
                r.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Which PC sound"));
            });
        });
    }

    fn webcam_picker(&mut self, ui: &mut Ui, width: f32) {
        ui.vertical(|ui| {
            heading(ui, "Webcam");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let w = &mut self.settings.webcam;
                if switch(ui, &mut w.on, "Show webcam") {
                    if w.on && w.device.is_none() {
                        self.webcams = platform::webcams();
                        w.device = self.webcams.first().cloned();
                        if w.device.is_none() {
                            w.on = false;
                            self.msg = Message::error("No webcam found.");
                        }
                    }
                    if w.on && w.device.is_some() {
                        self.msg = Message::info("Drag the webcam to move it, drag its round handle to resize it.");
                    }
                    self.dirty = true;
                }
                self.dirty |= device_menu(ui, "Webcam device", width, &mut w.device, &mut self.webcams, platform::webcams);
            });
        });
    }

    fn webcam_size(&mut self, ui: &mut Ui) {
        if !self.settings.webcam.on {
            return;
        }
        ui.vertical(|ui| {
            heading(ui, "Webcam size");
            ui.spacing_mut().slider_width = 120.0;
            // Visible on white as well.
            ui.visuals_mut().widgets.inactive.bg_fill = TRACK;
            let mut percent = self.settings.webcam.size * 100.0;
            let slider = egui::Slider::new(&mut percent, Webcam::MIN * 100.0..=100.0).show_value(false);
            let r = ui.add(slider);
            r.widget_info(|| egui::WidgetInfo::slider(true, percent as f64, "Webcam size in percent"));
            if r.changed() {
                self.settings.webcam.size = percent / 100.0;
                self.dirty = true;
            }
        });
    }

    /// Opens, switches or closes the webcam for the preview and fetches new pictures.
    fn update_camera(&mut self, ctx: &egui::Context) {
        let wanted = self.settings.webcam.device.as_ref().filter(|_| self.settings.webcam.on);
        if self.camera.as_ref().map(|c| &c.device) != wanted.map(|d| &d.id) {
            self.camera = None;
            self.camera = wanted.map(|d| LiveCamera { device: d.id.clone(), camera: Camera::open(d), tex: None, number: 0, reported: false });
        }
        let Some(c) = &mut self.camera else { return };
        if let Some(e) = c.camera.error() {
            c.tex = None;
            if !std::mem::replace(&mut c.reported, true) {
                self.msg = Message::error(e);
            }
            return;
        }
        if let Some(f) = c.camera.frame()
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

    fn monitor(&self) -> Option<&MonitorInfo> {
        self.monitors.get(self.settings.monitor)
    }

    fn set_wallpaper(&mut self, wp: Wallpaper) {
        if self.settings.wallpaper != wp {
            self.settings.wallpaper = wp;
            self.preview = None;
            self.dirty = true;
        }
    }

    /// Everything a recording needs, from the current settings.
    fn config(&mut self, m: &MonitorInfo, output: Option<PathBuf>) -> Result<SessionConfig, String> {
        let s = &self.settings;
        let display = (m.w as u32, m.h as u32);
        let out_size = s.output_size(display.0, display.1);
        let layout = FrameLayout::new(display, out_size, s.fit, s.section);
        if self.scenery.as_ref().is_none_or(|x| x.of != s.wallpaper) {
            let image = wallpaper::render(&s.wallpaper, display.0, display.1)?;
            self.scenery = Some(Scenery {
                of: s.wallpaper.clone(),
                dark: wallpaper::wants_dark_labels(&image),
                background: (!layout.covers(out_size)).then(|| Arc::new(wallpaper::backdrop(&image, out_size.0, out_size.1))),
                image: Arc::new(image),
            });
        }
        let scenery = self.scenery.as_ref().expect("was just made");
        Ok(SessionConfig {
            background: scenery.background.clone(),
            layout,
            system_audio: s.system_audio,
            sound_from: s.sound_from,
            webcam: s.webcam.clone(),
            label_dark: scenery.dark,
            label_shadow: matches!(s.wallpaper, Wallpaper::File(_)),
            wallpaper: scenery.image.clone(),
            apps: self.apps.clone(),
            taskbar: s.taskbar,
            cursor: s.cursor,
            audio: s.microphone().cloned(),
            out_size,
            fps: s.fps,
            bitrate: s.quality.bitrate(out_size.0, out_size.1, s.fps),
            output,
            monitor: m.clone(),
        })
    }

    fn start(&mut self, ctx: &egui::Context, record: bool) {
        let Some(m) = self.monitor().cloned() else {
            self.msg = Message::error("No display found.");
            return;
        };
        if self.settings.webcam.on && self.settings.webcam.device.is_none() {
            self.msg = Message::error("Choose a webcam or switch it off.");
            return;
        }
        self.scenery = None;
        let output = if record { self.settings.next_output().map(Some) } else { Ok(None) };
        let cfg = match output.and_then(|o| self.config(&m, o)) {
            Ok(c) => c,
            Err(e) => {
                self.msg = Message::error(e);
                return;
            }
        };
        // The recording needs the webcam for itself.
        self.camera = None;
        self.thumbs.clear();
        self.recording = record;
        self.before = Some((self.settings.clone(), self.apps.iter().map(|a| a.choice).collect()));
        self.page = Page::Apps;
        self.search.clear();
        self.msg = Message::info("");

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
            let [x, y, w, h] = WebcamPlace::new(&m, &cfg.layout, cfg.out_size).rect(&cfg.webcam, self.camera_aspect).map(|v| v as f32);
            Rect::from_min_size(pos2(x, y), vec2(w, h))
        });
        let other = self.monitors.iter().enumerate().find(|(i, _)| *i != self.settings.monitor).map(|(_, m)| m);
        self.control_placed = match self.control_at {
            Some((monitor, p)) if monitor == self.settings.monitor => p,
            _ => control_place(&m, other, self.settings.taskbar, webcam),
        };
        for c in [
            ViewportCommand::Maximized(false),
            ViewportCommand::EnableButtons { close: true, minimized: true, maximize: false },
            ViewportCommand::MinInnerSize(vec2(CONTROL.x, 360.0)),
            ViewportCommand::MaxInnerSize(vec2(640.0, 1200.0)),
            ViewportCommand::InnerSize(vec2(CONTROL.x, control_height(other.unwrap_or(&m)))),
            ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop),
            ViewportCommand::OuterPosition(self.control_placed / ppp),
        ] {
            ctx.send_viewport_cmd(c);
        }
        self.session = Some(Session::start(cfg, ctx.clone()));
    }

    fn finish(&mut self, ctx: &egui::Context, result: Result<Option<PathBuf>, String>) {
        let webcam = self.session.take().map(|s| s.webcam());
        if let Some((settings, choices)) = self.before.take() {
            if settings.wallpaper != self.settings.wallpaper {
                self.preview = None;
            }
            self.settings = settings;
            for (a, c) in self.apps.iter_mut().zip(choices) {
                a.choice = c;
            }
        }
        // Keep the place the webcam was dragged to.
        if let Some(w) = webcam {
            let old = &mut self.settings.webcam;
            self.dirty |= (w.x, w.y, w.size) != (old.x, old.y, old.size);
            (old.x, old.y, old.size) = (w.x, w.y, w.size);
        }
        self.scenery = None;
        self.search.clear();
        self.msg = match result {
            Ok(Some(p)) => Message {
                text: format!("Saved: {}", p.file_name().unwrap_or_default().to_string_lossy()),
                error: false,
                file: Some(p),
            },
            Ok(None) => Message::info("Test run finished. Nothing was recorded."),
            Err(e) => Message::error(e),
        };
        platform::exclude_from_capture(false);
        let ppp = ctx.pixels_per_point();
        if let Some(r) = ctx.input(|i| i.viewport().outer_rect.filter(|_| i.viewport().minimized != Some(true))) {
            let at = r.min * ppp;
            if (at - self.control_placed).length() > 4.0 {
                self.control_at = Some((self.settings.monitor, at));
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
        self.live_at = None;
    }

    /// Passes on what was changed in the control window.
    fn update_session(&mut self, shown: &Webcam) {
        if self.settings.webcam != *shown
            && let Some(s) = &mut self.session
        {
            s.set_webcam(self.settings.webcam.clone());
        }
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let Some(m) = self.monitor().cloned() else { return };
        match self.config(&m, None) {
            Ok(cfg) => {
                if let Some(s) = &mut self.session {
                    s.update(cfg);
                }
            }
            Err(e) => {
                // Only the wallpaper can fail: keep the one before.
                self.msg = Message::error(e);
                if let Some(s) = &self.scenery {
                    self.settings.wallpaper = s.of.clone();
                }
            }
        }
    }

    /// The window while recording: duration, pause, stop, apps and settings.
    fn control(&mut self, ctx: &egui::Context, state: &SessionState) {
        let frame = Frame::new().fill(Color32::WHITE).inner_margin(Margin::symmetric(16, 12));
        let (big, note) = match state {
            SessionState::Countdown(n) => (format!("Starting in {n}"), None),
            SessionState::Running { seconds, paused, note } => {
                (if *paused { format!("{} paused", time_text(*seconds)) } else { time_text(*seconds) }, note.clone())
            }
            _ => ("Saving".into(), None),
        };
        let busy = !matches!(state, SessionState::Countdown(_) | SessionState::Running { .. });
        egui::TopBottomPanel::top("control-state").frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.recording && let SessionState::Running { paused, .. } = state {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 34.0), Sense::hover());
                    if *paused {
                        for x in [-3.5, 3.5] {
                            ui.painter().rect_filled(Rect::from_center_size(r.center() + vec2(x, 0.0), vec2(4.0, 14.0)), 1, INK);
                        }
                    } else {
                        ui.painter().circle_filled(r.center(), 6.5, RED);
                    }
                }
                ui.label(RichText::new(big).font(bold(21.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let stop = egui::Button::new(RichText::new(if self.recording { "Stop" } else { "End test run" }).font(bold(14.5)).color(Color32::WHITE))
                        .fill(if self.recording { RED } else { INK })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(17));
                    if ui.add_enabled(!busy, stop).on_hover_text(STOP_HOTKEY).clicked()
                        && let Some(s) = &mut self.session
                    {
                        s.stop();
                    }
                    if self.recording && let SessionState::Running { paused, .. } = state {
                        let text = RichText::new(if *paused { "Resume" } else { "Pause" }).font(bold(14.5));
                        let b = ui.add(egui::Button::new(text).corner_radius(CornerRadius::same(17))).on_hover_text(PAUSE_HOTKEY);
                        if b.clicked()
                            && let Some(s) = &mut self.session
                        {
                            s.toggle_pause();
                        }
                    }
                });
            });
            let error = Some(&self.msg.text).filter(|_| self.msg.error).cloned();
            if let Some(text) = note.or(error) {
                ui.add(egui::Label::new(RichText::new(text).size(13.0).color(RED)).wrap());
            }
        });
        egui::TopBottomPanel::bottom("control-hint").frame(frame).show(ctx, |ui| {
            let run = if self.recording { "recording" } else { "test run" };
            ui.label(RichText::new(format!("This window is not in the video. Changes apply to this {run} only.")).size(12.5).color(MUTED));
            ui.label(RichText::new(format!("Hide or show it: {WINDOW_HOTKEY}")).size(12.5).color(MUTED));
        });
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if busy {
                ui.disable();
            }
            segmented(ui, &[(Page::Apps, "Apps".to_string()), (Page::Settings, "Settings".to_string())], &mut self.page, 18.0);
            ui.add_space(4.0);
            match self.page {
                Page::Apps => self.app_list(ui, ctx),
                Page::Settings => {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.control_settings(ui));
                }
            }
        });
    }

    fn control_settings(&mut self, ui: &mut Ui) {
        let width = 230.0;
        self.webcam_picker(ui, width);
        self.webcam_size(ui);
        ui.add_space(4.0);
        if self.recording {
            self.microphone_picker(ui, width);
            ui.add_space(4.0);
            self.dirty |= switch_row(ui, &mut self.settings.system_audio, "PC sound");
            if self.settings.system_audio {
                self.dirty |= segmented(ui, &SoundFrom::ALL.map(|s| (s, s.label().to_string())), &mut self.settings.sound_from, 13.0);
                ui.add_space(4.0);
            }
        }
        self.wallpaper_picker(ui);
        ui.add_space(4.0);
        self.desktop_switches(ui);
    }

    fn header(&mut self, ctx: &egui::Context) {
        let frame = Frame::new().fill(Color32::WHITE).inner_margin(Margin::symmetric(24, 12));
        egui::TopBottomPanel::top("header").frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Set up recording");
                ui.add_space(16.0);
                self.template_menu(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().button_padding = vec2(20.0, 10.0);
                    let ready = self.listed;
                    let rec = egui::Button::new(RichText::new("Start recording").font(bold(15.0)).color(Color32::WHITE))
                        .fill(RED)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(21));
                    if ui.add_enabled(ready, rec).clicked() {
                        self.start(ctx, true);
                    }
                    let test = egui::Button::new(RichText::new("Test run").font(bold(15.0))).corner_radius(CornerRadius::same(21));
                    if ui
                        .add_enabled(ready, test)
                        .on_hover_text("Shows the clean desktop without recording")
                        .clicked()
                    {
                        self.start(ctx, false);
                    }
                });
            });
        });
    }

    fn side(&mut self, ctx: &egui::Context) {
        let frame = Frame::new().fill(Color32::WHITE).inner_margin(Margin { left: 20, right: 20, top: 18, bottom: 14 });
        egui::SidePanel::right("selection").resizable(false).exact_width(404.0).frame(frame).show(ctx, |ui| {
            heading(ui, "Display");
            ui.columns(self.monitors.len().clamp(1, 3), |cols| {
                for (i, m) in self.monitors.iter().enumerate().take(3) {
                    let on = i == self.settings.monitor;
                    let ui = &mut cols[i];
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, &m.name));
                    let stroke = if on { line(2.0, INK) } else { line(1.0, LINE) };
                    ui.painter().rect(rect, CornerRadius::same(9), GROUND, stroke, StrokeKind::Inside);
                    ui.painter().text(rect.left_top() + vec2(12.0, 8.0), Align2::LEFT_TOP, &m.name, bold(14.0), INK);
                    ui.painter().text(
                        rect.left_bottom() + vec2(12.0, -8.0),
                        Align2::LEFT_BOTTOM,
                        format!("{} × {}", m.w, m.h),
                        FontId::proportional(12.5),
                        MUTED,
                    );
                    if resp.clicked() && !on {
                        self.settings.monitor = i;
                        self.preview = None;
                        self.live_at = None;
                        self.dirty = true;
                    }
                }
            });

            ui.add_space(6.0);
            self.wallpaper_picker(ui);
            ui.add_space(2.0);
            self.desktop_switches(ui);
            ui.separator();
            self.app_list(ui, ctx);
        });
    }

    fn wallpaper_picker(&mut self, ui: &mut Ui) {
        heading(ui, "Wallpaper");
        // While recording there is no file dialog, it would be in the video. Only the own image from before is offered.
        let kept = self.before.as_ref().map(|(s, _)| s.wallpaper.clone());
        let own_button = kept.as_ref().is_none_or(|w| matches!(w, Wallpaper::File(_)));
        ui.horizontal(|ui| {
            let own = matches!(self.settings.wallpaper, Wallpaper::File(_));
            let w = (ui.available_width() - 3.0 * 8.0 - if own_button { 108.0 + 8.0 } else { 0.0 }) / 4.0;
            for i in 0..self.wall_thumbs.len() {
                let on = self.settings.wallpaper == Wallpaper::BuiltIn(i);
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 42.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, wallpaper::name(i)));
                egui::Image::new(&self.wall_thumbs[i]).corner_radius(CornerRadius::same(7)).paint_at(ui, rect);
                let s = if on { line(3.0, INK) } else { line(1.0, Color32::from_rgb(0xC9, 0xD0, 0xD7)) };
                ui.painter().rect_stroke(rect, CornerRadius::same(7), s, StrokeKind::Outside);
                if resp.on_hover_text(wallpaper::name(i)).clicked() {
                    self.set_wallpaper(Wallpaper::BuiltIn(i));
                }
            }
            if !own_button {
                return;
            }
            let b = egui::Button::new(RichText::new("Your image").font(bold(13.5)))
                .stroke(if own { line(2.0, INK) } else { line(1.0, Color32::from_rgb(0xB4, 0xBE, 0xC8)) })
                .min_size(vec2(108.0, 42.0));
            if ui.add(b).clicked() {
                let chosen = kept.or_else(|| {
                    let dialog = rfd::FileDialog::new().set_title("Choose wallpaper").add_filter("Images", &["jpg", "jpeg", "png", "webp", "bmp"]);
                    dialog.pick_file().map(Wallpaper::File)
                });
                if let Some(w) = chosen {
                    self.set_wallpaper(w);
                }
            }
        });
    }

    fn desktop_switches(&mut self, ui: &mut Ui) {
        for (name, on) in [("Show taskbar", &mut self.settings.taskbar), ("Show mouse pointer", &mut self.settings.cursor)] {
            self.dirty |= switch_row(ui, on, name);
        }
    }

    fn app_list(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        // The control window has a tab with this name, and a file dialog would be in the video.
        if self.session.is_none() {
            ui.horizontal(|ui| {
                heading(ui, "Apps");
                if self.loading {
                    ui.spinner();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().button_padding = vec2(10.0, 4.0);
                    if ui.button("Add program").on_hover_text("For programs that are not in the Start menu").clicked()
                        && let Some(p) = rfd::FileDialog::new().set_title("Choose program").add_filter("Programs", &["exe"]).pick_file()
                        && !self.settings.extra.contains(&p)
                    {
                        self.settings.extra.push(p);
                        self.dirty = true;
                        self.reload_apps(ctx);
                    }
                });
            });
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(RichText::new("Search apps").color(MUTED))
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(10, 8)),
        );

        let n_desk = self.apps.iter().filter(|a| a.on_desktop).count();
        let n_sel = self.apps.iter().filter(|a| a.selected()).count();
        ui.horizontal(|ui| {
            segmented(
                ui,
                &[
                    (Tab::All, format!("All {}", self.apps.len())),
                    (Tab::Desktop, format!("Desktop {n_desk}")),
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
            ui.spacing_mut().button_padding = vec2(8.0, 3.0);
            ui.menu_button(RichText::new(if needle.is_empty() { "Change all" } else { "Change results" }).size(13.0), |ui| {
                ui.set_min_width(170.0);
                let mut apply: Option<Box<dyn Fn(&mut Choice)>> = None;
                for m in [WindowMode::Launchable, WindowMode::Off] {
                    if ui.button(format!("Window: {}", m.label())).clicked() {
                        apply = Some(Box::new(move |c| c.window = m));
                    }
                }
                if ui.button("Hide icons").clicked() {
                    apply = Some(Box::new(|c| c.icon = false));
                }
                if let Some(f) = apply {
                    for &i in &visible {
                        f(&mut self.apps[i].choice);
                    }
                    self.dirty = true;
                    ui.close();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                ui.allocate_ui_with_layout(vec2(112.0, 20.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(112.0);
                    ui.label(RichText::new("Window").size(13.0).color(MUTED));
                });
                ui.add_sized([40.0, 20.0], egui::Label::new(RichText::new("Icon").size(13.0).color(MUTED)));
            });
        });

        if visible.is_empty() {
            ui.add_space(12.0);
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
                .color(MUTED),
            );
            return;
        }

        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW - 8.0, visible.len(), |ui, range| {
            for &i in &visible[range] {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW - 8.0), Sense::hover());
                ui.painter().hline(rect.x_range(), rect.bottom() + 4.0, line(1.0, Color32::from_rgb(0xEB, 0xEE, 0xF1)));
                let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("row", i)).layout(Layout::left_to_right(Align::Center)));
                let ui = &mut row;
                let (ir, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                match &self.icons[i] {
                    Some(t) => egui::Image::new(t).paint_at(ui, ir),
                    None => {
                        ui.painter().rect_filled(ir, CornerRadius::same(6), TRACK);
                    }
                }
                let a = &mut self.apps[i];
                let before = a.choice;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(12.0);
                    ui.spacing_mut().button_padding = vec2(9.0, 4.0);
                    ui.spacing_mut().interact_size.y = 32.0;
                    egui::ComboBox::from_id_salt(("mode", i))
                        .width(112.0)
                        .selected_text(a.choice.window.label())
                        .show_ui(ui, |ui| {
                            for m in WindowMode::ALL {
                                ui.selectable_value(&mut a.choice.window, m, m.label());
                            }
                        })
                        .response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, format!("{}: window", a.name)));
                    ui.allocate_ui_with_layout(vec2(40.0, 32.0), Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                        check(ui, &mut a.choice.icon, &format!("{}: desktop icon", a.name));
                    });
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(&a.name).truncate()).on_hover_text(&a.name);
                    });
                });
                if a.choice != before {
                    // An icon that cannot open its window is rarely intended.
                    if a.choice.icon && !before.icon && a.choice.window == WindowMode::Off {
                        a.choice.window = WindowMode::Launchable;
                    }
                    self.dirty = true;
                    self.live_at = None;
                }
            }
        });
    }

    fn center(&mut self, ctx: &egui::Context) {
        let video = Frame::new().fill(GROUND).inner_margin(Margin { left: 24, right: 24, top: 10, bottom: 18 });
        egui::TopBottomPanel::bottom("video").frame(video).show(ctx, |ui| {
            self.target_row(ui);
            ui.add_space(8.0);
            let wide = ui.available_width() > 880.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 24.0;
                self.format_picker(ui);
                self.size_picker(ui);
                ui.vertical(|ui| {
                    heading(ui, "Frames per second");
                    self.dirty |= segmented(ui, &[30u32, 60].map(|f| (f, format!("  {f}  "))), &mut self.settings.fps, 18.0);
                });
                if wide {
                    self.quality_picker(ui);
                }
            });
            if !wide {
                ui.add_space(6.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 24.0;
                    self.quality_picker(ui);
                    self.webcam_picker(ui, 160.0);
                    self.webcam_size(ui);
                });
            }
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 24.0;
                self.microphone_picker(ui, 168.0);
                self.pc_sound_picker(ui, 180.0);
                if wide {
                    self.webcam_picker(ui, 168.0);
                    self.webcam_size(ui);
                }
            });
        });

        egui::CentralPanel::default().frame(Frame::new().fill(GROUND).inner_margin(Margin::same(24))).show(ctx, |ui| {
            let Some(m) = self.monitor().cloned() else {
                ui.label("No display found.");
                return;
            };
            let avail = ui.available_size() - vec2(0.0, 92.0);
            let (ow, oh) = self.settings.output_size(m.w as u32, m.h as u32);
            let aspect = ow as f32 / oh as f32;
            let w = avail.x.min(avail.y * aspect);
            let size = vec2(w, w / aspect);
            let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
            let rect = Rect::from_center_size(outer.center(), size);
            self.paint_preview(ui, rect, &m);

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let missing: Vec<&str> = self
                    .apps
                    .iter()
                    .enumerate()
                    .filter(|(i, a)| a.choice.window == WindowMode::Open && !self.live.iter().any(|l| l.app == *i))
                    .map(|(_, a)| a.name.as_str())
                    .take(3)
                    .collect();
                if self.msg.error {
                    ui.label(RichText::new(&self.msg.text).color(RED));
                } else {
                    ui.label(&self.msg.text);
                }
                if let Some(p) = self.msg.file.clone()
                    && ui.button("Show in folder").clicked()
                {
                    platform::show_file(&p);
                }
                if !missing.is_empty() {
                    ui.label(RichText::new(format!("Opens when you start: {}", missing.join(", "))).color(MUTED));
                }
            });
            let format = match self.settings.format {
                Format::Display => String::new(),
                f => format!("{}, ", f.label()),
            };
            let sound = match (self.settings.microphone().is_some(), self.settings.system_audio) {
                (true, true) => "with microphone and PC sound",
                (true, false) => "with microphone",
                (false, true) => "with PC sound",
                (false, false) => "without sound",
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 18.0;
                ui.label(RichText::new(size_text(self.settings.megabytes_per_minute((ow, oh)))).font(bold(13.0)))
                    .on_hover_text("Estimated for a lot of motion");
                ui.label(RichText::new("Less with little motion").size(13.0).color(MUTED));
            });
            let details = format!("{}, {format}{ow} × {oh}, {} fps, MP4 {sound}", m.name, self.settings.fps);
            ui.add(egui::Label::new(RichText::new(details).size(13.0).color(MUTED)).truncate());
        });
    }

    fn target_row(&mut self, ui: &mut Ui) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 24.0;
            ui.vertical(|ui| {
                let l = ui.label(RichText::new("File name").font(bold(15.5)));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let r = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.settings.file_name)
                                .hint_text(RichText::new("Recording with date and time").color(MUTED))
                                .desired_width(250.0)
                                .margin(Margin::symmetric(10, 8)),
                        )
                        .labelled_by(l.id);
                    self.dirty |= r.changed();
                    ui.label(RichText::new(".mp4").color(MUTED));
                });
            });
            ui.vertical(|ui| {
                heading(ui, "Save location");
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let folder = self.settings.output_dir();
                    let text = folder.display().to_string();
                    let w = (ui.available_width() - 90.0).max(120.0);
                    Frame::new()
                        .fill(Color32::WHITE)
                        .stroke(line(1.0, LINE))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 0))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(vec2(w - 22.0, 34.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(&text).truncate()).on_hover_text(&text);
                                ui.allocate_space(vec2(ui.available_width(), 0.0));
                            });
                        });
                    if ui.button("Change").clicked()
                        && let Some(p) = rfd::FileDialog::new().set_title("Choose save location").set_directory(&folder).pick_folder()
                    {
                        self.settings.folder = Some(p);
                        self.dirty = true;
                    }
                });
            });
        });
    }

    /// Shows the finished video; `canvas` has its shape.
    fn paint_preview(&mut self, ui: &mut Ui, canvas: Rect, m: &MonitorInfo) {
        if self.preview.is_none() {
            let (w, h) = (1280, (1280.0 * m.h as f32 / m.w as f32) as u32);
            match wallpaper::render(&self.settings.wallpaper, w, h) {
                Ok(image) => {
                    let dark = wallpaper::wants_dark_labels(&image);
                    self.preview = Some(Preview { tex: texture(ui.ctx(), "preview", &image), dark, image, backdrop: None });
                }
                Err(e) => {
                    self.msg = Message::error(e);
                    self.settings.wallpaper = Wallpaper::BuiltIn(0);
                    ui.ctx().request_repaint();
                    return;
                }
            }
        }
        let Some(preview) = &mut self.preview else { return };
        let display = (m.w as u32, m.h as u32);
        let out = self.settings.output_size(display.0, display.1);
        let layout = FrameLayout::new(display, out, self.settings.fit, self.settings.section);
        if !layout.covers(out) {
            let shape = (out.0 / 8, out.1 / 8);
            if preview.backdrop.as_ref().is_none_or(|b| b.1 != shape) {
                let img = wallpaper::backdrop(&preview.image, shape.0, shape.1);
                preview.backdrop = Some((texture(ui.ctx(), "backdrop", &img), shape));
            }
            if let Some((t, _)) = &preview.backdrop {
                egui::Image::new(t).paint_at(ui, canvas);
            }
        }
        // The whole display in preview coordinates; with "Fill" it sticks out of the video.
        let (src, dst) = (layout.src.map(|v| v as f32), layout.dst.map(|v| v as f32));
        let to_canvas = canvas.width() / out.0 as f32;
        let scale = dst[2] / src[2];
        let rect = Rect::from_min_size(
            canvas.min + vec2(dst[0] - src[0] * scale, dst[1] - src[1] * scale) * to_canvas,
            vec2(m.w as f32, m.h as f32) * scale * to_canvas,
        );
        self.drag_section(ui, canvas, &layout, m, scale * to_canvas);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(canvas).id_salt("display"));
        child.set_clip_rect(ui.clip_rect().intersect(canvas).intersect(rect));
        self.paint_display(&mut child, rect, canvas.intersect(rect), self.webcam_rect(canvas, out), m);
        self.paint_webcam(ui, canvas, out);
        ui.painter().rect_stroke(canvas, CornerRadius::ZERO, line(1.0, Color32::from_rgb(0xC9, 0xD0, 0xD7)), StrokeKind::Outside);
    }

    /// With "Fill", dragging the preview chooses which part of the display is visible.
    fn drag_section(&mut self, ui: &mut Ui, canvas: Rect, layout: &FrameLayout, m: &MonitorInfo, scale: f32) {
        let free = vec2(m.w as f32 - layout.src[2] as f32, m.h as f32 - layout.src[3] as f32) * scale;
        if free.max_elem() < 1.0 {
            return;
        }
        let r = ui.interact(canvas, ui.id().with("section"), Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab);
        let r = r.on_hover_text("Drag to choose the visible part");
        let moved = if free.x >= free.y { r.drag_delta().x / free.x } else { r.drag_delta().y / free.y };
        self.settings.section = (self.settings.section - moved).clamp(0.0, 1.0);
        self.dirty |= r.drag_stopped();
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

    fn paint_webcam(&mut self, ui: &mut Ui, canvas: Rect, out: (u32, u32)) {
        let Some(rect) = self.webcam_rect(canvas, out) else { return };
        let body = ui.interact(rect, ui.id().with("webcam"), Sense::drag()).on_hover_cursor(egui::CursorIcon::Move);
        let w = &mut self.settings.webcam;
        // The handle sits at the corner facing the middle, the opposite corner stays in place.
        let (left, top) = (w.x > 0.5, w.y > 0.5);
        let corner = pos2(if left { rect.left() } else { rect.right() }, if top { rect.top() } else { rect.bottom() });
        let cursor = if left == top { egui::CursorIcon::ResizeNwSe } else { egui::CursorIcon::ResizeNeSw };
        let handle = ui.interact(Rect::from_center_size(corner, Vec2::splat(24.0)), ui.id().with("webcam-size"), Sense::drag()).on_hover_cursor(cursor);

        let free = canvas.size() - rect.size();
        let moved = |pos: f32, delta: f32, free: f32| if free > 0.5 { (pos + delta / free).clamp(0.0, 1.0) } else { pos };
        w.x = moved(w.x, body.drag_delta().x, free.x);
        w.y = moved(w.y, body.drag_delta().y, free.y);
        let d = handle.drag_delta();
        let (dx, dy) = (if left { -d.x } else { d.x }, if top { -d.y } else { d.y } * self.camera_aspect);
        let grown = if dx.abs() > dy.abs() { dx } else { dy };
        if grown != 0.0 {
            w.size = ((rect.width() + grown) / canvas.width()).clamp(Webcam::MIN, 1.0);
        }
        self.dirty |= body.drag_stopped() || handle.drag_stopped();

        match self.camera.as_ref().and_then(|c| c.tex.as_ref()) {
            Some(t) => egui::Image::new(t).paint_at(ui, rect),
            None => {
                ui.painter().rect_filled(rect, CornerRadius::ZERO, INK);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Webcam", bold(13.0), Color32::WHITE);
            }
        }
        if body.hovered() || body.dragged() || handle.hovered() || handle.dragged() {
            ui.painter().rect_stroke(rect, CornerRadius::ZERO, line(2.0, Color32::WHITE), StrokeKind::Outside);
        }
        ui.painter().circle(corner, 6.0, Color32::WHITE, line(1.5, INK));
    }

    fn paint_display(&mut self, ui: &mut Ui, rect: Rect, visible: Rect, webcam: Option<Rect>, m: &MonitorInfo) {
        let Some(preview) = &self.preview else { return };
        egui::Image::new(&preview.tex).paint_at(ui, rect);
        let p = ui.painter().clone();
        let k = rect.width() / m.w as f32;
        let bar_h = if self.settings.taskbar { 48.0 * m.scale } else { 0.0 };
        let ink = if preview.dark { INK } else { Color32::WHITE };

        let shown: Vec<usize> = (0..self.apps.len()).filter(|&i| self.apps[i].choice.icon).collect();
        for (c, &i) in icon_cells(shown.len(), m.w as f32, m.h as f32, m.scale, bar_h).iter().zip(&shown) {
            let icon = Rect::from_min_size(
                rect.min + vec2(c.x + (c.w - c.icon) / 2.0, c.y + 6.0 * m.scale) * k,
                Vec2::splat(c.icon * k),
            );
            match &self.icons[i] {
                Some(t) => egui::Image::new(t).paint_at(ui, icon),
                None => {
                    p.rect_filled(icon, CornerRadius::same(4), TRACK);
                }
            }
            let mut job = egui::text::LayoutJob::simple(self.apps[i].name.clone(), FontId::proportional((12.0 * m.scale * k).max(5.0)), ink, (c.w - 4.0 * m.scale) * k);
            job.halign = Align::Center;
            job.wrap.max_rows = 2;
            let g = ui.fonts_mut(|f| f.layout_job(job));
            p.galley(pos2(icon.center().x, icon.bottom() + 5.0 * m.scale * k), g, ink);
        }

        if self.live_at.is_none_or(|t| t.elapsed() > Duration::from_millis(400)) {
            self.live = platform::live_windows(&self.apps, m);
            self.live_at = Some(Instant::now());
        }
        // Windows draws live thumbnails on top of everything, so they must not touch the webcam.
        let blocked = self.overlay
            || egui::Popup::is_any_open(ui.ctx())
            || webcam.is_some_and(|w| {
                self.live.iter().any(|l| {
                    let r = Rect::from_min_size(rect.min + vec2(l.rect[0], l.rect[1]) * rect.size(), vec2(l.rect[2], l.rect[3]) * rect.size());
                    r.intersect(visible).intersects(w)
                })
            });
        if blocked {
            self.thumbs.clear();
        }
        if blocked || !self.thumbs.update(&self.live, rect, visible, ui.ctx().pixels_per_point()) {
            for l in &self.live {
                let r = Rect::from_min_max(
                    rect.lerp_inside(vec2(l.rect[0], l.rect[1])),
                    rect.lerp_inside(vec2(l.rect[0] + l.rect[2], l.rect[1] + l.rect[3])),
                );
                p.rect(r, CornerRadius::same(5), Color32::WHITE, line(1.0, Color32::from_rgb(0x9A, 0xA5, 0xB0)), StrokeKind::Outside);
                p.text(r.center(), Align2::CENTER_CENTER, &self.apps[l.app].name, bold(15.0), MUTED);
            }
        }

        if self.settings.taskbar {
            let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - bar_h * k), rect.max);
            p.rect_filled(bar, CornerRadius::ZERO, Color32::from_rgb(0xF3, 0xF5, 0xF7));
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

/// Height of the control window in points; small displays have less room.
fn control_height(m: &MonitorInfo) -> f32 {
    CONTROL.y.min(m.h as f32 / m.scale - 120.0)
}

/// Place of the control window in desktop pixels: on another display if there is one. Otherwise in the
/// first corner where it does not cover the webcam.
fn control_place(m: &MonitorInfo, other: Option<&MonitorInfo>, taskbar: bool, webcam: Option<Rect>) -> egui::Pos2 {
    let at = other.unwrap_or(m);
    // Including title bar and borders.
    let size = vec2(CONTROL.x + 16.0, control_height(at) + 40.0) * at.scale;
    let area = Rect::from_min_size(pos2(at.x as f32, at.y as f32), vec2(at.w as f32, at.h as f32));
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

/// Apps shown in our own taskbar: selected icons and open windows.
pub fn bar_items(apps: &[AppEntry], monitor_w: f32, scale: f32) -> Vec<usize> {
    let max = ((monitor_w / (44.0 * scale)) as usize).saturating_sub(2);
    (0..apps.len())
        .filter(|&i| {
            let c = apps[i].choice;
            c.window == WindowMode::Open || (c.window == WindowMode::Launchable && c.icon)
        })
        .take(max)
        .collect()
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);

        if let Some(state) = self.session.as_ref().map(|s| s.state()) {
            if ctx.input(|i| i.viewport().close_requested()) {
                // Finish cleanly first so the video and the desktop are intact.
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if let Some(s) = &mut self.session {
                    s.stop();
                }
            }
            if let SessionState::Done(result) = state {
                self.finish(ctx, result);
            } else {
                let shown = self.session.as_ref().map(|s| s.webcam()).unwrap_or_default();
                self.settings.webcam = shown.clone();
                self.control(ctx, &state);
                self.update_session(&shown);
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
        }

        // After a recording the window keeps the size of the control window until the new size takes effect.
        // The full layout does not fit in there, egui panics on negative sizes.
        if ctx.viewport_rect().width() < 700.0 {
            egui::CentralPanel::default().show(ctx, |_| {});
            ctx.request_repaint();
            return;
        }

        self.update_camera(ctx);
        self.header(ctx);
        // "Start" was just clicked.
        if self.session.is_some() {
            ctx.request_repaint();
            return;
        }
        self.side(ctx);
        self.center(ctx);
        self.dialogs(ctx);

        if self.dirty {
            self.dirty = false;
            self.store_choices();
            self.settings.save();
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.thumbs.clear();
        self.session = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_window_stays_clear_of_the_webcam() {
        let m = MonitorInfo { handle: 0, name: String::new(), x: 1920, y: 0, w: 1920, h: 1080, scale: 1.0 };
        let at = |x: f32, y: f32, w: f32, h: f32| Some(Rect::from_min_size(pos2(x, y), vec2(w, h)));
        assert_eq!(control_place(&m, None, false, None), pos2(3368.0, 384.0));
        assert_eq!(control_place(&m, None, true, None), pos2(3368.0, 336.0));
        assert_eq!(control_place(&m, None, false, at(3331.0, 778.0, 480.0, 270.0)), pos2(1936.0, 384.0));
        // Nowhere is enough room: the usual place, in front of the webcam.
        assert_eq!(control_place(&m, None, false, at(1920.0, 0.0, 1920.0, 1080.0)), pos2(3368.0, 384.0));
        // Another display is always better, even if it is small.
        let other = MonitorInfo { handle: 0, name: String::new(), x: 0, y: 0, w: 1280, h: 720, scale: 1.25 };
        let p = control_place(&m, Some(&other), false, None);
        assert_eq!(p, pos2(355.0, 50.0));
    }
}
