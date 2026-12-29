//! The look of the program: every color, distance, font and control of the user interface.
//!
//! Everything lies on one surface in the ground color. Raised things have a light shadow at the top left
//! and a dark one at the bottom right, sunken things have shadows inside. Red is only for recording,
//! progress and marks of what is active.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Label, Layout, Margin, Mesh, Painter,
    Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Theme, Ui, UiBuilder, Vec2, Widget, WidgetInfo, WidgetType,
    emath::TSTransform,
    epaint::{PathShape, PathStroke, RectShape},
    pos2, vec2,
};
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::{Arc, Mutex};

pub struct Palette {
    /// Surface everything lies on, also the fill of cards and buttons.
    pub ground: Color32,
    /// Chosen option, and buttons under the mouse.
    pub raised: Color32,
    /// Bottom of sunken things.
    pub groove: Color32,
    pub ink: Color32,
    /// Small labels.
    pub muted: Color32,
    /// Rings and the recording dot, never text.
    pub accent: Color32,
    /// Small marks of what is active; darker where the accent would be hard to see.
    pub mark: Color32,
    glow: Color32,
    shade: Color32,
    inner_glow: Color32,
    inner_shade: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
const fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}
const fn black(alpha: u8) -> Color32 {
    Color32::from_black_alpha(alpha)
}

static LIGHT: Palette = Palette {
    ground: rgb(0xE3E1DE),
    raised: rgb(0xECEAE7),
    groove: rgb(0xDDDBD8),
    ink: rgb(0x1C1A1B),
    muted: rgb(0x595654),
    accent: rgb(0xFC4E46),
    mark: rgb(0xE0362E),
    glow: white(215),
    // Warm like the ground, plain black looks dirty on it.
    shade: Color32::from_rgba_premultiplied(22, 18, 15, 66),
    inner_glow: white(200),
    inner_shade: Color32::from_rgba_premultiplied(22, 18, 15, 74),
};

static DARK: Palette = Palette {
    ground: rgb(0x1F2024),
    raised: rgb(0x29282C),
    groove: rgb(0x1A1B1E),
    ink: rgb(0xF2F2F2),
    muted: rgb(0xA3A3A9),
    accent: rgb(0xFC4E46),
    mark: rgb(0xFC4E46),
    glow: white(15),
    shade: black(130),
    inner_glow: white(20),
    inner_shade: black(140),
};

pub fn palette(ui: &Ui) -> &'static Palette {
    of(ui.visuals().dark_mode)
}

pub fn of(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

fn painted(p: &Painter) -> &'static Palette {
    of(p.ctx().style().visuals.dark_mode)
}

/// Colors of things that imitate the finished video. They do not follow light and dark.
pub mod video {
    use super::{Color32, rgb};
    pub const INK: Color32 = rgb(0x16202B);
    pub const PAPER: Color32 = rgb(0xFFFFFF);
    /// A window that is not there from the start: what is behind it shines through.
    pub const LATER: Color32 = super::white(205);
    pub const TASKBAR: Color32 = rgb(0xF3F5F7);
    pub const DARK_TASKBAR: Color32 = rgb(0x1F2228);
    /// Icon that is not loaded yet.
    pub const EMPTY: Color32 = rgb(0xE2E7EB);
    pub const WINDOW_EDGE: Color32 = rgb(0x9AA5B0);
    pub const WINDOW_NAME: Color32 = rgb(0x55616E);
    /// As in `Veil` in `capture.rs`.
    pub const SOLID: Color32 = rgb(0x2B323B);
    /// Patches of a blurred area, one after the other.
    pub const BLUR: [Color32; 5] = [rgb(0xC9D0D6), rgb(0xE3E7EA), rgb(0xB9C1C9), rgb(0xD7DCE0), rgb(0xC0C8CF)];
}

/// A covered area as it looks in the video.
pub fn veil(p: &Painter, rect: Rect, solid: bool) {
    if solid {
        p.rect_filled(rect, 0.0, video::SOLID);
        return;
    }
    let mut mesh = egui::Mesh::default();
    const W: u32 = 7;
    const H: u32 = 4;
    for (x, y) in (0..H).flat_map(|y| (0..W).map(move |x| (x, y))) {
        let at = rect.min + vec2(x as f32 / (W - 1) as f32, y as f32 / (H - 1) as f32) * rect.size();
        mesh.colored_vertex(at, video::BLUR[(x * 3 + y * 7 + x * y) as usize % video::BLUR.len()]);
        if x + 1 < W && y + 1 < H {
            let i = y * W + x;
            mesh.add_triangle(i, i + 1, i + W);
            mesh.add_triangle(i + 1, i + W, i + W + 1);
        }
    }
    p.add(mesh);
}

/// With a fixed type, a plain number would be ambiguous.
pub fn line(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

/// Corners of cards.
pub const CARD: f32 = 28.0;
/// Fully round corners.
pub const PILL: f32 = 255.0;
const TILE: f32 = 16.0;
const FIELD_HEIGHT: f32 = 50.0;

// Motion

/// How something moves. `response`: seconds until it is nearly there, `damping`: 1 never swings beyond the target.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pace {
    pub damping: f32,
    pub response: f32,
}
/// Switches, tabs and everything else that is used all the time.
pub const QUICK: Pace = Pace { damping: 1.0, response: 0.2 };
/// Menus and messages.
pub const MENU: Pace = Pace { damping: 1.0, response: 0.25 };
/// Settings and dialogs.
pub const PANEL: Pace = Pace { damping: 1.0, response: 0.35 };

/// After letting go of something that was still moving: it swings a little.
const THROWN: Pace = Pace { damping: 0.8, response: 0.3 };

/// Closer than this counts as arrived.
const ARRIVED: f32 = 0.002;

/// A value on its way. It can get another target or pace at any time and goes on from where it is, as fast
/// as it is. The motion is calculated exactly, so it does not depend on the number of pictures per second.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spring {
    pub at: f32,
    /// Per second.
    pub speed: f32,
    pub to: f32,
}

impl Spring {
    pub fn resting(at: f32) -> Self {
        Self { at, speed: 0.0, to: at }
    }

    pub fn moving(&self) -> bool {
        self.at != self.to || self.speed != 0.0
    }

    pub fn step(&mut self, seconds: f32, pace: Pace) {
        let (x, v, t) = (self.at - self.to, self.speed, seconds.max(0.0));
        let w = TAU / pace.response.max(0.001);
        let (x, v) = if pace.damping >= 1.0 {
            let c = v + w * x;
            let fade = (-w * t).exp();
            ((x + c * t) * fade, (v - w * c * t) * fade)
        } else {
            let slow = pace.damping * w;
            let turn = w * (1.0 - pace.damping * pace.damping).sqrt();
            let b = (v + slow * x) / turn;
            let (sin, cos) = (turn * t).sin_cos();
            let fade = (-slow * t).exp();
            ((x * cos + b * sin) * fade, (v * cos - (slow * b + turn * x) * sin) * fade)
        };
        if x.abs() < ARRIVED && v.abs() < ARRIVED * w {
            *self = Self::resting(self.to);
        } else {
            (self.at, self.speed) = (self.to + x, v);
        }
    }
}

/// A spring that belongs to something on the screen, and when it was last moved.
#[derive(Clone, Copy)]
struct Glide {
    spring: Spring,
    at: f64,
}

impl Glide {
    /// Moves it to the time of this picture. While nothing moves, nothing is drawn, so the time since the last
    /// picture says nothing then.
    fn follow(&mut self, ctx: &egui::Context, to: f32, pace: Pace) -> f32 {
        let (now, usual) = ctx.input(|i| (i.time, i.predicted_dt));
        if !animated(ctx) {
            self.spring = Spring::resting(to);
        } else {
            let since = if self.spring.moving() { (now - self.at) as f32 } else { usual };
            self.spring.to = to;
            if now > self.at {
                self.spring.step(since.min(0.1), pace);
            }
            if self.spring.moving() {
                ctx.request_repaint();
            }
        }
        self.at = now;
        self.spring.at
    }
}

/// Moves a value to `to` with a spring. The first time it is there already.
pub fn glide(ctx: &egui::Context, id: egui::Id, to: f32, pace: Pace) -> f32 {
    glide_from(ctx, id, to, to, pace)
}

/// The same for something new that starts at `from`.
pub fn glide_from(ctx: &egui::Context, id: egui::Id, from: f32, to: f32, pace: Pace) -> f32 {
    let known: Option<Glide> = ctx.data(|d| d.get_temp(id));
    let mut g = known.unwrap_or(Glide { spring: Spring::resting(from), at: 0.0 });
    let at = g.follow(ctx, to, pace);
    ctx.data_mut(|d| d.insert_temp(id, g));
    at
}

/// The same between off (0) and on (1).
fn glide_on(ctx: &egui::Context, id: egui::Id, on: bool) -> f32 {
    glide(ctx, id, on as u8 as f32, QUICK).clamp(0.0, 1.0)
}

/// How far something still follows that was pulled this far beyond its limit: less and less, never further than `room`.
pub fn resisted(over: f32, room: f32) -> f32 {
    0.55 * over * room / (room + 0.55 * over.abs())
}

/// One edge of a `Trail`.
#[derive(Clone, Copy, Debug)]
struct Edge {
    /// Where the mouse has it, and what limits have left of that.
    free: f32,
    base: f32,
    /// How firmly it holds on to a line it has snapped to, from 0 to 1.
    pull: Spring,
    line: f32,
    /// What is still missing to its place.
    rest: Spring,
    drawn: f32,
    speed: f32,
}

/// Where something is drawn while it is dragged, and how it glides to its place afterwards: left, top, right, bottom.
/// This is only for the eyes. The real place is always known at once and is the one that counts.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    edges: Option<[Edge; 4]>,
    held: bool,
    thrown: bool,
}

impl Trail {
    /// Room beyond a limit in points or pixels.
    const ROOM: f32 = 80.0;
    /// From this speed on it was thrown, and faster than the second one makes no difference.
    const THROW: [f32; 2] = [400.0, 1500.0];

    /// `free`: where the mouse has it. `real`: its place, after snapping and limits. `snapped`: which edges have
    /// snapped to a line; between lines and limits it follows the mouse exactly.
    pub fn drag(&mut self, seconds: f32, free: [f32; 4], real: [f32; 4], snapped: [bool; 4]) -> [f32; 4] {
        let new = |i: usize| Edge { free: free[i], base: free[i], pull: Spring::resting(0.0), line: real[i], rest: Spring::resting(0.0), drawn: free[i], speed: 0.0 };
        let known = self.edges.is_some();
        let mut edges = self.edges.unwrap_or_else(|| std::array::from_fn(new));
        for (i, e) in edges.iter_mut().enumerate() {
            let base = if snapped[i] { free[i] } else { real[i] + resisted(free[i] - real[i], Self::ROOM) };
            if !self.held {
                // Goes on from where it is, also in the middle of a motion.
                *e = Edge { drawn: if known { e.drawn } else { base }, ..new(i) };
                e.rest.at = e.drawn - base;
            } else {
                // More than the mouse has moved, or the other way: its place has jumped, for example to another display.
                let (by, mouse) = (base - e.base, free[i] - e.free);
                if by < mouse.min(0.0) - 1.5 || by > mouse.max(0.0) + 1.5 {
                    e.rest.at -= by - mouse;
                }
            }
            (e.free, e.base, e.pull.to) = (free[i], base, snapped[i] as u8 as f32);
            if snapped[i] {
                e.line = real[i];
            }
            e.pull.step(seconds, QUICK);
            e.rest.step(seconds, QUICK);
            let loose = base + e.rest.at;
            let drawn = loose + (e.line - loose) * e.pull.at;
            if seconds > 0.0 {
                // Evened out over a few pictures, single ones say little.
                e.speed += ((drawn - e.drawn) / seconds - e.speed) * (1.0 - (-seconds / 0.04).exp());
            }
            e.drawn = drawn;
        }
        (self.edges, self.held) = (Some(edges), true);
        edges.map(|e| e.drawn)
    }

