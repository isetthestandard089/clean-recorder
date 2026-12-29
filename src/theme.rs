//! The look of the program: every color, distance, font and control of the user interface.
//!
//! Everything lies on one surface in the ground color. Raised things have a light shadow at the top left
//! and a dark one at the bottom right, sunken things have shadows inside. Red is only for recording,
//! progress and marks of what is active.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Label, Layout, Margin, Mesh, Painter,
    Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Theme, Ui, UiBuilder, Vec2, Widget, WidgetInfo, WidgetType,
    epaint::{PathShape, PathStroke, RectShape},
    pos2, vec2,
};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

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
/// Seconds an animation takes.
const ANIMATION: f32 = 0.16;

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

pub fn title(ui: &mut Ui, text: &str) -> Response {
    ui.label(RichText::new(text).font(heavy(25.0)))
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

/// Switches all animations on or off, as set in Windows.
pub fn animate(ctx: &egui::Context, on: bool) {
    ctx.all_styles_mut(|s| {
        s.animation_time = if on { ANIMATION } else { 0.0 };
        s.scroll_animation = if on { Default::default() } else { egui::style::ScrollAnimation::none() };
    });
}
pub fn animated(ctx: &egui::Context) -> bool {
    ctx.style().animation_time > 0.0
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
    Sun,
    Moon,
    Down,
    Warning,
    Speaker,
    Muted,
    Display,
    /// A window that has its place.
    Placed,
    Delete,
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
        Icon::Sun => {
            p.circle_stroke(center, size * 0.19, stroke);
            for i in 0..8 {
                let v = Vec2::angled(i as f32 * TAU / 8.0);
                p.line_segment([center + v * size * 0.34, center + v * size * 0.44], stroke);
            }
        }
        Icon::Moon => {
            // A large arc outside and a smaller one inside, between the same two tips.
            let arc = |c: Pos2, r: f32, a: f32, b: f32| (0..=20).map(move |i| c + r * size * Vec2::angled(a + (b - a) * i as f32 / 20.0));
            let mut points: Vec<Pos2> = arc(center, 0.38, -1.75, -1.75 - 4.35).collect();
            let (first, last) = (points[0], points[20]);
            let middle = first + (last - first) / 2.0;
            let inner = middle + (middle - center).normalized() * size * 0.1;
            let r = (first - inner).length() / size;
            let (a, b) = ((last - inner).angle(), (first - inner).angle());
            points.extend(arc(inner, r, a, if b < a { b + TAU } else { b }));
            p.add(PathShape::closed_line(points, stroke));
        }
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

// Controls

/// Draws the body of a button and returns its color: raised, lighter under the mouse, sunken while pressed.
fn body(ui: &Ui, r: &Response, rect: Rect, radius: f32, height: Height) {
    let c = palette(ui);
    let hover = ui.ctx().animate_bool(r.id.with("hover"), r.hovered() || r.has_focus());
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
    width: Option<f32>,
    limit: f32,
}

pub fn pill(text: &str) -> Pill<'_> {
    Pill { text, small: false, chosen: false, on: None, menu: false, width: None, limit: f32::INFINITY }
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
        let (height, pad, font) = if self.small { (30.0, 13.0, bold(13.0)) } else { (38.0, 18.0, bold(14.5)) };
        // Room for the dot also while there is none, so that the button keeps its size.
        let arrow = if self.menu || self.on.is_some() { 18.0 } else { 0.0 };
        let room = self.width.unwrap_or(self.limit) - 2.0 * pad - arrow;
        let mut job = egui::text::LayoutJob::simple_singleline(self.text.into(), font, c.ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let text = ui.painter().layout_job(job);
        let size = vec2(self.width.unwrap_or(text.size().x + 2.0 * pad + arrow), height);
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
        let x = if self.menu || self.on.is_some() || self.width.is_some_and(|_| text.elided) { rect.left() + pad } else { rect.center().x - text.size().x / 2.0 };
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
    let c = palette(ui);
    let before = *value;
    const EDGE: f32 = 4.0;
    let texts: Vec<_> = options.iter().map(|(_, t)| ui.painter().layout_no_wrap(t.clone(), bold(13.5), Color32::PLACEHOLDER)).collect();
    let width: f32 = texts.iter().map(|t| t.size().x + 2.0 * pad).sum();
    let (rect, group) = ui.allocate_exact_size(vec2(width + 2.0 * EDGE, 38.0), Sense::hover());
    inset(ui.painter(), rect, PILL);
    // The raised part goes below all names, but its place is known only after the clicks.
    let below: Vec<_> = (0..3).map(|_| ui.painter().add(Shape::Noop)).collect();
    let mut x = rect.left() + EDGE;
    let mut chosen = None;
    let mut parts = Vec::new();
    for (i, ((v, name), text)) in options.iter().zip(&texts).enumerate() {
        let part = Rect::from_min_size(pos2(x, rect.top() + EDGE), vec2(text.size().x + 2.0 * pad, rect.height() - 2.0 * EDGE));
        x = part.right();
        let r = ui.interact(part, group.id.with(i), Sense::click());
        if r.clicked() {
            *value = *v;
        }
        parts.push((part, r, *v, name));
    }
    for ((part, r, v, name), text) in parts.iter().zip(texts) {
        let on = *v == *value;
        r.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, *name));
        if on {
            chosen = Some(*part);
        }
        let t = ui.ctx().animate_bool(r.id, on);
        let color = if on || r.hovered() { c.ink } else { c.muted };
        ui.painter().galley(part.center() - text.size() / 2.0 - vec2(0.0, 2.0 * t), text, color);
        if t > 0.0 {
            dash(ui.painter(), pos2(part.center().x, part.bottom() - 4.5), t);
        }
        if r.has_focus() {
            focus(ui.painter(), part.shrink(1.0), PILL);
        }
    }
    if let Some(part) = chosen {
        // Relative to the group, so that it does not slide when the whole group moves.
        let time = ui.style().animation_time;
        let left = ui.ctx().animate_value_with_time(group.id.with("left"), part.left() - rect.left(), time);
        let width = ui.ctx().animate_value_with_time(group.id.with("width"), part.width(), time);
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

/// Groove with a raised knob; returns the middle of the knob.
fn slide(ui: &Ui, r: &Response, on: bool) -> Pos2 {
    let track = Rect::from_center_size(r.rect.center(), vec2(48.0, 26.0));
    inset(ui.painter(), track, PILL);
    let t = ui.ctx().animate_bool(r.id, on);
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

/// Switch between light and dark.
pub fn theme_switch(ui: &mut Ui, dark: &mut bool) -> bool {
    let (_, r) = ui.allocate_exact_size(vec2(48.0, 32.0), Sense::click());
    if r.clicked() {
        *dark = !*dark;
    }
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *dark, "Dark mode"));
    let knob = slide(ui, &r, *dark);
    icon(ui.painter(), if *dark { Icon::Moon } else { Icon::Sun }, knob, 14.0, palette(ui).mark);
    r.on_hover_text(if *dark { "Light mode" } else { "Dark mode" }).clicked()
}

/// Sunken field with an icon and a small label; returns the user interface for the value.
/// Without a value (`empty`) the label takes its place.
fn field(ui: &mut Ui, sign: Icon, label: &str, width: f32, empty: bool) -> (Rect, Ui, Response) {
    let c = palette(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(width, FIELD_HEIGHT), Sense::click());
    inset(ui.painter(), rect, PILL);
    icon(ui.painter(), sign, pos2(rect.left() + 25.0, rect.center().y), 17.0, c.muted);
    let inner = Rect::from_min_max(rect.min + vec2(44.0, 6.0), rect.max - vec2(20.0, 5.0));
    let mut head = Rect::from_min_size(inner.min, vec2(inner.width(), 16.0));
    let value = Rect::from_min_max(pos2(inner.left(), head.bottom()), inner.max);
    if empty {
        head = inner;
    }
    let place = |rect| UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center));
    let text = RichText::new(label).size(if empty { 14.5 } else { 12.0 }).color(c.muted);
    let name = ui.new_child(place(head)).add(Label::new(text).selectable(false));
    (rect, ui.new_child(place(value).id_salt(label)), name.union(r))
}

