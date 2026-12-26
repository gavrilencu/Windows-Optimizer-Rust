use eframe::egui::{self, Align, Layout, Ui};

use super::theme::{self, rich, Tip, Icon, Look, bold, button, button_as, muted, name, notice_with, pal, para, section, toggle};
use super::{App, Ask, Confirm, page};
use crate::elevation;
use crate::installer::{self, Action, BUNDLES, CATALOG, Listed, valid_id};
use crate::worker::{Job, PkgStatus};

const STORE_PAGE: &str = "ms-windows-store://pdp/?ProductId=9NBLGGH4NNS1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    All,
    Bundles,
    Installed,
    Updates,
    Selected,
    Group(&'static str),
}

fn group_icon(group: &str) -> Icon {
    match group {
        "Languages & runtimes" => Icon::Braces,
        "Web & frontend" => Icon::Globe,
        "Editors & IDEs" => Icon::Code,
        "Terminals & shells" => Icon::WindowConsole,
        "Command-line tools" => Icon::Toolbox,
        "Git & diff" => Icon::BranchFork,
        "Databases" => Icon::Database,
        "Database tools" => Icon::DocumentData,
        "Containers & Kubernetes" => Icon::Box,
        "Cloud & servers" => Icon::Cloud,
        "APIs & testing" => Icon::Pulse,
        "Code quality & security" => Icon::ShieldCheckmark,
        "Build & debug" => Icon::Wrench,
        "Mobile, games, IoT" => Icon::Games,
        "AI & data science" => Icon::Sparkle,
        "Design & docs" => Icon::PaintBrush,
        "Browsers" => Icon::GlobeSearch,
        "Communication" => Icon::Chat,
        _ => Icon::Apps,
    }
}

/// What a card or row was asked to do.
enum Do {
    Update(String),
    Remove(Listed),
}

impl App {
    pub(super) fn is_installed(&self, id: &str) -> bool {
        self.installed.contains_key(&id.to_lowercase())
    }

    /// Apps with a newer version. Those with an unreadable version would be offered forever.
    fn updates(&self) -> Vec<&Listed> {
        let mut v: Vec<_> = self.installed.values().filter(|p| p.available.is_some() && p.version != "Unknown").collect();
        v.sort_by_key(|p| p.name.to_lowercase());
        v
    }

    fn act(&mut self, what: Do) {
        match what {
            Do::Update(id) => {
                self.pkg_status.clear();
                self.start(Job::Packages(Action::Upgrade, vec![id]));
            }
            Do::Remove(p) => {
                let shared = ["Microsoft.DotNet", "Microsoft.VCRedist", "Microsoft.WindowsSDK", "Microsoft.WSL"].iter().any(|s| p.id.starts_with(s));
                let more = if shared { " Other programs may need it." } else { "" };
                self.confirm = Some(Confirm::Run(Ask {
                    title: "Uninstall this app?",
                    text: format!("{} is removed from this PC.{more} It cannot be undone here, but you can install it again.", p.name),
                    yes: "Uninstall",
                    danger: true,
                    job: Job::Packages(Action::Uninstall, vec![p.id]),
                }));
            }
        }
    }