    /// Nobody holds it. `glide`: another place is reached by gliding too, for example after choosing a layout.
    pub fn rest(&mut self, seconds: f32, real: [f32; 4], glide: bool) -> [f32; 4] {
        let Some(edges) = &mut self.edges else {
            let edge = |at| Edge { free: at, base: at, pull: Spring::resting(0.0), line: at, rest: Spring::resting(0.0), drawn: at, speed: 0.0 };
            self.edges = Some(real.map(edge));
            return real;
        };
        if self.held {
            self.held = false;
            self.thrown = edges.iter().any(|e| e.speed.abs() > Self::THROW[0]);
            for (e, real) in edges.iter_mut().zip(real) {
                let most = if self.thrown { Self::THROW[1] } else { 0.0 };
                e.rest = Spring { at: e.drawn - real, speed: e.speed.clamp(-most, most), to: 0.0 };
                e.base = real;
            }
        }
        let pace = if self.thrown { THROWN } else { MENU };
        for (e, real) in edges.iter_mut().zip(real) {
            if glide {
                e.rest.at += e.base - real;
            }
            e.base = real;
            e.rest.step(seconds, pace);
            (e.drawn, e.speed) = (real + e.rest.at, 0.0);
        }
        self.thrown &= edges.iter().any(|e| e.rest.moving());
        edges.map(|e| e.drawn)
    }

    /// Whether it moves without the mouse.
    pub fn moving(&self) -> bool {
        self.edges.iter().flatten().any(|e| e.rest.moving() || self.held && e.pull.moving())
    }
}

/// A `Trail` in the window.
#[derive(Clone, Default)]
pub struct Follower {
    trail: Trail,
    at: f64,
}

impl Follower {
    /// As with `Glide`: the time since the last picture counts only while something moves.
    fn since(&mut self, ctx: &egui::Context) -> f32 {
        let (now, usual) = ctx.input(|i| (i.time, i.predicted_dt));
        let since = if self.trail.moving() || self.trail.held { ((now - self.at) as f32).min(0.1) } else { usual };
        let new = now > self.at;
        self.at = now;
        if new { since } else { 0.0 }
    }

    pub fn drag(&mut self, ctx: &egui::Context, free: Rect, real: Rect, snapped: [bool; 4]) -> Rect {
        if !animated(ctx) {
            *self = Self::default();
            return real;
        }
        let since = self.since(ctx);
        self.drawn(ctx, |t| t.drag(since, edges(free), edges(real), snapped))
    }

    pub fn rest(&mut self, ctx: &egui::Context, real: Rect, glide: bool) -> Rect {
        if !animated(ctx) {
            *self = Self::default();
            return real;
        }
        let since = self.since(ctx);
        self.drawn(ctx, |t| t.rest(since, edges(real), glide))
    }

    fn drawn(&mut self, ctx: &egui::Context, step: impl FnOnce(&mut Trail) -> [f32; 4]) -> Rect {
        let [left, top, right, bottom] = step(&mut self.trail);
        if self.trail.moving() {
            ctx.request_repaint();
        }
        Rect::from_min_max(pos2(left, top), pos2(right, bottom))
    }

    pub fn moving(&self) -> bool {
        self.trail.moving()
    }
}

fn edges(r: Rect) -> [f32; 4] {
    [r.left(), r.top(), r.right(), r.bottom()]
}

/// Something on top of everything else: a menu or a dialog.
struct Floating {
    glide: Glide,
    pace: Pace,
    /// Point it grows from.
    from: Pos2,
    /// What it looked like last. Once it is closed, only this picture goes back; it takes no clicks.
    picture: Vec<egui::epaint::ClippedShape>,
    shown: u64,
    open: bool,
    /// What had the keyboard focus before, it gets that back.
    before: Option<egui::Id>,
}

#[derive(Clone, Default)]
struct AllFloating(Arc<Mutex<HashMap<egui::Id, Floating>>>);

impl AllFloating {
    fn of(ctx: &egui::Context) -> Self {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Self>(egui::Id::NULL).clone())
    }
}

/// How large something is that has come this far. It starts large enough to be recognized.
fn grown(from: Pos2, share: f32) -> TSTransform {
    let scale = 1.0 - 0.14 * (1.0 - share);
    TSTransform::new(from.to_vec2() * (1.0 - scale), scale)
}

/// It is solid early, so that nobody reads two texts on top of each other.
fn solid(share: f32) -> f32 {
    (share * 2.0).min(1.0)
}

/// Before drawing something that floats: how far it has come. `layer`: where it is drawn, `from`: where it grows from.
fn float(ctx: &egui::Context, layer: egui::LayerId, from: Pos2, pace: Pace) -> f32 {
    let focused = ctx.memory(|m| m.focused());
    let all = AllFloating::of(ctx);
    let mut all = all.0.lock().unwrap();
    let new = || Floating { glide: Glide { spring: Spring::resting(0.0), at: 0.0 }, pace, from, picture: Vec::new(), shown: 0, open: false, before: None };
    let f = all.entry(layer.id).or_insert_with(new);
    if !std::mem::replace(&mut f.open, true) {
        f.before = focused;
    }
    (f.from, f.shown) = (from, ctx.cumulative_pass_nr());
    let share = f.glide.follow(ctx, 1.0, pace).clamp(0.0, 1.0);
    ctx.set_transform_layer(layer, grown(from, share));
    share
}

/// After drawing it: remembers what it looks like. `share`: how far it has come.
fn remember(ctx: &egui::Context, layer: egui::LayerId, share: f32) {
    if !animated(ctx) {
        return;
    }
    let picture = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().cloned().collect::<Vec<_>>()));
    let all = AllFloating::of(ctx);
    // While it still fades in it would be too faint to fade out again.
    if let Some(f) = all.0.lock().unwrap().get_mut(&layer.id)
        && (solid(share) >= 1.0 || f.picture.is_empty())
    {
        f.picture = picture.unwrap_or_default();
    }
}

/// Once at the end of every picture: what was closed goes back to where it came from.
pub fn leave(ctx: &egui::Context) {
    let all = AllFloating::of(ctx);
    let now = ctx.cumulative_pass_nr();
    let mouse = ctx.input(|i| i.pointer.any_click() || i.pointer.any_pressed());
    let there = |id: egui::Id| ctx.viewport(|v| v.this_pass.widgets.contains(id));
    let mut focus = None;
    let mut all = all.0.lock().unwrap();
    all.retain(|id, f| {
        if f.shown == now {
            return true;
        }
        if std::mem::take(&mut f.open) && !mouse {
            focus = f.before;
        }
        let share = f.glide.follow(ctx, 0.0, f.pace).clamp(0.0, 1.0);
        if share < 0.01 {
            return false;
        }
        let mut p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, id.with("leaving")));
        p.set_opacity(solid(share));
        let way = grown(f.from, share);
        for s in &f.picture {
            let mut shape = s.shape.clone();
            shape.transform(way);
            // Nothing times zero would be no number.
            p.set_clip_rect(if s.clip_rect == Rect::EVERYTHING { s.clip_rect } else { way * s.clip_rect });
            p.add(shape);
        }
        true
    });
    if let Some(id) = focus {
        if ctx.memory(|m| m.focused()).is_some_and(there) {
            // A dialog that came out of a menu has the focus now. It gives it back to the button of the menu.
            all.values_mut().filter(|f| f.open && !f.before.is_some_and(there)).for_each(|f| f.before = Some(id));
        } else {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
    drop(all);
    pass_scroll_bar(ctx);
    // The focus must never point at something that is gone, for example the button of a menu whose line replaced it:
    // AccessKit ends the program then.
    if let Some(id) = ctx.memory(|m| m.focused()).filter(|id| !there(*id)) {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
}

/// The Tab key would stop at every scroll bar, which has no name and shows no focus. It goes on to the next control instead.
fn pass_scroll_bar(ctx: &egui::Context) {
    let back = ctx.input(|i| i.modifiers.shift);
    let next = ctx.memory(|m| m.focused()).and_then(|id| {
        ctx.viewport(|v| {
            let all = &v.this_pass.widgets;
            // No control is that thin.
            let bar = |w: &egui::WidgetRect| w.rect.size().min_elem() < 14.0;
            let (layer, at) = all.order(id).filter(|_| all.get(id).is_some_and(bar))?;
            let list: Vec<_> = all.get_layer(layer).collect();
            let free = |w: &&&egui::WidgetRect| w.enabled && w.sense.is_focusable() && !bar(w);
            let (before, after) = (&list[..at], &list[at + 1..]);
            if back { before.iter().rev().chain(after.iter().rev()).find(free) } else { after.iter().chain(before).find(free) }.map(|w| w.id)
        })
    });
    if let Some(id) = next {
        ctx.memory_mut(|m| m.request_focus(id));
    }
}

/// Whether something in `rect` has only just got the keyboard focus.
pub fn new_focus_in(ctx: &egui::Context, rect: Rect) -> bool {
    let id = ctx.memory(|m| m.focused());
    let inside = id.is_some_and(|id| ctx.viewport(|v| v.this_pass.widgets.get(id).is_some_and(|w| rect.contains(w.rect.center()))));
    let key = egui::Id::new("focus in a list");
    inside && ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default(key), id) != id)
}

/// Whether a menu or a dialog was open in the picture before.
pub fn open(ctx: &egui::Context) -> bool {
    let last = ctx.cumulative_pass_nr().saturating_sub(1);
    AllFloating::of(ctx).0.lock().unwrap().values().any(|f| f.shown >= last)
}

/// Whether a menu or a dialog is on top of everything, or just going away.
pub fn covered(ctx: &egui::Context) -> bool {
    !AllFloating::of(ctx).0.lock().unwrap().is_empty()
}

// Fonts

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn heavy(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("heavy".into()))
}

pub fn heading(ui: &mut Ui, text: &str) -> Response {
    ui.label(RichText::new(text).font(bold(15.5)))
}
/// Small gray label above a control.
pub fn caption(ui: &mut Ui, text: &str) -> Response {
    let color = palette(ui).muted;
    ui.label(RichText::new(text).size(12.5).color(color))
}

/// Text in gray, for hints.
pub fn muted(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.0).color(palette(ui).muted)
}

fn motion() -> egui::Id {
    egui::Id::new("motion")
}
/// Switches all animations on or off, as set in Windows.
pub fn animate(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(motion(), on));
    ctx.all_styles_mut(|s| {
        // egui animates with a fixed duration, here everything moves with springs.
        s.animation_time = 0.0;
        s.scroll_animation = if on { Default::default() } else { egui::style::ScrollAnimation::none() };
    });
}
pub fn animated(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(motion())).unwrap_or(false)
}

