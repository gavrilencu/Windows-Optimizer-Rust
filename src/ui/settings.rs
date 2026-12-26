//! Settings page, and saving or loading a setup file.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Color32, Sense, Ui, Vec2};

use super::theme::{self, ACCENTS, Icon, Tip, bold, button, muted, notice, pal, para, section, toggle};
use super::{App, Tab, page};
use crate::installer;
use crate::prefs::Mode;
use crate::setup_file::{self, Setup};
use crate::tweaks::{State, appx, catalog, find};

/// What goes into the file.
pub(super) struct SaveChoice {
    pub selected: bool,
    pub installed: bool,
    pub settings: bool,
}

#[derive(Default)]
pub(super) struct SetupUi {
    pub save: Option<SaveChoice>,
    /// A loaded file, and how many of its entries were dropped.
    pub load: Option<(Setup, usize)>,
    /// The answer of a file dialog; `true` means it was for saving.
    rx: Option<(bool, Receiver<Option<PathBuf>>)>,
    pending: Setup,
}

impl App {
    fn pick_file(&mut self, ctx: &egui::Context, save: bool) {
        if self.setup.rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        self.setup.rx = Some((save, rx));
        std::thread::spawn(move || {
            let _ = tx.send(setup_file::pick(save));
            ctx.request_repaint();
        });
    }

    /// Take the answer of an open file dialog, if there is one.
    pub(super) fn poll_files(&mut self) {
        let Some((save, rx)) = &self.setup.rx else { return };
        let save = *save;
        let path = match rx.try_recv() {
            Ok(p) => p,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => None,
        };
        self.setup.rx = None;
        let Some(path) = path else { return };
        if save {
            match setup_file::save(&path, &self.setup.pending) {
                Ok(()) => self.note(format!("Setup saved: {}", path.display()), pal().green),
                Err(e) => self.note(e, pal().red),
            }
        } else {
            match setup_file::load(&path) {
                Ok(s) => self.setup.load = Some(s),
                Err(e) => self.note(e, pal().red),
            }
        }
    }

    pub(super) fn setup_buttons(&mut self, ui: &mut Ui) {
        let free = self.setup.rx.is_none();
        if button(ui, Icon::ArrowImport, "Load setup", false, free && self.scanned).tip("Fill in apps and settings from a file. winget export files work too").clicked() {
            self.pick_file(ui.ctx(), false);
        }
        if button(ui, Icon::Save, "Save setup", false, free && self.scanned).tip("Keep your apps and settings in a file for another PC or a fresh Windows").clicked() {
            self.setup.save = Some(SaveChoice { selected: !self.packages.is_empty(), installed: true, settings: true });
        }
    }

    fn active_settings(&self) -> Vec<String> {
        catalog::TWEAKS.iter().filter(|t| self.state(t.id) == Some(State::Applied)).map(|t| t.id.to_owned()).collect()
    }

    fn removed_apps(&self) -> Vec<String> {
        appx::APPS
            .iter()
            .filter(|a| {
                let id = format!("app:{}", a.name);
                let ours = self.snapshots.iter().flat_map(|s| &s.entries).any(|e| !e.undone && e.tweak == id);
                ours && !self.scan.appx.contains_key(a.name)
            })
            .map(|a| a.name.to_owned())
            .collect()
    }

    pub(super) fn build_setup(&self, c: &SaveChoice) -> Setup {
        let mut packages: Vec<String> = Vec::new();
        if c.selected {
            packages.extend(self.packages.iter().cloned());
        }
        if c.installed {
            packages.extend(self.installed.values().filter(|p| installer::removal_lock(&p.id).is_none()).map(|p| p.id.clone()));
        }
        packages.sort_by_key(|p| p.to_lowercase());
        packages.dedup_by_key(|p| p.to_lowercase());
        let (settings, removed_apps) = if c.settings { (self.active_settings(), self.removed_apps()) } else { Default::default() };
        Setup { created: crate::sysinfo::timestamp(), packages, settings, removed_apps, ..Default::default() }
    }

