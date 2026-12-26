//! Debloat, FPS & System, and Network pages.

use eframe::egui::{self, Ui};

use super::theme::{self, rich, Tip, Icon, Look, badge, bold, button, button_as, muted, notice_with, para, risk_badge, section, status, toggle, pal};
use super::{App, Confirm, Tab, page};
use crate::network;
use crate::tweaks::{Page, Risk, State, Tweak, appx::{APPS, AppxApp}, catalog::TWEAKS};
use crate::worker::Job;

fn matches(q: &str, fields: &[&str]) -> bool {
    let q = q.trim().to_lowercase();
    q.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(&q))
}

fn tweak_icon(id: &str) -> Icon {
    match id {
        "telemetry" | "telemetry-tasks" => Icon::DocumentData,
        "ads-id" => Icon::Tag,
        "suggestions" => Icon::Megaphone,
        "activity" => Icon::History,
        "web-search" => Icon::GlobeSearch,
        "wer" => Icon::Bug,
        "copilot" => Icon::Bot,
        "recall" => Icon::Sparkle,
        "edge" => Icon::Globe,
        "widgets" => Icon::Board,
        "feeds" => Icon::News,
        "svc-xbox" | "game-mode" => Icon::Games,
        "svc-spooler" => Icon::Print,
        "onedrive" => Icon::CloudArrowDown,
        "game-dvr" => Icon::VideoClip,
        "hags" => Icon::DeveloperBoard,
        "windowed-opt" | "fso" | "mpo" => Icon::Window,
        "mmcss" => Icon::Timer,
        "mouse-accel" => Icon::Cursor,
        "power-high" | "power-ultimate" => Icon::Flash,
        "throttling" => Icon::TopSpeed,
        "fast-startup" | "hibernate" => Icon::Power,
        "visual-fx" => Icon::PaintBrush,
        "startup-delay" => Icon::Rocket,
        "bg-apps" => Icon::WindowApps,
        "sysmain" => Icon::Ram,
        "search-index" => Icon::Search,
        "vbs" => Icon::ShieldError,
        "delivery-opt" => Icon::People,
        "nagle" | "net-throttle" => Icon::Pulse,
        "nic-power" => Icon::BatteryCharge,
        "nic-eee" => Icon::LeafTwo,
        "nic-rss" | "nic-intmod" => Icon::VirtualNetwork,
        "wsl" => Icon::WindowConsole,
        "hyper-v" => Icon::DeveloperBoard,
        "sandbox" => Icon::Box,
        "hypervisor-platform" => Icon::Phone,
        "dev-mode" => Icon::Code,
        "long-paths" => Icon::FolderLink,
        "file-ext" => Icon::DocumentData,
        _ => Icon::Settings,
    }
}

fn app_icon(name: &str) -> Icon {
    const MAP: &[(&str, Icon)] = &[
        ("Clipchamp", Icon::VideoClip), ("ZuneVideo", Icon::VideoClip), ("Copilot", Icon::Bot), ("549981C3F5F10", Icon::Bot),
        ("News", Icon::News), ("Weather", Icon::WeatherSunny), ("BingSearch", Icon::GlobeSearch), ("GetHelp", Icon::QuestionCircle),
        ("QuickAssist", Icon::QuestionCircle), ("Getstarted", Icon::Info), ("Feedback", Icon::Megaphone), ("Maps", Icon::Map),
        ("communications", Icon::Mail), ("Outlook", Icon::Mail), ("Solitaire", Icon::Games), ("Xbox", Icon::Games), ("Gaming", Icon::Games),
        ("3DViewer", Icon::Box), ("MixedReality", Icon::Box), ("People", Icon::People), ("Family", Icon::People), ("Skype", Icon::Chat),
        ("Teams", Icon::Chat), ("Todos", Icon::CheckmarkCircle), ("YourPhone", Icon::Phone), ("Alarms", Icon::Clock), ("Camera", Icon::Camera),
        ("SoundRecorder", Icon::Speaker2), ("StickyNotes", Icon::Note), ("Notepad", Icon::DocumentText), ("ZuneMusic", Icon::MusicNote2),
        ("Photos", Icon::Image), ("Paint", Icon::PaintBrush), ("Calculator", Icon::Calculator), ("WebExperience", Icon::Board), ("Store", Icon::StoreMicrosoft),
    ];
    MAP.iter().find(|m| name.contains(m.0)).map_or(Icon::Window, |m| m.1)
}

