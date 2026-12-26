use eframe::egui::{self, Ui};

use super::theme::{self, rich, Icon, Look, bold, button, button_as, muted, para, section, status, pal};
use super::{App, Confirm, log_view, page};
use crate::backup;

impl App {
    pub(super) fn logs_page(&mut self, ui: &mut Ui) {
        page(ui, "logs", |ui| {
            ui.horizontal(|ui| {
                if button(ui, Icon::Braces, "Export .json", false, true).clicked() {
                    self.export(true);
                }
                if button(ui, Icon::DocumentText, "Export .log", false, true).clicked() {
                    self.export(false);
                }
                let dir = backup::data_dir();
                if button_as(ui, Icon::FolderOpen, "Open backup folder", Look::Quiet, dir.exists()).clicked() {
                    self.open_folder(dir);
                }
                if button_as(ui, Icon::Shield, "Windows System Restore", Look::Quiet, true).clicked() {
                    self.open_folder(crate::exec::sys32("rstrui.exe"));
                }
            });

            section(ui, "Snapshots");
            if self.snapshots.is_empty() {
                theme::panel(ui, |ui| theme::empty(ui, Icon::History, "No snapshots yet", "One is saved each time you apply changes, so you can go back."));
            }
            for s in self.snapshots.clone() {
                self.snapshot_card(ui, &s);
                ui.add_space(4.0);
            }

            section(ui, "Activity this session");
            theme::card().fill(theme::pal().rail).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(300.0);
                log_view(ui, &self.log, "log-page");
            });
        });
    }

    fn snapshot_card(&mut self, ui: &mut Ui, s: &backup::Snapshot) {
        let can = self.can_change();
        theme::list(ui, |ui| {
            theme::row_filled(ui, Icon::History, if s.pending() > 0 { pal().accent } else { pal().muted }, 130.0, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.label(bold(s.created.as_str(), 14.0));
                    if s.pending() == 0 {
                        status(ui, "Fully restored", pal().green);
                    }
                });
                let rp = s.restore_point.map_or(String::new(), |n| format!(", restore point #{n}"));
                para(ui, muted(format!("{} of {} changes can be undone{rp}, {}", s.pending(), s.entries.len(), s.user)));
            }, |ui| {
                if button(ui, Icon::ArrowUndo, "Restore all", false, s.pending() > 0 && can).clicked() {
                    self.confirm = Some(Confirm::Undo(s.clone(), None));
                }
            });
            let y = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, theme::pal().border));
            egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 16, top: 4, bottom: 6 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                egui::CollapsingHeader::new(rich("Details").size(13.0).color(pal().muted)).id_salt(&s.id).show(ui, |ui| {
                    for group in s.entries.chunk_by(|a, b| a.tweak == b.tweak) {
                        let e = &group[0];
                        let open = s.entries.iter().any(|x| x.tweak == e.tweak && !x.undone);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(bold(e.title.as_str(), 13.5));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !open {
                                    status(ui, "Restored", pal().green);
                                } else if button_as(ui, Icon::ArrowUndo, "Undo this", Look::Quiet, can).clicked() {
                                    self.confirm = Some(Confirm::Undo(s.clone(), Some(e.tweak.clone())));
                                }
                            });
                        });
                        for e in group {
                            para(ui, rich(e.prior.describe()).monospace().size(11.5).color(pal().muted));
                        }
                    }
                });
            });
        });
    }
}
