use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Ui};

use super::theme::{self, ACCENT, AMBER, GREEN, Icon, MUTED, RED, bold, button, display, muted, notice, para, section};
use super::{App, Confirm, Tab, page};
use crate::tweaks::{Risk, State, appx, catalog, find};
use crate::worker::Job;

const GB: f64 = 1_073_741_824.0;

impl App {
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

    /// Four figures, each opening the page behind it.
    fn overview(&mut self, ui: &mut Ui) {
        let active = self.scan.states.values().filter(|s| **s == State::Applied).count();
        let apps = appx::APPS.iter().filter(|a| self.scan.appx.contains_key(a.name)).count();
        let undo: usize = self.snapshots.iter().map(|s| s.pending()).sum();
        let (free, total) = (self.disk.0 as f64 / GB, self.disk.1 as f64 / GB);
        let used = 1.0 - free as f32 / total.max(1.0) as f32;
        let all = catalog::TWEAKS.len();
        let wait = |v: String| if self.scanned { v } else { "...".into() };
        let items = [
            (Icon::Options, "Active tweaks", wait(active.to_string()), format!("of {all}"), Some((active as f32 / all as f32, ACCENT)), Tab::System),
            (Icon::Apps, "Removable apps", wait(apps.to_string()), "installed".into(), None, Tab::Debloat),
            (Icon::HardDrive, "Free space", format!("{free:.0} GB"), format!("of {total:.0} GB"),
             Some((used, if used > 0.9 { RED } else if used > 0.8 { AMBER } else { ACCENT })), Tab::Storage),
            (Icon::History, "Changes you can undo", undo.to_string(), String::new(), None, Tab::Logs),
        ];
        let columns = if ui.available_width() < 780.0 { 2 } else { 4 };
        let mut go = None;
        theme::cells(ui, columns, items.len(), 102.0, |i, ui, rect| {
            let (ic, label, value, unit, part, tab) = &items[i];
            let r = ui.interact(rect, ui.scope_id().with(("kpi", i)), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{label}: {value} {unit}")));
            if r.hovered() || r.has_focus() {
                ui.painter().rect_stroke(rect, egui::CornerRadius::same(8), egui::Stroke::new(1.0, Color32::from_rgb(86, 93, 107)), egui::StrokeKind::Inside);
            }
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(theme::icon(*ic, 17.0, MUTED)).selectable(false));
                ui.add(egui::Label::new(RichText::new(*label).size(13.0).color(MUTED)).selectable(false).truncate());
            });
            ui.add_space(2.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 36.0), Layout::left_to_right(Align::BOTTOM), |ui| {
                ui.add(egui::Label::new(display(value.as_str(), 27.0)).selectable(false));
                ui.add(egui::Label::new(RichText::new(unit.as_str()).size(13.0).color(MUTED)).selectable(false));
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
                notice(ui, Icon::Info, AMBER, &format!("This PC belongs to the domain {d}. Company policy may block or revert changes; check with IT before you continue."));
                ui.add_space(6.0);
            }
            self.overview(ui);

            section(ui, "Start with a preset");
            ui.label(muted("A preset only fills in the selection. You see every change before anything happens."));
            ui.add_space(4.0);
            let ready = self.scanned && !self.worker.busy;
            let mut chosen = None;
            let looks = [(Icon::ShieldCheckmark, GREEN, "Low risk"), (Icon::Flash, AMBER, "Uses more power"), (Icon::Broom, RED, "Removes apps")];
            theme::cells(ui, 3, catalog::PRESETS.len(), 186.0, |i, ui, rect| {
                let (p, (ic, color, tag)) = (&catalog::PRESETS[i], looks[i]);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(22.0), Sense::hover());
                    theme::paint_icon(ui.painter(), r.center(), ic, 22.0, color, true);
                    ui.add(egui::Label::new(bold(p.name, 15.0)).truncate());
                });
                ui.add_space(2.0);
                para(ui, RichText::new(p.blurb).size(13.0).color(MUTED));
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
                        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.5), MUTED);
                        ui.vertical(|ui| {
                            para(ui, RichText::new(value));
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
