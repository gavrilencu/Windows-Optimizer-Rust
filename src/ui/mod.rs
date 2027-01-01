//! Application shell: navigation, status bar, console drawer and review dialog.

mod dashboard;
mod dev;
mod icon_art;
mod icons;
mod installer;
mod lab;
mod lang;
mod logs;
mod performance;
mod programs;
mod scene;
mod settings;
mod storage;
mod style;
#[cfg(test)]
mod tests;
pub mod theme;
mod titlebar;
mod tweaks;
mod walls;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Margin, ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::backup::{self, Snapshot};
use crate::elevation;
use crate::net_bench;
use crate::prefs::Prefs;
use crate::sysinfo::{self, Env};
use crate::tweaks::{Page, Risk, State, appx, catalog};
use crate::worker::{self, Event, Job, Level, LogLine, PkgStatus, PlanItem, Scan, Selection, Worker};
use theme::{Icon, Look, Tip, badge, bold, button, button_as, display, muted, notice, notice_with, pal, para, rich};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Dashboard,
    Debloat,
    System,
    Performance,
    Style,
    Network,
    Lab,
    Installer,
    Dev,
    Storage,
    Programs,
    Logs,
    Settings,
}

impl Tab {
    /// Tab, command-line name, title, icon and what the page is for.
    const ALL: [(Tab, &'static str, &'static str, Icon, &'static str); 13] = [
        (Tab::Dashboard, "dashboard", "Dashboard", Icon::Home, "This PC at a glance, and presets to start from"),
        (Tab::Debloat, "debloat", "Debloat & Apps", Icon::Broom, "Remove preinstalled apps, telemetry and promotions"),
        (Tab::System, "system", "FPS & System", Icon::Gauge, "Gaming, power and background settings"),
        (Tab::Performance, "performance", "Performance & Input", Icon::KeyboardMouse, "Startup programs, graphics drivers, gaming session, mouse and keyboard"),
        (Tab::Style, "style", "Windows Style", Icon::PaintBrush, "Themes, colours, wallpaper, taskbar and File Explorer"),
        (Tab::Network, "network", "Network Tweaks", Icon::Router, "Adapter and TCP settings that reduce delay inside this PC"),
        (Tab::Lab, "lab", "Network & Ping Lab", Icon::Pulse, "Measure latency before and after, and find the fastest DNS"),
        (Tab::Installer, "installer", "Dev & App Installer", Icon::Apps, "Install, update and remove apps with winget"),
        (Tab::Dev, "dev", "Dev Setup", Icon::WrenchScrewdriver, "Windows features, PATH, Git, SSH keys and ports in use"),
        (Tab::Storage, "storage", "Storage & Cache", Icon::Storage, "Clear caches, old node_modules and large files"),
        (Tab::Programs, "programs", "Programs on Disks", Icon::FolderOpen, "Find programs on your other drives and add them to this Windows"),
        (Tab::Logs, "logs", "Logs & Rollback", Icon::History, "Undo changes and export reports"),
        (Tab::Settings, "settings", "Settings", Icon::Settings, "Language, colours and moving to another PC"),
    ];
    /// Headings in the sidebar, with the first tab under each.
    const GROUPS: [(Tab, &'static str); 4] =
        [(Tab::Debloat, "Optimize"), (Tab::Network, "Network"), (Tab::Installer, "Develop"), (Tab::Storage, "Manage")];

    pub fn parse(s: &str) -> Option<Tab> {
        Self::ALL.iter().find(|t| t.1 == s).map(|t| t.0)
    }
}

struct Review {
    plan: Vec<PlanItem>,
    sel: Selection,
    restore_point: bool,
    accepted: bool,
}

/// Actions that need a yes/no first.
enum Confirm {
    Undo(Snapshot, Option<String>),
    /// Id prefix and what it covers.
    UndoGroup(&'static str, &'static str),
    Winsock,
    Restart,
    Run(Ask),
}

/// A question about one job.
struct Ask {
    title: &'static str,
    text: String,
    yes: &'static str,
    danger: bool,
    job: Job,
}

pub struct App {
    env: Arc<Env>,
    worker: Worker,
    tab: Tab,
    scan: Scan,
    scanned: bool,
    tweaks: HashSet<&'static str>,
    apps: HashSet<&'static str>,
    all_users: bool,
    search: String,
    packages: HashSet<String>,
    custom: Vec<String>,
    custom_input: String,
    pkg_search: String,
    pkg_view: installer::View,
    pkg_status: HashMap<String, PkgStatus>,
    installed: crate::installer::Installed,
    installed_failed: bool,
    prefs: Prefs,
    setup: settings::SetupUi,
    dev: dev::Dev,
    style: style::StylePage,
    hero: dashboard::Hero,
    perf: performance::Perf,
    lab: lab::Lab,
    /// Results for the exported report.
    bench_log: worker::Benchmarks,
    log: Vec<LogLine>,
    console: bool,
    progress: (String, f32),
    review: Option<Review>,
    confirm: Option<Confirm>,
    snapshots: Vec<Snapshot>,
    reboot: bool,
    storage: storage::Storage,
    programs: programs::Programs,
    /// (free, total) bytes of the Windows drive.
    disk: (u64, u64),
    toast: Option<(String, Color32, Instant)>,
    logo: egui::TextureHandle,
}

/// Optional restore point, off unless the user ticks it.
fn restore_choice(ui: &mut Ui, on: &mut bool) {
    let blocked = crate::backup::restore_blocked();
    *on &= !blocked;
    ui.add_enabled(!blocked, egui::Checkbox::new(on, theme::tr("Also create a System Restore point (optional)")))
        .tip("Turns on System Protection for the Windows drive if it is off. If you ask for one and it fails, nothing is changed.");
    if blocked {
        ui.label(muted("Not available: System Restore is turned off by a Windows policy on this PC. Changes can still be undone from the snapshot."));
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, env: Arc<Env>, tab: Tab) -> Self {
        theme::install(&cc.egui_ctx);
        let saved = net_bench::load(&env);
        let art = theme::window_icon();
        let logo = egui::ColorImage::from_rgba_unmultiplied([art.width as usize, art.height as usize], &art.rgba);
        let mut app = Self {
            logo: cc.egui_ctx.load_texture("logo", logo, egui::TextureOptions::LINEAR),
            worker: Worker::new(env.clone(), cc.egui_ctx.clone()),
            tab,
            scan: Scan::default(),
            scanned: false,
            tweaks: HashSet::new(),
            apps: HashSet::new(),
            all_users: false,
            search: String::new(),
            packages: HashSet::new(),
            custom: Vec::new(),
            custom_input: String::new(),
            pkg_search: String::new(),
            pkg_view: installer::View::All,
            pkg_status: HashMap::new(),
            installed: Default::default(),
            installed_failed: false,
            prefs: Prefs::load(&env),
            setup: Default::default(),
            dev: Default::default(),
            style: Default::default(),
            hero: dashboard::Hero::new(cc),
            perf: Default::default(),
            bench_log: worker::Benchmarks { baseline: saved.baseline.clone(), ..Default::default() },
            lab: lab::Lab::new(saved),
            log: Vec::new(),
            console: false,
            progress: Default::default(),
            review: None,
            confirm: None,
            snapshots: Vec::new(),
            reboot: false,
            storage: Default::default(),
            programs: Default::default(),
            disk: sysinfo::disk_space(),
            toast: None,
            env,
        };
        app.reload_snapshots();
        app.start(Job::Scan);
        app
    }

    fn start(&mut self, job: Job) {
        let winget = self.scan.winget.as_ref().map(|w| w.0.clone());
        self.worker.start(job, winget);
    }

    fn note(&mut self, text: impl Into<String>, color: Color32) {
        self.toast = Some((text.into(), color, Instant::now()));
    }

    fn log_local(&mut self, level: Level, text: String) {
        self.log.push(LogLine { time: sysinfo::timestamp(), level, text });
    }

    fn reload_snapshots(&mut self) {
        let (ok, bad) = backup::load_all(&backup::snapshot_dir());
        self.snapshots = ok;
        for b in bad {
            self.log_local(Level::Warn, format!("Unreadable snapshot {b}"));
        }
    }

    fn state(&self, id: &str) -> Option<State> {
        self.scan.states.get(id).copied()
    }

    /// Can this session change the system right now?
    fn can_change(&self) -> bool {
        self.env.elevated && !self.worker.busy
    }

    fn selection(&self) -> Selection {
        Selection {
            tweaks: catalog::TWEAKS.iter().filter(|t| self.tweaks.contains(t.id)).collect(),
            apps: appx::APPS.iter().filter(|a| self.apps.contains(a.name)).collect(),
            all_users: self.all_users,
        }
    }

    fn selected_count(&self) -> usize {
        self.tweaks.len() + self.apps.len()
    }

    fn clear_selection(&mut self) {
        self.tweaks.clear();
        self.apps.clear();
        self.all_users = false;
    }

    fn drain_events(&mut self) {
        while let Ok(e) = self.worker.rx.try_recv() {
            match e {
                Event::Log(l) => {
                    self.log.push(l);
                    if self.log.len() > 5000 {
                        self.log.drain(..1000);
                    }
                }
                Event::Progress(label, f) => self.progress = (label, f),
                Event::Scan(s) => {
                    self.scan = *s;
                    self.scanned = true;
                }
                Event::Plan(plan, sel) => {
                    if plan.is_empty() {
                        self.note("Nothing to change: this PC already matches your selection", pal().green);
                    } else {
                        self.review = Some(Review { plan, sel, restore_point: false, accepted: false });
                    }
                }
                Event::Package(id, st) => {
                    self.pkg_status.insert(id, st);
                }
                Event::Installed(m) => {
                    // An old list is better than none, but the page says that it may be out of date.
                    self.installed_failed = m.is_none();
                    self.installed = m.unwrap_or_else(|| std::mem::take(&mut self.installed));
                }
                Event::Dev(i) => self.dev.set(*i),
                Event::Perf(p) => {
                    self.perf.keyboard = None;
                    self.perf.info = Some(*p);
                }
                Event::States(s) => self.scan.states.extend(s),
                Event::Bench(r) => self.bench_done(r),
                Event::Dns(r) => {
                    self.bench_log.dns.push(r.clone());
                    self.lab.dns = r;
                }
                Event::RebootNeeded => self.reboot = true,
                Event::ProgramsLive(p) => self.programs.live = Some(p),
                Event::Programs(f) => self.programs.set(f, &self.env),
                Event::StorageLive(l) => self.storage.live = Some(l),
                Event::StorageScan(r) => self.storage.set_result(r),
                Event::Cleaning(t) => self.storage.cleaning = t,
                Event::Cleaned(r) => self.storage.set_cleaned(r),
                Event::Done(r) => {
                    self.worker.busy = false;
                    self.storage.scanning = false;
                    self.programs.scanning = false;
                    self.programs.refresh(&self.env);
                    self.disk = sysinfo::disk_space();
                    self.reload_snapshots();
                    match r {
                        Ok(m) if !m.is_empty() => self.note(m, pal().green),
                        Err(e) => self.note(e, pal().red),
                        _ => {}
                    }
                }
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.add(egui::Image::new((self.logo.id(), Vec2::splat(30.0))));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(display("WinForge", 17.0));
                ui.label(rich(concat!("Version ", env!("CARGO_PKG_VERSION"))).size(11.5).color(pal().muted));
            });
        });
        ui.add_space(14.0);
        let foot = if self.env.elevated { 58.0 } else { 98.0 };
        let nav = ui.available_height() - foot;
        ScrollArea::vertical().id_salt("nav").max_height(nav).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (tab, _, label, ic, _) in Tab::ALL {
                if let Some((_, g)) = Tab::GROUPS.iter().find(|g| g.0 == tab) {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = 16.0;
                        ui.add_space(12.0);
                        ui.label(rich(*g).size(12.0).color(pal().muted));
                    });
                }
                self.nav_item(ui, tab, label, ic);
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| self.account(ui));
    }

    fn nav_item(&mut self, ui: &mut Ui, tab: Tab, label: &str, ic: Icon) {
        let selected = self.tab == tab;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, theme::tr(label)));
        let hot = resp.hovered() || resp.has_focus();
        let p = ui.painter();
        if selected || hot {
            p.rect_filled(rect, CornerRadius::same(6), if selected { theme::pal().raised } else { pal().card });
        }
        let t = ui.ctx().animate_bool_responsive(resp.id, selected);
        if t > 0.0 {
            let bar = egui::Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, 18.0 * t));
            p.rect_filled(bar, CornerRadius::same(2), pal().accent);
        }
        let c = if selected || hot { pal().text } else { pal().muted };
        theme::paint_icon(p, pos2(rect.left() + 23.0, rect.center().y), ic, 20.0, if selected { pal().accent } else { c }, selected);
        let font = egui::FontId::proportional(14.0);
        p.text(pos2(rect.left() + 44.0, rect.center().y), egui::Align2::LEFT_CENTER, theme::tr(label), font, c);
        let n = self.picked_on(tab);
        if n > 0 {
            let at = pos2(rect.right() - 18.0, rect.center().y);
            p.rect_filled(egui::Rect::from_center_size(at, vec2(24.0, 18.0)), CornerRadius::same(9), theme::pal().fill);
            p.text(at, egui::Align2::CENTER_CENTER, n, egui::FontId::proportional(11.5), Color32::WHITE);
        }
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.tab = tab;
            self.search.clear();
        }
    }

    /// Items waiting on a page for "Review changes" or "Install selected".
    fn picked_on(&self, tab: Tab) -> usize {
        let on = |page| catalog::TWEAKS.iter().filter(|t| t.page == page && self.tweaks.contains(t.id)).count();
        match tab {
            Tab::Debloat => on(Page::Debloat) + self.apps.len(),
            Tab::System => on(Page::System),
            Tab::Network => on(Page::Network),
            Tab::Dev => on(Page::Dev),
            Tab::Installer => self.packages.len(),
            Tab::Programs => self.programs.picked.len(),
            _ => 0,
        }
    }

    /// Who the changes are for, and whether they can be made. Laid out from the bottom up.
    fn account(&mut self, ui: &mut Ui) {
        if !self.env.elevated {
            let w = ui.available_width();
            let r = ui
                .scope(|ui| {
                    // Stretch the button over the sidebar, whatever the language.
                    let text = ui.painter().layout_no_wrap(theme::tr("Restart as admin").into_owned(), theme::bold_font(14.0), Color32::WHITE);
                    ui.spacing_mut().button_padding.x = (w - 27.0 - text.size().x).max(8.0) / 2.0;
                    button(ui, Icon::ShieldCheckmark, "Restart as admin", true, !self.worker.busy)
                })
                .inner
                .tip("Until then you can look around and preview, but not change anything");
            if r.clicked() {
                if elevation::relaunch_elevated(&self.env.sid, None) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.note("Administrator rights were not granted", pal().amber);
                }
            }
        }
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
        let p = ui.painter();
        p.circle_filled(pos2(rect.left() + 20.0, rect.center().y), 15.0, theme::pal().raised);
        theme::paint_icon(p, pos2(rect.left() + 20.0, rect.center().y), Icon::Person, 17.0, pal().text, false);
        let name = self.env.user.rsplit('\\').next().unwrap_or_default();
        let mode = if self.env.elevated { ("Administrator", pal().green) } else { ("Preview only", pal().amber) };
        let area = egui::Rect::from_min_max(pos2(rect.left() + 46.0, rect.top() + 2.0), rect.max);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
        c.spacing_mut().item_spacing.y = 0.0;
        c.add(egui::Label::new(bold(name, 13.5)).truncate());
        theme::status(&mut c, mode.0, mode.1);
        resp.tip(format!("{}: per-user settings are changed for this account", self.env.user));
        let top = ui.cursor().bottom() - 4.0;
        ui.painter().hline(rect.x_range(), top, Stroke::new(1.0, pal().border));
    }

    fn header(&mut self, ui: &mut Ui) {
        let (_, _, title, _, text) = Tab::ALL[Tab::ALL.iter().position(|t| t.0 == self.tab).unwrap_or(0)];
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(display(title, 24.0));
                ui.label(rich(text).size(13.5).color(pal().muted));
            });
        });
    }

    fn banners(&mut self, ui: &mut Ui) {
        if !self.env.same_user {
            notice(ui, Icon::Person, pal().amber, &format!(
                "Running with another administrator's account. Settings are changed for {}, but apps installed per user go to the administrator's profile.",
                self.env.user
            ));
        }
        if self.pending(crate::performance::SESSION) > 0 && self.tab != Tab::Performance {
            notice_with(ui, Icon::Games, pal().green, "Gaming session active: background programs are slowed down.", 160.0, |ui| {
                if button(ui, Icon::ArrowReset, "Restore session", false, self.can_change()).clicked() {
                    self.restore_session();
                }
            });
        }
        if self.reboot {
            notice_with(ui, Icon::ArrowClockwise, pal().accent, "Some changes take effect after you restart Windows.", 140.0, |ui| {
                if button(ui, Icon::Power, "Restart now", false, self.can_change()).clicked() {
                    self.confirm = Some(Confirm::Restart);
                }
            });
        }
    }

    fn action_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let n = self.selected_count();
            if n == 0 {
                ui.label(rich("Switch on what you want. You see every change before it is made.").color(pal().muted));
            } else {
                ui.label(bold(format!("{n} selected"), 14.5));
                ui.label(muted("across all pages"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let idle = !self.worker.busy;
                if button(ui, Icon::Eye, "Review changes", true, n > 0 && idle).clicked() {
                    let sel = self.selection();
                    self.start(Job::Plan(sel));
                }
                if n > 0 && button_as(ui, Icon::Dismiss, "Clear", Look::Quiet, true).clicked() {
                    self.clear_selection();
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 24.0;
            let ic = if self.console { Icon::ChevronDown } else { Icon::ChevronUp };
            if button_as(ui, ic, "Activity", Look::Quiet, true).tip("Everything WinForge did, step by step").clicked() {
                self.console = !self.console;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match (&self.scan.winget, self.scanned) {
                    (Some((_, v)), _) => theme::status(ui, &format!("winget {v}"), pal().green),
                    (None, true) => theme::status(ui, "winget missing", pal().red),
                    _ => theme::status(ui, "winget", pal().muted),
                };
                ui.add_space(8.0);
                if self.worker.busy {
                    if button_as(ui, Icon::Dismiss, "Stop after this step", Look::Quiet, true).clicked() {
                        self.worker.cancel();
                    }
                    ui.add(egui::ProgressBar::new(self.progress.1).desired_width(150.0).desired_height(6.0).animate(true).fill(pal().accent));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if self.worker.busy {
                        ui.add(egui::Label::new(rich(self.progress.0.as_str()).size(12.5)).truncate());
                    } else if let Some(l) = self.log.last() {
                        ui.add(egui::Label::new(rich(&l.text).size(12.5).color(level_color(l.level))).truncate());
                    }
                });
            });
        });
    }

    fn console(&self, ui: &mut Ui) {
        log_view(ui, &self.log, "console");
    }

    fn review_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.review.take() else { return };
        let mut keep = true;
        let for_everyone = r.sel.all_users && !r.sel.apps.is_empty();
        let extreme = for_everyone || r.plan.iter().any(|p| p.risk == Risk::Extreme);
        let size = ctx.content_rect().size();
        let resp = egui::Modal::new(egui::Id::unique("review")).frame(theme::dialog()).show(ctx, |ui| {
            ui.set_width((size.x - 120.0).min(840.0));
            let n: usize = r.plan.iter().map(|p| p.changes.len()).sum();
            theme::dialog_head(ui, Icon::Eye, pal().accent, &format!("Review {n} change{}", if n == 1 { "" } else { "s" }),
                "Nothing has been changed yet. Each earlier value is saved before it is replaced.");
            ScrollArea::vertical().max_height(size.y - 380.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_width(ui.available_width() - 14.0);
                ui.spacing_mut().interact_size.y = 18.0;
                for p in &r.plan {
                    egui::Frame::new().fill(pal().bg).stroke(Stroke::new(1.0, pal().border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(14, 11)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(bold(p.title.as_str(), 14.0));
                            theme::risk_badge(ui, p.risk);
                            if p.reboot {
                                badge(ui, "Restart", pal().accent);
                            }
                        });
                        if !p.warning.is_empty() {
                            para(ui, rich(p.warning).size(12.5).color(if p.risk == Risk::Extreme { pal().red } else { pal().amber }));
                        }
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for c in &p.changes {
                            para(ui, rich(c.target.as_str()).monospace().size(11.5).color(pal().muted));
                            ui.horizontal_wrapped(|ui| {
                                ui.add_space(14.0);
                                ui.label(rich(c.from.as_str()).monospace().size(11.5).color(pal().muted));
                                ui.label(theme::icon(Icon::ArrowRight, 13.0, pal().muted));
                                ui.label(rich(c.to.as_str()).monospace().size(11.5).color(pal().text));
                            });
                        }
                    });
                }
            });
            ui.add_space(8.0);
            restore_choice(ui, &mut r.restore_point);
            if extreme {
                ui.checkbox(&mut r.accepted, rich(if for_everyone {
                    "I understand: apps are removed for every user, and Extreme items can break features"
                } else {
                    "I have read the warnings for the Extreme items and want to apply them"
                }).color(pal().red));
            }
            theme::dialog_foot(ui, |ui| {
                let ok = self.can_change() && (r.accepted || !extreme);
                let label = if self.env.elevated { "Apply changes" } else { "Apply (needs administrator)" };
                if button(ui, Icon::Checkmark, label, true, ok).clicked() {
                    self.start(Job::Apply { sel: r.sel.clone(), restore_point: r.restore_point });
                    self.clear_selection();
                    self.console = true;
                    keep = false;
                }
                if button(ui, Icon::Dismiss, "Close", false, true).clicked() {
                    keep = false;
                }
            });
        });
        if keep && !resp.should_close() {
            self.review = Some(r);
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = self.confirm.take() else { return };
        let (title, text, yes, look) = match &c {
            Confirm::Undo(s, only) => {
                let what = match only {
                    Some(t) => s.entries.iter().find(|e| &e.tweak == t).map_or_else(String::new, |e| format!("\"{}\"", e.title)),
                    None => format!("all {} remaining changes", s.pending()),
                };
                ("Restore earlier settings?", format!(
                    "This puts back {what} from the run on {}. Removed apps come back with default settings; their old data is not recovered.", s.created
                ), "Restore", Look::Primary)
            }
            Confirm::UndoGroup(_, what) => ("Restore earlier settings?", format!("This puts back {what}, to how things were before the first one."), "Restore", Look::Primary),
            Confirm::Winsock => ("Reset Winsock?", "This repairs broken network connections by resetting the socket catalog. VPN, proxy and some security software may need to be reinstalled. It cannot be undone automatically and needs a restart.".into(), "Reset Winsock", Look::Danger),
            Confirm::Run(a) => (a.title, a.text.clone(), a.yes, if a.danger { Look::Danger } else { Look::Primary }),
            Confirm::Restart => ("Restart Windows now?", "Save your work in other programs first.".into(), "Restart now", Look::Primary),
        };
        let mut answer = None;
        let resp = egui::Modal::new(egui::Id::unique("confirm")).frame(theme::dialog()).show(ctx, |ui| {
            ui.set_width(460.0);
            let (ic, color) = match (&c, look) {
                (_, Look::Danger) => (Icon::Warning, pal().red),
                (Confirm::Restart, _) => (Icon::Power, pal().accent),
                (Confirm::Run(_), _) => (Icon::Info, pal().accent),
                _ => (Icon::ArrowUndo, pal().accent),
            };
            theme::dialog_head(ui, ic, color, title, &text);
            theme::dialog_foot(ui, |ui| {
                if button_as(ui, Icon::Checkmark, yes, look, self.can_change()).clicked() {
                    answer = Some(true);
                }
                if button(ui, Icon::Dismiss, "Cancel", false, true).clicked() {
                    answer = Some(false);
                }
            });
        });
        match answer {
            Some(true) => match c {
                Confirm::Undo(snap, only) => {
                    self.console = true;
                    self.start(Job::Undo { snap, only });
                }
                Confirm::UndoGroup(prefix, _) => self.start(Job::UndoGroup { prefix: prefix.into(), reboot: false }),
                Confirm::Winsock => self.start(Job::WinsockReset),
                Confirm::Run(a) => {
                    self.console |= matches!(a.job, Job::Packages(..));
                    self.start(a.job);
                }
                // "/t 0" lets open programs object; a longer delay would force them closed.
                Confirm::Restart => {
                    if let Err(e) = crate::exec::tool("shutdown.exe", &["/r", "/t", "0"]) {
                        self.note(e, pal().red);
                    }
                }
            },
            None if !resp.should_close() => self.confirm = Some(c),
            _ => {}
        }
    }

    fn toast(&mut self, ctx: &egui::Context) {
        let Some((text, color, since)) = &self.toast else { return };
        let left = 7.0 - since.elapsed().as_secs_f32();
        if left <= 0.0 {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f32(left));
        let clicked = egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::RIGHT_BOTTOM, [-20.0, -108.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let ic = match *color {
                    c if c == pal().red => Icon::DismissCircle,
                    c if c == pal().amber => Icon::Warning,
                    _ => Icon::CheckmarkCircle,
                };
                theme::dialog()
                    .fill(theme::pal().raised)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 11))
                    .show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.horizontal_top(|ui| {
                            ui.label(theme::icon(ic, 19.0, *color));
                            para(ui, rich(text.as_str()));
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .clicked()
            })
            .inner;
        if clicked {
            self.toast = None;
        }
    }

    fn export(&mut self, json: bool) {
        match worker::export(&self.env, &self.log, &self.snapshots, &self.bench_log, json) {
            Ok(p) => {
                self.note(format!("Report saved: {}", p.display()), pal().green);
                self.open_folder(p.parent().map(PathBuf::from).unwrap_or_default());
            }
            Err(e) => self.note(e, pal().red),
        }
    }

    fn open_folder(&mut self, p: PathBuf) {
        if !elevation::shell_open(&p.to_string_lossy()) {
            self.note(format!("Cannot open {}", p.display()), pal().red);
        }
    }
}

