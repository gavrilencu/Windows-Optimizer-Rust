//! Design system: colours, fonts and the shared building blocks every page uses.

use std::cell::Cell;
use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Layout, Margin, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, TextStyle, Ui, UiBuilder, Vec2, epaint::text::VariationCoords, pos2, vec2,
};

pub use super::icons::Icon;
pub use super::lang::tr;
use crate::prefs::Mode;
use crate::tweaks::Risk;

/// Every colour the app uses, for one theme and accent.
#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    /// Sidebar and status bar, page, card, and controls on a card, each a step apart.
    pub rail: Color32,
    pub bg: Color32,
    pub card: Color32,
    pub raised: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// Accent for text and icons; `fill` is the one that white text sits on.
    pub accent: Color32,
    pub fill: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub red: Color32,
    pub red_fill: Color32,
    /// Control outline, at rest and hovered; and control fill, hovered and pressed.
    pub edge: Color32,
    pub edge_hot: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub knob: Color32,
    /// Raw program output in the log.
    pub output: Color32,
    pub stripe: Color32,
}

const fn c(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

const DARK: Palette = Palette {
    light: false,
    rail: c(12, 13, 15),
    bg: c(17, 18, 21),
    card: c(25, 27, 31),
    raised: c(36, 39, 45),
    border: c(41, 44, 51),
    text: c(237, 238, 241),
    muted: c(160, 166, 177),
    accent: ACCENTS[0].1,
    fill: ACCENTS[0].3,
    green: c(94, 201, 146),
    amber: c(233, 182, 84),
    red: c(244, 118, 116),
    red_fill: c(190, 50, 52),
    edge: c(62, 67, 77),
    edge_hot: c(96, 103, 117),
    hover: c(46, 50, 58),
    pressed: c(30, 33, 38),
    knob: c(190, 195, 205),
    output: c(122, 128, 140),
    stripe: Color32::from_rgba_premultiplied(4, 4, 4, 4),
};

const LIGHT: Palette = Palette {
    light: true,
    rail: c(237, 240, 244),
    bg: c(247, 248, 250),
    card: c(255, 255, 255),
    raised: c(233, 236, 241),
    border: c(218, 222, 229),
    text: c(27, 30, 36),
    muted: c(86, 93, 106),
    accent: ACCENTS[0].2,
    fill: ACCENTS[0].3,
    green: c(17, 117, 65),
    amber: c(142, 88, 0),
    red: c(190, 36, 38),
    red_fill: c(190, 50, 52),
    edge: c(188, 194, 204),
    edge_hot: c(122, 130, 143),
    hover: c(223, 227, 234),
    pressed: c(210, 215, 224),
    knob: c(92, 99, 112),
    output: c(104, 111, 124),
    stripe: Color32::from_black_alpha(6),
};

/// Name, colour on dark, colour on light, and fill under white text.
pub const ACCENTS: &[(&str, Color32, Color32, Color32)] = &[
    ("Blue", c(117, 167, 255), c(28, 88, 204), c(44, 104, 226)),
    ("Violet", c(180, 155, 255), c(101, 62, 206), c(112, 76, 222)),
    ("Teal", c(84, 203, 204), c(0, 108, 114), c(0, 122, 128)),
    ("Pink", c(247, 140, 190), c(180, 28, 106), c(200, 40, 120)),
    ("Orange", c(255, 160, 102), c(168, 68, 6), c(186, 78, 10)),
];

thread_local! {
    static PALETTE: Cell<Palette> = const { Cell::new(DARK) };
    static STYLE: Cell<Option<(bool, usize)>> = const { Cell::new(None) };
}

pub fn pal() -> Palette {
    PALETTE.get()
}

/// Switch colours. Cheap when nothing changed, so it can run every frame.
pub fn apply(ctx: &egui::Context, mode: Mode, accent: usize) {
    let light = match mode {
        Mode::Dark => false,
        Mode::Light => true,
        Mode::System => ctx.system_theme() == Some(egui::Theme::Light),
    };
    let accent = accent.min(ACCENTS.len() - 1);
    if STYLE.replace(Some((light, accent))) == Some((light, accent)) {
        return;
    }
    let (_, on_dark, on_light, fill) = ACCENTS[accent];
    PALETTE.set(Palette { accent: if light { on_light } else { on_dark }, fill, ..if light { LIGHT } else { DARK } });
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    set_style(ctx);
    ctx.request_repaint();
}

/// Text in the chosen language.
pub fn rich(s: impl AsRef<str>) -> RichText {
    RichText::new(tr(s.as_ref()))
}

/// Hover text in the chosen language.
pub trait Tip {
    fn tip(self, text: impl AsRef<str>) -> Response;
}
impl Tip for Response {
    fn tip(self, text: impl AsRef<str>) -> Response {
        self.on_hover_ui(|ui| { ui.label(rich(text)); })
    }
}

const RADIUS: CornerRadius = CornerRadius::same(8);
const CONTROL: CornerRadius = CornerRadius::same(6);

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let dir = crate::exec::system_dir().parent().map(|w| w.join("Fonts")).unwrap_or_default();
    // Windows 11 has the variable Segoe UI; Windows 10 the classic one. egui's own font is the last resort.
    let variable = std::fs::read(dir.join("SegUIVar.ttf")).ok().map(Arc::new);
    for (family, weight, optical, classic) in [
        (FontFamily::Proportional, 400.0, 10.5, "segoeui.ttf"),
        (named("bold"), 600.0, 10.5, "seguisb.ttf"),
        (named("display"), 600.0, 28.0, "seguisb.ttf"),
    ] {
        let data = match &variable {
            Some(v) => Some(FontData::from_owned(v.to_vec()).tweak(FontTweak {
                coords: VariationCoords::new([(b"wght", weight), (b"opsz", optical)]),
                ..Default::default()
            })),
            None => std::fs::read(dir.join(classic)).ok().map(FontData::from_owned),
        };
        let mut list = fallback.clone();
        if let Some(d) = data {
            let name = format!("segoe-{family}");
            fonts.font_data.insert(name.clone(), Arc::new(d));
            list.insert(0, name);
        }
        fonts.families.insert(family, list);
    }
    for (name, bytes) in [
        ("icons", include_bytes!("../../assets/icons/fluent-regular.ttf").as_slice()),
        ("icons-filled", include_bytes!("../../assets/icons/fluent-filled.ttf").as_slice()),
    ] {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes).tweak(FontTweak { y_offset_factor: 0.07, ..Default::default() })));
        fonts.families.insert(named(name), vec![name.into()]);
    }
    ctx.set_fonts(fonts);
    // Set again by `apply`, on this window.
    STYLE.set(None);
}