/// Loads the fonts and sets the style for light and dark.
pub fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mut family = fonts.families[&FontFamily::Proportional].clone();
    for (name, file, other) in [("ui", "segoeui.ttf", "Regular"), ("bold", "seguisb.ttf", "Semibold"), ("heavy", "segoeuib.ttf", "Bold")] {
        let paths = [format!("{win}\\Fonts\\{file}"), format!("/usr/share/fonts/truetype/open-sans/OpenSans-{other}.ttf")];
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            // The lighter ones stay behind it in case the file is missing next time.
            family.insert(0, name.into());
        }
        let key = if name == "ui" { FontFamily::Proportional } else { FontFamily::Name(name.into()) };
        fonts.families.insert(key, family.clone());
    }
    ctx.set_fonts(fonts);

    for theme in [Theme::Light, Theme::Dark] {
        let c = of(theme == Theme::Dark);
        ctx.style_mut_of(theme, |s| {
            use egui::TextStyle::*;
            s.text_styles = [
                (Small, regular(12.5)),
                (Body, regular(14.5)),
                (Button, regular(14.5)),
                (Heading, heavy(25.0)),
                (Monospace, FontId::monospace(13.0)),
            ]
            .into();
            s.spacing.item_spacing = vec2(8.0, 8.0);
            s.spacing.interact_size.y = 34.0;
            s.spacing.menu_margin = Margin::same(8);
            let v = &mut s.visuals;
            v.override_text_color = Some(c.ink);
            v.panel_fill = c.ground;
            v.window_fill = c.ground;
            v.extreme_bg_color = c.groove;
            v.window_stroke = line(1.0, c.raised);
            v.menu_corner_radius = CornerRadius::same(18);
            v.window_corner_radius = CornerRadius::same(CARD as u8);
            v.popup_shadow = egui::Shadow { offset: [6, 8], blur: 22, spread: 0, color: c.shade };
            v.window_shadow = egui::Shadow { offset: [10, 14], blur: 40, spread: 0, color: c.shade };
            v.selection.bg_fill = c.muted.gamma_multiply(0.4);
            v.selection.stroke = line(1.5, c.ink);
            v.text_cursor.stroke = line(2.0, c.ink);
            v.widgets.noninteractive.bg_stroke = line(1.0, c.muted.gamma_multiply(0.25));
            // Scroll bars and tooltips; everything else is drawn by the functions below.
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = CornerRadius::same(12);
                w.bg_fill = c.groove;
                w.weak_bg_fill = c.ground;
                w.bg_stroke = Stroke::NONE;
                w.fg_stroke = line(1.5, c.muted);
                w.expansion = 0.0;
            }
        });
    }
}

// Surfaces

/// How far something stands out.
#[derive(Clone, Copy, PartialEq)]
pub enum Height {
    Card,
    Button,
    Small,
}

/// Something raised. The shadows need about 20 points of room around a card, 8 around a button.
pub fn raised(p: &Painter, rect: Rect, radius: f32, height: Height, fill: Color32) {
    let c = painted(p);
    let (offset, blur) = match height {
        Height::Card => (7.0, 20.0),
        Height::Button => (3.5, 10.0),
        Height::Small => (2.0, 5.0),
    };
    let corner = CornerRadius::same(radius.min(rect.size().min_elem() / 2.0).round() as u8);
    for (o, color) in [(-offset, c.glow), (offset, c.shade)] {
        p.add(RectShape::filled(rect.translate(Vec2::splat(o)), corner, color).with_blur_width(blur));
    }
    p.rect_filled(rect, corner, fill);
}

/// Something sunken.
pub fn inset(p: &Painter, rect: Rect, radius: f32) {
    let c = painted(p);
    let radius = radius.min(rect.size().min_elem() / 2.0);
    let dark = p.ctx().style().visuals.dark_mode;
    let px = 1.0 / p.ctx().pixels_per_point();
    p.rect_filled(rect, CornerRadius::same(radius.round() as u8), c.groove);
    let key = [rect.left(), rect.top(), rect.right(), rect.bottom(), radius, px].map(f32::to_bits);
    // Only calculated again when place or size change.
    let mesh = p.ctx().memory_mut(|m| m.caches.cache::<egui::cache::FrameCache<Arc<Mesh>, InnerShadow>>().get((key, dark)));
    p.add(Shape::Mesh(mesh));
}

#[derive(Default)]
struct InnerShadow;

impl egui::cache::ComputerMut<([u32; 6], bool), Arc<Mesh>> for InnerShadow {
    fn compute(&mut self, (key, dark): ([u32; 6], bool)) -> Arc<Mesh> {
        let [l, t, r, b, radius, px] = key.map(f32::from_bits);
        Arc::new(inner_shadow(Rect::from_min_max(pos2(l, t), pos2(r, b)), radius, px, of(dark)))
    }
}

/// Rings of points that follow the edge inwards. The color depends on the side the edge faces: dark at the
/// top left, light at the bottom right. egui has no inner shadows.
fn inner_shadow(rect: Rect, radius: f32, px: f32, c: &Palette) -> Mesh {
    const STEPS: usize = 8;
    let reach = (rect.size().min_elem() * 0.3).clamp(3.0, 11.0);
    // Depth and strength; the first two make the edge smooth.
    let mut rings = vec![(-0.5 * px, 0.0)];
    rings.extend((0..=STEPS).map(|i| {
        let t = i as f32 / STEPS as f32;
        (0.5 * px + t * reach, (1.0 - t) * (1.0 - t))
    }));
    let arc = (radius / 2.0).ceil().clamp(3.0, 24.0) as usize;
    let mut mesh = Mesh::default();
    let around = 4 * (arc + 1);
    for &(depth, strength) in &rings {
        for corner in 0..4 {
            for i in 0..=arc {
                let angle = FRAC_PI_2 * (corner as f32 + i as f32 / arc as f32);
                let out = Vec2::angled(angle);
                let inner = rect.shrink(radius.max(depth).min(rect.size().min_elem() / 2.0));
                let center = [inner.right_bottom(), inner.left_bottom(), inner.left_top(), inner.right_top()][corner];
                let side = out.dot(vec2(-1.0, -1.0).normalized());
                let color = if side > 0.0 { c.inner_shade } else { c.inner_glow };
                mesh.colored_vertex(center + out * (radius - depth).max(0.0), color.gamma_multiply(side.abs() * strength));
            }
        }
    }
    for ring in 0..rings.len() - 1 {
        for i in 0..around {
            let next = (i + 1) % around;
            let [a, b] = [ring * around + i, ring * around + next].map(|v| v as u32);
            let n = around as u32;
            mesh.add_triangle(a, b, a + n);
            mesh.add_triangle(b, b + n, a + n);
        }
    }
    mesh
}

/// Frame around whatever has the keyboard focus. In the text color, so it is not mistaken for a mark.
pub fn focus(p: &Painter, rect: Rect, radius: f32) {
    let rect = rect.expand(2.0);
    let corner = CornerRadius::same((radius + 2.0).min(rect.size().min_elem() / 2.0).round() as u8);
    p.rect_stroke(rect, corner, line(2.0, painted(p).ink), StrokeKind::Outside);
}

/// The user interface inside of a card.
pub fn inside(ui: &mut Ui, rect: Rect, margin: Vec2, name: &str) -> Ui {
    ui.new_child(UiBuilder::new().max_rect(rect.shrink2(margin)).id_salt(name).layout(Layout::top_down(Align::Min)))
}

/// A tile that stays pressed in while it is chosen, with a red dot. Several can be chosen.
pub fn tile(ui: &mut Ui, size: Vec2, on: bool, name: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, name));
    let dot = pos2(rect.right() - 16.0, rect.top() + 17.0f32.min(size.y / 2.0));
    toggle(ui, &r, rect, TILE, Height::Button, on, dot);
    r
}

/// Body of a button that stays pressed in while it is on, with a red dot.
fn toggle(ui: &Ui, r: &Response, rect: Rect, radius: f32, height: Height, on: bool, dot: Pos2) {
    if !on {
        return body(ui, r, rect, radius, height);
    }
    inset(ui.painter(), rect, radius);
    ui.painter().circle_filled(dot, 3.5, palette(ui).mark);
    if r.has_focus() {
        focus(ui.painter(), rect, radius);
    }
}

/// Small picture to choose; the chosen one has a red frame.
pub fn picture(ui: &mut Ui, size: Vec2, on: bool, name: &str, texture: &egui::TextureHandle) -> Response {
    let c = palette(ui);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, name));
    let inner = rect.shrink(3.0);
    raised(ui.painter(), inner, 11.0, Height::Small, c.ground);
    egui::Image::new(texture).corner_radius(CornerRadius::same(11)).paint_at(ui, inner);
    if on {
        ui.painter().rect_stroke(rect, 14.0, line(2.0, c.mark), StrokeKind::Middle);
    }
    if r.has_focus() {
        focus(ui.painter(), rect, 14.0);
    }
    r
}

/// Part of a red circle, clockwise from the top; `from` and `to` in turns. The start fades in.
pub fn ring(p: &Painter, center: Pos2, radius: f32, width: f32, from: f32, to: f32) {
    let share = (to - from).clamp(0.0, 1.0);
    if share <= 0.002 {
        return;
    }
    let color = painted(p).accent;
    if share >= 0.999 {
        p.circle_stroke(center, radius, Stroke::new(width, color));
        return;
    }
    let at = |turn: f32| center + radius * Vec2::angled(turn * TAU - FRAC_PI_2);
    let n = (share * 96.0).ceil() as usize + 1;
    let points = (0..=n).map(|i| at(from + share * i as f32 / n as f32)).collect();
    let stroke = PathStroke::new_uv(width, move |_, pos| {
        // The round cap at the start sits a little before it.
        let turn = ((pos - center).angle() + FRAC_PI_2) / TAU - from;
        let along = (turn + 0.02).rem_euclid(1.0) - 0.02;
        color.gamma_multiply(0.35 + 0.65 * (along / share).clamp(0.0, 1.0))
    });
    p.add(PathShape::line(points, stroke));
    p.circle_filled(at(from + share), width / 2.0, color);
}

/// Rectangle with corners of any radius, filled with a picture or with one color, with a soft edge.
/// `part`: the visible part of the picture; from right to left for a mirror.
pub fn cutout(p: &Painter, rect: Rect, radius: f32, picture: Option<&egui::TextureHandle>, part: Rect, color: Color32) {
    let soft = 0.5 / p.pixels_per_point();
    let mut mesh = egui::Mesh::with_texture(picture.map_or_else(Default::default, |t| t.id()));
    let mut add = |at: Pos2, color| {
        let uv = match picture {
            Some(_) => pos2(egui::remap(at.x, rect.x_range(), part.x_range()), egui::remap(at.y, rect.y_range(), part.y_range())),
            None => egui::epaint::WHITE_UV,
        };
        mesh.vertices.push(egui::epaint::Vertex { pos: at, uv, color });
    };
    add(rect.center(), color);
    let (inner, outer) = (outline(rect.shrink(soft), radius - soft), outline(rect.expand(soft), radius + soft));
    let n = inner.len() as u32;
    for (i, o) in inner.into_iter().zip(outer) {
        add(i, color);
        add(o, Color32::TRANSPARENT);
    }
    for i in 0..n {
        let (a, b) = (1 + 2 * i, 1 + 2 * ((i + 1) % n));
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + 1, b + 1);
        mesh.add_triangle(a, b + 1, b);
    }
    p.add(mesh);
}

/// Points around a rectangle with corners of any radius, always the same number.
pub fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    const STEPS: usize = 24;
    let r = radius.clamp(0.0, rect.width().min(rect.height()) / 2.0);
    let inner = rect.shrink(r);
    let corners = [inner.right_bottom(), inner.left_bottom(), inner.left_top(), inner.right_top()];
    let turn = |corner: usize, step: usize| (corner as f32 + step as f32 / STEPS as f32) * FRAC_PI_2;
    corners.iter().enumerate().flat_map(|(i, c)| (0..=STEPS).map(move |s| *c + r * Vec2::angled(turn(i, s)))).collect()
}