impl App {
    fn tweak_row(&mut self, ui: &mut Ui, t: &'static Tweak) {
        let state = self.state(t.id);
        let locked = matches!(state, Some(State::Applied | State::Unavailable)) || !t.applies_to(self.env.build);
        // Active tweaks show as on; they are switched off through Logs & Rollback.
        let mut on = self.tweaks.contains(t.id) || state == Some(State::Applied);
        let mut changed = false;
        theme::row(ui, tweak_icon(t.id), 150.0, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(bold(t.title, 14.0));
                risk_badge(ui, t.risk);
                if t.reboot {
                    status(ui, "Needs restart", pal().accent);
                }
                if t.security {
                    badge(ui, "Lowers security", pal().red);
                }
            });
            para(ui, rich(t.desc).size(13.0).color(pal().muted));
            if !t.warning.is_empty() {
                para(ui, rich(t.warning).size(13.0).color(if t.risk == Risk::Extreme { pal().red } else { pal().amber }));
            }
        }, |ui| {
            ui.add_enabled_ui(!locked, |ui| changed = toggle(ui, &mut on, t.title).changed());
            match state {
                Some(State::Applied) => { status(ui, "Active", pal().green).tip("Already set on this PC. If WinForge set it, undo it in Logs & Rollback"); }
                Some(State::Partial) => { status(ui, "Partly active", pal().amber); }
                Some(State::Unavailable) => { ui.label(muted("Not on this PC")); }
                Some(State::Off) => {}
                None => { ui.label(muted("Checking...")); }
            }
        });
        if changed && on {
            self.tweaks.insert(t.id);
            // The two power plans exclude each other.
            match t.id {
                "power-high" => self.tweaks.remove("power-ultimate"),
                "power-ultimate" => self.tweaks.remove("power-high"),
                _ => false,
            };
        } else if changed {
            self.tweaks.remove(t.id);
        }
    }

    /// Returns whether anything matched the search.
    pub(super) fn tweak_groups(&mut self, ui: &mut Ui, which: Page) -> bool {
        let shown: Vec<_> = TWEAKS.iter().filter(|t| t.page == which && matches(&self.search, &[t.title, t.desc, t.group])).collect();
        for group in shown.chunk_by(|a, b| a.group == b.group) {
            section(ui, group[0].group);
            theme::list(ui, |ui| group.iter().for_each(|t| self.tweak_row(ui, t)));
        }
        !shown.is_empty()
    }

    fn nothing_found(&self, ui: &mut Ui) {
        theme::empty(ui, Icon::Search, "Nothing found", &format!("No item on this page matches \"{}\".", self.search.trim()));
    }

    pub(super) fn tweak_page(&mut self, ui: &mut Ui, which: Page) {
        theme::search(ui, &mut self.search, "Search tweaks", 320.0);
        page(ui, "tweaks", |ui| {
            if !self.tweak_groups(ui, which) {
                self.nothing_found(ui);
            }
        });
    }

    fn app_card(&mut self, ui: &mut Ui, rect: egui::Rect, a: &'static AppxApp) {
        let mut on = self.apps.contains(a.name);
        theme::cell_row(ui, rect, app_icon(a.name), 40.0, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(bold(a.title, 13.5)).truncate()).tip(a.name);
                if a.risk != Risk::Safe {
                    risk_badge(ui, a.risk);
                }
            });
            if !a.note.is_empty() {
                let c = if a.note.starts_with("BREAKS") { pal().red } else { pal().muted };
                ui.add(egui::Label::new(rich(a.note).size(12.5).color(c)).truncate()).tip(a.note);
            }
        }, |ui| {
            if toggle(ui, &mut on, a.title).changed() {
                if on { self.apps.insert(a.name); } else { self.apps.remove(a.name); }
            }
        });
    }

    pub(super) fn debloat_page(&mut self, ui: &mut Ui) {
        theme::search(ui, &mut self.search, "Search apps and tweaks", 320.0);
        page(ui, "debloat", |ui| {
            let present: Vec<_> = APPS.iter().filter(|a| self.scan.appx.contains_key(a.name)).collect();
            let shown: Vec<_> = present.iter().copied().filter(|a| matches(&self.search, &[a.title, a.name, a.note])).collect();
            if !shown.is_empty() || self.search.is_empty() {
                section(ui, "Preinstalled apps");
                if !self.scanned {
                    theme::panel(ui, |ui| ui.label(muted("Checking which apps are installed...")));
                } else if present.is_empty() {
                    theme::panel(ui, |ui| ui.label(muted("None of the known removable apps are installed.")));
                } else {
                    ui.horizontal(|ui| {
                        if button_as(ui, Icon::Checkmark, "Select all Safe", Look::Plain, true).clicked() {
                            self.apps.extend(present.iter().filter(|a| a.risk == Risk::Safe).map(|a| a.name));
                        }
                        if !self.apps.is_empty() && button_as(ui, Icon::Dismiss, "Select none", Look::Quiet, true).clicked() {
                            self.apps.clear();
                        }
                        ui.add_space(6.0);
                        ui.checkbox(&mut self.all_users, theme::tr("Remove for all users and new accounts"))
                            .tip("Also deletes the copy Windows keeps, so undo has to download the app from the Store again");
                    });
                    ui.add_space(4.0);
                    let columns = if ui.available_width() < 700.0 { 1 } else { 2 };
                    theme::cells(ui, columns, shown.len(), 62.0, |i, ui, rect| self.app_card(ui, rect, shown[i]));
                    let absent = APPS.len() - present.len();
                    if absent > 0 {
                        ui.label(muted(format!("{absent} other known apps are not installed here.")));
                    }
                }
            }
            if !self.tweak_groups(ui, Page::Debloat) && shown.is_empty() {
                self.nothing_found(ui);
            }
        });
    }

    pub(super) fn network_page(&mut self, ui: &mut Ui) {
        theme::search(ui, &mut self.search, "Search tweaks", 320.0);
        page(ui, "network", |ui| {
            if self.search.is_empty() {
                ui.add_space(8.0);
                notice_with(ui, Icon::Info, pal().accent, "Ping is mostly distance and routing. These settings remove delays inside this PC, usually a millisecond or less. A cable instead of Wi-Fi and a nearby game server help far more.", 270.0, |ui| {
                    if button(ui, Icon::Pulse, "Measure latency and choose DNS", false, true).clicked() {
                        self.tab = Tab::Lab;
                    }
                });
                self.adapter_list(ui);
            }
            if !self.tweak_groups(ui, Page::Network) {
                self.nothing_found(ui);
            }
            if self.search.is_empty() {
                section(ui, "Repair");
                theme::list(ui, |ui| {
                    theme::row(ui, Icon::ArrowClockwise, 160.0, |ui| {
                        ui.label(bold("DNS cache", 14.0));
                        para(ui, muted("Forgets saved addresses. Try this when one site does not open."));
                    }, |ui| {
                        if button(ui, Icon::ArrowClockwise, "Flush DNS cache", false, self.can_change()).clicked() {
                            self.start(Job::FlushDns);
                        }
                    });
                    theme::row(ui, Icon::Wrench, 160.0, |ui| {
                        ui.label(bold("Winsock", 14.0));
                        para(ui, muted("Last resort for a broken connection. VPN software may need reinstalling."));
                    }, |ui| {
                        if button(ui, Icon::ArrowReset, "Reset Winsock...", false, self.can_change()).clicked() {
                            self.confirm = Some(Confirm::Winsock);
                        }
                    });
                });
            }
        });
    }

    fn adapter_list(&mut self, ui: &mut Ui) {
        let all = network::adapters();
        if all.is_empty() {
            return;
        }
        section(ui, "Adapters");
        theme::list(ui, |ui| {
            for n in all {
                theme::row(ui, Icon::VirtualNetwork, 120.0, |ui| {
                    ui.label(bold(n.name.as_str(), 14.0));
                    let facts: Vec<_> = [("RSS", "*RSS"), ("Interrupt moderation", "*InterruptModeration")]
                        .iter()
                        .filter_map(|(label, prop)| Some(format!("{label} {}", if n.property(prop)? { "on" } else { "off" })))
                        .collect();
                    if !facts.is_empty() {
                        ui.label(muted(facts.join(", ")));
                    }
                }, |ui| {
                    if n.connected { status(ui, "Connected", pal().green) } else { status(ui, "Not connected", pal().muted) };
                });
            }
        });
    }
}