/// Field for text.
pub fn text_field(ui: &mut Ui, sign: Icon, label: &str, hint: &str, width: f32, text: &mut String) -> Response {
    let c = palette(ui);
    let id = ui.id().with(label);
    let empty = text.is_empty() && hint.is_empty() && !ui.memory(|m| m.has_focus(id));
    let (rect, mut inner, name) = field(ui, sign, label, width, empty);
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
    let (_, mut inner, _) = field(ui, sign, label, width, false);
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
pub fn menu_with_room(button: &Response, width: f32, content: impl FnOnce(&mut Ui, f32)) -> bool {
    let window = button.ctx.viewport_rect();
    // Above or below the button, wherever more fits; less gap, frame and a little distance to the edge.
    let room = (window.bottom() - button.rect.bottom()).max(button.rect.top() - window.top()) - 34.0;
    let shown = egui::Popup::menu(button).gap(6.0).show(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 2.0;
        content(ui, room.clamp(100.0, 640.0));
    });
    shown.is_some()
}

/// List that is as high as its content, up to `height`.
pub fn scroll(ui: &mut Ui, height: f32, content: impl FnOnce(&mut Ui)) {
    // Without the smallest height a menu would keep the height it had when it was opened first.
    egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
}

/// Line in a menu; a chosen one has a red dot and bold text.
pub fn option(ui: &mut Ui, on: bool, text: &str) -> Response {
    let c = palette(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), on, text));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 11.0, c.raised);
    }
    if on {
        ui.painter().circle_filled(pos2(rect.left() + 13.0, rect.center().y), 3.5, c.mark);
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), if on { bold(14.0) } else { regular(14.0) }, c.ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 34.0);
    let text = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.left() + 25.0, rect.center().y - text.size().y / 2.0), text, c.ink);
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 11.0, line(2.0, c.ink), StrokeKind::Inside);
    }
    r
}

/// Slider: red up to the raised knob.
fn slider(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64, width: f32, name: &str) -> Response {
    let c = palette(ui);
    let r = ui
        .scope(|ui| {
            // egui moves it, also with the keyboard. What it draws is not visible.
            ui.set_opacity(0.0);
            ui.spacing_mut().slider_width = width;
            ui.add(egui::Slider::new(value, range.clone()).step_by(step).show_value(false).handle_shape(egui::style::HandleShape::Circle))
        })
        .inner;
    let now = *value;
    r.widget_info(|| WidgetInfo::slider(ui.is_enabled(), now as f64, name));
    let track = Rect::from_center_size(r.rect.center(), vec2(r.rect.width(), 10.0));
    inset(ui.painter(), track, PILL);
    let x = egui::remap_clamp(now, range, r.rect.x_range().shrink(r.rect.height() / 2.5));
    let done = Rect::from_min_max(track.min + vec2(3.0, 3.0), pos2(x, track.bottom() - 3.0));
    ui.painter().rect_filled(done, 2.0, c.mark);
    let knob = Rect::from_center_size(pos2(x, track.center().y), Vec2::splat(22.0));
    raised(ui.painter(), knob, PILL, Height::Small, c.raised);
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