/// Round groove with a raised button-like middle and a red ring between them.
/// Returns the middle for whatever belongs in there. `track` shows the whole circle faintly.
pub fn dial(p: &Painter, center: Pos2, radius: f32, share: f32, track: bool) -> Rect {
    inset(p, Rect::from_center_size(center, Vec2::splat(radius * 2.0)), PILL);
    let middle = Rect::from_center_size(center, Vec2::splat(radius * 1.36));
    raised(p, middle, PILL, if radius > 40.0 { Height::Button } else { Height::Small }, painted(p).ground);
    let width = (radius * 0.055).max(2.5);
    if track {
        p.circle_stroke(center, radius * 0.85, line(width, painted(p).accent.gamma_multiply(0.3)));
    }
    ring(p, center, radius * 0.85, width, 0.0, share);
    middle
}

// Icons

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Record,
    Pause,
    Play,
    Stop,
    Check,
    Search,
    File,
    Folder,
    Down,
    Warning,
    Speaker,
    Muted,
    Display,
    /// A window that has its place.
    Placed,
    Delete,
    Gear,
    Microphone,
    Webcam,
    Eye,
    Close,
    Keyboard,
    Apps,
    /// Something that is covered.
    Blur,
}

/// Draws an icon into a square with the given side length.
pub fn icon(p: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let at = |x: f32, y: f32| center + vec2(x, y) * size;
    let stroke = Stroke::new((size * 0.085).max(1.4), color);
    let path = |points: &[(f32, f32)]| {
        p.line(points.iter().map(|&(x, y)| at(x, y)).collect(), stroke);
        for &(x, y) in points {
            p.circle_filled(at(x, y), stroke.width / 2.0, color);
        }
    };
    match icon {
        Icon::Record => {
            p.circle_filled(center, size * 0.36, color);
        }
        Icon::Pause => {
            for x in [-0.17, 0.17] {
                p.rect_filled(Rect::from_center_size(at(x, 0.0), vec2(0.16, 0.62) * size), size * 0.06, color);
            }
        }
        Icon::Play => {
            p.add(PathShape::convex_polygon(vec![at(-0.2, -0.32), at(0.34, 0.0), at(-0.2, 0.32)], color, Stroke::new(size * 0.06, color)));
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(center, Vec2::splat(size * 0.54)), size * 0.1, color);
        }
        Icon::Check => path(&[(-0.34, 0.04), (-0.1, 0.28), (0.36, -0.24)]),
        Icon::Search => {
            p.circle_stroke(at(-0.08, -0.08), size * 0.29, stroke);
            path(&[(0.14, 0.14), (0.38, 0.38)]);
        }
        Icon::File => {
            path(&[(-0.28, -0.4), (0.08, -0.4), (0.3, -0.18), (0.3, 0.4), (-0.28, 0.4), (-0.28, -0.4)]);
            path(&[(0.08, -0.4), (0.08, -0.18), (0.3, -0.18)]);
        }
        Icon::Folder => path(&[(-0.4, -0.3), (-0.1, -0.3), (0.0, -0.17), (0.4, -0.17), (0.4, 0.32), (-0.4, 0.32), (-0.4, -0.3)]),
        Icon::Down => path(&[(-0.26, -0.13), (0.0, 0.14), (0.26, -0.13)]),
        Icon::Warning => {
            path(&[(0.0, -0.36), (0.42, 0.36), (-0.42, 0.36), (0.0, -0.36)]);
            path(&[(0.0, -0.1), (0.0, 0.1)]);
            p.circle_filled(at(0.0, 0.23), stroke.width * 0.6, color);
        }
        Icon::Display => {
            path(&[(-0.42, -0.34), (0.42, -0.34), (0.42, 0.2), (-0.42, 0.2), (-0.42, -0.34)]);
            path(&[(0.0, 0.2), (0.0, 0.38)]);
            path(&[(-0.2, 0.38), (0.2, 0.38)]);
        }
        Icon::Placed => {
            path(&[(-0.38, -0.3), (0.38, -0.3), (0.38, 0.3), (-0.38, 0.3), (-0.38, -0.3)]);
            p.circle_filled(center, size * 0.12, color);
        }
        Icon::Delete => {
            path(&[(-0.36, -0.24), (0.36, -0.24)]);
            path(&[(-0.13, -0.26), (-0.13, -0.4), (0.13, -0.4), (0.13, -0.26)]);
            path(&[(-0.27, -0.22), (-0.21, 0.4), (0.21, 0.4), (0.27, -0.22)]);
        }
        Icon::Gear => {
            p.circle_stroke(center, size * 0.13, stroke);
            // Eight teeth around a ring.
            let points = (0..32).map(|i| {
                let r = if i % 4 < 2 { 0.42 } else { 0.31 };
                center + r * size * Vec2::angled((i as f32 - 0.5) * TAU / 32.0)
            });
            p.add(PathShape::closed_line(points.collect(), stroke));
        }
        Icon::Microphone => {
            let body = Rect::from_center_size(at(0.0, -0.14), vec2(0.28, 0.54) * size);
            p.rect_stroke(body, size * 0.14, stroke, StrokeKind::Middle);
            p.line((0..=16).map(|i| at(0.0, -0.06) + 0.31 * size * Vec2::angled(i as f32 / 16.0 * TAU / 2.0)).collect(), stroke);
            path(&[(0.0, 0.25), (0.0, 0.42)]);
            path(&[(-0.16, 0.42), (0.16, 0.42)]);
        }
        Icon::Webcam => {
            let body = Rect::from_min_max(at(-0.44, -0.25), at(0.16, 0.25));
            p.rect_stroke(body, size * 0.1, stroke, StrokeKind::Middle);
            path(&[(0.16, -0.07), (0.43, -0.23), (0.43, 0.23), (0.16, 0.07)]);
        }
        Icon::Eye => {
            let lid = |up: f32| (0..=16).map(move |i| i as f32 / 8.0 - 1.0).map(move |x| (x * 0.44, up * 0.27 * (1.0 - x * x)));
            path(&lid(-1.0).collect::<Vec<_>>());
            path(&lid(1.0).collect::<Vec<_>>());
            p.circle_filled(center, size * 0.12, color);
        }
        Icon::Close => {
            path(&[(-0.28, -0.28), (0.28, 0.28)]);
            path(&[(0.28, -0.28), (-0.28, 0.28)]);
        }
        Icon::Keyboard => {
            p.rect_stroke(Rect::from_center_size(center, vec2(0.88, 0.58) * size), size * 0.09, stroke, StrokeKind::Middle);
            for x in [-0.24, 0.0, 0.24] {
                p.circle_filled(at(x, -0.09), stroke.width * 0.6, color);
            }
            path(&[(-0.17, 0.12), (0.17, 0.12)]);
        }
        Icon::Apps => {
            for (x, y) in [(-0.2, -0.2), (0.2, -0.2), (-0.2, 0.2), (0.2, 0.2)] {
                p.rect_stroke(Rect::from_center_size(at(x, y), Vec2::splat(0.26 * size)), size * 0.07, stroke, StrokeKind::Middle);
            }
        }
        Icon::Blur => {
            // Spots that get smaller towards the edge.
            for (x, y) in (-2..=2).flat_map(|x| (-2..=2).map(move |y| (x as f32, y as f32))) {
                let far = (x * x + y * y).sqrt();
                if far < 2.5 {
                    p.circle_filled(at(x * 0.19, y * 0.19), size * (0.088 - 0.02 * far), color);
                }
            }
        }
        Icon::Speaker | Icon::Muted => {
            path(&[(-0.42, -0.14), (-0.24, -0.14), (-0.02, -0.34), (-0.02, 0.34), (-0.24, 0.14), (-0.42, 0.14), (-0.42, -0.14)]);
            if icon == Icon::Muted {
                path(&[(0.16, -0.14), (0.42, 0.14)]);
                path(&[(0.42, -0.14), (0.16, 0.14)]);
            } else {
                for r in [0.16, 0.34] {
                    p.line((-5..=5).map(|i| at(0.06, 0.0) + r * size * Vec2::angled(i as f32 * 0.17)).collect(), stroke);
                }
            }
        }
    }
}

/// The icon of something that can be off; then it is crossed out. `back`: what is behind it.
pub fn icon_on(p: &Painter, sign: Icon, center: Pos2, size: f32, on: bool, back: Color32) {
    let c = painted(p);
    icon(p, sign, center, size, if on { c.ink } else { c.muted });
    if !on {
        let ends = [center + vec2(-0.4, -0.4) * size, center + vec2(0.4, 0.4) * size];
        // A gap on both sides, so that the line does not get lost in the icon.
        p.line_segment(ends, line(size * 0.085 + 4.0, back));
        p.line_segment(ends, line((size * 0.1).max(1.8), c.ink));
    }
}

// Controls

/// Draws the body of a button and returns its color: raised, lighter under the mouse, sunken while pressed.
fn body(ui: &Ui, r: &Response, rect: Rect, radius: f32, height: Height) {
    let c = palette(ui);
    let hover = glide_on(ui.ctx(), r.id.with("hover"), r.hovered() || r.has_focus());
    if r.is_pointer_button_down_on() {
        inset(ui.painter(), rect, radius);
    } else {
        raised(ui.painter(), rect, radius, height, c.ground.lerp_to_gamma(c.raised, hover));
    }
    if r.has_focus() {
        focus(ui.painter(), rect, radius);
    }
}

/// Round-ended button with text.
pub struct Pill<'a> {
    text: &'a str,
    small: bool,
    chosen: bool,
    on: Option<bool>,
    menu: bool,
    sign: Option<Icon>,
    width: Option<f32>,
    limit: f32,
}

pub fn pill(text: &str) -> Pill<'_> {
    Pill { text, small: false, chosen: false, on: None, menu: false, sign: None, width: None, limit: f32::INFINITY }
}

impl Pill<'_> {
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    /// Marked with a red dash like a chosen option.
    pub fn chosen(mut self, on: bool) -> Self {
        self.chosen = on;
        self
    }
    /// Stays pressed in while it is on, with a red dot like a tile.
    pub fn toggle(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }
    /// With an arrow, because it opens something.
    pub fn menu(mut self) -> Self {
        self.menu = true;
        self
    }
    /// With an icon in front of the text.
    pub fn sign(mut self, icon: Icon) -> Self {
        self.sign = Some(icon);
        self
    }
    /// Longer text is cut off.
    pub fn limit(mut self, w: f32) -> Self {
        self.limit = w;
        self
    }
    /// Fixed width; longer text is cut off.
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
}

impl Widget for Pill<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let c = palette(ui);
        let (height, pad, font) = if self.small { (32.0, 13.0, bold(13.0)) } else { (38.0, 18.0, bold(14.5)) };
        // Room for the dot also while there is none, so that the button keeps its size.
        let arrow = if self.menu || self.on.is_some() { 18.0 } else { 0.0 };
        let front = if self.sign.is_some() { 25.0 } else { 0.0 };
        let room = self.width.unwrap_or(self.limit) - 2.0 * pad - arrow - front;
        let mut job = egui::text::LayoutJob::simple_singleline(self.text.into(), font, c.ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let text = ui.painter().layout_job(job);
        let size = vec2(self.width.unwrap_or(text.size().x + 2.0 * pad + arrow + front), height);
        let (rect, r) = ui.allocate_exact_size(size, Sense::click());
        r.widget_info(|| match self.on {
            Some(on) => WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, self.text),
            None => WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), self.text),
        });
        let height = if self.small { Height::Small } else { Height::Button };
        match self.on {
            Some(on) => toggle(ui, &r, rect, PILL, height, on, pos2(rect.right() - pad - 2.0, rect.center().y)),
            None => body(ui, &r, rect, PILL, height),
        }
        let x = if self.menu || self.on.is_some() || self.width.is_some_and(|_| text.elided) { rect.left() + pad } else { rect.center().x - (text.size().x + front) / 2.0 };
        if let Some(sign) = self.sign {
            icon(ui.painter(), sign, pos2(x + 8.0, rect.center().y), 18.0, c.ink);
        }
        let x = x + front;
        ui.painter().galley(pos2(x, rect.center().y - text.size().y / 2.0), text, c.ink);
        if self.menu {
            icon(ui.painter(), Icon::Down, pos2(rect.right() - pad - 3.0, rect.center().y), 13.0, c.muted);
        }
        if self.chosen {
            dash(ui.painter(), pos2(rect.center().x, rect.bottom() - 5.0), 1.0);
        }
        r
    }
}