fn level_color(l: Level) -> Color32 {
    match l {
        Level::Info => pal().muted,
        Level::Ok => pal().green,
        Level::Warn => pal().amber,
        Level::Error => pal().red,
        Level::Output => pal().output,
    }
}

fn log_view(ui: &mut Ui, log: &[LogLine], id: &str) {
    let h = ui.text_style_height(&egui::TextStyle::Monospace);
    ScrollArea::both().id_salt(id).stick_to_bottom(true).auto_shrink([false, false]).show_rows(ui, h, log.len(), |ui, rows| {
        for l in &log[rows] {
            let time = l.time.get(11..).unwrap_or_default();
            let text = egui::RichText::new(format!("{time}  {}", theme::tr(&l.text))).monospace().color(level_color(l.level));
            ui.add(egui::Label::new(text).extend());
        }
    });
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        lang::set_romanian(self.prefs.romanian);
        theme::apply(ctx, self.prefs.mode, self.prefs.accent);
        self.poll_files();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.drain_events();
        let ctx = ui.ctx().clone();
        let bar = |fill, x, y| egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(x, y));

        // Closing mid-change would leave a half-applied run, so ask the job to stop instead.
        if ctx.input(|i| i.viewport().close_requested()) && self.worker.busy && self.env.elevated && self.scanned {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.worker.cancel();
            self.note("Finishing the current step. Close the window again when it is done", pal().amber);
        }

        egui::Panel::left("nav").exact_size(236.0).resizable(false).show_separator_line(false).frame(bar(pal().rail, 12, 16)).show(ui, |ui| self.sidebar(ui));
        egui::Panel::bottom("status").show_separator_line(false).frame(bar(pal().rail, 8, 3)).show(ui, |ui| self.status_bar(ui));
        if self.console {
            egui::Panel::bottom("console")
                .resizable(true)
                .default_size(190.0)
                .size_range(90.0..=420.0)
                .frame(egui::Frame::new().fill(pal().rail).inner_margin(Margin::symmetric(16, 10)))
                .show(ui, |ui| self.console(ui));
        }
        if matches!(self.tab, Tab::Debloat | Tab::System | Tab::Network | Tab::Installer) || (self.tab == Tab::Dev && self.dev_has_actions()) || (self.tab == Tab::Programs && !self.programs.rows.is_empty()) {
            egui::Panel::bottom("actions").frame(bar(pal().card, 28, 10)).show(ui, |ui| {
                match self.tab {
                    Tab::Installer => self.install_bar(ui),
                    Tab::Programs => self.programs_bar(ui),
                    _ => self.action_bar(ui),
                }
            });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal().bg).inner_margin(Margin { left: 28, right: 12, top: titlebar::HEIGHT as i8 - 8, bottom: 0 }))
            .show(ui, |ui| {
                self.header(ui);
                ui.add_space(12.0);
                self.banners(ui);
                match self.tab {
                    Tab::Dashboard => self.dashboard(ui),
                    Tab::Debloat => self.debloat_page(ui),
                    Tab::System => self.tweak_page(ui, Page::System),
                    Tab::Network => self.network_page(ui),
                    Tab::Performance => self.performance_page(ui),
                    Tab::Style => self.style_page(ui),
                    Tab::Lab => self.lab_page(ui),
                    Tab::Storage => self.storage_page(ui),
                    Tab::Programs => self.programs_page(ui),
                    Tab::Installer => self.installer_page(ui),
                    Tab::Dev => self.dev_page(ui),
                    Tab::Logs => self.logs_page(ui),
                    Tab::Settings => self.settings_page(ui),
                }
            });

        self.review_dialog(&ctx);
        self.confirm_dialog(&ctx);
        self.clean_dialog(&ctx);
        self.msi_dialog(&ctx);
        self.setup_dialogs(&ctx);
        self.toast(&ctx);
        titlebar::show(&ctx);
    }
}

/// Page body with a scrollbar beside the cards, and lines that stay readable on wide screens.
fn page(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width((ui.available_width() - 16.0).min(1240.0));
        add(ui);
        ui.add_space(24.0);
    });
}