fn set_style(ctx: &egui::Context) {
    let p = pal();
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::new(24.0, named("display"))),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Small, FontId::proportional(12.5)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.icon_width = 18.0;
        s.spacing.icon_width_inner = 10.0;
        s.spacing.slider_width = 150.0;
        s.spacing.menu_margin = Margin::same(6);
        let v = &mut s.visuals;
        *v = if p.light { egui::Visuals::light() } else { egui::Visuals::dark() };
        v.panel_fill = pal().bg;
        v.window_fill = pal().card;
        v.window_stroke = Stroke::new(1.0, pal().border);
        v.window_corner_radius = RADIUS;
        v.menu_corner_radius = RADIUS;
        v.extreme_bg_color = pal().rail;
        v.faint_bg_color = p.stripe;
        v.override_text_color = Some(pal().text);
        v.selection.bg_fill = pal().fill.gamma_multiply(0.55);
        v.selection.stroke = Stroke::new(1.0, pal().text);
        v.hyperlink_color = pal().accent;
        v.slider_trailing_fill = true;
        for (w, fill, stroke) in [
            (&mut v.widgets.noninteractive, p.card, p.border),
            (&mut v.widgets.inactive, p.raised, p.edge),
            (&mut v.widgets.hovered, p.hover, p.edge_hot),
            (&mut v.widgets.active, p.pressed, p.accent),
            (&mut v.widgets.open, p.hover, p.border),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, stroke);
            w.fg_stroke = Stroke::new(1.0, pal().text);
            w.corner_radius = CONTROL;
            w.expansion = 0.0;
        }
    });
}

fn named(n: &str) -> FontFamily {
    FontFamily::Name(n.into())
}

fn glyph(i: Icon) -> String {
    char::from_u32(i as u32).unwrap_or(' ').to_string()
}

pub fn icon(i: Icon, size: f32, color: Color32) -> RichText {
    RichText::new(glyph(i)).font(FontId::new(size, named("icons"))).color(color)
}