/// Small red dash below something chosen.
fn dash(p: &Painter, center: Pos2, opacity: f32) {
    p.rect_filled(Rect::from_center_size(center, vec2(14.0, 3.0)), 1.5, painted(p).mark.gamma_multiply(opacity));
}

/// Round button with an icon and its name.
pub struct Round<'a> {
    icon: Icon,
    text: &'a str,
    size: f32,
    red: bool,
    below: bool,
    /// Only the icon, the name is for screen readers.
    quiet: bool,
}

pub fn round(icon: Icon, text: &str, size: f32) -> Round<'_> {
    Round { icon, text, size, red: false, below: false, quiet: false }
}

impl Round<'_> {
    /// For everything that has to do with recording.
    pub fn red(mut self) -> Self {
        self.red = true;
        self
    }
    /// Name below instead of on the right.
    pub fn below(mut self) -> Self {
        self.below = true;
        self
    }
    /// Without its name. Say it when the mouse is over it.
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }
}

impl Widget for Round<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let c = palette(ui);
        let text = ui.painter().layout_no_wrap(self.text.into(), bold(if self.below { 13.0 } else { 15.0 }), c.ink);
        let size = if self.quiet {
            Vec2::splat(self.size)
        } else if self.below {
            vec2(self.size.max(text.size().x), self.size + 8.0 + text.size().y)
        } else {
            vec2(self.size + 12.0 + text.size().x, self.size)
        };
        let (rect, all) = ui.allocate_exact_size(size, Sense::hover());
        let half = self.size / 2.0;
        let center = if self.quiet {
            rect.center()
        } else if self.below {
            pos2(rect.center().x, rect.top() + half)
        } else {
            pos2(rect.left() + half, rect.center().y)
        };
        let circle = Rect::from_center_size(center, Vec2::splat(self.size));
        // The name is only text: a click on it must not start or stop a recording.
        let r = ui.interact(circle, all.id.with("button"), Sense::click());
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), self.text));
        body(ui, &r, circle, PILL, Height::Button);
        icon(ui.painter(), self.icon, center, self.size * 0.42, if self.red { c.accent } else { c.ink });
        if self.quiet {
            return r;
        }
        let at = if self.below {
            pos2(rect.center().x - text.size().x / 2.0, rect.bottom() - text.size().y)
        } else {
            pos2(rect.right() - text.size().x, rect.center().y - text.size().y / 2.0)
        };
        ui.painter().galley(at, text, c.ink);
        r
    }
}

/// Options side by side in a groove, the chosen one is raised.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, options: &[(T, String)], value: &mut T, pad: f32) -> bool {
    segments(ui, &options.iter().map(|(v, name)| (*v, None, name.as_str())).collect::<Vec<_>>(), value, pad)
}

/// The same for pages, with an icon in front of each name.
pub fn tabs<T: PartialEq + Copy>(ui: &mut Ui, options: &[(T, Icon, &str)], value: &mut T, pad: f32) -> bool {
    segments(ui, &options.iter().map(|(v, sign, name)| (*v, Some(*sign), *name)).collect::<Vec<_>>(), value, pad)
}

fn segments<T: PartialEq + Copy>(ui: &mut Ui, options: &[(T, Option<Icon>, &str)], value: &mut T, pad: f32) -> bool {
    const SIGN: f32 = 21.0;
    let c = palette(ui);
    let before = *value;
    const EDGE: f32 = 4.0;
    let texts: Vec<_> = options.iter().map(|(_, _, t)| ui.painter().layout_no_wrap((*t).into(), bold(13.5), Color32::PLACEHOLDER)).collect();
    let front = |sign: &Option<Icon>| if sign.is_some() { SIGN } else { 0.0 };
    let width: f32 = options.iter().zip(&texts).map(|(o, t)| front(&o.1) + t.size().x + 2.0 * pad).sum();
    let (rect, group) = ui.allocate_exact_size(vec2(width + 2.0 * EDGE, 38.0), Sense::hover());
    inset(ui.painter(), rect, PILL);
    // The raised part goes below all names, but its place is known only after the clicks.
    let below: Vec<_> = (0..3).map(|_| ui.painter().add(Shape::Noop)).collect();
    let mut x = rect.left() + EDGE;
    let mut chosen = None;
    let mut parts = Vec::new();
    for (i, ((v, sign, name), text)) in options.iter().zip(&texts).enumerate() {
        let part = Rect::from_min_size(pos2(x, rect.top() + EDGE), vec2(front(sign) + text.size().x + 2.0 * pad, rect.height() - 2.0 * EDGE));
        x = part.right();
        // The groove belongs to it as well, that is easier to hit.
        let r = ui.interact(part.expand2(vec2(0.0, EDGE)), group.id.with(i), Sense::click());
        if r.clicked() {
            *value = *v;
        }
        parts.push((part, r, *v, *sign, name));
    }
    for ((part, r, v, sign, name), text) in parts.iter().zip(texts) {
        let on = *v == *value;
        r.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, name.trim()));
        if on {
            chosen = Some(*part);
        }
        if r.is_pointer_button_down_on() && !on {
            ui.painter().rect_filled(*part, PILL, c.groove);
        }
        let t = glide_on(ui.ctx(), r.id.with("on"), on);
        let color = if on || r.hovered() { c.ink } else { c.muted };
        let left = pos2(part.left() + pad, part.center().y - 2.0 * t);
        if let Some(sign) = sign {
            icon(ui.painter(), *sign, left + vec2(7.0, 0.0), 16.0, color);
        }
        ui.painter().galley(left + vec2(front(sign), -text.size().y / 2.0), text, color);
        if t > 0.0 {
            dash(ui.painter(), pos2(part.center().x, part.bottom() - 4.5), t);
        }
        if r.has_focus() {
            focus(ui.painter(), part.shrink(1.0), PILL);
        }
    }
    if let Some(part) = chosen {
        // Relative to the group, so that it does not slide when the whole group moves.
        let left = glide(ui.ctx(), group.id.with("left"), part.left() - rect.left(), QUICK);
        let width = glide(ui.ctx(), group.id.with("width"), part.width(), QUICK);
        let thumb = Rect::from_min_size(pos2(rect.left() + left, part.top()), vec2(width, part.height()));
        let corner = CornerRadius::same((thumb.height() / 2.0) as u8);
        let shadow = |o: f32, color| RectShape::filled(thumb.translate(Vec2::splat(o)), corner, color).with_blur_width(5.0);
        // Less light than elsewhere, the groove is close.
        ui.painter().set(below[0], shadow(-1.0, c.glow.gamma_multiply(0.5)));
        ui.painter().set(below[1], shadow(2.0, c.shade));
        ui.painter().set(below[2], RectShape::filled(thumb, corner, c.raised));
    }
    before != *value
}

/// Categories below each other, the chosen one is raised.
pub fn sections<T: PartialEq + Copy>(ui: &mut Ui, options: &[(T, Icon, &str)], value: &mut T, width: f32) {
    const HEIGHT: f32 = 40.0;
    let c = palette(ui);
    let (rect, group) = ui.allocate_exact_size(vec2(width, options.len() as f32 * HEIGHT), Sense::hover());
    let row = |i: usize| Rect::from_min_size(rect.min + vec2(0.0, i as f32 * HEIGHT), vec2(width, HEIGHT));
    let below = ui.painter().add(Shape::Noop);
    for (i, (v, sign, name)) in options.iter().enumerate() {
        let r = ui.interact(row(i), group.id.with(i), Sense::click());
        if r.clicked() {
            *value = *v;
        }
        let on = *v == *value;
        r.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, *name));
        if r.is_pointer_button_down_on() {
            ui.painter().rect_filled(row(i).shrink(2.0), 12.0, c.groove);
        }
        let color = if on || r.hovered() { c.ink } else { c.muted };
        let middle = row(i).left_center();
        icon(ui.painter(), *sign, middle + vec2(24.0, 0.0), 17.0, color);
        ui.painter().text(middle + vec2(44.0, 0.0), egui::Align2::LEFT_CENTER, *name, bold(14.5), color);
        if r.has_focus() {
            focus(ui.painter(), row(i).shrink(4.0), 12.0);
        }
    }
    let at = options.iter().position(|o| o.0 == *value).unwrap_or(0) as f32;
    let at = glide(ui.ctx(), group.id.with("at"), at, QUICK);
    let thumb = Rect::from_min_size(rect.min + vec2(0.0, at * HEIGHT), vec2(width, HEIGHT)).shrink(2.0);
    let mark = Rect::from_center_size(thumb.left_center() + vec2(5.0, 0.0), vec2(3.0, 16.0));
    ui.painter().set(below, Shape::Vec(vec![RectShape::filled(thumb, 12.0, c.raised).into(), RectShape::filled(mark, 1.5, c.mark).into()]));
}

/// What belongs to a tab. It comes from the side where its tab is, `at` counts them.
pub fn page(ui: &mut Ui, name: &str, at: usize, below_each_other: bool, content: impl FnOnce(&mut Ui)) {
    let away = at as f32 - glide(ui.ctx(), ui.id().with(name), at as f32, QUICK);
    let by = away.clamp(-1.0, 1.0) * 16.0;
    let by = if below_each_other { vec2(0.0, by) } else { vec2(by, 0.0) };
    ui.with_visual_transform(TSTransform::from_translation(by), |ui| {
        ui.multiply_opacity(1.0 - away.abs().min(1.0));
        content(ui);
    });
}

/// Something that changes now and then, for example a message: the old one goes the way it came, then the new one
/// comes. Returns what to show now, `content` draws it.
pub fn turn<T: Clone + PartialEq + Send + Sync + 'static>(ui: &mut Ui, name: &str, now: &T, content: impl FnOnce(&mut Ui, &T)) {
    let id = ui.id().with(name);
    let mut shown = ui.data(|d| d.get_temp::<T>(id)).unwrap_or_else(|| now.clone());
    let there = shown == *now;
    let mut share = glide(ui.ctx(), id.with("share"), there as u8 as f32, QUICK).clamp(0.0, 1.0);
    if !there && share < 0.05 {
        shown = now.clone();
        share = 0.0;
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, shown.clone()));
    if !animated(ui.ctx()) {
        share = 1.0;
    }
    ui.with_visual_transform(TSTransform::from_translation(vec2(0.0, 8.0 * (1.0 - share))), |ui| {
        ui.multiply_opacity(share);
        content(ui, &shown);
    });
}

/// Controls that can be switched off as a group. The mouse over them then says why.
pub fn group<R>(ui: &mut Ui, on: bool, why: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    let r = ui.add_enabled_ui(on, content);
    r.response.on_disabled_hover_text(why);
    r.inner
}

