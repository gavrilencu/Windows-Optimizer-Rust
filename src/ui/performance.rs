//! Performance & Input page.

use eframe::egui::{self, Sense, Ui, Vec2};
use egui_extras::{Column, TableBuilder};

use super::theme::{self, rich, Tip, Icon, Look, bold, button, button_as, icon, muted, notice, para, section, status, toggle, pal};
use super::{App, Confirm, page, restore_choice};
use crate::elevation;
use crate::performance::{self, PerfInfo, SESSION, SessionOptions, TimerGuard};
use crate::tweaks::Plan;
use crate::worker::{Job, QuickItem};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Startup,
    Gpu,
    Profiles,
    Input,
}

pub(super) struct MsiReview {
    pub item: QuickItem,
    pub accepted: bool,
    pub restore_point: bool,
}

pub(super) struct Perf {
    pub info: Option<PerfInfo>,
    pub section: Section,
    pub search: String,
    pub show_locked: bool,
    pub session: SessionOptions,
    pub hold_timer: bool,
    pub timer: Option<TimerGuard>,
    /// Keyboard sliders while being edited.
    pub keyboard: Option<(u32, u32)>,
    pub msi: Option<MsiReview>,
}

impl Default for Perf {
    fn default() -> Self {
        Self {
            info: None,
            section: Section::Startup,
            search: String::new(),
            show_locked: false,
            session: SessionOptions::default(),
            hold_timer: true,
            timer: None,
            keyboard: None,
            msi: None,
        }
    }
}

impl App {
    /// Changes under this id prefix that can still be undone.
    pub(super) fn pending(&self, prefix: &str) -> usize {
        self.snapshots
            .iter()
            .filter(|s| s.sid == self.env.sid)
            .flat_map(|s| &s.entries)
            .filter(|e| !e.undone && e.tweak.starts_with(prefix))
            .count()
    }

    fn quick(&mut self, item: QuickItem) {
        self.start(Job::Quick { items: vec![item], restore_point: false });
    }

    fn undo_group(&mut self, prefix: &str) {
        self.start(Job::UndoGroup { prefix: prefix.into(), reboot: prefix.starts_with("msi:") || prefix == "timer-global" });
    }