    /// Progress or result of the last job for one package. Returns false if there is none.
    fn package_status(&self, ui: &mut Ui, id: &str) -> bool {
        let line = |ui: &mut Ui, ic, text: &str, c| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(theme::icon(ic, 15.0, c));
                ui.add(egui::Label::new(rich(text).size(12.5).color(c)).truncate()).tip(text);
            });
        };
        match self.pkg_status.get(id) {
            Some(PkgStatus::Queued) => line(ui, Icon::Clock, "Queued", pal().muted),
            Some(PkgStatus::Running) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(13.0));
                    ui.label(muted("Working..."));
                });
            }
            Some(PkgStatus::Done(m)) => line(ui, Icon::CheckmarkCircle, m, pal().green),
            Some(PkgStatus::Failed(m)) => line(ui, Icon::DismissCircle, m, pal().red),
            None => return false,
        }
        true
    }

    /// Update and uninstall buttons, right to left.
    fn manage_buttons(&self, ui: &mut Ui, p: &Listed) -> Option<Do> {
        let can = self.can_change() && self.scan.winget.is_some();
        ui.spacing_mut().item_spacing.x = 2.0;
        let mut out = None;
        match installer::removal_lock(&p.id) {
            Some(why) => { ui.label(theme::icon(Icon::LockClosed, 16.0, pal().muted)).tip(why); }
            None => {
                if theme::icon_button(ui, Icon::Delete, &format!("Uninstall {}", p.name), can).clicked() {
                    out = Some(Do::Remove(p.clone()));
                }
            }
        }
        if p.available.is_some() && theme::icon_button(ui, Icon::ArrowSync, &format!("Update {}", p.name), can).clicked() {
            out = Some(Do::Update(p.id.clone()));
        }
        out
    }

    fn package_card(&mut self, ui: &mut Ui, rect: egui::Rect, ic: Icon, id: &str, name: &str, note: &str) {
        let have = self.installed.get(&id.to_lowercase()).cloned();
        let mut on = self.packages.contains(id);
        let (mut todo, mut flipped) = (None, false);
        theme::cell_row(ui, rect, ic, if have.is_some() { 64.0 } else { 40.0 }, |ui| {
            ui.add(egui::Label::new(theme::name(name, 13.5)).truncate()).on_hover_text(id);
            if self.package_status(ui, id) {
                return;
            }
            match &have {
                Some(Listed { version, available: Some(new), .. }) => { theme::status(ui, &format!("{version}, update to {new}"), pal().amber); }
                Some(p) => { theme::status(ui, &format!("Installed {}", p.version), pal().green); }
                None if note.is_empty() => {}
                None => { ui.add(egui::Label::new(muted(note)).truncate()).tip(note); }
            }
        }, |ui| match &have {
            Some(p) => todo = self.manage_buttons(ui, p),
            None => {
                flipped = toggle(ui, &mut on, name).changed();
            }
        });
        if flipped {
            if on { self.packages.insert(id.to_owned()); } else { self.packages.remove(id); }
        }
        if let Some(t) = todo {
            self.act(t);
        }
    }

    /// The Installed and Updates views.
    fn installed_list(&mut self, ui: &mut Ui, q: &str) {
        let updates = self.pkg_view == View::Updates;
        let mut rows: Vec<Listed> = if updates { self.updates().into_iter().cloned().collect() } else { self.installed.values().cloned().collect() };
        rows.retain(|p| q.is_empty() || p.name.to_lowercase().contains(q) || p.id.to_lowercase().contains(q));
        rows.sort_by_key(|p| p.name.to_lowercase());
        page(ui, if updates { "updates" } else { "installed" }, |ui| {
            if self.installed_failed && !self.worker.busy {
                notice_with(ui, Icon::Warning, pal().amber, "winget did not answer, so this list may be incomplete.", 130.0, |ui| {
                    if button(ui, Icon::ArrowClockwise, "Try again", false, true).clicked() {
                        self.start(Job::Scan);
                    }
                });
                if rows.is_empty() {
                    return;
                }
            }
            if rows.is_empty() {
                let (title, text) = match (self.scanned && !self.worker.busy, updates) {
                    (false, _) => ("Checking installed apps", "This takes a few seconds."),
                    (_, true) => ("Everything is up to date", "winget knows no newer versions of your apps."),
                    _ => ("No apps found", "Only apps that winget can manage are listed here."),
                };
                theme::empty(ui, Icon::CheckmarkCircle, title, text);
                return;
            }
            let mut todo = None;
            theme::list(ui, |ui| {
                for p in &rows {
                    let ic = installer::find(&p.id).map_or(Icon::Box, |c| group_icon(c.group));
                    theme::row(ui, ic, 64.0, |ui| {
                        ui.add(egui::Label::new(name(&p.name, 13.5)).truncate()).on_hover_text(&p.id);
                        if !self.package_status(ui, &p.id) {
                            match &p.available {
                                Some(new) => theme::status(ui, &format!("{}, update to {new}", p.version), pal().amber),
                                None => ui.label(muted(&p.version)),
                            };
                        }
                    }, |ui| todo = todo.take().or(self.manage_buttons(ui, p)));
                }
            });
            if let Some(t) = todo {
                self.act(t);
            }
        });
    }

    fn bundle_list(&mut self, ui: &mut Ui) {
        page(ui, "bundles", |ui| {
            para(ui, muted("Pick a set to select everything in it. You can switch apps on or off before you install."));
            ui.add_space(6.0);
            let icons = [Icon::Globe, Icon::Database, Icon::Sparkle, Icon::Cloud, Icon::Phone];
            theme::list(ui, |ui| {
                for (b, ic) in BUNDLES.iter().zip(icons) {
                    let left: Vec<_> = b.ids.iter().filter(|id| !self.is_installed(id)).collect();
                    theme::row(ui, ic, 130.0, |ui| {
                        ui.label(bold(b.name, 14.0));
                        para(ui, muted(b.blurb));
                        let names: Vec<_> = b.ids.iter().filter_map(|id| installer::find(id)).map(|p| p.name).collect();
                        para(ui, egui::RichText::new(names.join(", ")).size(12.5).color(pal().text));
                        if left.len() < b.ids.len() {
                            theme::status(ui, &format!("{} of {} already installed", b.ids.len() - left.len(), b.ids.len()), pal().green);
                        }
                    }, |ui| {
                        if button(ui, Icon::Checkmark, &format!("Select {}", left.len()), false, !left.is_empty()).clicked() {
                            self.packages.extend(left.iter().map(|id| id.to_string()));
                            self.pkg_view = View::Selected;
                        }
                    });
                }
            });
        });
    }

    pub(super) fn add_custom(&mut self) {
        let id = self.custom_input.trim().to_owned();
        if !valid_id(&id) {
            self.note("Enter an exact winget ID such as Publisher.App", pal().amber);
            return;
        }
        if !CATALOG.iter().any(|p| p.id == id) && !self.custom.contains(&id) {
            self.custom.push(id.clone());
        }
        self.packages.insert(id);
        self.custom_input.clear();
    }

    pub(super) fn install_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let n = self.packages.len();
            if self.pkg_view == View::Updates {
                let ids: Vec<String> = self.updates().iter().map(|p| p.id.clone()).collect();
                ui.label(muted("Close the apps first; some cannot be updated while they run."));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = self.can_change() && self.scan.winget.is_some() && !ids.is_empty();
                    if button(ui, Icon::ArrowSync, &format!("Update all ({})", ids.len()), true, ready).clicked() {
                        self.pkg_status.clear();
                        self.console = true;
                        self.start(Job::Packages(Action::Upgrade, ids));
                    }
                });
                return;
            }
            if n > 0 {
                ui.label(bold(format!("{n} selected"), 14.5));
            }
            ui.label(muted("Installing accepts the apps' licence terms."));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ready = self.can_change() && self.scan.winget.is_some() && n > 0;
                if button(ui, Icon::ArrowDownload, &format!("Install selected ({n})"), true, ready).clicked() {
                    let known = CATALOG.iter().map(|p| p.id.to_owned());
                    let queue: Vec<String> = known.chain(self.custom.iter().cloned()).filter(|id| self.packages.contains(id)).collect();
                    self.packages.clear();
                    self.pkg_status.clear();
                    self.console = true;
                    self.start(Job::Packages(Action::Install, queue));
                }
                if n > 0 && button_as(ui, Icon::Dismiss, "Clear", Look::Quiet, true).clicked() {
                    self.packages.clear();
                }
            });
        });
    }

    pub(super) fn installer_page(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            theme::search(ui, &mut self.pkg_search, &format!("Search {} apps", CATALOG.len()), 260.0);
            self.setup_buttons(ui);
        });
        ui.add_space(4.0);
        let area = ui.available_rect_before_wrap();
        let rail = 214.0;
        let left = egui::Rect::from_min_size(area.min, egui::vec2(rail, area.height()));
        let right = egui::Rect::from_min_max(egui::pos2(area.left() + rail + 14.0, area.top()), area.max);
        let mut l = ui.new_child(egui::UiBuilder::new().id_salt("groups").max_rect(left));
        self.group_rail(&mut l);
        let mut r = ui.new_child(egui::UiBuilder::new().id_salt("apps").max_rect(right));
        self.package_list(&mut r);
        ui.allocate_rect(area, egui::Sense::hover());
    }

    fn group_rail(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let mut items = vec![
                (View::All, "All apps", Icon::Apps, CATALOG.len()),
                (View::Bundles, "Ready-made sets", Icon::Box, BUNDLES.len()),
                (View::Installed, "Installed", Icon::Storage, self.installed.len()),
                (View::Updates, "Updates", Icon::ArrowSync, self.updates().len()),
            ];
            if !self.packages.is_empty() {
                items.push((View::Selected, "Selected", Icon::CheckmarkCircle, self.packages.len()));
            }
            items.extend(CATALOG.chunk_by(|a, b| a.group == b.group).map(|g| (View::Group(g[0].group), g[0].group, group_icon(g[0].group), g.len())));
            for (view, label, ic, count) in items {
                // A search looks everywhere.
                let on = self.pkg_view == view && (self.pkg_search.trim().is_empty() || matches!(view, View::Installed | View::Updates));
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width() - 6.0, 31.0), egui::Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, theme::tr(label)));
                let hot = resp.hovered() || resp.has_focus();
                let p = ui.painter();
                if on || hot {
                    p.rect_filled(rect, egui::CornerRadius::same(6), if on { theme::pal().raised } else { theme::pal().card });
                }
                let c = if on || hot { theme::pal().text } else { pal().muted };
                theme::paint_icon(p, egui::pos2(rect.left() + 17.0, rect.center().y), ic, 17.0, if on { theme::pal().accent } else { c }, on);
                p.text(egui::pos2(rect.left() + 34.0, rect.center().y), egui::Align2::LEFT_CENTER, theme::tr(label), egui::FontId::proportional(13.0), c);
                p.text(egui::pos2(rect.right() - 9.0, rect.center().y), egui::Align2::RIGHT_CENTER, count, egui::FontId::proportional(11.5), pal().muted);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.pkg_view = view;
                    self.pkg_search.clear();
                }
            }
        });
    }

    fn package_list(&mut self, ui: &mut Ui) {
        if self.pkg_view == View::Selected && self.packages.is_empty() {
            self.pkg_view = View::All;
        }
        let q = self.pkg_search.trim().to_lowercase();
        if matches!(self.pkg_view, View::Installed | View::Updates) {
            return self.installed_list(ui, &q);
        }
        if self.pkg_view == View::Bundles && q.is_empty() {
            return self.bundle_list(ui);
        }
        let view = if q.is_empty() { self.pkg_view } else { View::All };
        let shown: Vec<_> = CATALOG
            .iter()
            .filter(|p| match view {
                View::All | View::Bundles | View::Installed | View::Updates => q.split_whitespace().all(|w| [p.name, p.id, p.note, p.group].iter().any(|t| t.to_lowercase().contains(w) || theme::tr(t).to_lowercase().contains(w))),
                View::Selected => self.packages.contains(p.id),
                View::Group(g) => p.group == g,
            })
            .collect();
        let key = match view {
            View::All | View::Bundles | View::Installed | View::Updates => "all",
            View::Selected => "selected",
            View::Group(g) => g,
        };
        page(ui, key, |ui| {
            if self.scanned && self.scan.winget.is_none() {
                notice_with(ui, Icon::Warning, pal().red, "winget was not found. It comes with 'App Installer' from the Microsoft Store. Try the repair under 'All apps' first, then the Store page.", 170.0, |ui| {
                    if button(ui, Icon::StoreMicrosoft, "Open Store page", false, true).clicked() && !elevation::shell_open(STORE_PAGE) {
                        self.note("The Microsoft Store could not be opened. Visit aka.ms/getwinget in a browser", pal().amber);
                    }
                });
            }
            let columns = match ui.available_width() {
                w if w < 520.0 => 1,
                w if w < 900.0 => 2,
                _ => 3,
            };
            for (n, group) in shown.chunk_by(|a, b| a.group == b.group).enumerate() {
                if n > 0 {
                    ui.add_space(12.0);
                }
                ui.horizontal(|ui| {
                    ui.label(bold(group[0].group, 14.5));
                    if matches!(view, View::Group(_)) {
                        let open: Vec<_> = group.iter().filter(|p| !self.is_installed(p.id)).collect();
                        let all = !open.is_empty() && open.iter().all(|p| self.packages.contains(p.id));
                        let (ic, label) = if all { (Icon::Dismiss, "Select none") } else { (Icon::Checkmark, "Select all") };
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button_as(ui, ic, label, Look::Quiet, true).clicked() {
                                for p in open {
                                    if all { self.packages.remove(p.id); } else { self.packages.insert(p.id.to_owned()); }
                                }
                            }
                        });
                    }
                });
                let ic = group_icon(group[0].group);
                theme::cells(ui, columns, group.len(), 62.0, |i, ui, rect| self.package_card(ui, rect, ic, group[i].id, group[i].name, group[i].note));
            }
            let custom: Vec<_> = self.custom.iter().filter(|c| q.is_empty() || c.to_lowercase().contains(&q)).cloned().collect();
            if shown.is_empty() && custom.is_empty() {
                theme::empty(ui, Icon::Search, "Not in this list", "Look it up with 'winget search' and add its exact ID below.");
            }
            if matches!(view, View::Group(_)) {
                return;
            }
            section(ui, "Any other winget package");
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 140.0).min(320.0);
                let r = theme::field(ui, &mut self.custom_input, "Exact ID, e.g. Publisher.App", w);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if button(ui, Icon::Add, "Add to list", false, true).clicked() || enter {
                    self.add_custom();
                }
            });
            if !custom.is_empty() {
                ui.add_space(4.0);
                theme::cells(ui, columns, custom.len(), 62.0, |i, ui, rect| self.package_card(ui, rect, Icon::Box, &custom[i], &custom[i], ""));
            }
            if view != View::All || !q.is_empty() {
                return;
            }
            section(ui, "Package manager");
            theme::list(ui, |ui| {
                theme::row(ui, Icon::Wrench, 150.0, |ui| {
                    ui.label(bold("Repair winget", 14.0));
                    theme::para(ui, muted("Registers or reinstalls winget when it is missing or broken."));
                }, |ui| {
                    if button(ui, Icon::Wrench, "Repair", false, self.can_change()).clicked() {
                        self.start(Job::RepairWinget);
                    }
                });
                theme::row(ui, Icon::ArrowReset, 150.0, |ui| {
                    ui.label(bold("Reset sources", 14.0));
                    theme::para(ui, muted("Restores winget's default package sources."));
                }, |ui| {
                    if button(ui, Icon::ArrowReset, "Reset", false, self.can_change() && self.scan.winget.is_some()).clicked() {
                        self.start(Job::ResetSources);
                    }
                });
            });
            ui.label(muted("Undo last run does not remove apps installed here. Uninstall them from the Installed list."));
        });
    }
}