/// Puts controls at the right end of a row, but in reading order, also for the Tab key.
pub fn at_right<R>(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.id().with(name);
    // As wide as it was last; if that has changed, the picture is made once more before anybody sees it.
    let known = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    ui.add_space((ui.available_width() - known).max(0.0));
    let r = ui.scope(content);
    let width = r.response.rect.width();
    if (width - known).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, width));
        ui.ctx().request_discard("controls at the right have another width");
    }
    r.inner
}

/// Something that is recorded, as in video calls: a click on the icon switches it on and off, the arrow next to it opens a menu.
/// Returns whether it was switched, and the arrow.
pub fn source(ui: &mut Ui, sign: Icon, name: &str, on: bool, now: &str) -> (bool, Response) {
    const SIZE: f32 = 46.0;
    const ARROW: f32 = 32.0;
    let c = palette(ui);
    let (rect, all) = ui.allocate_exact_size(vec2(SIZE + ARROW + 6.0, SIZE + 26.0), Sense::hover());
    let circle = Rect::from_min_size(rect.min, Vec2::splat(SIZE));
    let r = ui.interact(circle, all.id.with("switch"), Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, name));
    body(ui, &r, circle, PILL, Height::Button);
    icon_on(ui.painter(), sign, circle.center(), 22.0, on, c.ground);
    let r = r.on_hover_text(if on { format!("{name} is on: {now}") } else { format!("{name} is off") });
    let place = Rect::from_min_size(pos2(circle.right() + 6.0, rect.top() + (SIZE - ARROW) / 2.0), Vec2::splat(ARROW));
    let arrow = ui.interact(place, all.id.with("menu"), Sense::click());
    arrow.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), format!("{name}: options")));
    body(ui, &arrow, place, PILL, Height::Small);
    icon(ui.painter(), Icon::Down, place.center(), 13.0, c.muted);
    let text = ui.painter().layout_no_wrap(name.into(), bold(13.0), if on { c.ink } else { c.muted });
    ui.painter().galley(pos2(rect.center().x - text.size().x / 2.0, rect.bottom() - text.size().y), text, c.ink);
    (r.clicked(), arrow.on_hover_text(format!("{name}: options")))
}

/// The eye in front of an app, crossed out if it is hidden.
pub fn eye(ui: &mut Ui, on: bool, name: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, format!("Show {name}")));
    let c = palette(ui);
    let lit = glide_on(ui.ctx(), r.id.with("hover"), r.hovered() || r.has_focus());
    let back = if r.is_pointer_button_down_on() { c.groove } else { c.ground.lerp_to_gamma(c.raised, lit) };
    ui.painter().circle_filled(rect.center(), 16.0, back);
    icon_on(ui.painter(), Icon::Eye, rect.center(), 19.0, on, back);
    if r.has_focus() {
        focus(ui.painter(), rect.shrink(2.0), PILL);
    }
    r.on_hover_text(if on { "Hide" } else { "Show" }).clicked()
}

/// The largest and only red button: starts the recording.
pub fn record(ui: &mut Ui, text: &str) -> Response {
    const SIZE: f32 = 64.0;
    let c = palette(ui);
    let text_shape = ui.painter().layout_no_wrap(text.into(), bold(14.5), c.ink);
    let (rect, all) = ui.allocate_exact_size(vec2(text_shape.size().x.max(SIZE), SIZE + 8.0 + text_shape.size().y), Sense::hover());
    let circle = Rect::from_center_size(pos2(rect.center().x, rect.top() + SIZE / 2.0), Vec2::splat(SIZE));
    let r = ui.interact(circle, all.id.with("button"), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    body(ui, &r, circle, PILL, Height::Button);
    let down = glide_on(ui.ctx(), r.id.with("down"), r.is_pointer_button_down_on());
    let lit = glide_on(ui.ctx(), r.id.with("lit"), r.hovered());
    ui.painter().circle_filled(circle.center(), SIZE * (0.41 - 0.03 * down), c.accent.lerp_to_gamma(video::PAPER, 0.1 * lit));
    ui.painter().circle_filled(circle.center(), SIZE * 0.13, video::PAPER);
    ui.painter().galley(pos2(rect.center().x - text_shape.size().x / 2.0, rect.bottom() - text_shape.size().y), text_shape, c.ink);
    r
}

/// Groove with a raised knob; returns the middle of the knob.
fn slide(ui: &Ui, r: &Response, on: bool) -> Pos2 {
    let track = Rect::from_center_size(r.rect.center(), vec2(48.0, 26.0));
    inset(ui.painter(), track, PILL);
    let t = glide_on(ui.ctx(), r.id.with("on"), on);
    let knob = pos2(egui::lerp(track.left() + 13.0..=track.right() - 13.0, t), track.center().y);
    raised(ui.painter(), Rect::from_center_size(knob, Vec2::splat(20.0)), PILL, Height::Small, palette(ui).raised);
    if r.has_focus() {
        focus(ui.painter(), track, PILL);
    }
    knob
}

/// On/off switch.
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> bool {
    let (_, r) = ui.allocate_exact_size(vec2(48.0, 32.0), Sense::click());
    if r.clicked() {
        *on = !*on;
    }
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, name));
    let knob = slide(ui, &r, *on);
    let c = palette(ui);
    if *on {
        ui.painter().circle_filled(knob, 4.5, c.mark);
    } else {
        ui.painter().circle_stroke(knob, 3.5, line(1.5, c.muted));
    }
    r.clicked()
}

/// Name on the left, switch on the right.
pub fn switch_row(ui: &mut Ui, on: &mut bool, name: &str) -> bool {
    ui.horizontal(|ui| {
        heading(ui, name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| switch(ui, on, name)).inner
    })
    .inner
}

/// Sunken field with an icon and a small label; returns the user interface for the value.
/// Without a value (`empty`) the label takes its place. A `low` one shows its label only then.
fn field(ui: &mut Ui, sign: Icon, label: &str, width: f32, empty: bool, low: bool) -> (Rect, Ui, Response) {
    let c = palette(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(width, if low { 38.0 } else { FIELD_HEIGHT }), Sense::CLICK);
    inset(ui.painter(), rect, PILL);
    icon(ui.painter(), sign, pos2(rect.left() + 25.0, rect.center().y), 17.0, c.muted);
    let inner = Rect::from_min_max(rect.min + vec2(44.0, 6.0), rect.max - vec2(20.0, 5.0));
    let mut head = Rect::from_min_size(inner.min, vec2(inner.width(), 16.0));
    let value = if low { inner } else { Rect::from_min_max(pos2(inner.left(), head.bottom()), inner.max) };
    if empty || low {
        head = inner;
    }
    let place = |rect| UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center));
    let color = if low && !empty { Color32::TRANSPARENT } else { c.muted };
    let text = RichText::new(label).size(if empty || low { 14.5 } else { 12.0 }).color(color);
    let name = ui.new_child(place(head)).add(Label::new(text).selectable(false));
    (rect, ui.new_child(place(value).id_salt(label)), name.union(r))
}

/// Field for text.
pub fn text_field(ui: &mut Ui, sign: Icon, label: &str, hint: &str, width: f32, text: &mut String) -> Response {
    let id = ui.id().with(label);
    let empty = text.is_empty() && hint.is_empty() && !ui.memory(|m| m.has_focus(id));
    let parts = field(ui, sign, label, width, empty, false);
    edit(ui, id, parts, hint, text)
}

/// Lower field to search a list.
pub fn search_field(ui: &mut Ui, label: &str, width: f32, text: &mut String) -> Response {
    let id = ui.id().with(label);
    let parts = field(ui, Icon::Search, label, width, text.is_empty(), true);
    edit(ui, id, parts, "", text)
}

fn edit(ui: &mut Ui, id: egui::Id, (rect, mut inner, name): (Rect, Ui, Response), hint: &str, text: &mut String) -> Response {
    let c = palette(ui);
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(RichText::new(hint).color(c.muted))
        .frame(false)
        .margin(Margin::ZERO)
        .desired_width(f32::INFINITY);
    let r = inner.add(edit).labelled_by(name.id);
    if name.clicked() {
        r.request_focus();
    }
    if r.has_focus() {
        focus(ui.painter(), rect, PILL);
    }
    r
}

/// Field that only shows something; what does not fit appears under the mouse.
pub fn value_field(ui: &mut Ui, sign: Icon, label: &str, width: f32, text: &str) {
    let (_, mut inner, _) = field(ui, sign, label, width, false, false);
    inner.add(Label::new(text).truncate()).on_hover_text(text);
}

/// List to choose from; `content` adds the options. `name` is read aloud.
pub fn select(ui: &mut Ui, name: &str, width: f32, menu_width: f32, text: &str, content: impl FnOnce(&mut Ui)) -> Response {
    let r = ui.add(pill(text).small().menu().width(width));
    r.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), name));
    menu(&r, menu_width, content);
    r
}

/// Menu below a button. Scrolls only if it does not fit into the window.
pub fn menu(button: &Response, width: f32, content: impl FnOnce(&mut Ui)) -> bool {
    menu_with_room(button, width, |ui, room| scroll(ui, room, content))
}

/// Menu that does not scroll by itself. `content` gets the height there is for it.
/// It grows out of its button and goes back there.
pub fn menu_with_room(button: &Response, width: f32, content: impl FnOnce(&mut Ui, f32)) -> bool {
    const SPACE: f32 = 6.0;
    let ctx = &button.ctx;
    let window = ctx.viewport_rect();
    // Above or below the button, wherever more fits; less gap, frame and a little distance to the edge.
    let room = (window.bottom() - button.rect.bottom()).max(button.rect.top() - window.top()) - 34.0;
    // A line that was chosen closes it, see `option`. Switches do not. The Tab key goes to the lines, not to the menu itself.
    let popup = egui::Popup::menu(button)
        .gap(SPACE)
        .frame(Frame::NONE)
        .sense(Sense::CLICK)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if !popup.is_open() {
        // With a click on the button it is open from this picture on.
        if !button.clicked() {
            return popup.show(|_| ()).is_some();
        }
    }
    let layer = egui::LayerId::new(egui::Order::Foreground, popup.get_id());
    // Where it was last says whether it is above or below. The very first time it follows the room.
    let above = match popup.get_popup_rect() {
        Some(r) => r.center().y < button.rect.center().y,
        None => window.bottom() - button.rect.bottom() < button.rect.top() - window.top(),
    };
    let from = if above { button.rect.center_top() } else { button.rect.center_bottom() };
    let mut share = 0.0;
    let shown = popup.show(|ui| {
        share = float(ui.ctx(), layer, from, MENU);
        ui.multiply_opacity(solid(share));
        Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            content(ui, room.clamp(100.0, 640.0));
        });
    });
    if shown.is_some() {
        remember(ctx, layer, share);
    }
    shown.is_some()
}

/// Dialog in the middle of the window. It grows out of `from`, or out of its own middle, and goes back there.
/// `true`: a click next to it or Esc wants to close it.
pub fn dialog(ctx: &egui::Context, name: &str, from: Option<Pos2>, margin: i8, content: impl FnOnce(&mut Ui)) -> bool {
    let id = egui::Id::new(name);
    let layer = egui::LayerId::new(egui::Order::Foreground, id);
    let share = float(ctx, layer, from.unwrap_or(ctx.content_rect().center()), PANEL);
    let modal = egui::Modal::new(id).backdrop_color(Color32::TRANSPARENT).frame(Frame::NONE).show(ctx, |ui| {
        ui.multiply_opacity(solid(share));
        // Much larger than the window, so that it covers all of it at every size.
        let mut p = ui.painter().clone();
        p.set_clip_rect(Rect::EVERYTHING);
        p.rect_filled(ctx.content_rect().expand(4000.0), 0.0, black(100));
        let frame = Frame::popup(ui.style()).inner_margin(Margin::same(margin)).corner_radius(CornerRadius::same(CARD as u8));
        frame.show(ui, content);
    });
    remember(ctx, layer, share);
    modal.should_close()
}