/// Paint an icon centred on a point; the filled style marks selected or coloured states.
pub fn paint_icon(p: &egui::Painter, at: egui::Pos2, i: Icon, size: f32, color: Color32, filled: bool) {
    let family = named(if filled { "icons-filled" } else { "icons" });
    p.text(at, egui::Align2::CENTER_CENTER, glyph(i), FontId::new(size, family), color);
}

pub fn bold(s: impl AsRef<str>, size: f32) -> RichText {
    rich(s).font(FontId::new(size, named("bold")))
}

/// Bold text that is never translated, such as an app or file name.
pub fn name(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).font(FontId::new(size, named("bold")))
}

pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, named("bold"))
}

pub fn display(s: impl AsRef<str>, size: f32) -> RichText {
    rich(s).font(FontId::new(size, named("display")))
}

pub fn muted(s: impl AsRef<str>) -> RichText {
    rich(s).size(12.5).color(pal().muted)
}

/// Text that wraps, for descriptions.
pub fn para(ui: &mut Ui, t: RichText) -> Response {
    ui.add(egui::Label::new(t).wrap())
}

pub fn card() -> egui::Frame {
    egui::Frame::new().fill(pal().card).stroke(Stroke::new(1.0, pal().border)).corner_radius(RADIUS).inner_margin(Margin::symmetric(16, 14))
}

/// Full-width card with free content.
pub fn panel<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn dialog() -> egui::Frame {
    egui::Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(1.0, pal().edge))
        .corner_radius(CornerRadius::same(12))
        .shadow(egui::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(if pal().light { 70 } else { 140 }) })
        .inner_margin(Margin::same(24))
}

/// Icon, title and one line of explanation at the top of a dialog.
pub fn dialog_head(ui: &mut Ui, i: Icon, color: Color32, title: &str, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        ui.painter().rect_filled(r, RADIUS, color.gamma_multiply(0.14));
        paint_icon(ui.painter(), r.center(), i, 22.0, color, true);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(display(title, 19.0));
            para(ui, rich(text).size(13.5).color(pal().muted));
        });
    });
    ui.add_space(8.0);
}

/// Dialog buttons, right-aligned. Add the main action first.
pub fn dialog_foot(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    let w = ui.available_width();
    ui.allocate_ui_with_layout(vec2(w, 34.0), Layout::right_to_left(Align::Center), add);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Primary,
    Plain,
    /// No fill until hovered, for low-priority actions.
    Quiet,
    Danger,
}

pub fn button_as(ui: &mut Ui, i: Icon, label: &str, look: Look, enabled: bool) -> Response {
    let label = &*tr(label);
    let strong = matches!(look, Look::Primary | Look::Danger);
    let fg = if strong { Color32::WHITE } else { pal().text };
    let mut job = egui::text::LayoutJob::default();
    let fmt = |font| egui::TextFormat { font_id: font, color: fg, valign: Align::Center, ..Default::default() };
    job.append(&glyph(i), 0.0, fmt(FontId::new(17.0, named("icons"))));
    job.append(label, 8.0, fmt(if strong { FontId::new(14.0, named("bold")) } else { FontId::proportional(14.0) }));
    let r = ui
        .scope(|ui| {
            let w = &mut ui.visuals_mut().widgets;
            let base = match look {
                Look::Primary => Some(pal().fill),
                Look::Danger => Some(pal().red_fill),
                _ => None,
            };
            if let Some(c) = base {
                for (s, k) in [(&mut w.inactive, 0.0), (&mut w.hovered, 0.14), (&mut w.active, -0.14)] {
                    let to = if k > 0.0 { Color32::WHITE } else { Color32::BLACK };
                    s.weak_bg_fill = c.lerp_to_gamma(to, f32::abs(k));
                    s.bg_stroke = Stroke::NONE;
                }
            } else if look == Look::Quiet {
                w.inactive.weak_bg_fill = Color32::TRANSPARENT;
                w.inactive.bg_stroke = Stroke::NONE;
                w.hovered.bg_stroke = Stroke::NONE;
            }
            ui.add_enabled(enabled, egui::Button::new(job).wrap_mode(egui::TextWrapMode::Extend).min_size(vec2(0.0, 34.0)))
        })
        .inner;
    // Screen readers get the label without the icon character.
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    r
}

pub fn button(ui: &mut Ui, i: Icon, label: &str, primary: bool, enabled: bool) -> Response {
    button_as(ui, i, label, if primary { Look::Primary } else { Look::Plain }, enabled)
}

