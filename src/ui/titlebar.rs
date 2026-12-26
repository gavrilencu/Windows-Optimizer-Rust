//! Window buttons, dragging and resizing. The system title bar is off, so the page runs to the top edge.

use eframe::egui::{
    self, Color32, CursorIcon, Id, Order, PointerButton, Rect, ResizeDirection, Sense, Stroke, StrokeKind, Ui, ViewportCommand, pos2, vec2,
};

use super::theme::{pal, tr};

pub const HEIGHT: f32 = 34.0;
const BUTTON: f32 = 46.0;
const CLOSE_RED: Color32 = Color32::from_rgb(196, 43, 28);

pub fn show(ctx: &egui::Context) {
    let win = ctx.content_rect();
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    // Above dialogs, so the window can always be moved and closed.
    egui::Area::new(Id::unique("titlebar")).order(Order::Tooltip).fixed_pos(win.min).constrain(false).show(ctx, |ui| {
        let bar = Rect::from_min_size(win.min, vec2(win.width(), HEIGHT));
        let drag = ui.allocate_rect(bar, Sense::click_and_drag());
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if drag.drag_started_by(PointerButton::Primary) && edge(ctx, win, maximized).is_none() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let at = |n: f32| Rect::from_min_size(pos2(win.right() - BUTTON * n, win.top()), vec2(BUTTON, HEIGHT));
        if button(ui, at(3.0), "Minimize window", pal().raised, |p, c, s| { p.hline(c.x - 5.0..=c.x + 5.0, c.y, s); }) {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let name = if maximized { "Restore window" } else { "Maximize window" };
        if button(ui, at(2.0), name, pal().raised, |p, c, s| {
            if maximized {
                p.rect_stroke(Rect::from_center_size(c + vec2(-1.0, 1.0), vec2(8.0, 8.0)), 1.0, s, StrokeKind::Middle);
                p.line(vec![c + vec2(-2.5, -5.0), c + vec2(5.0, -5.0), c + vec2(5.0, 2.5)], s);
            } else {
                p.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.0, s, StrokeKind::Middle);
            }
        }) {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        if button(ui, at(1.0), "Close window", CLOSE_RED, |p, c, s| {
            p.line_segment([c - vec2(5.0, 5.0), c + vec2(5.0, 5.0)], s);
            p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s);
        }) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    });
    if let Some((dir, cursor)) = edge(ctx, win, maximized) {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}

fn button(ui: &mut Ui, rect: Rect, name: &str, hot: Color32, draw: impl FnOnce(&egui::Painter, egui::Pos2, Stroke)) -> bool {
    let r = ui.interact(rect, Id::unique(("window-button", hot, rect.left() as i32, name)), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr(name)));
    let on = r.hovered() || r.has_focus();
    if on {
        ui.painter().rect_filled(rect, 0.0, if r.is_pointer_button_down_on() { hot.gamma_multiply(0.8) } else { hot });
    }
    let c = rect.center();
    draw(ui.painter(), pos2(c.x.floor() + 0.5, c.y.floor() + 0.5), Stroke::new(1.0, if on && hot == CLOSE_RED { Color32::WHITE } else if on { pal().text } else { pal().muted }));
    r.clicked()
}

/// Which window edge the pointer is on.
fn edge(ctx: &egui::Context, win: Rect, maximized: bool) -> Option<(ResizeDirection, CursorIcon)> {
    let p = ctx.pointer_latest_pos().filter(|p| !maximized && win.contains(*p))?;
    direction(win, p)
}

fn direction(win: Rect, p: egui::Pos2) -> Option<(ResizeDirection, CursorIcon)> {
    const EDGE: f32 = 5.0;
    const CORNER: f32 = 12.0;
    let near = |d: f32| (d < EDGE, d < CORNER);
    let (l, r) = (near(p.x - win.left()), near(win.right() - p.x));
    let (t, b) = (near(p.y - win.top()), near(win.bottom() - p.y));
    if !(l.0 || r.0 || t.0 || b.0) {
        return None;
    }
    Some(match (t.1, b.1, l.1, r.1) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        _ if t.0 => (ResizeDirection::North, CursorIcon::ResizeVertical),
        _ if b.0 => (ResizeDirection::South, CursorIcon::ResizeVertical),
        _ if l.0 => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        _ => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
    })
}

#[cfg(test)]
#[test]
fn edges() {
    let win = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0));
    let d = |x, y| direction(win, pos2(x, y)).map(|d| d.0);
    assert_eq!(d(2.0, 300.0), Some(ResizeDirection::West));
    assert_eq!(d(898.0, 300.0), Some(ResizeDirection::East));
    assert_eq!(d(450.0, 1.0), Some(ResizeDirection::North));
    assert_eq!(d(450.0, 598.0), Some(ResizeDirection::South));
    assert_eq!(d(10.0, 2.0), Some(ResizeDirection::NorthWest));
    assert_eq!(d(898.0, 592.0), Some(ResizeDirection::SouthEast));
    assert_eq!(d(20.0, 20.0), None);
}
