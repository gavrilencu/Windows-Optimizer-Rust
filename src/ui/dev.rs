//! Dev Setup page: Windows features, PATH and variables, Git and SSH, and ports in use.

use eframe::egui::{self, Align, Layout, Ui};
use egui_extras::{Column, TableBuilder};

use super::theme::{self, Icon, Look, Tip, bold, button, button_as, field, muted, notice, pal, para, section, status, toggle};
use super::{App, Ask, Confirm, page};
use crate::devenv::{self, DevInfo, GitForm, Health};
use crate::elevation;
use crate::reg::Root;
use crate::tweaks::Page;
use crate::worker::{Job, QuickItem};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Features,
    Path,
    Vars,
    Git,
    Ports,
}

pub(super) struct Dev {
    pub info: Option<DevInfo>,
    pub section: Section,
    pub root: Root,
    /// Edited PATH lists, until they are saved.
    pub user_path: Option<Vec<String>>,
    pub machine_path: Option<Vec<String>>,
    /// Folder checks, redone only when a list changes.
    health: Option<(Vec<String>, Vec<Health>)>,
    pub new_path: String,
    pub search: String,
    pub var_name: String,
    pub var_value: String,
    pub git: GitForm,
    pub key_name: String,
    pub passphrase: String,
    pub show_system: bool,
}

impl Default for Dev {
    fn default() -> Self {
        Self {
            info: None,
            section: Section::Features,
            root: Root::User,
            user_path: None,
            machine_path: None,
            health: None,
            new_path: String::new(),
            search: String::new(),
            var_name: String::new(),
            var_value: String::new(),
            git: GitForm::default(),
            key_name: "id_ed25519".into(),
            passphrase: String::new(),
            show_system: false,
        }
    }
}

impl Dev {
    pub fn set(&mut self, i: DevInfo) {
        // Keep what the user is typing; take over what is now saved.
        if self.info.as_ref().is_none_or(|o| o.config == self.git) {
            self.git = i.config.clone();
            if self.git.branch.is_empty() {
                self.git.branch = "main".into();
            }
        }
        if self.user_path.as_ref() == Some(&i.user_path) {
            self.user_path = None;
        }
        if self.machine_path.as_ref() == Some(&i.machine_path) {
            self.machine_path = None;
        }
        self.health = None;
        if i.keys.iter().any(|k| k.file.trim_end_matches(".pub") == self.key_name) {
            self.passphrase.clear();
        }
        self.info = Some(i);
    }
}

fn scope_choice(ui: &mut Ui, root: &mut Root) {
    theme::choice(ui, root, &[(Root::User, "Your account"), (Root::Machine, "Whole PC")]);
}

