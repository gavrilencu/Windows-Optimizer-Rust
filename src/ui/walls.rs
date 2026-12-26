//! The picture gallery on the Windows Style page.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use super::theme::{self, Icon, Look, bold, button, button_as, muted, pal, rich, status, toggle};
use super::App;
use crate::style::Rgb;
use crate::walls::{self, CATEGORIES, Find, Photo, Small};
use crate::worker::Job;

enum Found {
    Page(Result<(Vec<Photo>, bool), String>),
    Small(String, Small),
}

pub(super) struct Gallery {
    pub find: Find,
    pub only_8k: bool,
    pub words: String,
    /// Take the accent colour from the picture too.
    pub accent: bool,
    pub list: Vec<Photo>,
    small: HashMap<String, (egui::TextureHandle, Rgb)>,
    page: u32,
    more: bool,
    error: Option<String>,
    /// Pages already seen, so that going back does not search again.
    seen: HashMap<(Find, bool), (Vec<Photo>, u32, bool)>,
    rx: Option<Receiver<Found>>,
    searching: bool,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            find: Find::Category(0),
            only_8k: false,
            words: String::new(),
            accent: false,
            list: Vec::new(),
            small: HashMap::new(),
            page: 0,
            more: false,
            error: None,
            seen: HashMap::new(),
            rx: None,
            searching: false,
        }
    }
}

impl Gallery {
    /// Show what `find` and `only_8k` ask for.
    fn open(&mut self, ctx: &egui::Context) {
        self.error = None;
        if let Some((list, page, more)) = self.seen.get(&(self.find.clone(), self.only_8k)).cloned() {
            (self.list, self.page, self.more) = (list, page, more);
            self.searching = false;
            self.load(ctx, false);
            return;
        }
        (self.list, self.page, self.more) = (Vec::new(), 0, false);
        self.load(ctx, true);
    }

