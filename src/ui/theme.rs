//! Design system: colours, fonts and the shared building blocks every page uses.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Layout, Margin, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, TextStyle, Ui, UiBuilder, Vec2, epaint::text::VariationCoords, pos2, vec2,
};

pub use super::icons::Icon;
use crate::tweaks::Risk;

/// Sidebar and status bar, page, card, and controls on a card: each step is a little lighter.
pub const RAIL: Color32 = Color32::from_rgb(12, 13, 15);
pub const BG: Color32 = Color32::from_rgb(17, 18, 21);
pub const CARD: Color32 = Color32::from_rgb(25, 27, 31);
pub const RAISED: Color32 = Color32::from_rgb(36, 39, 45);
pub const BORDER: Color32 = Color32::from_rgb(41, 44, 51);
pub const TEXT: Color32 = Color32::from_rgb(237, 238, 241);
pub const MUTED: Color32 = Color32::from_rgb(160, 166, 177);
/// Accent for text and icons; `FILL` is the darker one that white text sits on.
pub const ACCENT: Color32 = Color32::from_rgb(117, 167, 255);
pub const FILL: Color32 = Color32::from_rgb(44, 104, 226);
pub const GREEN: Color32 = Color32::from_rgb(94, 201, 146);
pub const AMBER: Color32 = Color32::from_rgb(233, 182, 84);
pub const RED: Color32 = Color32::from_rgb(244, 118, 116);
const RED_FILL: Color32 = Color32::from_rgb(190, 50, 52);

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

    ctx.set_theme(egui::Theme::Dark);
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
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = RADIUS;
        v.menu_corner_radius = RADIUS;
        v.extreme_bg_color = RAIL;
        v.faint_bg_color = Color32::from_white_alpha(4);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = FILL.gamma_multiply(0.55);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.hyperlink_color = ACCENT;
        v.slider_trailing_fill = true;
        for (w, fill, stroke) in [
            (&mut v.widgets.noninteractive, CARD, BORDER),
            (&mut v.widgets.inactive, RAISED, Color32::from_rgb(62, 67, 77)),
            (&mut v.widgets.hovered, Color32::from_rgb(46, 50, 58), Color32::from_rgb(96, 103, 117)),
            (&mut v.widgets.active, Color32::from_rgb(30, 33, 38), ACCENT),
            (&mut v.widgets.open, Color32::from_rgb(46, 50, 58), BORDER),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, stroke);
            w.fg_stroke = Stroke::new(1.0, TEXT);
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

pub fn bold(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).font(FontId::new(size, named("bold")))
}

pub fn display(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).font(FontId::new(size, named("display")))
}

pub fn muted(s: impl Into<String>) -> RichText {
    RichText::new(s).size(12.5).color(MUTED)
}

/// Text that wraps, for descriptions.
pub fn para(ui: &mut Ui, t: RichText) -> Response {
    ui.add(egui::Label::new(t).wrap())
}

pub fn card() -> egui::Frame {
    egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0, BORDER)).corner_radius(RADIUS).inner_margin(Margin::symmetric(16, 14))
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
        .fill(CARD)
        .stroke(Stroke::new(1.0, Color32::from_rgb(58, 62, 71)))
        .corner_radius(CornerRadius::same(12))
        .shadow(egui::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(140) })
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
            para(ui, RichText::new(text).size(13.5).color(MUTED));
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
    let strong = matches!(look, Look::Primary | Look::Danger);
    let fg = if strong { Color32::WHITE } else { TEXT };
    let mut job = egui::text::LayoutJob::default();
    let fmt = |font| egui::TextFormat { font_id: font, color: fg, valign: Align::Center, ..Default::default() };
    job.append(&glyph(i), 0.0, fmt(FontId::new(17.0, named("icons"))));
    job.append(label, 8.0, fmt(if strong { FontId::new(14.0, named("bold")) } else { FontId::proportional(14.0) }));
    let r = ui
        .scope(|ui| {
            let w = &mut ui.visuals_mut().widgets;
            let base = match look {
                Look::Primary => Some(FILL),
                Look::Danger => Some(RED_FILL),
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
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(30.0), if enabled { Sense::click() } else { Sense::hover() });
    let hot = enabled && (r.hovered() || r.has_focus());
    if hot {
        ui.painter().rect_filled(rect, CONTROL, RAISED);
    }
    let c = if !enabled { MUTED.gamma_multiply(0.45) } else if hot { TEXT } else { MUTED };
    paint_icon(ui.painter(), rect.center(), i, 17.0, c, false);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    r.on_hover_text(tip)
}

pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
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
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(12.5), MUTED);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(13.0, 0.0), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().circle_filled(pos2(rect.left() + 4.0, rect.center().y + 0.5), 3.5, color);
    ui.painter().galley(rect.min + vec2(13.0, 0.0), galley, MUTED);
    resp
}