impl App {
    pub(super) fn dev_page(&mut self, ui: &mut Ui) {
        if self.dev.info.is_none() && self.scanned && !self.worker.busy {
            self.start(Job::ScanDev);
        }
        ui.horizontal(|ui| {
            theme::tabs(ui, &mut self.dev.section, &[
                (Section::Features, Icon::Window, "Windows"),
                (Section::Path, Icon::FolderLink, "PATH"),
                (Section::Vars, Icon::Braces, "Variables"),
                (Section::Git, Icon::BranchFork, "Git & SSH"),
                (Section::Ports, Icon::PlugConnected, "Ports"),
            ]);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(16.0);
                if theme::icon_button(ui, Icon::ArrowClockwise, "Refresh", !self.worker.busy).clicked() {
                    self.start(if self.dev.section == Section::Features { Job::Scan } else { Job::ScanDev });
                }
            });
        });
        let y = ui.cursor().top() - 6.0;
        ui.painter().hline(ui.max_rect().left()..=ui.max_rect().right() - 16.0, y, egui::Stroke::new(1.0, pal().border));
        ui.add_space(6.0);
        if self.dev.section == Section::Features {
            page(ui, "dev-features", |ui| { self.tweak_groups(ui, Page::Dev); });
            return;
        }
        let Some(info) = self.dev.info.take() else {
            ui.label(muted("Reading PATH, Git and ports..."));
            return;
        };
        match self.dev.section {
            Section::Path => page(ui, "dev-path", |ui| self.path_section(ui, &info)),
            Section::Vars => page(ui, "dev-vars", |ui| self.vars_section(ui, &info)),
            Section::Git => page(ui, "dev-git", |ui| self.git_section(ui, &info)),
            _ => page(ui, "dev-ports", |ui| self.ports_section(ui, &info)),
        }
        self.dev.info = Some(info);
    }

    fn quick_or_note(&mut self, item: Result<QuickItem, String>) {
        match item {
            Ok(i) if i.steps.is_empty() => self.note("Nothing to change", pal().green),
            Ok(i) => self.start(Job::Quick { items: vec![i], restore_point: false }),
            Err(e) => self.note(e, pal().amber),
        }
    }

    fn undo_env(&mut self, ui: &mut Ui, prefix: &'static str, what: &'static str) {
        let can = self.can_change();
        if self.pending(prefix) > 0 && button_as(ui, Icon::ArrowUndo, "Undo all", Look::Quiet, can).clicked() {
            self.confirm = Some(Confirm::UndoGroup(prefix, what));
        }
    }

    fn path_section(&mut self, ui: &mut Ui, info: &DevInfo) {
        let can = self.can_change();
        para(ui, muted("PATH is where terminals look for commands such as git or node. Windows searches the whole-PC list first, from top to bottom."));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            scope_choice(ui, &mut self.dev.root);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.undo_env(ui, "env-path-", "all PATH changes made with WinForge");
            });
        });
        let root = self.dev.root;
        let (saved, before) = if root == Root::User { (&info.user_path, &info.machine_path[..]) } else { (&info.machine_path, &[][..]) };
        let edited = if root == Root::User { &mut self.dev.user_path } else { &mut self.dev.machine_path };
        let changed = edited.is_some();
        let mut list = edited.clone().unwrap_or_else(|| saved.clone());
        if self.dev.health.as_ref().is_none_or(|h| h.0 != list) {
            self.dev.health = Some((list.clone(), devenv::check(&list, before)));
        }
        let health = self.dev.health.as_ref().map(|h| h.1.clone()).unwrap_or_default();
        let bad = health.iter().filter(|h| matches!(h, Health::Missing | Health::Duplicate)).count();

        let mut save = false;
        let mut discard = false;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if bad > 0 {
                if button(ui, Icon::Broom, &format!("Remove {bad} unneeded"), !changed, true).tip("Entries whose folder does not exist, and repeated ones").clicked() {
                    let mut h = health.iter();
                    list.retain(|_| !matches!(h.next(), Some(Health::Missing | Health::Duplicate)));
                }
            } else {
                status(ui, "No missing or repeated folders", pal().green);
            }
            if changed {
                save = button(ui, Icon::Save, "Save PATH", true, can).clicked();
                discard = button_as(ui, Icon::Dismiss, "Discard edits", Look::Quiet, true).clicked();
            }
        });
        ui.add_space(4.0);
        let (mut drop, mut swap) = (None, None);
        let last = list.len().saturating_sub(1);
        theme::list(ui, |ui| {
            if list.is_empty() {
                theme::empty(ui, Icon::FolderLink, "This list is empty", "Add a folder below.");
            }
            for (i, e) in list.iter().enumerate() {
                let (label, c, tip) = match health.get(i) {
                    Some(Health::Missing) => ("Folder not found", pal().amber, "Safe to remove unless you plan to create this folder"),
                    Some(Health::Duplicate) => ("Repeated", pal().amber, "The same folder is already searched earlier"),
                    Some(Health::Offline) => ("Drive not connected", pal().muted, "On a network or removable drive that WinForge cannot see now"),
                    _ => ("", pal().muted, ""),
                };
                theme::row(ui, Icon::Folder, 240.0, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(e).size(13.5)).truncate());
                }, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if theme::icon_button(ui, Icon::Delete, "Remove", true).clicked() {
                        drop = Some(i);
                    }
                    if theme::icon_button(ui, Icon::ArrowDown, "Move down", i < last).clicked() {
                        swap = Some((i, i + 1));
                    }
                    if theme::icon_button(ui, Icon::ArrowUp, "Move up", i > 0).clicked() {
                        swap = Some((i - 1, i));
                    }
                    if !label.is_empty() {
                        status(ui, label, c).tip(tip);
                    }
                });
            }
        });
        if let Some(i) = drop {
            list.remove(i);
        }
        if let Some((a, b)) = swap {
            list.swap(a, b);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 150.0).min(420.0);
            let r = field(ui, &mut self.dev.new_path, r"Full path, e.g. C:\Tools\bin", w);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (button(ui, Icon::Add, "Add folder", false, true).clicked() || enter) && !self.dev.new_path.trim().is_empty() {
                list.push(self.dev.new_path.trim().trim_matches('"').to_owned());
                self.dev.new_path.clear();
            }
        });
        let next = (!discard && list != *saved).then_some(list);
        if save && let Some(l) = &next {
            let item = devenv::path_item(&self.env, root, saved, l);
            self.quick_or_note(item);
        }
        if root == Root::User { self.dev.user_path = next } else { self.dev.machine_path = next }
    }

    fn vars_section(&mut self, ui: &mut Ui, info: &DevInfo) {
        let can = self.can_change();
        ui.horizontal(|ui| {
            theme::search(ui, &mut self.dev.search, "Search variables", 260.0);
            ui.add_space(4.0);
            scope_choice(ui, &mut self.dev.root);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.undo_env(ui, "env-var-", "all variable changes made with WinForge");
            });
        });
        ui.add_space(6.0);
        let root = self.dev.root;
        let q = self.dev.search.trim().to_lowercase();
        let vars: Vec<_> = info.vars.iter().filter(|v| v.root == root && (q.is_empty() || v.name.to_lowercase().contains(&q))).collect();
        theme::list(ui, |ui| {
            if vars.is_empty() {
                theme::empty(ui, Icon::Braces, "No variables", "Add one below.");
            }
            for v in vars {
                let secret = devenv::looks_secret(&v.name, &v.value);
                theme::row(ui, if v.lock.is_some() { Icon::LockClosed } else { Icon::Braces }, 100.0, |ui| {
                    ui.label(theme::name(&v.name, 13.5));
                    let shown = if secret { theme::tr("(hidden)").into_owned() } else { v.value.clone() };
                    ui.add(egui::Label::new(egui::RichText::new(shown).size(12.5).color(pal().muted)).truncate());
                }, |ui| {
                    if let Some(why) = v.lock {
                        status(ui, "Locked", pal().muted).tip(why);
                        return;
                    }
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if theme::icon_button(ui, Icon::Delete, &format!("Delete {}", v.name), can).clicked() {
                        match devenv::var_item(root, &v.name, None) {
                            Ok(i) => self.confirm = Some(Confirm::Run(Ask {
                                title: "Delete this variable?",
                                text: format!("Programs that read {} may stop working. You can bring it back with Undo all.", v.name),
                                yes: "Delete",
                                danger: true,
                                job: Job::Quick { items: vec![i], restore_point: false },
                            })),
                            Err(e) => self.note(e, pal().amber),
                        }
                    }
                    if theme::icon_button(ui, Icon::Edit, &format!("Edit {}", v.name), can).clicked() {
                        self.dev.var_name = v.name.clone();
                        self.dev.var_value = v.value.clone();
                    }
                });
            }
        });
        section(ui, "Add or change a variable");
        ui.horizontal(|ui| {
            field(ui, &mut self.dev.var_name, "Name, e.g. JAVA_HOME", 190.0);
            let w = (ui.available_width() - 110.0).clamp(120.0, 460.0);
            field(ui, &mut self.dev.var_value, "Value", w);
            let ready = can && !self.dev.var_name.trim().is_empty() && !self.dev.var_value.is_empty();
            if button(ui, Icon::Save, "Save", true, ready).clicked() {
                let item = devenv::var_item(root, &self.dev.var_name, Some(&self.dev.var_value));
                let ok = item.is_ok();
                self.quick_or_note(item);
                if ok {
                    self.dev.var_name.clear();
                    self.dev.var_value.clear();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(muted("Passwords and keys are edited only in Windows, so they never reach WinForge's logs."));
            if button_as(ui, Icon::Window, "Open Windows dialog", Look::Quiet, true).clicked() {
                let dialog = std::process::Command::new(crate::exec::sys32("rundll32.exe")).arg("sysdm.cpl,EditEnvironmentVariables").spawn();
                if let Err(e) = dialog {
                    self.note(e.to_string(), pal().red);
                }
            }
        });
        ui.label(muted("Programs that are already open see changes only after you restart them."));
    }

    fn git_section(&mut self, ui: &mut Ui, info: &DevInfo) {
        let can = self.can_change();
        section(ui, "Git");
        match &info.git {
            None => {
                let text = "Git for Windows was not found, or it is installed only for your account. Install Git from Dev & App Installer.";
                notice(ui, Icon::Info, pal().amber, text);
            }
            Some(v) => theme::panel(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold("Your identity in commits", 14.0));
                    status(ui, &format!("Git {v}"), pal().green);
                });
                let g = &mut self.dev.git;
                egui::Grid::new("git").num_columns(2).spacing([18.0, 8.0]).show(ui, |ui| {
                    for (label, text, hint) in [
                        ("Name", &mut g.name, "First and last name"),
                        ("Email", &mut g.email, "The one from your GitHub or GitLab account"),
                        ("First branch in new projects", &mut g.branch, "main"),
                    ] {
                        ui.label(muted(label));
                        field(ui, text, hint, 320.0);
                        ui.end_row();
                    }
                    ui.label(muted("Allow long paths in Git"));
                    toggle(ui, &mut g.long_paths, "Allow long paths in Git");
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if button(ui, Icon::Save, "Save Git settings", true, can && self.dev.git != info.config).clicked() {
                        let item = devenv::git_item(&self.env, &info.config, &self.dev.git);
                        self.quick_or_note(item);
                    }
                    self.undo_env(ui, "git-", "all Git settings changed with WinForge");
                });
            }),
        }
        section(ui, "SSH keys");
        para(ui, muted("A key lets you use GitHub, GitLab or a server without typing a password. Give away only the public key."));
        ui.add_space(4.0);
        theme::list(ui, |ui| {
            if info.keys.is_empty() {
                theme::empty(ui, Icon::Key, "No SSH keys yet", "Create one below.");
            }
            for k in &info.keys {
                theme::row(ui, Icon::Key, 170.0, |ui| {
                    ui.label(theme::name(&k.file, 13.5));
                    ui.label(egui::RichText::new(format!("{}  {}", k.kind, k.comment)).size(12.5).color(pal().muted));
                }, |ui| {
                    if button(ui, Icon::Copy, "Copy public key", false, true).clicked() {
                        ui.ctx().copy_text(k.text.clone());
                        self.note("Public key copied. Paste it on the GitHub or GitLab page", pal().green);
                    }
                });
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (label, url) in [("GitHub keys page", "https://github.com/settings/keys"), ("GitLab keys page", "https://gitlab.com/-/user_settings/ssh_keys")] {
                if button_as(ui, Icon::Globe, label, Look::Quiet, true).clicked() && !elevation::shell_open(url) {
                    self.note("The browser could not be opened", pal().red);
                }
            }
        });
        section(ui, "Create a key");
        ui.horizontal(|ui| {
            field(ui, &mut self.dev.key_name, "Key name", 150.0);
            let r = ui.add(egui::TextEdit::singleline(&mut self.dev.passphrase).password(true).hint_text(theme::tr("Passphrase (optional)")).desired_width(190.0).margin(egui::Margin::symmetric(12, 8)));
            r.tip("Protects the key if someone copies the file. You type it when you use the key");
            let taken = info.keys.iter().any(|k| k.file.trim_end_matches(".pub") == self.dev.key_name.trim());
            if button(ui, Icon::Add, "Create key", info.keys.is_empty(), can && !taken && devenv::valid_key_name(self.dev.key_name.trim())).clicked() {
                self.start(Job::SshKey {
                    name: self.dev.key_name.trim().to_owned(),
                    comment: self.dev.git.email.clone(),
                    passphrase: self.dev.passphrase.clone(),
                });
            }
            if taken {
                ui.label(muted("This name is taken"));
            }
        });
        ui.label(muted("Type ed25519. An existing key is never overwritten."));
    }

    fn ports_section(&mut self, ui: &mut Ui, info: &DevInfo) {
        let can = self.can_change();
        ui.horizontal(|ui| {
            theme::search(ui, &mut self.dev.search, "Port or program, e.g. 3000", 260.0);
            ui.add_space(6.0);
            ui.checkbox(&mut self.dev.show_system, theme::tr("Show parts of Windows"));
        });
        let q = self.dev.search.trim().to_lowercase();
        let rows: Vec<_> = info
            .ports
            .iter()
            .filter(|p| self.dev.show_system || !q.is_empty() || p.lock.is_none())
            .filter(|p| q.is_empty() || p.port.to_string().starts_with(&q) || p.name.to_lowercase().contains(&q) || p.path.to_lowercase().contains(&q))
            .collect();
        ui.label(muted(format!("{} programs waiting for TCP connections. Press Refresh to look again.", rows.len())));
        if rows.is_empty() {
            theme::empty(ui, Icon::PlugConnected, "No program uses this port", "It is free, or used by a part of Windows that is hidden.");
            return;
        }
        let mut ask = None;
        let height = (rows.len() as f32 * 44.0 + 40.0).max(120.0);
        TableBuilder::new(ui)
            .striped(true)
            .vscroll(false)
            .min_scrolled_height(height)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(64.0))
            .column(Column::initial(190.0).at_least(110.0).clip(true))
            .column(Column::exact(150.0))
            .column(Column::remainder().at_least(80.0).clip(true))
            .column(Column::exact(100.0))
            .header(32.0, |mut h| {
                for t in ["Port", "Program", "Reachable from", "Location", ""] {
                    h.col(|ui| { ui.label(bold(t, 13.0).color(pal().muted)); });
                }
            })
            .body(|body| {
                body.rows(38.0, rows.len(), |mut row| {
                    let p = rows[row.index()];
                    row.col(|ui| { ui.label(theme::name(p.port.to_string(), 13.5)); });
                    row.col(|ui| {
                        let who = p.service.as_ref().filter(|_| p.lock.is_none()).map_or_else(|| p.name.clone(), |s| format!("{} ({s})", p.name));
                        ui.add(egui::Label::new(who).truncate()).tip(format!("Process {}", p.pid));
                    });
                    row.col(|ui| {
                        if p.open { status(ui, "Other devices too", pal().amber).tip("If the firewall allows it") } else { status(ui, "This PC only", pal().green) };
                    });
                    row.col(|ui| { ui.add(egui::Label::new(egui::RichText::new(&p.path).size(12.5).color(pal().muted)).truncate()).on_hover_text(&p.path); });
                    row.col(|ui| {
                        if let Some(why) = p.lock {
                            status(ui, "Locked", pal().muted).tip(why);
                        } else if theme::icon_button(ui, Icon::DismissCircle, &format!("Stop {} on port {}", p.name, p.port), can).clicked() {
                            ask = Some(p.clone());
                        }
                    });
                });
            });
        if let Some(p) = ask {
            self.confirm = Some(Confirm::Run(match &p.service {
                Some(s) => Ask {
                    title: "Stop this service?",
                    text: format!("{s} frees port {} and starts again with Windows, or when you undo it in Logs & Rollback.", p.port),
                    yes: "Stop service",
                    danger: false,
                    job: Job::Quick {
                        items: vec![QuickItem {
                            id: format!("port-{s}"),
                            title: format!("Stop service {s}"),
                            steps: vec![crate::tweaks::Step::StopService { name: s.clone() }],
                            reboot: false,
                        }],
                        restore_point: false,
                    },
                },
                None => Ask {
                    title: "Stop this program?",
                    text: format!("{} (process {}) is closed at once, without saving. Unsaved work in it is lost.", p.name, p.pid),
                    yes: "Stop program",
                    danger: true,
                    job: Job::StopPort(p),
                },
            }));
        }
    }

    /// Whether the bar with "Review changes" belongs on this page now.
    pub(super) fn dev_has_actions(&self) -> bool {
        self.dev.section == Section::Features
    }
}

