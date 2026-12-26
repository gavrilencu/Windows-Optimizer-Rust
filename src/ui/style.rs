//! Windows Style page: ready-made themes, accent colour, taskbar and File Explorer.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use super::theme::{self, Icon, Look as Style, Tip, bold, button, button_as, muted, notice, pal, para, section, status, toggle};
use super::walls::Gallery;
use super::{App, Ask, Confirm, page};
use crate::style::{self, COLOURS, Look, OPTIONS, Rgb, SWITCH, THEMES};
use crate::worker::{Job, QuickItem};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Themes,
    Pictures,
    Options,
}

pub(super) struct StylePage {
    pub look: Look,
    pub read: Option<Instant>,
    pub wallpaper: bool,
    pub picked: Rgb,
    art: Vec<egui::TextureHandle>,
    pub section: Section,
    pub gallery: Gallery,
    /// A change was made that only a restarted Explorer shows.
    pub stale: bool,
}

impl Default for StylePage {
    fn default() -> Self {
        Self { look: Look::default(), read: None, wallpaper: true, picked: style::colour(COLOURS[0]), art: Vec::new(), section: Section::Themes, gallery: Gallery::default(), stale: false }
    }
}

fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn option_icon(id: &str) -> Icon {
    match id {
        "apps" | "accent-title" => Icon::Window,
        "system" => Icon::WeatherMoon,
        "transparency" => Icon::Sparkle,
        "accent-bar" => Icon::PaintBrush,
        "search" => Icon::Search,
        "task-view" | "combine" => Icon::WindowApps,
        "seconds" => Icon::Clock,
        "end-task" => Icon::DismissCircle,
        "classic-menu" => Icon::Cursor,
        "start-in" => Icon::FolderOpen,
        "compact" => Icon::DocumentText,
        "hidden" => Icon::Eye,
        _ => Icon::Apps,
    }
}

impl App {
    fn apply_style(&mut self, item: QuickItem) {
        self.style.read = None;
        self.start(Job::Quick { items: vec![item], restore_point: false });
    }