/// Square button with only an icon; `tip` is its name.
pub fn icon_button(ui: &mut Ui, i: Icon, tip: &str, enabled: bool) -> Response {
    let tip = &*tr(tip);
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(30.0), if enabled { Sense::click() } else { Sense::hover() });
    let hot = enabled && (r.hovered() || r.has_focus());
    if hot {
        ui.painter().rect_filled(rect, CONTROL, pal().raised);
    }
    let c = if !enabled { pal().muted.gamma_multiply(0.45) } else if hot { pal().text } else { pal().muted };
    paint_icon(ui.painter(), rect.center(), i, 17.0, c, false);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    r.on_hover_text(tip)
}

pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let text = &*tr(text);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(12.0), color);
    let pad = vec2(8.0, 2.0);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + pad * 2.0, Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().rect_filled(rect, CornerRadius::same(5), color.gamma_multiply(0.13));
    ui.painter().galley(rect.min + pad, galley, color);
    resp
}

/// A dot and a word: quieter than a badge.
pub fn status(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let text = &*tr(text);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(12.5), pal().muted);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(13.0, 0.0), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().circle_filled(pos2(rect.left() + 4.0, rect.center().y + 0.5), 3.5, color);
    ui.painter().galley(rect.min + vec2(13.0, 0.0), galley, pal().muted);
    resp
}

pub fn risk_badge(ui: &mut Ui, r: Risk) {
    match r {
        Risk::Safe => status(ui, "Safe", pal().green),
        Risk::Moderate => status(ui, "Moderate", pal().amber),
        Risk::Extreme => badge(ui, "Extreme", pal().red),
    };
}

pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let label = &*tr(label);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *on, label));
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let hot = resp.hovered() || resp.has_focus();
    let p = ui.painter();
    let track = pal().rail.lerp_to_gamma(pal().fill, t);
    let edge = if hot { pal().text } else { pal().edge_hot }.lerp_to_gamma(pal().fill, t);
    p.rect(rect, CornerRadius::same(11), track, Stroke::new(1.0, edge), StrokeKind::Inside);
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), CornerRadius::same(13), Stroke::new(1.5, pal().accent), StrokeKind::Outside);
    }
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    let r = if hot { 7.0 } else { 6.0 };
    p.circle_filled(pos2(x, rect.center().y), r, pal().knob.lerp_to_gamma(Color32::WHITE, t));
    resp
}

/// A message strip across the page.
pub fn notice(ui: &mut Ui, i: Icon, color: Color32, text: &str) {
    notice_with(ui, i, color, text, 0.0, |_| {});
}

/// The same, with actions of a known width at the right.
pub fn notice_with(ui: &mut Ui, i: Icon, color: Color32, text: &str, trail: f32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(color.gamma_multiply(0.09)).stroke(Stroke::new(1.0, color.gamma_multiply(0.28))).corner_radius(RADIUS).show(ui, |ui| {
        ui.set_width(ui.available_width());
        row_filled(ui, i, color, trail, |ui| { para(ui, rich(text).size(13.5)); }, add);
    });
    ui.add_space(4.0);
}

/// Heading above a group of cards or rows.
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(16.0);
    ui.label(bold(title, 14.5));
    ui.add_space(2.0);
}

/// A card made of rows with hairlines between them.
pub fn list(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    card().inner_margin(Margin::ZERO).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

/// One setting: icon, text that may wrap, and controls of a known width at the right.
pub fn row(ui: &mut Ui, i: Icon, trail: f32, text: impl FnOnce(&mut Ui), controls: impl FnOnce(&mut Ui)) -> Rect {
    row_impl(ui, i, pal().muted, false, trail, text, controls)
}

pub fn row_filled(ui: &mut Ui, i: Icon, color: Color32, trail: f32, text: impl FnOnce(&mut Ui), controls: impl FnOnce(&mut Ui)) -> Rect {
    row_impl(ui, i, color, true, trail, text, controls)
}

fn row_impl(ui: &mut Ui, i: Icon, color: Color32, filled: bool, trail: f32, text: impl FnOnce(&mut Ui), controls: impl FnOnce(&mut Ui)) -> Rect {
    let start = ui.cursor().min;
    let width = ui.available_width();
    let first = start.y <= ui.min_rect().top() + 0.5;
    let area = Rect::from_min_size(start, vec2(width, f32::INFINITY));
    let h = row_text(ui, area, 11.0, trail, text).max(26.0) + 22.0;
    let rect = Rect::from_min_size(start, vec2(width, h));
    if !first {
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, pal().border));
    }
    paint_icon(ui.painter(), pos2(rect.left() + 28.0, rect.center().y), i, 20.0, color, filled);
    row_controls(ui, rect, trail, controls);
    ui.allocate_rect(rect, Sense::hover());
    rect
}