    /// Fill in the selection with what this PC does not have yet.
    pub(super) fn load_setup(&mut self, s: &Setup) {
        for id in &s.packages {
            if self.is_installed(id) {
                continue;
            }
            match installer::find(id) {
                Some(p) => self.packages.insert(p.id.to_owned()),
                None => {
                    if !self.custom.contains(id) {
                        self.custom.push(id.clone());
                    }
                    self.packages.insert(id.clone())
                }
            };
        }
        self.tweaks.extend(self.missing_settings(s));
        self.apps.extend(self.present_apps(s));
    }

    fn missing_settings(&self, s: &Setup) -> Vec<&'static str> {
        let open = |t: &&'static crate::tweaks::Tweak| {
            t.applies_to(self.env.build) && !matches!(self.state(t.id), Some(State::Applied | State::Unavailable))
        };
        let mut v: Vec<_> = s.settings.iter().filter_map(|id| find(id)).filter(open).map(|t| t.id).collect();
        // Both power plans can be in the file, but only one can be active.
        if v.contains(&"power-ultimate") || self.state("power-ultimate") == Some(State::Applied) {
            v.retain(|t| *t != "power-high");
        }
        v
    }

    fn present_apps(&self, s: &Setup) -> Vec<&'static str> {
        appx::APPS.iter().filter(|a| s.removed_apps.iter().any(|r| r == a.name) && self.scan.appx.contains_key(a.name)).map(|a| a.name).collect()
    }

    pub(super) fn setup_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(mut c) = self.setup.save.take() {
            let (mut keep, mut go) = (true, false);
            let resp = egui::Modal::new(egui::Id::unique("setup-save")).frame(theme::dialog()).show(ctx, |ui| {
                ui.set_width(480.0);
                theme::dialog_head(ui, Icon::Save, pal().accent, "Save setup", "Choose what goes into the file. It has no passwords, licences or personal files.");
                let rows = [
                    (&mut c.selected, "Selected apps", self.packages.len()),
                    (&mut c.installed, "Installed apps", self.installed.len()),
                    (&mut c.settings, "Active settings", self.active_settings().len()),
                ];
                for (on, label, n) in rows {
                    ui.horizontal(|ui| {
                        toggle(ui, on, label);
                        ui.label(theme::rich(label));
                        ui.label(muted(n.to_string()));
                    });
                }
                theme::dialog_foot(ui, |ui| {
                    go = button(ui, Icon::Save, "Choose where to save", true, c.selected || c.installed || c.settings).clicked();
                    if button(ui, Icon::Dismiss, "Cancel", false, true).clicked() {
                        keep = false;
                    }
                });
            });
            if go {
                self.setup.pending = self.build_setup(&c);
                self.pick_file(ctx, true);
            } else if keep && !resp.should_close() {
                self.setup.save = Some(c);
            }
        }
        if let Some((s, dropped)) = self.setup.load.take() {
            let new = s.packages.iter().filter(|p| !self.is_installed(p)).count();
            let (settings, apps) = (self.missing_settings(&s).len(), self.present_apps(&s).len());
            let (mut keep, mut go) = (true, false);
            let resp = egui::Modal::new(egui::Id::unique("setup-load")).frame(theme::dialog()).show(ctx, |ui| {
                ui.set_width(520.0);
                theme::dialog_head(ui, Icon::ArrowImport, pal().accent, "Load setup", "This only fills in the selection. You can change it, and nothing happens until you press Install or Apply.");
                for (label, n, done) in [
                    ("Apps to install", new, s.packages.len() - new),
                    ("Settings to turn on", settings, s.settings.len() - settings),
                    ("Built-in apps to remove", apps, s.removed_apps.len() - apps),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(theme::rich(label));
                        ui.label(bold(n.to_string(), 14.0));
                        if done > 0 {
                            ui.label(muted(format!("{done} already done or not for this PC")));
                        }
                    });
                }
                if dropped > 0 {
                    notice(ui, Icon::Info, pal().amber, &format!("Entries left out because WinForge does not know them: {dropped}"));
                }
                theme::dialog_foot(ui, |ui| {
                    go = button(ui, Icon::Checkmark, "Add to selection", true, new + settings + apps > 0).clicked();
                    if button(ui, Icon::Dismiss, "Cancel", false, true).clicked() {
                        keep = false;
                    }
                });
            });
            if go {
                self.load_setup(&s);
                if new > 0 {
                    self.tab = Tab::Installer;
                    self.pkg_view = super::installer::View::Selected;
                    self.pkg_search.clear();
                } else {
                    self.tab = Tab::System;
                }
                self.note("Selection filled in. Apps wait on the installer page, settings on their own pages", pal().green);
            } else if keep && !resp.should_close() {
                self.setup.load = Some((s, dropped));
            }
        }
    }

    pub(super) fn settings_page(&mut self, ui: &mut Ui) {
        let old = self.prefs.clone();
        page(ui, "settings", |ui| {
            section(ui, "Appearance");
            theme::list(ui, |ui| {
                theme::row(ui, Icon::LocalLanguage, 210.0, |ui| {
                    ui.label(bold("Language", 14.0));
                    para(ui, muted("Log files and reports stay in English."));
                }, |ui| theme::choice(ui, &mut self.prefs.romanian, &[(false, "English"), (true, "Română")]));
                theme::row(ui, Icon::WeatherMoon, 260.0, |ui| {
                    ui.label(bold("Theme", 14.0));
                    para(ui, muted("Like Windows follows the app colour chosen in Windows settings."));
                }, |ui| theme::choice(ui, &mut self.prefs.mode, &[(Mode::Dark, "Dark"), (Mode::Light, "Light"), (Mode::System, "Like Windows")]));
                theme::row(ui, Icon::Color, 210.0, |ui| {
                    ui.label(bold("Accent colour", 14.0));
                    para(ui, muted("For buttons, switches and the selected page."));
                }, |ui| {
                    for (i, a) in ACCENTS.iter().enumerate().rev() {
                        let (rect, r) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                        let on = self.prefs.accent == i;
                        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, theme::tr(a.0)));
                        ui.painter().circle_filled(rect.center(), 10.0, a.3);
                        if on || r.hovered() || r.has_focus() {
                            ui.painter().circle_stroke(rect.center(), 13.0, egui::Stroke::new(1.5, if on { a.3 } else { pal().edge_hot }));
                        }
                        if on {
                            theme::paint_icon(ui.painter(), rect.center(), Icon::Checkmark, 13.0, Color32::WHITE, true);
                        }
                        if r.tip(a.0).clicked() {
                            self.prefs.accent = i;
                        }
                    }
                });
            });

            section(ui, "Move to another PC");
            theme::list(ui, |ui| {
                theme::row(ui, Icon::Box, 290.0, |ui| {
                    ui.label(bold("Setup file", 14.0));
                    para(ui, muted("Save your apps and settings, and load them on another PC or after reinstalling Windows."));
                }, |ui| self.setup_buttons(ui));
            });

            section(ui, "Dashboard");
            theme::list(ui, |ui| {
                theme::row(ui, Icon::Sparkle, 60.0, |ui| {
                    ui.label(bold("3D animation", 14.0));
                    para(ui, muted("Moves only while this window is in front. Uses the graphics card a little."));
                }, |ui| { toggle(ui, &mut self.prefs.motion, "3D animation"); });
            });

            section(ui, "After a Windows update");
            theme::list(ui, |ui| {
                let n = self.prefs.ignored.len();
                theme::row(ui, Icon::ArrowClockwise, 200.0, |ui| {
                    ui.label(bold("Settings that were reset", 14.0));
                    para(ui, muted(if n == 0 {
                        "WinForge checks at every start and tells you on the dashboard.".to_owned()
                    } else {
                        format!("WinForge checks at every start. You chose to ignore {n}.")
                    }));
                }, |ui| {
                    if button(ui, Icon::ArrowReset, "Stop ignoring", false, !self.prefs.ignored.is_empty()).clicked() {
                        self.prefs.ignored.clear();
                    }
                });
            });
        });
        if self.prefs != old && let Err(e) = self.prefs.save(&self.env) {
            self.note(e, pal().red);
        }
    }
}