    pub(super) fn style_page(&mut self, ui: &mut Ui) {
        // Windows Settings can change the same things while this page is open.
        if self.style.read.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) && !self.worker.busy {
            if !cfg!(test) || self.style.read.is_none() {
                self.style.look = Look::read(&self.env);
            }
            self.style.read = Some(Instant::now());
            ui.ctx().request_repaint_after(Duration::from_secs(3));
        }
        if self.style.art.is_empty() {
            const SIZE: [usize; 2] = [480, 270];
            self.style.art = THEMES.iter().map(|t| {
                let img = egui::ColorImage::from_rgb(SIZE, &style::render(t, SIZE[0], SIZE[1]));
                ui.ctx().load_texture(format!("style-{}", t.id), img, egui::TextureOptions::LINEAR)
            }).collect();
        }
        page(ui, "style", |ui| {
            let can = self.can_change();
            // Beside the tabs if there is room, else on a line of their own.
            let narrow = ui.available_width() < 800.0;
            ui.horizontal(|ui| {
                theme::tabs(ui, &mut self.style.section, &[
                    (Section::Themes, Icon::PaintBrush, "Themes"),
                    (Section::Pictures, Icon::Image, "4K and 8K pictures"),
                    (Section::Options, Icon::Options, "Colours and taskbar"),
                ]);
                if !narrow {
                    self.style_buttons(ui, can);
                }
            });
            if narrow {
                ui.horizontal(|ui| self.style_buttons(ui, can));
            }
            ui.add_space(8.0);
            let section_now = self.style.section;
            if (section_now == Section::Pictures || section_now == Section::Themes && self.style.wallpaper) && self.style.look.wallpaper_lost {
                notice(ui, Icon::Warning, pal().amber, "Undo cannot bring back your current wallpaper: it is a slideshow, Spotlight, or a picture that is no longer on this PC.");
            }
            match section_now {
                Section::Themes => {
                    ui.horizontal(|ui| {
                        toggle(ui, &mut self.style.wallpaper, "Also change the wallpaper");
                        ui.label(theme::rich("Also change the wallpaper"));
                    });
                    ui.add_space(6.0);
                    return self.theme_cards(ui, can);
                }
                Section::Pictures => return self.gallery(ui, can),
                Section::Options => {}
            }
            self.accent_row(ui, can);
            let shown: Vec<_> = OPTIONS.iter().enumerate().filter(|(_, o)| o.on(&self.env)).collect();
            for group in shown.chunk_by(|a, b| a.1.group == b.1.group) {
                section(ui, group[0].1.group);
                let mut change = None;
                theme::list(ui, |ui| {
                    for &(i, o) in group {
                        let was = self.style.look.values.get(i).copied().unwrap_or_default();
                        let mut now = was;
                        theme::row(ui, option_icon(o.id), 270.0, |ui| {
                            ui.label(bold(o.title, 14.0));
                            para(ui, muted(o.desc));
                        }, |ui| {
                            ui.add_enabled_ui(can, |ui| {
                                if o.choices == SWITCH {
                                    let mut on = was == 1;
                                    toggle(ui, &mut on, o.title);
                                    now = on.into();
                                } else {
                                    theme::choice(ui, &mut now, o.choices);
                                }
                            });
                        });
                        if now != was {
                            change = Some((o, now));
                        }
                    }
                });
                if let Some((o, v)) = change {
                    self.style.stale |= o.restart;
                    self.apply_style(o.item(v));
                }
            }
            ui.label(muted("Changes apply at once to your account and can be undone here or in Logs & Rollback. If the taskbar keeps its old colour, restart Explorer."));
        });
    }

    fn style_buttons(&mut self, ui: &mut Ui, can: bool) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button_as(ui, Icon::ArrowClockwise, "Restart Explorer", if self.style.stale { Style::Primary } else { Style::Quiet }, can)
                .tip("Some changes show only after the taskbar and File Explorer restart").clicked()
            {
                self.confirm = Some(Confirm::Run(Ask {
                    title: "Restart Explorer?",
                    text: "The taskbar disappears for a few seconds and open File Explorer windows close. Other programs keep running.".into(),
                    yes: "Restart Explorer",
                    danger: false,
                    job: Job::RestartExplorer,
                }));
            }
            if self.pending("style-") > 0 && button_as(ui, Icon::ArrowUndo, "Back to my look", Style::Quiet, can).clicked() {
                self.confirm = Some(Confirm::UndoGroup("style-", "all appearance changes made with WinForge"));
            }
        });
    }

    fn theme_cards(&mut self, ui: &mut Ui, can: bool) {
        let columns = match ui.available_width() {
            w if w < 700.0 => 2,
            w if w < 1050.0 => 3,
            _ => 4,
        };
        let width = (ui.available_width() - 10.0 * (columns - 1) as f32) / columns as f32;
        let art = (width * 0.5).round();
        let mut go = None;
        theme::cells(ui, columns, THEMES.len(), art + 52.0, |i, ui, rect| {
            let t = &THEMES[i];
            let on = self.style.look.uses(t);
            let view = Rect::from_min_size(rect.min + Vec2::splat(1.0), vec2(rect.width() - 2.0, art));
            let round = CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 };
            egui::Image::new((self.style.art[i].id(), view.size()))
                .uv(Rect::from_min_max(pos2(0.0, 0.055), pos2(1.0, 0.945)))
                .corner_radius(round)
                .paint_at(ui, view);
            sketch(ui, view, t);
            if on {
                ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(2.0, pal().accent), StrokeKind::Inside);
            }
            let line = Rect::from_min_max(pos2(rect.left() + 14.0, view.bottom()), pos2(rect.right() - 8.0, rect.bottom()));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(line).layout(Layout::left_to_right(Align::Center)));
            ui.label(bold(t.name, 14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if on {
                    status(ui, "In use", pal().green);
                } else if button(ui, Icon::PaintBrush, "Apply", false, can).clicked() {
                    go = Some(i);
                }
            });
        });
        if let Some(theme) = go {
            self.style.read = None;
            self.start(Job::Theme { theme, wallpaper: self.style.wallpaper });
        }
    }

    fn accent_row(&mut self, ui: &mut Ui, can: bool) {
        section(ui, "Accent colour");
        let mut pick = None;
        theme::panel(ui, |ui| {
            ui.add_enabled_ui(can, |ui| ui.horizontal_wrapped(|ui| {
                for &hex in COLOURS {
                    let c = style::colour(hex);
                    let (rect, r) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                    let on = self.style.look.accent == c;
                    let label = format!("Accent #{hex:06X}");
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, can, on, &label));
                    ui.painter().circle_filled(rect.center(), 11.0, color(c));
                    if on || r.hovered() || r.has_focus() {
                        ui.painter().circle_stroke(rect.center(), 14.0, Stroke::new(1.5, if on { color(c) } else { pal().edge_hot }));
                    }
                    if on {
                        theme::paint_icon(ui.painter(), rect.center(), Icon::Checkmark, 14.0, Color32::WHITE, true);
                    }
                    if r.on_hover_text(format!("#{hex:06X}")).clicked() && !on {
                        pick = Some(c);
                    }
                }
                ui.add_space(12.0);
                ui.label(muted("Your own"));
                ui.color_edit_button_srgb(&mut self.style.picked);
                if button(ui, Icon::Color, "Use this colour", false, can && self.style.picked != self.style.look.accent).clicked() {
                    pick = Some(self.style.picked);
                }
            }));
        });
        if let Some(c) = pick {
            self.apply_style(style::accent_item(c));
        }
    }
}

/// A small desktop on top of the wallpaper: one window and the taskbar.
fn sketch(ui: &Ui, view: Rect, t: &style::Theme) {
    let p = ui.painter();
    let (back, line, bar) = if t.light {
        (Color32::from_rgb(250, 251, 253), Color32::from_rgb(196, 202, 212), Color32::from_rgba_unmultiplied(243, 246, 250, 235))
    } else {
        (Color32::from_rgb(32, 34, 39), Color32::from_rgb(82, 88, 99), Color32::from_rgba_unmultiplied(24, 26, 31, 235))
    };
    let accent = color(t.accent);
    let u = view.width() / 100.0;
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(view.min + vec2(x, y) * u, vec2(w, h) * u);
    p.rect_filled(at(10.0, 8.0, 42.0, 27.0), CornerRadius::same(4), back);
    p.rect_filled(at(13.5, 12.0, 18.0, 1.8), CornerRadius::same(1), line);
    p.rect_filled(at(13.5, 17.0, 34.0, 1.4), CornerRadius::same(1), line.gamma_multiply(0.6));
    p.rect_filled(at(13.5, 21.0, 27.0, 1.4), CornerRadius::same(1), line.gamma_multiply(0.6));
    p.rect_filled(at(36.0, 27.0, 12.5, 4.6), CornerRadius::same(2), accent);
    let tray = Rect::from_min_max(pos2(view.left(), view.bottom() - 6.0 * u), view.max);
    p.rect_filled(tray, CornerRadius::ZERO, bar);
    for i in 0..5 {
        let r = Rect::from_center_size(pos2(view.center().x + (i as f32 - 2.0) * 5.0 * u, tray.center().y), Vec2::splat(2.8 * u));
        p.rect_filled(r, CornerRadius::same(1), if i == 0 { accent } else { line });
    }
}