    /// Get the next page, or only the small pictures that are still missing.
    fn load(&mut self, ctx: &egui::Context, next: bool) {
        // Dropping the old receiver ends the earlier search.
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.searching = next;
        self.error = None;
        let missing: Vec<_> = self.list.iter().filter(|p| !self.small.contains_key(&p.id)).cloned().collect();
        let (find, only_8k, page, ctx) = (self.find.clone(), self.only_8k, self.page + 1, ctx.clone());
        std::thread::spawn(move || {
            let mut list = missing;
            if next {
                let r = walls::search(&find, only_8k, page);
                if let Ok((l, _)) = &r {
                    list.extend(l.iter().cloned());
                }
                if tx.send(Found::Page(r)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            walls::small(&list, &|p, s| {
                let ok = tx.send(Found::Small(p.id.clone(), s)).is_ok();
                ctx.request_repaint();
                ok
            });
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Some(m) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match m {
                Found::Page(Ok((l, more))) => {
                    self.searching = false;
                    for p in l {
                        if !self.list.iter().any(|q| q.id == p.id) {
                            self.list.push(p);
                        }
                    }
                    self.page += 1;
                    self.more = more;
                    // Small pictures take video memory, so forget the ones from long ago.
                    if self.small.len() > 400 {
                        self.small.retain(|id, _| self.list.iter().any(|p| p.id == *id));
                    }
                    self.seen.insert((self.find.clone(), self.only_8k), (self.list.clone(), self.page, more));
                }
                Found::Page(Err(e)) => {
                    self.searching = false;
                    self.error = Some(e);
                }
                Found::Small(id, s) => {
                    let img = egui::ColorImage::from_rgb(s.size, &s.rgb);
                    self.small.insert(id.clone(), (ctx.load_texture(id, img, egui::TextureOptions::LINEAR), s.accent));
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn show(&mut self, list: Vec<Photo>) {
        self.list = list;
        self.page = 1;
    }
    #[cfg(test)]
    pub(super) fn loading(&self) -> bool {
        self.searching || self.list.iter().any(|p| !self.small.contains_key(&p.id))
    }
    #[cfg(test)]
    pub(super) fn pick(&mut self, ctx: &egui::Context, i: usize) {
        self.find = Find::Category(i);
        self.open(ctx);
    }
}

fn category_icon(name: &str) -> Icon {
    match name {
        "Cars" => Icon::TopSpeed,
        "Motorcycles" => Icon::Gauge,
        "Weapons" => Icon::Shield,
        "Aircraft" => Icon::Rocket,
        "Nature" | "Forest" => Icon::LeafTwo,
        "Sea" => Icon::WeatherSunny,
        "Space" => Icon::WeatherMoon,
        "Cities" => Icon::Map,
        "Animals" => Icon::Eye,
        "Coding" => Icon::Code,
        "Hackers" => Icon::WindowConsole,
        "Hardware" => Icon::DeveloperBoard,
        "Cyberpunk" => Icon::Flash,
        "Games" => Icon::Games,
        _ => Icon::Sparkle,
    }
}

/// A rounded button that stays on.
fn chip(ui: &mut Ui, icon: Icon, label: &str, on: bool) -> bool {
    let text = theme::tr(label);
    let galley = ui.painter().layout_no_wrap(text.clone().into_owned(), egui::FontId::proportional(13.5), Color32::PLACEHOLDER);
    let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 46.0, 32.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, &*text));
    let hot = r.hovered() || r.has_focus();
    let (fill, edge, ink) = if on {
        (pal().fill, pal().fill, Color32::WHITE)
    } else {
        (if hot { pal().hover } else { pal().card }, if hot { pal().edge_hot } else { pal().border }, pal().text)
    };
    ui.painter().rect(rect, CornerRadius::same(16), fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    theme::paint_icon(ui.painter(), pos2(rect.left() + 19.0, rect.center().y), icon, 16.0, if on { ink } else { pal().muted }, on);
    ui.painter().galley(pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

impl App {
    pub(super) fn gallery(&mut self, ui: &mut Ui, can: bool) {
        let ctx = ui.ctx().clone();
        let g = &mut self.style.gallery;
        g.poll(&ctx);
        let first = g.page == 0 && !g.searching && g.error.is_none();
        let mut open = first && !cfg!(test);

        ui.horizontal(|ui| {
            let w = (ui.available_width() - 330.0).clamp(200.0, 380.0);
            theme::search(ui, &mut g.words, "Search in English: BMW, tiger, Tokyo", w);
            let go = ui.input(|i| i.key_pressed(egui::Key::Enter));
            let words: String = g.words.trim().chars().take(60).collect();
            if (button(ui, Icon::Search, "Search", false, !words.is_empty()).clicked() || go) && !words.is_empty() {
                g.find = Find::Words(words);
                open = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let was = g.only_8k;
                theme::choice(ui, &mut g.only_8k, &[(false, "4K and up"), (true, "8K only")]);
                open |= g.only_8k != was;
            });
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            for (i, c) in CATEGORIES.iter().enumerate() {
                if chip(ui, category_icon(c.name), c.name, g.find == Find::Category(i)) {
                    g.find = Find::Category(i);
                    g.words.clear();
                    open = true;
                }
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            toggle(ui, &mut g.accent, "Match the accent colour to the picture");
            ui.label(rich("Match the accent colour to the picture"));
        });
        ui.add_space(6.0);
        if open {
            g.open(&ctx);
        }

        let columns = match ui.available_width() {
            w if w < 700.0 => 2,
            w if w < 1050.0 => 3,
            _ => 4,
        };
        let art = ((ui.available_width() - 10.0 * (columns - 1) as f32) / columns as f32 * 0.5625).round();
        let mut go = None;
        theme::cells(ui, columns, g.list.len(), art + 52.0, |i, ui, rect| {
            // Only what is on the screen is drawn; the list can grow long.
            if !ui.is_rect_visible(rect) {
                return;
            }
            let p = &g.list[i];
            let view = Rect::from_min_size(rect.min + Vec2::splat(1.0), vec2(rect.width() - 2.0, art));
            let round = CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 };
            match g.small.get(&p.id) {
                Some((t, _)) => {
                    egui::Image::new((t.id(), view.size())).corner_radius(round).paint_at(ui, view);
                }
                None => {
                    ui.painter().rect_filled(view, round, pal().raised);
                    theme::paint_icon(ui.painter(), view.center(), Icon::Image, 26.0, pal().muted, false);
                }
            }
            let on = p.is_at(&self.style.look.wallpaper);
            if on {
                ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(2.0, pal().accent), StrokeKind::Inside);
            }
            if p.is_8k() {
                let tag = Rect::from_min_size(view.min + Vec2::splat(8.0), vec2(32.0, 20.0));
                ui.painter().rect_filled(tag, CornerRadius::same(5), Color32::from_black_alpha(190));
                ui.painter().text(tag.center(), egui::Align2::CENTER_CENTER, "8K", theme::bold_font(12.0), Color32::WHITE);
            }
            let line = Rect::from_min_max(pos2(rect.left() + 12.0, view.bottom()), pos2(rect.right() - 8.0, rect.bottom()));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(line).layout(Layout::left_to_right(Align::Center)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if on {
                    status(ui, "In use", pal().green);
                } else if button(ui, Icon::ArrowDownload, "Apply", false, can).clicked() {
                    go = Some(i);
                }
                if theme::icon_button(ui, Icon::Info, "Open the picture's page: author and source", true).clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(p.page()));
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(9.0);
                    ui.add(egui::Label::new(bold(format!("{} × {}", p.width, p.height), 13.0)).truncate());
                    ui.add(egui::Label::new(muted(format!("{:.1} MB", p.bytes as f64 / 1e6))).truncate());
                });
            });
        });
        if g.searching {
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                ui.spinner();
                ui.label(muted("Looking for pictures"));
            });
        } else if let Some(e) = g.error.clone() {
            ui.vertical_centered(|ui| {
                theme::empty(ui, Icon::Warning, "No pictures", &e);
                if button(ui, Icon::ArrowClockwise, "Try again", false, true).clicked() {
                    g.load(&ctx, true);
                }
            });
        } else if g.list.is_empty() && g.page > 0 {
            theme::empty(ui, Icon::Image, "Nothing found", "Try another word in English, or allow pictures from 4K up.");
        } else if g.more {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                if button_as(ui, Icon::ChevronDown, "More pictures", Look::Plain, true).clicked() {
                    g.load(&ctx, true);
                }
            });
        }
        ui.add_space(8.0);
        theme::para(ui, muted("Pictures come from wallhaven.cc and belong to their authors; use them only for your own desktop. Only the category or your search words are sent."));

        if let Some(i) = go {
            let photo = g.list[i].clone();
            let accent = g.small.get(&photo.id).map(|s| s.1).filter(|_| g.accent);
            self.style.read = None;
            self.start(Job::Photo { photo, accent });
        }
    }
}