/// Lay out the text column and return its height. Text shorter than the row is centred using
/// the height it had last frame.
fn row_text(ui: &mut Ui, area: Rect, pad: f32, trail: f32, text: impl FnOnce(&mut Ui)) -> f32 {
    let right = area.right() - if trail > 0.0 { trail + 28.0 } else { 16.0 };
    let key = ui.next_auto_id().with("row-h");
    let last: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(26.0);
    let inner = if area.height().is_finite() { area.height() } else { last.max(26.0) + pad * 2.0 };
    let top = area.top() + ((inner - last) / 2.0).max(pad.min(4.0));
    let max = Rect::from_min_max(pos2(area.left() + 52.0, top), pos2(right.max(area.left() + 120.0), top + 4000.0));
    let mut c = ui.new_child(UiBuilder::new().max_rect(max).layout(Layout::top_down(Align::Min)));
    c.spacing_mut().item_spacing = vec2(8.0, 2.0);
    c.spacing_mut().interact_size.y = 18.0;
    text(&mut c);
    let h = c.min_rect().height();
    if (h - last).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(key, h));
        ui.ctx().request_repaint();
    }
    h
}

fn row_controls(ui: &mut Ui, rect: Rect, trail: f32, controls: impl FnOnce(&mut Ui)) {
    let max = Rect::from_min_max(pos2(rect.right() - trail - 16.0, rect.top()), pos2(rect.right() - 16.0, rect.bottom()));
    let mut c = ui.new_child(UiBuilder::new().max_rect(max).layout(Layout::right_to_left(Align::Center)));
    c.spacing_mut().item_spacing = vec2(8.0, 6.0);
    controls(&mut c);
}

/// Equal cards in a grid, all of one height.
pub fn cells(ui: &mut Ui, columns: usize, count: usize, height: f32, mut add: impl FnMut(usize, &mut Ui, Rect)) {
    const GAP: f32 = 10.0;
    let w = (ui.available_width() - GAP * (columns - 1) as f32) / columns as f32;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        for r in 0..count.div_ceil(columns) {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            for c in 0..columns.min(count - r * columns) {
                let rect = Rect::from_min_size(pos2(line.left() + c as f32 * (w + GAP), line.top()), vec2(w, height));
                ui.painter().rect(rect, RADIUS, pal().card, Stroke::new(1.0, pal().border), StrokeKind::Inside);
                let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(16.0, 14.0))).layout(Layout::top_down(Align::Min)));
                child.spacing_mut().item_spacing = vec2(8.0, 4.0);
                child.spacing_mut().interact_size.y = 20.0;
                add(r * columns + c, &mut child, rect);
            }
        }
    });
}

/// The same parts as `row`, inside a cell of fixed size.
pub fn cell_row(ui: &mut Ui, rect: Rect, i: Icon, trail: f32, text: impl FnOnce(&mut Ui), controls: impl FnOnce(&mut Ui)) {
    row_text(ui, rect, 8.0, trail, text);
    paint_icon(ui.painter(), pos2(rect.left() + 28.0, rect.center().y), i, 20.0, pal().muted, false);
    row_controls(ui, rect, trail, controls);
}

/// Tabs inside a page.
pub fn tabs<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, all: &[(T, Icon, &str)]) {
    ui.spacing_mut().item_spacing.x = 4.0;
    for &(v, i, label) in all {
        let (on, label) = (*current == v, &*tr(label));
        let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::new(14.0, if on { named("bold") } else { FontFamily::Proportional }), Color32::PLACEHOLDER);
        let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 48.0, 38.0), Sense::click());
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, label));
        let hot = r.hovered() || r.has_focus();
        if hot && !on {
            ui.painter().rect_filled(rect.shrink2(vec2(0.0, 3.0)), CONTROL, pal().card);
        }
        let c = if on || hot { pal().text } else { pal().muted };
        paint_icon(ui.painter(), pos2(rect.left() + 20.0, rect.center().y), i, 18.0, if on { pal().accent } else { c }, on);
        ui.painter().galley(pos2(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0), galley, c);
        if on {
            let line = Rect::from_min_max(pos2(rect.left() + 12.0, rect.bottom() - 3.0), pos2(rect.right() - 12.0, rect.bottom()));
            ui.painter().rect_filled(line, CornerRadius::same(2), pal().accent);
        }
        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            *current = v;
        }
    }
}