    pub(super) fn performance_page(&mut self, ui: &mut Ui) {
        if self.perf.info.is_none() && self.scanned && !self.worker.busy {
            self.start(Job::ScanPerf);
        }
        ui.horizontal(|ui| {
            theme::tabs(ui, &mut self.perf.section, &[
                (Section::Startup, Icon::Rocket, "Startup & tasks"),
                (Section::Gpu, Icon::DeveloperBoard, "GPU & MSI mode"),
                (Section::Profiles, Icon::Games, "Power & gaming session"),
                (Section::Input, Icon::KeyboardMouse, "Mouse & keyboard"),
            ]);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(16.0);
                if theme::icon_button(ui, Icon::ArrowClockwise, "Refresh", !self.worker.busy).clicked() {
                    self.start(Job::ScanPerf);
                }
            });
        });
        let y = ui.cursor().top() - 6.0;
        ui.painter().hline(ui.max_rect().left()..=ui.max_rect().right() - 16.0, y, egui::Stroke::new(1.0, theme::pal().border));
        ui.add_space(6.0);
        if self.perf.info.is_none() {
            ui.label(muted("Reading startup entries, drivers and input settings..."));
            return;
        }
        match self.perf.section {
            Section::Startup => self.startup_section(ui),
            Section::Gpu => page(ui, "perf-gpu", |ui| self.gpu_section(ui)),
            Section::Profiles => page(ui, "perf-power", |ui| self.power_section(ui)),
            Section::Input => page(ui, "perf-input", |ui| self.input_section(ui)),
        }
    }

    fn startup_section(&mut self, ui: &mut Ui) {
        let can = self.can_change();
        let undoable = self.pending("startup:");
        ui.horizontal(|ui| {
            theme::search(ui, &mut self.perf.search, "Name, publisher, updater, telemetry...", 320.0);
            ui.add_space(6.0);
            ui.checkbox(&mut self.perf.show_locked, theme::tr("Show locked entries"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(16.0);
                if button(ui, Icon::ArrowUndo, "Restore original state", false, can && undoable > 0)
                    .tip(format!("{undoable} startup changes made with WinForge"))
                    .clicked()
                {
                    self.confirm = Some(Confirm::UndoGroup("startup:", "all startup changes made with WinForge"));
                }
            });
        });
        let Some(info) = &self.perf.info else { return };
        if let Some(w) = &info.warning {
            ui.colored_label(pal().amber, theme::tr(w));
        }
        let q = self.perf.search.trim().to_lowercase();
        let rows: Vec<_> = info
            .startup
            .iter()
            .filter(|i| self.perf.show_locked || i.lock.is_none())
            .filter(|i| {
                q.is_empty()
                    || [i.name.as_str(), &i.publisher, &i.command, i.source.label(), i.tag.unwrap_or("")]
                        .iter()
                        .any(|t| t.to_lowercase().contains(&q))
            })
            .collect();
        let on = rows.iter().filter(|i| i.enabled).count();
        ui.label(muted(format!(
            "{} entries, {on} enabled. Switching one off keeps the program installed. Turning off an updater also stops its security updates.",
            rows.len()
        )));
        let mut change = None;
        TableBuilder::new(ui)
            .striped(true)
            .auto_shrink([false, false])
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(52.0))
            .column(Column::initial(260.0).at_least(120.0).resizable(true).clip(true))
            .column(Column::exact(96.0))
            .column(Column::exact(104.0))
            .column(Column::initial(150.0).at_least(80.0).resizable(true).clip(true))
            .column(Column::remainder().at_least(80.0).clip(true))
            .header(32.0, |mut h| {
                for t in ["", "Name", "", "Type", "Publisher", "Command"] {
                    h.col(|ui| { ui.label(bold(t, 13.0).color(pal().muted)); });
                }
            })
            .body(|body| {
                body.rows(38.0, rows.len(), |mut row| {
                    let i = rows[row.index()];
                    row.col(|ui| {
                        if let Some(why) = i.lock {
                            ui.add_space(10.0);
                            ui.label(icon(Icon::LockClosed, 17.0, pal().muted)).tip(format!("Locked: {why}"));
                        } else {
                            let mut on = i.enabled;
                            ui.add_enabled_ui(can, |ui| {
                                if toggle(ui, &mut on, &i.name).changed() {
                                    change = Some((i.id.clone(), i.name.clone(), on, i.toggle(on)));
                                }
                            });
                        }
                    });
                    row.col(|ui| { ui.add(egui::Label::new(i.name.as_str()).truncate()); });
                    row.col(|ui| match (i.lock, i.tag) {
                        (Some(why), _) => { status(ui, "Locked", pal().muted).tip(why); }
                        (_, Some("Telemetry")) => { status(ui, "Telemetry", pal().amber); }
                        (_, Some(t)) => { status(ui, t, pal().accent); }
                        _ => {}
                    });
                    row.col(|ui| { ui.label(muted(i.source.label())); });
                    row.col(|ui| { ui.add(egui::Label::new(muted(if i.publisher.is_empty() { "-" } else { &i.publisher })).truncate()); });
                    row.col(|ui| { ui.add(egui::Label::new(muted(i.command.as_str())).truncate()).tip(&i.command); });
                });
            });
        match change {
            Some((id, name, on, Ok(step))) => {
                let title = format!("{} {name}", if on { "Enable" } else { "Disable" });
                self.quick(QuickItem { id, title, steps: vec![step], reboot: false });
            }
            Some((.., Err(e))) => self.note(e, pal().red),
            None => {}
        }
    }

    fn gpu_section(&mut self, ui: &mut Ui) {
        let can = self.can_change();
        let Some(info) = &self.perf.info else { return };
        let (mut toast, mut review, mut undo) = (None, None, None);
        section(ui, "Graphics drivers");
        theme::list(ui, |ui| {
            for g in &info.gpus {
                let url = g.vendor.driver_page();
                theme::row(ui, if url.is_some() { Icon::DeveloperBoard } else { Icon::Desktop }, if url.is_some() { 230.0 } else { 0.0 }, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.label(bold(g.name.as_str(), 14.0));
                        match g.age_days {
                            Some(d) if url.is_some() && d > 180 => { status(ui, "Over 6 months old", pal().amber); }
                            Some(d) if url.is_some() && d >= 0 => { status(ui, &format!("{d} days old"), pal().green); }
                            _ => {}
                        }
                    });
                    let mut t = format!("Driver {}", g.version);
                    if g.version != g.windows_version {
                        t += &format!(" (Windows: {})", g.windows_version);
                    }
                    if !g.date.is_empty() {
                        t += &format!(", dated {}", g.date);
                    }
                    para(ui, muted(t));
                }, |ui| {
                    let Some(url) = url else { return };
                    if theme::icon_button(ui, Icon::Copy, "Copy link", true).clicked() {
                        ui.ctx().copy_text(url.into());
                        toast = Some(("Link copied".into(), pal().green));
                    }
                    if button(ui, Icon::Globe, "Official driver page", false, true).clicked() && !elevation::shell_open(url) {
                        toast = Some(("The browser could not be opened".to_owned(), pal().red));
                    }
                });
            }
        });
        ui.label(muted("WinForge shows the age of your driver. It cannot see whether a newer one exists; check the official page."));

        section(ui, "MSI mode (message-signaled interrupts)");
        notice(ui, Icon::Warning, pal().amber,
            "Leave this alone unless you are fixing a latency problem. Most devices already use MSI, and a wrong setting can cause a black screen, no network, or Windows failing to start. If that happens, start in Safe Mode and undo it there. Installing a driver may reset it.");
        theme::list(ui, |ui| {
            for d in &info.msi {
                let on = d.msi == Some(true);
                let allowed = d.can_set(!on);
                let id = format!("msi:{}", d.instance);
                theme::row(ui, if d.kind == "GPU" { Icon::DeveloperBoard } else { Icon::VirtualNetwork }, 200.0, |ui| {
                    ui.label(bold(d.name.as_str(), 14.0));
                    let modes = d.support.map_or_else(|| "unknown".to_owned(), |s| {
                        [(1, "line-based"), (2, "MSI"), (4, "MSI-X")].iter().filter(|m| s & m.0 != 0).map(|m| m.1).collect::<Vec<_>>().join(", ")
                    });
                    let why = allowed.err().map_or_else(String::new, |e| format!(". Locked: {e}"));
                    para(ui, muted(format!("{}. Hardware supports: {modes}{why}", d.kind)));
                }, |ui| {
                    ui.add_enabled_ui(can && allowed.is_ok(), |ui| {
                        let mut v = on;
                        if toggle(ui, &mut v, &format!("MSI mode for {}", d.name)).changed() {
                            match d.toggle(v) {
                                Ok(item) => review = Some(MsiReview { item, accepted: false, restore_point: false }),
                                Err(e) => toast = Some((e, pal().red)),
                            }
                        }
                    });
                    match d.msi {
                        Some(true) => status(ui, "MSI on", pal().green),
                        Some(false) => status(ui, "MSI off", pal().amber),
                        None => status(ui, "Not set by driver", pal().muted),
                    };
                    if self.pending(&id) > 0 && button_as(ui, Icon::ArrowUndo, "Undo", Look::Quiet, can).clicked() {
                        undo = Some(id.clone());
                    }
                });
            }
        });
        if review.is_some() {
            self.perf.msi = review;
        }
        if let Some(id) = undo {
            self.undo_group(&id);
        }
        if let Some((t, c)) = toast {
            self.note(t, c);
        }
    }

    fn power_section(&mut self, ui: &mut Ui) {
        let can = self.can_change();
        let Some(info) = &self.perf.info else { return };
        let (plan, timer_ms, global) = (info.plan.clone(), info.timer_ms, info.timer_global);
        let active = self.pending(SESSION) > 0;
        section(ui, "Power profile");
        let profiles = [
            (Plan::Balanced, "Desktop / Coding", "Balanced plan. Full speed when needed, quiet and cool otherwise.", Icon::Desktop),
            (Plan::High, "Gaming (Latency Mode)", "High performance plan. Steadier clocks, more heat and power use.", Icon::Flash),
        ];
        let mut switch = None;
        theme::cells(ui, 2, 2, 134.0, |i, ui, rect| {
            let (p, name, text, ic) = profiles[i];
            let current = plan == p.guid();
            if current {
                ui.painter().rect_stroke(rect, egui::CornerRadius::same(8), egui::Stroke::new(1.5, pal().accent), egui::StrokeKind::Inside);
            }
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                theme::paint_icon(ui.painter(), r.center(), ic, 21.0, if current { pal().accent } else { pal().muted }, current);
                ui.label(bold(name, 14.5));
            });
            para(ui, rich(text).size(13.0).color(pal().muted));
            let foot = egui::Rect::from_min_max(egui::pos2(rect.left() + 16.0, rect.bottom() - 48.0), rect.max - egui::vec2(14.0, 12.0));
            let mut f = ui.new_child(egui::UiBuilder::new().max_rect(foot).layout(egui::Layout::left_to_right(egui::Align::Center)));
            if current {
                status(&mut f, "In use", pal().green);
            } else if button(&mut f, Icon::Checkmark, &format!("Use {name}"), false, can && !active).clicked() {
                switch = Some(p);
            }
        });
        if profiles.iter().all(|p| plan != p.0.guid()) {
            ui.label(muted("Another power plan is in use now, such as Ultimate Performance or one from the PC maker."));
        }
        if let Some(p) = switch {
            self.quick(performance::profile_item(p));
        }
        if self.pending("power-profile") > 0 && button_as(ui, Icon::ArrowUndo, "Back to my original plan", Look::Quiet, can && !active).clicked() {
            self.undo_group("power-profile");
        }

        section(ui, "Gaming session");
        let held = self.perf.timer.is_some();
        theme::list(ui, |ui| {
            theme::row_filled(ui, Icon::Games, if active { pal().green } else { pal().accent }, 210.0, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.label(bold("Quiet the background while you play", 14.0));
                    if active {
                        status(ui, "Session active", pal().green);
                    }
                    if held {
                        status(ui, "1 ms timer held", pal().muted);
                    }
                });
                para(ui, rich("Stays on until you restore it. Programs get the lowest priority but are not closed or frozen, so tabs, downloads and calls survive. Services are stopped, not disabled; Windows may start its update service again by itself.").size(13.0).color(pal().muted));
            }, |ui| {
                if active {
                    if button(ui, Icon::ArrowReset, "Restore session", true, can).clicked() {
                        self.restore_session();
                    }
                } else if button(ui, Icon::Play, "Start gaming session", true, can).clicked() {
                    let item = performance::session_item(self.perf.session);
                    if item.steps.is_empty() {
                        self.note("Nothing to pause: none of these are running", pal().amber);
                    } else {
                        self.perf.timer = if self.perf.hold_timer { TimerGuard::acquire(global) } else { None };
                        self.quick(item);
                    }
                }
            });
            let o = &mut self.perf.session;
            for (ic, on, title, text) in [
                (Icon::Flash, &mut o.power, "High performance power plan", ""),
                (Icon::Globe, &mut o.browsers, "Slow down browsers", "Chrome, Edge, Firefox, Opera, Brave, Vivaldi"),
                (Icon::Chat, &mut o.apps, "Slow down sync and work apps", "OneDrive, Dropbox, Google Drive, Teams, Slack, Adobe"),
                (Icon::Search, &mut o.indexing, "Pause search indexing", ""),
                (Icon::ArrowDownload, &mut o.updates, "Pause Windows Update downloads", ""),
            ] {
                theme::row(ui, ic, 44.0, |ui| {
                    ui.label(rich(title));
                    if !text.is_empty() {
                        para(ui, muted(text));
                    }
                }, |ui| { ui.add_enabled_ui(!active, |ui| toggle(ui, on, title)); });
            }
            theme::row(ui, Icon::Timer, 44.0, |ui| {
                ui.label(rich("Hold a 1 ms system timer"));
                if !global {
                    para(ui, muted("Only useful with system-wide timer requests, below."));
                }
            }, |ui| { ui.add_enabled_ui(!active && global, |ui| toggle(ui, &mut self.perf.hold_timer, "Hold a 1 ms system timer")); });
        });

        section(ui, "Timer resolution");
        theme::list(ui, |ui| {
            theme::row(ui, Icon::Clock, 90.0, |ui| {
                ui.label(bold("Current system timer", 14.0));
                para(ui, rich("Since Windows 10 version 2004, a timer request speeds up only the program that makes it. Games already ask for what they need, so 'timer resolution' tools usually do nothing for them.").size(13.0).color(pal().muted));
            }, |ui| { ui.label(bold(timer_ms.map_or("unknown".into(), |t| format!("{t:.2} ms")), 14.5)); });
            if self.env.build >= 22000 {
                let mut on = global;
                theme::row(ui, Icon::Timer, 44.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.label(bold("System-wide timer requests", 14.0));
                        status(ui, "Needs restart", pal().accent);
                    });
                    para(ui, rich("Lets one program's timer request affect all others. Not officially documented by Microsoft; raises idle power use.").size(13.0).color(pal().muted));
                }, |ui| {
                    ui.add_enabled_ui(can, |ui| {
                        if toggle(ui, &mut on, "System-wide timer requests").changed() {
                            self.quick(performance::global_timer_item(on));
                        }
                    });
                });
            }
        });
        if self.env.build < 22000 && !global {
            ui.label(muted("This Windows version has no switch for the old system-wide behaviour."));
        }
    }

    pub(super) fn restore_session(&mut self) {
        self.perf.timer = None;
        self.undo_group(SESSION);
    }

    /// Row with a switch that undoes our own change when possible, else sets Windows' default.
    fn input_toggle(&mut self, ui: &mut Ui, ic: Icon, on: bool, title: &str, text: &str, item: impl Fn(bool) -> QuickItem) {
        let can = self.can_change();
        theme::row(ui, ic, 44.0, |ui| {
            ui.label(bold(title, 14.0));
            para(ui, rich(text).size(13.0).color(pal().muted));
        }, |ui| {
            let mut v = on;
            ui.add_enabled_ui(can, |ui| {
                if toggle(ui, &mut v, title).changed() {
                    let it = item(v);
                    if !v && self.pending(&it.id) > 0 { self.undo_group(&it.id) } else { self.quick(it) }
                }
            });
        });
    }

    fn input_section(&mut self, ui: &mut Ui) {
        let Some(input) = self.perf.info.as_ref().map(|i| i.input) else { return };
        let env = self.env.clone();
        section(ui, "Mouse");
        theme::list(ui, |ui| self.input_toggle(ui, Icon::Cursor, !input.acceleration, "Disable mouse acceleration",
            "Turns off 'Enhance pointer precision', so the pointer moves the same distance however fast you move the mouse. Many games read the mouse directly and ignore this.",
            |off| performance::acceleration_item(!off)));
        section(ui, "Keyboard");
        if input.sticky_in_use {
            notice(ui, Icon::Info, pal().amber, "Sticky Keys or Filter Keys is in use on this account. Turning it off can make the keyboard harder to use for someone who relies on it.");
        }
        let can = self.can_change();
        let (mut delay, mut rate) = self.perf.keyboard.unwrap_or((input.delay, input.rate));
        theme::list(ui, |ui| {
            self.input_toggle(ui, Icon::Keyboard, !input.sticky, "Disable Sticky Keys & Filter Keys",
                "Also turns off their shortcuts, so pressing Shift five times or holding right Shift no longer interrupts a game.",
                |off| performance::sticky_item(&env, !off));
            theme::row(ui, Icon::Clock, 250.0, |ui| {
                ui.label(bold("Delay before a key repeats", 14.0));
                para(ui, muted("Shorter starts repeating sooner. Times are approximate."));
            }, |ui| { ui.add(egui::Slider::new(&mut delay, 0..=3).custom_formatter(|v, _| format!("{} ms", (v as u32 + 1) * 250))); });
            theme::row(ui, Icon::TopSpeed, 250.0, |ui| {
                ui.label(bold("Repeat rate", 14.0));
                para(ui, muted("Affects typing and menus; most games track key presses themselves."));
            }, |ui| { ui.add(egui::Slider::new(&mut rate, 0..=31).custom_formatter(|v, _| format!("{:.0} per s", 2.5 + v * 27.5 / 31.0))); });
        });
        self.perf.keyboard = Some((delay, rate));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let changed = (delay, rate) != (input.delay, input.rate);
            if button(ui, Icon::Checkmark, "Apply key repeat", true, can && changed).clicked() {
                self.quick(performance::keyboard_item(delay, rate));
            }
            if button(ui, Icon::Games, "Gaming (fastest)", false, true).clicked() {
                self.perf.keyboard = Some((0, 31));
            }
            if button_as(ui, Icon::ArrowReset, "Windows default", Look::Quiet, true).clicked() {
                self.perf.keyboard = Some((1, 31));
            }
            if self.pending("input-keyboard") > 0 && button_as(ui, Icon::ArrowUndo, "Undo", Look::Quiet, can).clicked() {
                self.perf.keyboard = None;
                self.undo_group("input-keyboard");
            }
        });
    }

    pub(super) fn msi_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.perf.msi.take() else { return };
        let mut keep = true;
        let resp = egui::Modal::new(egui::Id::unique("msi")).frame(theme::dialog()).show(ctx, |ui| {
            ui.set_width(540.0);
            theme::dialog_head(ui, Icon::Warning, pal().amber, "Change interrupt mode?", &r.item.title);
            notice(ui, Icon::ShieldError, pal().red, "If the screen stays black or Windows does not start afterwards: interrupt startup three times to reach Windows Recovery, choose Troubleshoot > Advanced options > Startup Settings, start in Safe Mode, and open the undo file named below.");
            ui.add(egui::Label::new(muted(r"The current value is saved first, in a snapshot and in C:\ProgramData\WinForge\registry\<newest folder>\undo-msi-mode.reg. Activity shows the exact path; write it down.")).wrap());
            restore_choice(ui, &mut r.restore_point);
            ui.checkbox(&mut r.accepted, rich("I know how to get back into Windows if this goes wrong").color(pal().red));
            theme::dialog_foot(ui, |ui| {
                if button_as(ui, Icon::Checkmark, "Change and restart later", Look::Danger, self.can_change() && r.accepted).clicked() {
                    self.console = true;
                    self.start(Job::Quick { items: vec![r.item.clone()], restore_point: r.restore_point });
                    keep = false;
                }
                if button(ui, Icon::Dismiss, "Cancel", false, true).clicked() {
                    keep = false;
                }
            });
        });
        if keep && !resp.should_close() {
            self.perf.msi = Some(r);
        }
    }
}

/// Reserve a row of the given height; used by the chart on the lab page.
pub(super) fn strip(ui: &mut Ui, height: f32) -> (egui::Rect, egui::Response) {
    ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover())
}