pub fn risk_badge(ui: &mut Ui, r: Risk) {
    match r {
        Risk::Safe => status(ui, "Safe", GREEN),
        Risk::Moderate => status(ui, "Moderate", AMBER),
        Risk::Extreme => badge(ui, "Extreme", RED),
    };
}

pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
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
    let track = RAIL.lerp_to_gamma(FILL, t);
    let edge = if hot { TEXT } else { Color32::from_rgb(126, 132, 144) }.lerp_to_gamma(FILL, t);
    p.rect(rect, CornerRadius::same(11), track, Stroke::new(1.0, edge), StrokeKind::Inside);
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), CornerRadius::same(13), Stroke::new(1.5, ACCENT), StrokeKind::Outside);
    }
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    let r = if hot { 7.0 } else { 6.0 };
    p.circle_filled(pos2(x, rect.center().y), r, Color32::from_rgb(190, 195, 205).lerp_to_gamma(Color32::WHITE, t));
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
        row_filled(ui, i, color, trail, |ui| { para(ui, RichText::new(text).size(13.5)); }, add);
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
    row_impl(ui, i, MUTED, false, trail, text, controls)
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
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, BORDER));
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
                ui.painter().rect(rect, RADIUS, CARD, Stroke::new(1.0, BORDER), StrokeKind::Inside);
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
    paint_icon(ui.painter(), pos2(rect.left() + 28.0, rect.center().y), i, 20.0, MUTED, false);
    row_controls(ui, rect, trail, controls);
}

/// Tabs inside a page.
pub fn tabs<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, all: &[(T, Icon, &str)]) {
    ui.spacing_mut().item_spacing.x = 4.0;
    for &(v, i, label) in all {
        let on = *current == v;
        let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::new(14.0, if on { named("bold") } else { FontFamily::Proportional }), Color32::PLACEHOLDER);
        let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 48.0, 38.0), Sense::click());
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, label));
        let hot = r.hovered() || r.has_focus();
        if hot && !on {
            ui.painter().rect_filled(rect.shrink2(vec2(0.0, 3.0)), CONTROL, CARD);
        }
        let c = if on || hot { TEXT } else { MUTED };
        paint_icon(ui.painter(), pos2(rect.left() + 20.0, rect.center().y), i, 18.0, if on { ACCENT } else { c }, on);
        ui.painter().galley(pos2(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0), galley, c);
        if on {
            let line = Rect::from_min_max(pos2(rect.left() + 12.0, rect.bottom() - 3.0), pos2(rect.right() - 12.0, rect.bottom()));
            ui.painter().rect_filled(line, CornerRadius::same(2), ACCENT);
        }
        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            *current = v;
        }
    }
}

/// Small set of exclusive choices in one control.
pub fn choice<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, all: &[(T, &str)]) {
    egui::Frame::new().fill(RAIL).stroke(Stroke::new(1.0, BORDER)).corner_radius(CONTROL).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // Frames inside a right-to-left row would reverse the order.
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            for &(v, label) in all {
                let on = *current == v;
                let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(13.0), Color32::PLACEHOLDER);
                let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, 26.0), Sense::click());
                r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, label));
                let hot = r.hovered() || r.has_focus();
                if on {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(52, 57, 66));
                }
                let c = if on || hot { TEXT } else { MUTED };
                ui.painter().galley(rect.center() - galley.size() / 2.0, galley, c);
                if r.clicked() {
                    *current = v;
                }
            }
        });
    });
}

/// Search field with a clear button.
pub fn search(ui: &mut Ui, text: &mut String, hint: &str, width: f32) {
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
    paint_icon(ui.painter(), pos2(rect.left() + 19.0, rect.center().y), Icon::Search, 17.0, MUTED, false);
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
    ui.painter().rect_filled(r, radius, RAISED);
    let w = r.width() * part.clamp(0.0, 1.0);
    if w > 0.0 {
        ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(w.max(height), height)), radius, color);
    }
}

/// Centred message for an empty list.
pub fn empty(ui: &mut Ui, i: Icon, title: &str, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(22.0);
        ui.label(icon(i, 32.0, MUTED));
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