/// Every list that scrolls. With a mouse nobody drags the content itself, and without that the Tab key does not stop at
/// the list as a whole.
pub fn list(ui: &Ui) -> egui::ScrollArea {
    let drag = ui.input(|i| i.has_touch_screen());
    egui::ScrollArea::vertical().scroll_source(egui::scroll_area::ScrollSource { drag, ..Default::default() })
}

/// List that is as high as its content, up to `height`.
pub fn scroll(ui: &mut Ui, height: f32, content: impl FnOnce(&mut Ui)) {
    // Without the smallest height a menu would keep the height it had when it was opened first.
    list(ui).max_height(height).min_scrolled_height(height).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
}

/// Line in a menu; a chosen one has a red dot and bold text. A click closes the menu, also with the keyboard.
pub fn option(ui: &mut Ui, on: bool, text: &str) -> Response {
    let c = palette(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), on, text));
    if r.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 11.0, c.groove);
    } else if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 11.0, c.raised);
    }
    if on {
        ui.painter().circle_filled(pos2(rect.left() + 13.0, rect.center().y), 3.5, c.mark);
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), if on { bold(14.0) } else { regular(14.0) }, c.ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 34.0);
    let shown = ui.painter().layout_job(job);
    let cut = shown.elided;
    ui.painter().galley(pos2(rect.left() + 25.0, rect.center().y - shown.size().y / 2.0), shown, c.ink);
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 11.0, line(2.0, c.ink), StrokeKind::Inside);
    }
    if r.clicked() {
        ui.close();
    }
    if cut { r.on_hover_text(text) } else { r }
}

/// Slider: red up to the raised knob. The knob stays where it was grabbed, a click next to it brings it there.
fn slider(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64, width: f32, name: &str) -> Response {
    const KNOB: f32 = 22.0;
    let c = palette(ui);
    let mut r = ui
        .scope(|ui| {
            // egui moves it with the keyboard and for screen readers. What it draws is not visible.
            ui.set_opacity(0.0);
            ui.spacing_mut().slider_width = width;
            ui.spacing_mut().interact_size.y = 32.0;
            ui.add(egui::Slider::new(value, range.clone()).step_by(step).show_value(false).handle_shape(egui::style::HandleShape::Circle))
        })
        .inner;
    // Above it, for the mouse.
    let mouse = ui.interact(r.rect, r.id.with("mouse"), Sense::DRAG);
    let way = r.rect.x_range().shrink(KNOB / 2.0);
    let held = r.id.with("held");
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|_| mouse.is_pointer_button_down_on());
    let middle = r.rect.center().y;
    let real = |value: f32| Rect::from_center_size(pos2(egui::remap_clamp(value, range.clone(), way), middle), Vec2::ZERO);
    let mut follower: Follower = ui.data(|d| d.get_temp(r.id)).unwrap_or_default();
    let at = if let Some(p) = pointer {
        let grip = ui.data(|d| d.get_temp::<f32>(held)).unwrap_or_else(|| {
            r.request_focus();
            let off = real(*value).left() - p.x;
            if off.abs() <= KNOB / 2.0 { off } else { 0.0 }
        });
        ui.data_mut(|d| d.insert_temp(held, grip));
        let free = p.x + grip;
        let new = egui::remap_clamp(free, way, range.clone());
        let new = (new as f64 / step).round() as f32 * step as f32;
        if new != *value {
            *value = new;
            r.mark_changed();
        }
        follower.drag(ui.ctx(), Rect::from_center_size(pos2(free, middle), Vec2::ZERO), real(new), [false; 4])
    } else {
        ui.data_mut(|d| d.remove::<f32>(held));
        follower.rest(ui.ctx(), real(*value), false)
    };
    ui.data_mut(|d| d.insert_temp(r.id, follower));
    let now = *value;
    r.widget_info(|| WidgetInfo::slider(ui.is_enabled(), now as f64, name));
    let track = Rect::from_center_size(r.rect.center(), vec2(r.rect.width(), 10.0));
    inset(ui.painter(), track, PILL);
    let x = at.left();
    let done = Rect::from_min_max(track.min + vec2(3.0, 3.0), pos2(x.max(track.left() + 3.0), track.bottom() - 3.0));
    ui.painter().rect_filled(done, 2.0, c.mark);
    let knob = Rect::from_center_size(pos2(x, track.center().y), Vec2::splat(KNOB));
    raised(ui.painter(), knob, PILL, Height::Small, if pointer.is_some() { c.ground } else { c.raised });
    if r.has_focus() {
        focus(ui.painter(), knob, PILL);
    }
    r
}

/// Loudspeaker, crossed out while muted.
pub fn mute(ui: &mut Ui, muted: &mut bool, name: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(MUTE), Sense::click());
    if r.clicked() {
        *muted = !*muted;
    }
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *muted, format!("Mute {name}")));
    body(ui, &r, rect.shrink(1.0), PILL, Height::Small);
    let c = palette(ui);
    icon(ui.painter(), if *muted { Icon::Muted } else { Icon::Speaker }, rect.center(), 17.0, if *muted { c.muted } else { c.ink });
    r.on_hover_text(if *muted { "Unmute" } else { "Mute" }).clicked()
}

/// Room on the right of a volume for its value, below it for the mark of a level that is too loud.
const VALUE: f32 = 80.0;
const MUTE: f32 = 32.0;

/// Level below a volume, `peak` 1 is the limit. Too loud is a sign with text, not a color.
pub fn meter(ui: &mut Ui, peak: f32, loud: bool, name: &str) {
    let c = palette(ui);
    // In decibels, like the ear: half the bar is still quite loud.
    const LOWEST: f32 = -54.0;
    let share = (1.0 - 20.0 * peak.max(1e-6).log10() / LOWEST).clamp(0.0, 1.0);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let text = format!("{name}: level {:.0}%{}", share * 100.0, if loud { ", too loud" } else { "" });
    r.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, true, &text));
    let bar = Rect::from_min_max(pos2(rect.left() + MUTE + 10.0, rect.center().y - 5.0), pos2(rect.right() - VALUE - 10.0, rect.center().y + 5.0));
    inset(ui.painter(), bar, PILL);
    let full = bar.shrink(3.0);
    let level = Rect::from_min_size(full.min, vec2(full.width() * share, full.height()));
    ui.painter().rect_filled(level, 2.0, c.ink);
    if loud {
        let text = ui.painter().layout_no_wrap("Too loud".into(), bold(13.0), c.ink);
        let left = rect.right() - text.size().x;
        icon(ui.painter(), Icon::Warning, pos2(left - 11.0, rect.center().y), 13.0, c.ink);
        ui.painter().galley(pos2(left, rect.center().y - text.size().y / 2.0), text, c.ink);
    }
}

/// Mute button, slider and value. Uses the whole width.
pub fn volume(ui: &mut Ui, percent: &mut u8, max: u8, muted: &mut bool, name: &str) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let mut changed = mute(ui, muted, name);
        let mut value = *percent as f32;
        let width = (ui.available_width() - VALUE - 10.0).max(40.0);
        if slider(ui, &mut value, 0.0..=max as f32, 1.0, width, &format!("{name}: volume in percent")).changed() {
            *percent = value.round() as u8;
            changed = true;
        }
        let c = palette(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(VALUE, 20.0), Sense::hover());
        let (text, color) = if *muted { ("Muted".into(), c.muted) } else { (format!("{percent}%"), c.ink) };
        ui.painter().text(rect.right_center(), egui::Align2::RIGHT_CENTER, text, bold(13.5), color);
        changed
    })
    .inner
}

/// Sign in front of an error. Not red, that is only for recording.
pub fn warning_sign(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
    icon(ui.painter(), Icon::Warning, rect.center(), 16.0, palette(ui).ink);
}

/// Error with its sign, over several lines if necessary.
pub fn warning(ui: &mut Ui, text: &str) {
    ui.horizontal_top(|ui| {
        warning_sign(ui);
        ui.add(Label::new(RichText::new(text).font(bold(13.5))).wrap());
    });
}

