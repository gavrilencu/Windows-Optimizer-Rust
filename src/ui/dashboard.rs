use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Layout, Sense, Ui};

use super::theme::{self, rich, Icon, bold, button, display, muted, notice, para, section, pal};
use super::scene::{Format, Live, Part, Scene};
use super::{App, Confirm, Tab, page};
use crate::tweaks::{Risk, State, appx, catalog, find};
use crate::sysinfo::{self, Load};
use crate::worker::Job;

const GB: f64 = 1_073_741_824.0;

/// Something WinForge changed that is no longer in place.
pub(super) enum Reset {
    Setting(&'static crate::tweaks::Tweak),
    App(&'static appx::AppxApp),
}

/// The live scene at the top of the page.
pub(super) struct Hero {
    scene: Scene,
    load: Load,
    memory: (u64, u64),
    read: Option<Instant>,
    /// The figure under the pointer.
    named: Option<Part>,
    /// Whether the window can show 3D.
    gpu: bool,
    /// Drawn by the processor, as on a PC without a graphics driver: too slow to animate.
    software: bool,
}

impl Hero {
    pub(super) fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let state = cc.wgpu_render_state.as_ref();
        if let Some(s) = state {
            s.renderer.write().callback_resources.insert(Format(s.target_format));
        }
        Self {
            scene: Scene::default(),
            load: Load::default(),
            memory: sysinfo::memory(),
            read: None,
            named: None,
            gpu: state.is_some(),
            software: state.is_some_and(|s| s.adapter.get_info().device_type == eframe::wgpu::DeviceType::Cpu),
        }
    }
}

impl App {
    /// Changes that were applied, never undone, and are gone now. Windows updates do this, and so
    /// does changing the setting by hand. The key also names the run, so applying a setting again
    /// ends an earlier "ignore".
    pub(super) fn resets(&self) -> Vec<(String, Reset)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        // Newest run first; only the latest word on each setting counts.
        for s in self.snapshots.iter().filter(|s| s.sid == self.env.sid) {
            for e in s.entries.iter().rev().filter(|e| !e.undone) {
                // Power plans replace each other.
                let slot = if matches!(e.prior, crate::backup::Prior::Power { .. }) { "power" } else { e.tweak.as_str() };
                if e.tweak == "style-transparency" {
                    seen.insert("visual-fx");
                }
                if !seen.insert(slot) {
                    continue;
                }
                let key = format!("{}@{}", e.tweak, s.id);
                if self.prefs.ignored.contains(&key) {
                    continue;
                }
                if let Some(name) = e.tweak.strip_prefix("app:") {
                    let back = appx::APPS.iter().find(|a| a.name == name && self.scan.appx.contains_key(a.name));
                    out.extend(back.map(|a| (key, Reset::App(a))));
                } else if let Some(t) = find(&e.tweak).filter(|t| t.title == e.title)
                    && matches!(self.state(t.id), Some(State::Off | State::Partial))
                {
                    out.push((key, Reset::Setting(t)));
                }
            }
        }
        out
    }

    fn reset_card(&mut self, ui: &mut Ui) {
        if !self.scanned || self.pending(crate::performance::SESSION) > 0 {
            return;
        }
        let list = self.resets();
        if list.is_empty() {
            return;
        }
        section(ui, "Settings that did not stay");
        let updated = self.snapshots.iter().filter(|s| s.sid == self.env.sid).map(|s| &s.os).next().filter(|os| **os != self.env.os).cloned();
        let ready = !self.worker.busy;
        theme::list(ui, |ui| {
            theme::row_filled(ui, Icon::ArrowClockwise, pal().amber, 330.0, |ui| {
                ui.label(bold(match list.len() {
                    1 => "1 change is no longer active".to_owned(),
                    n => format!("{n} changes are no longer active"),
                }, 14.0));
                para(ui, muted(match &updated {
                    Some(_) => "Windows was updated since your last run, and updates can switch settings back.",
                    None => "A Windows update, another program or a change by hand switched them back.",
                }));
                let names: Vec<_> = list.iter().map(|(_, r)| match r {
                    Reset::Setting(t) => theme::tr(t.title).into_owned(),
                    Reset::App(a) => a.title.to_owned(),
                }).collect();
                para(ui, egui::RichText::new(names.join(", ")).size(12.5));
            }, |ui| {
                if button(ui, Icon::Eye, "Review and reapply", true, ready).clicked() {
                    self.clear_selection();
                    for (_, r) in &list {
                        match r {
                            Reset::Setting(t) => self.tweaks.insert(t.id),
                            Reset::App(a) => self.apps.insert(a.name),
                        };
                    }
                    let sel = self.selection();
                    self.start(Job::Plan(sel));
                }
                if theme::button_as(ui, Icon::Dismiss, "Ignore", theme::Look::Quiet, true).clicked() {
                    self.prefs.ignored.extend(list.iter().map(|(k, _)| k.clone()));
                    if let Err(e) = self.prefs.save(&self.env) {
                        self.note(e, pal().red);
                    }
                }
            });
        });
    }