/// Small set of exclusive choices in one control.
pub fn choice<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, all: &[(T, &str)]) {
    let texts: Vec<_> = all.iter().map(|o| ui.painter().layout_no_wrap(tr(o.1).into_owned(), FontId::proportional(13.0), Color32::PLACEHOLDER)).collect();
    let width = texts.iter().map(|g| g.size().x + 22.0).sum::<f32>() + 4.0;
    let (area, group) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.painter().rect(area, CONTROL, pal().rail, Stroke::new(1.0, pal().border), egui::StrokeKind::Inside);
    let mut x = area.left() + 3.0;
    for ((i, &(v, label)), galley) in all.iter().enumerate().zip(texts) {
        let rect = Rect::from_min_size(pos2(x, area.top() + 4.0), vec2(galley.size().x + 20.0, 26.0));
        x = rect.right() + 2.0;
        let r = ui.interact(rect, group.id.with(i), Sense::click());
        let on = *current == v;
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, tr(label)));
        if on {
            ui.painter().rect_filled(rect, CornerRadius::same(4), pal().hover);
        }
        let c = if on || r.hovered() || r.has_focus() { pal().text } else { pal().muted };
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, c);
        if r.clicked() {
            *current = v;
        }
    }
}

/// Search field with a clear button.
pub fn search(ui: &mut Ui, text: &mut String, hint: &str, width: f32) {
    let hint = &*tr(hint);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let r = ui.put(
        rect,
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .align(egui::Align2::LEFT_CENTER)
            .margin(Margin { left: 36, right: 34, top: 7, bottom: 7 })
            .desired_width(width),
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, hint));
    paint_icon(ui.painter(), pos2(rect.left() + 19.0, rect.center().y), Icon::Search, 17.0, pal().muted, false);
    if !text.is_empty() {
        let at = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), Vec2::splat(30.0));
        let mut c = ui.new_child(UiBuilder::new().max_rect(at));
        if icon_button(&mut c, Icon::Dismiss, "Clear search", true).clicked() {
            text.clear();
        }
    }
}

/// Thin horizontal gauge.
pub fn meter(ui: &mut Ui, part: f32, color: Color32, height: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let radius = CornerRadius::same((height / 2.0) as u8);
    ui.painter().rect_filled(r, radius, pal().raised);
    let w = r.width() * part.clamp(0.0, 1.0);
    if w > 0.0 {
        ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(w.max(height), height)), radius, color);
    }
}

/// Centred message for an empty list.
pub fn empty(ui: &mut Ui, i: Icon, title: &str, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(22.0);
        ui.label(icon(i, 32.0, pal().muted));
        ui.label(bold(title, 14.5));
        ui.label(muted(text));
        ui.add_space(22.0);
    });
}

/// The logo drawn in code, so window icon and .ico (made by build.rs) match.
pub fn window_icon() -> egui::IconData {
    let size = 64;
    egui::IconData { rgba: super::icon_art::render(size), width: size, height: size }
}

/// Text field with a hint, in the size used beside buttons.
pub fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let hint = &*tr(hint);
    let r = ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(width).margin(Margin::symmetric(12, 8)));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, hint));
    r
}

#[cfg(test)]
#[test]
fn text_is_readable_in_every_theme() {
    fn luminance(c: Color32) -> f32 {
        let f = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }
    let ratio = |a: Color32, b: Color32| {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };
    for (p, dark) in [(DARK, true), (LIGHT, false)] {
        for bg in [p.rail, p.bg, p.card] {
            for (n, c) in [("text", p.text), ("muted", p.muted), ("green", p.green), ("amber", p.amber), ("red", p.red)] {
                assert!(ratio(c, bg) >= 4.5, "{n} dark={dark}: {}", ratio(c, bg));
            }
            for a in ACCENTS {
                let c = if dark { a.1 } else { a.2 };
                assert!(ratio(c, bg) >= 4.5, "{} dark={dark}: {}", a.0, ratio(c, bg));
            }
        }
    }
    for a in ACCENTS {
        assert!(ratio(a.3, Color32::WHITE) >= 4.5, "{}: {}", a.0, ratio(a.3, Color32::WHITE));
    }
    assert!(ratio(DARK.red_fill, Color32::WHITE) >= 4.5);
}