/// Something is loading.
pub fn busy(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    let turn = if animated(ui.ctx()) {
        ui.ctx().request_repaint();
        ui.input(|i| i.time).fract() as f32
    } else {
        0.0
    };
    ring(ui.painter(), rect.center(), 7.0, 2.0, turn, turn + 0.7);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_readable_and_marks_are_visible() {
        for (name, c) in [("light", &LIGHT), ("dark", &DARK)] {
            for (place, back) in [("ground", c.ground), ("raised", c.raised), ("groove", c.groove)] {
                for (what, color, least) in [("ink", c.ink, 4.5), ("muted", c.muted, 4.5), ("mark", c.mark, 3.0)] {
                    let found = contrast(color, back);
                    assert!(found >= least, "{name}: {what} on {place} has only {found:.2}:1");
                }
            }
        }
    }

    #[test]
    fn springs_arrive_without_going_beyond_the_target() {
        for pace in [QUICK, MENU, PANEL] {
            let mut s = Spring { to: 100.0, ..Spring::resting(0.0) };
            let mut last = 0.0;
            for _ in 0..240 {
                s.step(1.0 / 60.0, pace);
                assert!(s.at >= last && s.at <= 100.0, "{pace:?}: {last} to {}", s.at);
                last = s.at;
            }
            assert!(!s.moving() && s.at == 100.0);
            let mut s = Spring { to: 1.0, ..Spring::resting(0.0) };
            s.step(pace.response, pace);
            assert!(s.at > 0.98, "{pace:?}: only {} in time", s.at);
        }
    }

    #[test]
    fn springs_do_not_depend_on_the_number_of_pictures() {
        for damping in [1.0, 0.8] {
            let pace = Pace { damping, response: 0.3 };
            let run = |n: u32| {
                let mut s = Spring { at: 0.0, speed: -300.0, to: 200.0 };
                (0..n).for_each(|_| s.step(0.15 / n as f32, pace));
                s
            };
            let (once, often) = (run(1), run(40));
            assert!((once.at - often.at).abs() < 0.05 && (once.speed - often.speed).abs() < 1.0, "{once:?} {often:?}");
        }
    }

    /// Turned around at any moment: neither the place nor the speed jumps, and it still arrives.
    #[test]
    fn springs_can_be_turned_around_at_any_moment() {
        const STEP: f32 = 1.0 / 1000.0;
        for damping in [1.0, 0.8] {
            let pace = Pace { damping, response: 0.25 };
            for turn in (1..400).step_by(13) {
                let mut s = Spring { to: 100.0, ..Spring::resting(0.0) };
                (0..turn).for_each(|_| s.step(STEP, pace));
                let before = s;
                s.to = 0.0;
                assert_eq!((s.at, s.speed), (before.at, before.speed));
                s.step(STEP, pace);
                // The most a force can change within one step, from either side of the turn.
                let w = TAU / pace.response;
                let force = w * w * 100.0 * 1.2 + 2.0 * w * before.speed.abs();
                assert!((s.speed - before.speed).abs() <= force * STEP, "after {turn} steps: {before:?} {s:?}");
                assert!((s.at - before.at).abs() <= (before.speed.abs() + force * STEP) * STEP, "after {turn} steps: {before:?} {s:?}");
                (0..3000).for_each(|_| s.step(STEP, pace));
                assert_eq!(s, Spring::resting(0.0));
            }
        }
    }

    #[test]
    fn only_a_throw_swings_beyond_the_target() {
        let pace = Pace { damping: 0.8, response: 0.3 };
        let mut s = Spring { at: 0.0, speed: 2000.0, to: 100.0 };
        let mut most: f32 = 0.0;
        for _ in 0..200 {
            s.step(1.0 / 60.0, pace);
            most = most.max(s.at);
        }
        assert!(most > 101.0 && most < 150.0, "{most}");
        assert_eq!(s, Spring::resting(100.0));
    }

    const TICK: f32 = 1.0 / 60.0;

    fn square(x: f32) -> [f32; 4] {
        [x, 0.0, x + 50.0, 50.0]
    }

    #[test]
    fn dragging_follows_the_mouse_exactly_and_stops_softly_at_limits() {
        let mut t = Trail::default();
        t.rest(TICK, square(0.0), false);
        for x in (0..300).step_by(7).map(|x| x as f32) {
            assert_eq!(t.drag(TICK, square(x), square(x), [false; 4]), square(x));
        }
        // The limit is at 294: it goes on a little, less and less, and never far.
        let mut last = [294.0, 0.0];
        for x in (301..3000).step_by(7).map(|x| x as f32) {
            let at = t.drag(TICK, square(x), square(294.0), [false; 4])[0];
            let step = at - last[0];
            assert!(step > 0.0 && step < 7.0 && at < 294.0 + Trail::ROOM, "{x}: {at}");
            assert!(last[1] == 0.0 || step <= last[1] + 0.01, "{x}: {step} after {}", last[1]);
            last = [at, step];
        }
        let mut at = last[0];
        for _ in 0..90 {
            let now = t.rest(TICK, square(294.0), false)[0];
            assert!((now - at).abs() < 12.0 && now >= 293.0, "{at} to {now}");
            at = now;
        }
        assert!(at == 294.0 && !t.moving());
    }

    #[test]
    fn snapping_glides_to_the_line_and_away_from_it() {
        let mut t = Trail::default();
        let mut last = 80.0;
        // The line is at 100 and holds everything closer than 8.
        for x in (160..=280).chain((160..280).rev()).map(|x| x as f32 / 2.0) {
            let snapped = (x - 100.0).abs() <= 8.0;
            let at = t.drag(TICK, square(x), square(if snapped { 100.0 } else { x }), [snapped, false, snapped, false])[0];
            assert!((at - last).abs() < 3.0, "at {x}: {last} to {at}");
            last = at;
        }
        for _ in 0..60 {
            last = t.drag(TICK, square(95.0), square(100.0), [true, false, true, false])[0];
        }
        assert_eq!(last, 100.0);
    }

    #[test]
    fn another_place_is_reached_without_a_jump() {
        // Letting go on another display, choosing a layout, and grabbing it in the middle of that. No step is
        // larger than the fastest one of a spring over the longest way, 400 points.
        let most = 400.0 * TAU / MENU.response / std::f32::consts::E * TICK * 1.05;
        let mut t = Trail::default();
        t.rest(TICK, square(0.0), true);
        let mut last = 0.0;
        for i in 0..200 {
            let at = match i {
                0..4 => t.rest(TICK, square(400.0), true),
                4..8 => t.rest(TICK, square(100.0), true),
                8..30 => t.drag(TICK, square(100.0 + i as f32), square(100.0 + i as f32), [false; 4]),
                30..60 => t.drag(TICK, square(100.0 + i as f32), square(300.0), [false; 4]),
                _ => t.rest(TICK, square(300.0), true),
            }[0];
            assert!((at - last).abs() < most, "step {i}: {last} to {at}");
            last = at;
        }
        assert!(last == 300.0 && !t.moving());
        // A window that changes its size takes everything along at once.
        assert_eq!(t.rest(TICK, square(50.0), false), square(50.0));
    }

    #[test]
    fn only_a_throw_swings_after_letting_go() {
        for (speed, swings) in [(100.0, false), (1200.0, true)] {
            let mut t = Trail::default();
            let mut x = 0.0;
            for _ in 0..20 {
                x += speed * TICK;
                t.drag(TICK, square(x), square(x), [false; 4]);
            }
            let list: Vec<f32> = (0..60).map(|_| t.rest(TICK, square(x), false)[0] - x).collect();
            let most = list.iter().copied().fold(0.0, f32::max);
            assert!(if swings { most > 2.0 && most < 40.0 } else { most == 0.0 }, "{speed}: {most}");
            assert_eq!(list.last(), Some(&0.0));
        }
    }

    #[test]
    fn nothing_moves_without_animations() {
        let ctx = egui::Context::default();
        setup(&ctx);
        for (on, jumps) in [(false, true), (true, false)] {
            animate(&ctx, on);
            let id = egui::Id::new(("test", on));
            let mut seen = Vec::new();
            for (i, to) in [0.0, 1.0, 1.0].into_iter().enumerate() {
                let input = egui::RawInput { time: Some(1.0 + on as u8 as f64 + i as f64 / 60.0), ..Default::default() };
                let _ = ctx.run(input, |ctx| seen.push(glide(ctx, id, to, QUICK)));
            }
            assert_eq!(seen[1] == 1.0, jumps, "{seen:?}");
            assert!(seen[1] > 0.0, "it moves in the very next picture");
        }
    }

    #[test]
    fn volume_works_with_the_keyboard() {
        use egui::{Event, Key, Modifiers};
        let ctx = egui::Context::default();
        setup(&ctx);
        let (mut percent, mut muted) = (148, false);
        let press = |key, percent: &mut u8, muted: &mut bool| {
            for pressed in [true, false] {
                let event = Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
                let input = egui::RawInput { events: vec![event], ..Default::default() };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| volume(ui, percent, 150, muted, "Browser"));
                });
            }
        };
        press(Key::Tab, &mut percent, &mut muted);
        press(Key::Space, &mut percent, &mut muted);
        assert_eq!((percent, muted), (148, true));
        press(Key::Tab, &mut percent, &mut muted);
        press(Key::ArrowLeft, &mut percent, &mut muted);
        assert_eq!((percent, muted), (147, true));
        // Stops at the end.
        (0..5).for_each(|_| press(Key::ArrowRight, &mut percent, &mut muted));
        assert_eq!(percent, 150);
    }

    #[test]
    fn tab_passes_the_scroll_bar() {
        use egui::{Event, Key, Modifiers};
        let ctx = egui::Context::default();
        setup(&ctx);
        let tab = |modifiers| {
            let mut names = Vec::new();
            let event = Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers };
            for events in [vec![event], Vec::new()] {
                let input = egui::RawInput { events, modifiers, ..Default::default() };
                let _ = ctx.run(input, |ctx| {
                    names.clear();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let lines = list(ui).max_height(60.0).show(ui, |ui| [0, 1, 2].map(|i| ui.add_sized([100.0, 40.0], egui::Button::new(format!("{i}")))));
                        names.extend(lines.inner.map(|r| r.id));
                        names.push(ui.button("After").id);
                    });
                    leave(ctx);
                });
            }
            let focused = ctx.memory(|m| m.focused());
            names.iter().position(|id| Some(*id) == focused)
        };
        let there: Vec<_> = (0..4).map(|_| tab(Modifiers::NONE)).collect();
        assert_eq!(there, [Some(0), Some(1), Some(2), Some(3)]);
        let back: Vec<_> = (0..3).map(|_| tab(Modifiers::SHIFT)).collect();
        assert_eq!(back, [Some(2), Some(1), Some(0)]);
    }

    #[test]
    fn focus_goes_back_only_to_what_is_still_there() {
        use egui::{Event, Key, Modifiers};
        for stays in [true, false] {
            let ctx = egui::Context::default();
            setup(&ctx);
            ctx.enable_accesskit();
            let (mut chosen, mut button) = (false, None);
            let mut press = |key: Option<Key>, chosen: &mut bool| {
                let events = key.into_iter().flat_map(|key| {
                    [true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE })
                });
                let input = egui::RawInput { events: events.collect(), ..Default::default() };
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if stays || !*chosen {
                            let r = ui.button("Menu");
                            button = Some(r.id);
                            menu_with_room(&r, 200.0, |ui, _| *chosen |= option(ui, false, "One").clicked());
                        }
                    });
                    leave(ctx);
                });
                let update = out.platform_output.accesskit_update.unwrap();
                let there = update.nodes.iter().any(|(id, _)| *id == update.focus);
                assert!(there, "the focus points at something that is gone");
            };
            for key in [Key::Tab, Key::Space, Key::Tab, Key::Enter] {
                press(Some(key), &mut chosen);
                press(None, &mut chosen);
            }
            assert!(chosen, "the menu works with the keyboard");
            (0..3).for_each(|_| press(None, &mut chosen));
            assert_eq!(ctx.memory(|m| m.focused()), button.filter(|_| stays));
        }
    }

    #[test]
    fn dialog_out_of_a_menu_keeps_the_focus_and_gives_it_back() {
        use egui::{Event, Key, Modifiers};
        let ctx = egui::Context::default();
        setup(&ctx);
        let (mut asks, mut button, mut field) = (false, None, None);
        let mut press = |key: Option<Key>, asks: &mut bool| {
            let event = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
            let input = egui::RawInput { events: key.map(event).into_iter().collect(), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                let before = *asks;
                egui::CentralPanel::default().show(ctx, |ui| {
                    let r = ui.button("Menu");
                    button = Some(r.id);
                    menu_with_room(&r, 200.0, |ui, _| *asks |= option(ui, false, "Save").clicked());
                });
                if *asks {
                    let closed = dialog(ctx, "ask", None, 10, |ui| {
                        let r = ui.text_edit_singleline(&mut String::new());
                        field = Some(r.id);
                        if !before {
                            r.request_focus();
                        }
                    });
                    *asks = !closed;
                }
                leave(ctx);
            });
            (ctx.memory(|m| m.focused()), button, field)
        };
        for key in [Key::Tab, Key::Space, Key::Tab, Key::Enter] {
            press(Some(key), &mut asks);
            press(None, &mut asks);
        }
        let (focused, _, field) = (0..3).map(|_| press(None, &mut asks)).last().unwrap();
        assert!(asks && focused.is_some());
        assert_eq!(focused, field);
        // The first Esc belongs to the text field, as everywhere in egui, if it takes it.
        for key in [Some(Key::Escape), None, None, None] {
            press(key, &mut asks);
        }
        assert!(!asks);
        let (focused, button, _) = press(None, &mut asks);
        assert_eq!(focused, button);
    }

    #[test]
    fn menus_grow_with_their_content() {
        let ctx = egui::Context::default();
        setup(&ctx);
        let height = |count: usize| {
            let mut found = 0.0;
            for _ in 0..3 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    let area = egui::Area::new("menu".into()).show(ctx, |ui| {
                        ui.set_width(200.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        scroll(ui, 400.0, |ui| (0..count).for_each(|i| drop(option(ui, false, &format!("Option {i}")))));
                    });
                    found = area.response.rect.height();
                });
            }
            found
        };
        let few = height(2);
        assert!((60.0..80.0).contains(&few), "{few}");
        let more = height(10);
        assert!((330.0..350.0).contains(&more), "{more}");
        let many = height(50);
        assert!((390.0..=410.0).contains(&many), "{many}");
    }

    #[test]
    fn inner_shadow_stays_inside() {
        for (size, radius) in [(vec2(400.0, 50.0), 25.0), (vec2(22.0, 22.0), 7.0), (vec2(10.0, 200.0), 5.0), (vec2(60.0, 60.0), 0.0)] {
            let rect = Rect::from_min_size(pos2(10.0, 20.0), size);
            let mesh = inner_shadow(rect, radius, 1.0, &LIGHT);
            assert!(mesh.is_valid());
            assert!(rect.expand(0.51).contains_rect(mesh.calc_bounds()));
        }
    }
}