    fn load_preset(&mut self, p: &catalog::Preset) {
        self.clear_selection();
        for id in p.tweaks {
            let open = !matches!(self.state(id), Some(State::Applied | State::Unavailable));
            if let Some(t) = find(id).filter(|t| open && t.applies_to(self.env.build)) {
                self.tweaks.insert(t.id);
            }
        }
        if p.apps {
            self.all_users = true;
            let present = appx::APPS.iter().filter(|a| a.risk == Risk::Safe && self.scan.appx.contains_key(a.name));
            self.apps.extend(present.map(|a| a.name));
        }
        let sel = self.selection();
        self.start(Job::Plan(sel));
    }

    #[cfg(test)]
    pub(super) fn show_load(&mut self, threads: &[f32]) {
        self.hero.load.threads = threads.to_vec();
        self.hero.read = Some(Instant::now() + Duration::from_secs(60));
    }

    fn open_part(&mut self, p: Part) {
        self.tab = match p {
            Part::Cpu(_) | Part::Memory => Tab::Performance,
            Part::Drive => Tab::Storage,
        };
    }

    /// The motherboard, with the figures it shows on its left.
    fn hero(&mut self, ui: &mut Ui) {
        let dialog = self.review.is_some() || self.confirm.is_some();
        let (w, tall) = (ui.available_width(), ui.clip_rect().height());
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, (tall * 0.6).clamp(320.0, 440.0)), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        // The first reading only sets the starting point for the second.
        let every = Duration::from_millis(if self.hero.load.total() == 0.0 { 200 } else { 900 });
        if self.hero.read.is_none_or(|t| t.elapsed() >= every) {
            self.hero.load.sample();
            self.hero.memory = sysinfo::memory();
            self.hero.read = Some(Instant::now());
        }
        let memory = self.hero.memory.0 as f32 / self.hero.memory.1.max(1) as f32;
        let (free, total) = (self.disk.0 as f64 / GB, self.disk.1 as f64 / GB);
        let used = 1.0 - (free / total.max(1.0)) as f32;
        let drive_color = if used > 0.9 { pal().red } else if used > 0.8 { pal().amber } else { pal().accent };

        let column = if w > 780.0 { 250.0 } else { 196.0 };
        let mut go = None;
        if self.hero.gpu {
            let stage = egui::Rect::from_min_max(egui::pos2(rect.left() + column, rect.top()), rect.max - egui::vec2(0.0, 18.0));
            let animate = self.prefs.motion && !self.hero.software && !dialog && ui.input(|i| i.focused);
            let live = Live { threads: &self.hero.load.threads, memory, drive: used, drive_color: if used > 0.8 { drive_color } else { pal().fill } };
            let named = self.hero.named;
            let (r, part) = self.hero.scene.show(ui, rect.expand2(egui::vec2(12.0, 0.0)), stage, &live, named, animate);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, theme::tr("Live 3D view of this PC")));
            ui.ctx().request_repaint_after(if animate { Duration::from_millis(16) } else { every });
            ui.painter().text(egui::pos2(stage.center().x, rect.bottom() - 9.0), egui::Align2::CENTER_CENTER,
                theme::tr("Each column is one processor thread. Drag to turn."), egui::FontId::proportional(12.5), pal().muted);
            if let Some(p) = part {
                let text = match p {
                    Part::Cpu(Some(i)) => format!("Thread {}: {:.0}%", i + 1, self.hero.load.threads.get(i).unwrap_or(&0.0) * 100.0),
                    Part::Cpu(None) => format!("Processor: {:.0}%", self.hero.load.total() * 100.0),
                    Part::Memory => format!("Memory: {:.0}%", memory * 100.0),
                    Part::Drive => format!("Windows drive: {:.0}% full", used * 100.0),
                };
                let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| { ui.label(rich(&text)); });
                if r.clicked() {
                    go = Some(p);
                }
            }
        } else {
            ui.ctx().request_repaint_after(every);
        }

        // Figures. Pointing at one lights up its part.
        self.hero.named = None;
        let threads = format!("{} threads", self.env.threads);
        let figures = [
            (Part::Cpu(None), "Processor", format!("{:.0}%", self.hero.load.total() * 100.0), String::new(), None),
            (Part::Memory, "Memory", format!("{:.1} GB", self.hero.memory.0 as f64 / GB), format!("of {:.0} GB", self.hero.memory.1 as f64 / GB), Some((memory, pal().accent))),
            (Part::Drive, "Free space", format!("{free:.0} GB"), format!("of {total:.0} GB"), Some((used, drive_color))),
        ];
        let short = rect.height() < 360.0;
        let first = if short { 132.0 } else { 160.0 };
        let mut y = rect.center().y - (first + 172.0) / 2.0;
        for (part, label, value, unit, meter) in &figures {
            let big = meter.is_none();
            let area = egui::Rect::from_min_size(egui::pos2(rect.left(), y), egui::vec2(column - 26.0, if big { first } else { 76.0 }));
            y = area.bottom() + 10.0;
            let r = ui.interact(area, ui.scope_id().with(("figure", label)), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {value} {}", theme::tr(label), theme::tr(unit))));
            if r.hovered() || r.has_focus() {
                self.hero.named = Some(*part);
            }
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
            c.spacing_mut().item_spacing = egui::vec2(8.0, 2.0);
            let lit = r.hovered() || r.has_focus();
            c.add(egui::Label::new(rich(*label).size(13.5).color(if lit { pal().accent } else { pal().muted })).selectable(false));
            if big {
                c.add(egui::Label::new(display(value.as_str(), if short { 44.0 } else { 60.0 })).selectable(false));
                c.add(egui::Label::new(egui::RichText::new(&self.env.cpu).size(13.0)).selectable(false).truncate());
                c.add(egui::Label::new(muted(threads.as_str())).selectable(false));
            } else {
                c.allocate_ui_with_layout(egui::vec2(column - 26.0, 32.0), Layout::left_to_right(Align::BOTTOM), |ui| {
                    ui.add(egui::Label::new(display(value.as_str(), 23.0)).selectable(false));
                    ui.add(egui::Label::new(rich(unit.as_str()).size(13.0).color(pal().muted)).selectable(false));
                });
            }
            if let Some((p, color)) = meter {
                c.add_space(5.0);
                theme::meter(&mut c, *p, *color, 4.0);
            }
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                go = Some(*part);
            }
        }
        if let Some(p) = go {
            self.open_part(p);
        }
    }

    /// Three figures, each opening the page behind it.
    fn overview(&mut self, ui: &mut Ui) {
        let active = self.scan.states.values().filter(|s| **s == State::Applied).count();
        let apps = appx::APPS.iter().filter(|a| self.scan.appx.contains_key(a.name)).count();
        let undo: usize = self.snapshots.iter().map(|s| s.pending()).sum();
        let all = catalog::TWEAKS.len();
        let wait = |v: String| if self.scanned { v } else { "...".into() };
        let items = [
            (Icon::Options, "Active tweaks", wait(active.to_string()), format!("of {all}"), Some((active as f32 / all as f32, pal().accent)), Tab::System),
            (Icon::Apps, "Removable apps", wait(apps.to_string()), "installed".into(), None, Tab::Debloat),
            (Icon::History, "Changes you can undo", undo.to_string(), String::new(), None, Tab::Logs),
        ];
        let mut go = None;
        theme::cells(ui, 3, items.len(), 102.0, |i, ui, rect| {
            let (ic, label, value, unit, part, tab) = &items[i];
            let r = ui.interact(rect, ui.scope_id().with(("kpi", i)), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{label}: {value} {unit}")));
            if r.hovered() || r.has_focus() {
                ui.painter().rect_stroke(rect, egui::CornerRadius::same(8), egui::Stroke::new(1.0, pal().edge_hot), egui::StrokeKind::Inside);
            }
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(theme::icon(*ic, 17.0, pal().muted)).selectable(false));
                ui.add(egui::Label::new(rich(*label).size(13.0).color(pal().muted)).selectable(false).truncate());
            });
            ui.add_space(2.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 36.0), Layout::left_to_right(Align::BOTTOM), |ui| {
                ui.add(egui::Label::new(display(value.as_str(), 27.0)).selectable(false));
                ui.add(egui::Label::new(rich(unit.as_str()).size(13.0).color(pal().muted)).selectable(false));
            });
            if let Some((p, c)) = part {
                ui.add_space(4.0);
                theme::meter(ui, *p, *c, 4.0);
            }
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                go = Some(*tab);
            }
        });
        if let Some(t) = go {
            self.tab = t;
        }
    }

    pub(super) fn dashboard(&mut self, ui: &mut Ui) {
        page(ui, "dashboard", |ui| {
            let env = self.env.clone();
            if let Some(d) = &env.domain {
                notice(ui, Icon::Info, pal().amber, &format!("This PC belongs to the domain {d}. Company policy may block or revert changes; check with IT before you continue."));
                ui.add_space(6.0);
            }
            self.hero(ui);
            ui.add_space(8.0);
            self.overview(ui);

            self.reset_card(ui);

            section(ui, "Start with a preset");
            ui.label(muted("A preset only fills in the selection. You see every change before anything happens."));
            ui.add_space(4.0);
            let ready = self.scanned && !self.worker.busy;
            let mut chosen = None;
            let looks = [(Icon::ShieldCheckmark, pal().green, "Low risk"), (Icon::Flash, pal().amber, "Uses more power"), (Icon::Broom, pal().red, "Removes apps")];
            theme::cells(ui, 3, catalog::PRESETS.len(), 186.0, |i, ui, rect| {
                let (p, (ic, color, tag)) = (&catalog::PRESETS[i], looks[i]);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(22.0), Sense::hover());
                    theme::paint_icon(ui.painter(), r.center(), ic, 22.0, color, true);
                    ui.add(egui::Label::new(bold(p.name, 15.0)).truncate());
                });
                ui.add_space(2.0);
                para(ui, rich(p.blurb).size(13.0).color(pal().muted));
                let foot = egui::Rect::from_min_max(egui::pos2(rect.left() + 16.0, rect.bottom() - 50.0), rect.max - egui::vec2(14.0, 14.0));
                let mut f = ui.new_child(egui::UiBuilder::new().max_rect(foot).layout(Layout::right_to_left(Align::Center)));
                if button(&mut f, Icon::Eye, "Preview", i == 0, ready).clicked() {
                    chosen = Some(p);
                }
                f.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add(egui::Label::new(muted(format!("{} settings", p.tweaks.len()))).truncate());
                    ui.add(egui::Label::new(muted(tag)).truncate());
                });
            });
            if let Some(p) = chosen {
                self.load_preset(p);
            }

            section(ui, "This PC");
            let fact = |ui: &mut Ui, ic, label: &str, value: &str, extra: &str| {
                theme::row(ui, ic, 0.0, |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(130.0, 18.0), Sense::hover());
                        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, theme::tr(label), egui::FontId::proportional(13.5), pal().muted);
                        ui.vertical(|ui| {
                            para(ui, rich(value));
                            if !extra.is_empty() {
                                para(ui, muted(extra));
                            }
                        });
                    });
                }, |_| {});
            };
            theme::list(ui, |ui| {
                fact(ui, Icon::Window, "Windows", &env.os, "");
                fact(ui, Icon::DeveloperBoard, "Processor", &env.cpu, &format!("{} threads", env.threads));
                fact(ui, Icon::Desktop, "Graphics", &env.gpus.join("\n"), "");
                fact(ui, Icon::Ram, "Memory", &format!("{:.0} GB", env.ram_gb), "");
                fact(ui, Icon::ShieldLock, "Core security", if self.scanned { self.scan.vbs.as_str() } else { "Checking..." }, "");
            });

            section(ui, "Safety net");
            theme::list(ui, |ui| {
                let last = self.snapshots.iter().find(|s| s.pending() > 0).cloned();
                let text = last.as_ref().map_or_else(
                    || "Nothing to undo. A snapshot is saved each time you apply changes.".to_owned(),
                    |s| format!("{}: {} changes can be undone", s.created, s.pending()),
                );
                theme::row(ui, Icon::ArrowUndo, 160.0, |ui| {
                    ui.label(bold("Last run", 14.0));
                    para(ui, muted(text));
                }, |ui| {
                    if button(ui, Icon::ArrowUndo, "Undo last run", false, last.is_some() && self.can_change()).clicked()
                        && let Some(s) = last.clone()
                    {
                        self.confirm = Some(Confirm::Undo(s, None));
                    }
                });
                let blocked = crate::backup::restore_blocked();
                let text = match (&self.scan.restore_point, env.elevated, self.scanned) {
                    _ if blocked => "Turned off by a Windows policy on this PC. WinForge uses its own snapshots.".into(),
                    (Some(r), ..) => format!("Optional. Latest: {r}"),
                    (None, false, _) => "Optional. Restore points are visible to administrators only.".into(),
                    (None, true, false) => "Checking...".into(),
                    (None, true, true) => "Optional. No restore point found.".into(),
                };
                theme::row(ui, Icon::Shield, 200.0, |ui| {
                    ui.label(bold("Windows System Restore", 14.0));
                    para(ui, muted(text));
                }, |ui| {
                    if button(ui, Icon::Add, "Create restore point", false, self.can_change() && !blocked).clicked() {
                        self.start(Job::RestorePoint);
                    }
                });
                theme::row(ui, Icon::ArrowClockwise, 130.0, |ui| {
                    ui.label(bold("Check this PC again", 14.0));
                    para(ui, muted("Reads which settings and apps are active now. Changes nothing."));
                }, |ui| {
                    if button(ui, Icon::ArrowClockwise, "Scan again", false, !self.worker.busy).clicked() {
                        self.start(Job::Scan);
                    }
                });
            });
        });
    }
}
