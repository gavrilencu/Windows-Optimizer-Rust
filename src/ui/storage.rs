//! Storage & Cache page.

use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use eframe::egui::{self, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use super::theme::{self, rich, Tip, Icon, Look, bold, button, button_as, display, icon, muted, notice, para, section, status, toggle, pal};
use super::{App, page};
use crate::cleaner::{self, CATEGORIES, CacheInfo, Class, CleanReport, CleanRequest, Kind, LargeFile, Live, MB, Module, ScanRequest, human};
use crate::sysinfo;
use crate::worker::Job;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Name,
    Path,
    Size,
    Modified,
    Class,
}

pub(super) struct Review {
    pub req: CleanRequest,
    pub bytes: u64,
    pub count: u64,
    pub room: u64,
    pub accepted: bool,
}

pub(super) struct Storage {
    pub modules: Vec<Module>,
    pub picked_modules: HashSet<PathBuf>,
    pub caches: HashMap<&'static str, CacheInfo>,
    pub picked: HashSet<&'static str>,
    pub large: Vec<LargeFile>,
    pub scanned_large: bool,
    pub partial: bool,
    pub unreadable: u64,
    pub files: HashSet<PathBuf>,
    pub threshold_mb: u64,
    pub custom: bool,
    pub exclude: Vec<PathBuf>,
    pub exclude_input: String,
    pub permanent: bool,
    pub live: Option<Live>,
    pub cleaning: String,
    pub scanning: bool,
    pub sort: (Sort, bool),
    pub review: Option<Review>,
    pub last: Option<CleanReport>,
}

impl Default for Storage {
    fn default() -> Self {
        Self {
            modules: Vec::new(),
            picked_modules: HashSet::new(),
            caches: HashMap::new(),
            picked: CATEGORIES.iter().filter(|c| c.recommended).map(|c| c.id).collect(),
            large: Vec::new(),
            scanned_large: false,
            partial: false,
            unreadable: 0,
            files: HashSet::new(),
            threshold_mb: 1024,
            custom: false,
            exclude: Vec::new(),
            exclude_input: String::new(),
            permanent: false,
            live: None,
            cleaning: String::new(),
            scanning: false,
            sort: (Sort::Size, true),
            review: None,
            last: None,
        }
    }
}

impl Storage {
    pub fn set_result(&mut self, r: cleaner::ScanResult) {
        self.scanning = false;
        self.caches = r.caches.into_iter().collect();
        if let Some(l) = r.large {
            self.large = l;
            self.modules = r.modules.unwrap_or_default();
            self.picked_modules.clear();
            self.scanned_large = true;
            self.partial = r.cancelled;
            self.unreadable = r.unreadable;
            self.files.clear();
            self.resort();
        }
    }

    pub fn set_cleaned(&mut self, r: CleanReport) {
        self.large.retain(|f| !r.removed.contains(&f.path));
        self.files.retain(|p| !r.removed.contains(p));
        self.modules.retain(|m| !r.removed.contains(&m.path));
        self.picked_modules.retain(|p| !r.removed.contains(p));
        self.cleaning.clear();
        self.last = Some(r);
    }

    pub fn resort(&mut self) {
        let (by, desc) = self.sort;
        self.large.sort_by(|a, b| {
            let o = match by {
                Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Sort::Path => a.folder_path.to_lowercase().cmp(&b.folder_path.to_lowercase()),
                Sort::Size => a.size.cmp(&b.size),
                Sort::Modified => a.modified.cmp(&b.modified),
                Sort::Class => (a.class, a.label).cmp(&(b.class, b.label)),
            };
            if desc { o.reverse() } else { o }
        });
    }

    /// Something to clean? Windows may hide the Delivery Optimization folder even from
    /// administrators, but its own command still works.
    fn cleanable(&self, c: &cleaner::Category, elevated: bool) -> bool {
        self.picked.contains(c.id)
            && self.caches.get(c.id).is_some_and(|i| {
                i.files > 0 || (i.denied && elevated && c.kind == Kind::DeliveryOptimization)
            })
    }

    fn cache_totals(&self) -> (u64, u64) {
        self.picked.iter().filter_map(|id| self.caches.get(id)).fold((0, 0), |a, c| (a.0 + c.bytes, a.1 + c.files))
    }

    fn file_bytes(&self) -> u64 {
        self.large.iter().filter(|f| self.files.contains(&f.path)).map(|f| f.size).sum()
    }
}

fn cache_icon(id: &str) -> Icon {
    match id {
        "user-temp" | "win-temp" => Icon::Clock,
        "thumbs" => Icon::Image,
        "shader" => Icon::DeveloperBoard,
        "chrome" | "edge" | "firefox" | "operagx" => Icon::Globe,
        "wu" => Icon::ArrowDownload,
        "do" => Icon::People,
        "wer" | "dumps" => Icon::Bug,
        "prefetch" => Icon::Rocket,
        "recycle" => Icon::Recycle,
        "winold" => Icon::History,
        "docker" | "npm" | "yarn" | "pnpm" | "nuget" | "composer" | "cargo" => Icon::Box,
        "pip" | "go" | "gradle" => Icon::Braces,
        _ => Icon::Broom,
    }
}

fn show_in_explorer(path: &std::path::Path) -> std::io::Result<()> {
    let exe = crate::exec::system_dir().with_file_name("explorer.exe");
    // Explorer parses this itself; file names cannot contain quotes.
    std::process::Command::new(exe).raw_arg(format!("/select,\"{}\"", path.display())).spawn().map(drop)
}

impl App {
    pub(super) fn storage_page(&mut self, ui: &mut Ui) {
        page(ui, "storage", |ui| {
            self.disk_card(ui);
            ui.add_space(6.0);
            self.scan_controls(ui);
            self.cache_card(ui);
            self.module_card(ui);
            self.large_card(ui);
        });
    }

    fn disk_card(&mut self, ui: &mut Ui) {
        let (free, total) = self.disk;
        let used = 1.0 - free as f32 / total.max(1) as f32;
        let color = if used > 0.9 { pal().red } else if used > 0.8 { pal().amber } else { pal().accent };
        theme::panel(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(display(human(free), 27.0));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(bold("free on the Windows drive", 13.5));
                    ui.label(muted(format!("{} used of {}", human(total.saturating_sub(free)), human(total))));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.scan_button(ui));
            });
            ui.add_space(6.0);
            theme::meter(ui, used, color, 8.0);
            if let Some(l) = &self.storage.last {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    status(ui, &format!("Before: {} free", human(l.free_before)), pal().muted);
                    ui.add_space(8.0);
                    status(ui, &format!("After: {} free", human(l.free_after)), pal().green);
                });
                let mut t = format!("Last cleanup: {} files deleted, {} freed, {} skipped", l.deleted, human(l.freed), l.skipped);
                if l.recycled > 0 {
                    t += &format!(". {} files ({}) are in the Recycle Bin and still use space until you empty it", l.recycled, human(l.recycled_bytes));
                }
                para(ui, muted(t));
            }
            if let Some(l) = &self.storage.live {
                let found = if self.storage.partial && !self.storage.scanning { " (stopped early)" } else { "" };
                ui.add_space(2.0);
                ui.label(rich(format!(
                    "Scanned {} files. Found {} large files and {} of caches{found}",
                    l.files, l.large, human(l.reclaimable)
                )).size(13.0));
            }
            if !self.storage.cleaning.is_empty() {
                ui.label(rich(&self.storage.cleaning));
            }
        });
    }

    fn scan_button(&mut self, ui: &mut Ui) {
        if self.storage.scanning {
            if button(ui, Icon::Dismiss, "Cancel scan", false, true).clicked() {
                self.worker.cancel();
            }
        } else if button(ui, Icon::Search, "Scan drive", true, !self.worker.busy).clicked() {
            self.storage.scanning = true;
            self.storage.live = Some(Live::default());
            self.start(Job::ScanStorage(ScanRequest {
                min_size: Some(self.storage.threshold_mb.max(1) * MB),
                exclude: self.storage.exclude.clone(),
            }));
        }
    }

    fn scan_controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(muted("List files larger than"));
            let s = &mut self.storage;
            let mut pick = if s.custom { 0 } else { s.threshold_mb };
            theme::choice(ui, &mut pick, &[(500, "500 MB"), (1024, "1 GB"), (2048, "2 GB"), (5120, "5 GB"), (0, "Custom")]);
            s.custom = pick == 0;
            if !s.custom {
                s.threshold_mb = pick;
            }
            if s.custom {
                ui.add(egui::DragValue::new(&mut s.threshold_mb).range(10..=1_000_000).suffix(" MB"));
            }
        });
        egui::CollapsingHeader::new(rich(format!("Excluded folders ({})", self.storage.exclude.len()))).id_salt("exclude").show(ui, |ui| {
            ui.horizontal(|ui| {
                let hint = r"Full path, e.g. C:\Games";
                let r = ui.add(egui::TextEdit::singleline(&mut self.storage.exclude_input).hint_text(theme::tr(hint)).desired_width(320.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if button(ui, Icon::Add, "Exclude", false, true).clicked() || enter {
                    let p = PathBuf::from(self.storage.exclude_input.trim().trim_matches('"'));
                    if p.is_absolute() && p.is_dir() {
                        if !self.storage.exclude.contains(&p) {
                            self.storage.exclude.push(p);
                        }
                        self.storage.exclude_input.clear();
                    } else {
                        self.note("That folder does not exist. Enter its full path", pal().amber);
                    }
                }
            });
            let mut drop = None;
            for (i, p) in self.storage.exclude.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(p.display().to_string());
                    if theme::icon_button(ui, Icon::Dismiss, "Remove", true).clicked() {
                        drop = Some(i);
                    }
                });
            }
            if let Some(i) = drop {
                self.storage.exclude.remove(i);
            }
        });
    }

    fn cache_card(&mut self, ui: &mut Ui) {
        section(ui, "Caches & junk");
        self.cache_rows(ui, false);
        section(ui, "Developer caches");
        self.cache_rows(ui, true);
        ui.add_space(4.0);
        self.clean_row(ui);
    }

    fn cache_rows(&mut self, ui: &mut Ui, dev: bool) {
        // Tools that are not on this PC only add noise.
        let shown: Vec<_> = CATEGORIES.iter().filter(|c| c.dev == dev && (!dev || self.storage.caches.get(c.id).is_none_or(|i| i.files > 0 || i.denied))).collect();
        if shown.is_empty() {
            theme::panel(ui, |ui| ui.label(muted("No developer caches on this PC.")));
            return;
        }
        theme::list(ui, |ui| {
            for c in shown {
                let info = self.storage.caches.get(c.id).copied();
                let old = c.kind == Kind::WindowsOld;
                if old && info.is_none_or(|i| i.files == 0 && !i.denied) {
                    continue;
                }
                theme::row(ui, cache_icon(c.id), if old { 290.0 } else { 180.0 }, |ui| {
                    ui.label(bold(c.name, 14.0));
                    para(ui, muted(c.note));
                }, |ui| {
                    if old {
                        // Windows' own tool shows what goes and asks before removing anything.
                        if button(ui, Icon::Broom, "Open Windows cleanup", false, true).clicked()
                            && let Err(e) = std::process::Command::new(crate::exec::sys32("cleanmgr.exe")).spawn()
                        {
                            self.note(format!("Cannot open Disk Cleanup: {e}. Use Settings > System > Storage"), pal().red);
                        }
                    } else {
                        let mut on = self.storage.picked.contains(c.id);
                        if toggle(ui, &mut on, c.name).changed() {
                            if on { self.storage.picked.insert(c.id); } else { self.storage.picked.remove(c.id); }
                        }
                        ui.add_space(4.0);
                    }
                    match info {
                        None => { ui.label(muted("Not scanned")); }
                        Some(i) if i.denied && c.kind == Kind::Docker => { ui.label(muted("Not running")); }
                        Some(i) if i.denied && i.bytes == 0 => { ui.label(muted(if self.env.elevated { "Size unknown" } else { "Needs administrator" })); }
                        Some(i) => { ui.label(if i.bytes == 0 { muted("Empty") } else { bold(human(i.bytes), 14.0) }); }
                    }
                });
            }
        });
    }

    fn clean_row(&mut self, ui: &mut Ui) {
        let scanned = !self.storage.caches.is_empty();
        let (bytes, files) = self.storage.cache_totals();
        ui.horizontal(|ui| {
            let elevated = self.env.elevated;
            let ready = !self.worker.busy && CATEGORIES.iter().any(|c| self.storage.cleanable(c, elevated));
            if button(ui, Icon::Broom, "Clean selected...", ready, ready).clicked() {
                let caches = CATEGORIES.iter().filter(|c| self.storage.cleanable(c, elevated));
                self.storage.review = Some(Review {
                    req: CleanRequest { caches: caches.collect(), permanent: true, ..Default::default() },
                    bytes,
                    count: files,
                    room: 0,
                    accepted: false,
                });
            }
            ui.label(if scanned { rich(format!("{} in {files} files", human(bytes))) } else { muted("Scan the drive first to see sizes") });
        });
    }

    fn module_card(&mut self, ui: &mut Ui) {
        if !self.storage.scanned_large {
            return;
        }
        section(ui, "node_modules folders");
        if self.storage.modules.is_empty() {
            theme::panel(ui, |ui| ui.label(muted("No project with node_modules was found.")));
            return;
        }
        const OLD: std::time::Duration = std::time::Duration::from_secs(90 * 24 * 3600);
        let old = |m: &Module| m.used.and_then(|t| t.elapsed().ok()).is_some_and(|a| a > OLD);
        para(ui, muted("Downloaded packages of your projects. Delete them for projects you do not work on now; npm install brings them back. The project itself is not touched."));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let n = self.storage.modules.iter().filter(|m| old(m)).count();
            if button(ui, Icon::Clock, &format!("Select unused for 90 days ({n})"), false, n > 0).clicked() {
                self.storage.picked_modules = self.storage.modules.iter().filter(|m| old(m)).map(|m| m.path.clone()).collect();
            }
            if !self.storage.picked_modules.is_empty() && button_as(ui, Icon::Dismiss, "Select none", Look::Quiet, true).clicked() {
                self.storage.picked_modules.clear();
            }
        });
        ui.add_space(4.0);
        theme::list(ui, |ui| {
            let s = &mut self.storage;
            for m in s.modules.iter().take(100) {
                theme::row(ui, Icon::Folder, 150.0, |ui| {
                    ui.add(egui::Label::new(theme::name(&m.project, 13.5)).truncate());
                    if let Some(t) = m.used {
                        ui.label(muted(format!("Project last changed {}", sysinfo::format_time(t))));
                    }
                }, |ui| {
                    let mut on = s.picked_modules.contains(&m.path);
                    if toggle(ui, &mut on, &m.project).changed() {
                        if on { s.picked_modules.insert(m.path.clone()); } else { s.picked_modules.remove(&m.path); }
                    }
                    ui.add_space(4.0);
                    ui.label(bold(human(m.size), 14.0));
                });
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let picked: Vec<_> = self.storage.modules.iter().filter(|m| self.storage.picked_modules.contains(&m.path)).collect();
            let bytes = picked.iter().map(|m| m.size).sum();
            let n = picked.len();
            let modules = picked.iter().map(|m| m.path.clone()).collect();
            if button_as(ui, Icon::Delete, "Delete selected folders...", if n > 0 { Look::Danger } else { Look::Plain }, n > 0 && !self.worker.busy).clicked() {
                self.storage.review = Some(Review {
                    req: CleanRequest { modules, permanent: true, ..Default::default() },
                    bytes,
                    count: n as u64,
                    room: 0,
                    accepted: false,
                });
            }
            ui.label(rich(format!("{n} selected, {}", human(bytes))));
        });
    }

    fn large_card(&mut self, ui: &mut Ui) {
        section(ui, "Large files");
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if self.storage.large.is_empty() {
                if self.storage.scanned_large {
                    theme::empty(ui, Icon::CheckmarkCircle, "No large files", "Nothing above this size was found.");
                } else {
                    theme::empty(ui, Icon::HardDrive, "Not scanned yet", "Scan the drive to list its largest files. Online-only cloud files are left out because they use no space here.");
                }
                return;
            }
            ui.horizontal(|ui| {
                if button(ui, Icon::Checkmark, "Select all", false, true).tip("Everything except locked files").clicked() {
                    let open = self.storage.large.iter().filter(|f| f.class != Class::Protected);
                    self.storage.files = open.map(|f| f.path.clone()).collect();
                }
                if button_as(ui, Icon::Dismiss, "Deselect all", Look::Quiet, true).clicked() {
                    self.storage.files.clear();
                }
                let mode_color = if self.storage.permanent { pal().red } else { theme::pal().text };
                ui.checkbox(&mut self.storage.permanent, rich("Delete permanently (Shift+Delete)").color(mode_color))
                    .tip("Off: files go to the Recycle Bin and can be restored");
            });
            if self.storage.unreadable > 0 {
                ui.label(muted(format!("{} folders could not be read.", self.storage.unreadable)));
            }
            self.large_table(ui);
            ui.separator();
            ui.horizontal(|ui| {
                let n = self.storage.files.len();
                let label = if self.storage.permanent { "Delete selected permanently..." } else { "Move selected to Recycle Bin..." };
                let look = if n == 0 { Look::Plain } else if self.storage.permanent { Look::Danger } else { Look::Primary };
                if button_as(ui, Icon::Delete, label, look, n > 0 && !self.worker.busy).clicked() {
                    let files: Vec<_> = self.storage.large.iter().filter(|f| self.storage.files.contains(&f.path)).cloned().collect();
                    self.storage.review = Some(Review {
                        bytes: self.storage.file_bytes(),
                        count: files.len() as u64,
                        room: cleaner::recycle_room(&self.env),
                        req: CleanRequest { files, permanent: self.storage.permanent, ..Default::default() },
                        accepted: false,
                    });
                }
                ui.label(rich(format!("{n} selected, {}", human(self.storage.file_bytes()))));
            });
        });
    }

    fn large_table(&mut self, ui: &mut Ui) {
        let mut sort = self.storage.sort;
        let mut toast = None;
        let s = &mut self.storage;
        let rows = s.large.len();
        let height = (rows as f32 * (38.0 + ui.spacing().item_spacing.y)).clamp(64.0, 380.0);
        ui.push_id("large-table", |ui| {
            TableBuilder::new(ui)
                .striped(true)
                .auto_shrink([false, true])
                .min_scrolled_height(height)
                .max_scroll_height(height)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(28.0))
                .column(Column::initial(190.0).at_least(80.0).resizable(true).clip(true))
                .column(Column::remainder().at_least(100.0).clip(true))
                .column(Column::exact(78.0))
                .column(Column::exact(122.0))
                .column(Column::exact(150.0))
                .column(Column::exact(72.0))
                .header(32.0, |mut h| {
                    h.col(|_| {});
                    for (by, label) in [(Sort::Name, "File name"), (Sort::Path, "Full path"), (Sort::Size, "Size"), (Sort::Modified, "Last modified"), (Sort::Class, "Category")] {
                        h.col(|ui| {
                            let active = sort.0 == by;
                            let r = ui.add(egui::Label::new(bold(label, 13.0).color(if active { pal().accent } else { pal().muted })).selectable(false).sense(Sense::click()));
                            if active {
                                ui.label(icon(if sort.1 { Icon::ChevronDown } else { Icon::ChevronUp }, 13.0, pal().accent));
                            }
                            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                // Sizes and dates start with the largest and newest.
                                sort = (by, if active { !sort.1 } else { matches!(by, Sort::Size | Sort::Modified) });
                            }
                        });
                    }
                    h.col(|_| {});
                })
                .body(|body| {
                    body.rows(38.0, rows, |mut row| {
                        let f = &s.large[row.index()];
                        row.col(|ui| {
                            if f.class == Class::Protected {
                                ui.add_space(3.0);
                                ui.label(icon(Icon::LockClosed, 16.0, pal().muted)).tip("Locked: Windows or an installed app needs this file");
                                return;
                            }
                            let mut on = s.files.contains(&f.path);
                            let r = ui.checkbox(&mut on, "");
                            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, format!("Select {}", f.name)));
                            if r.changed() {
                                if on { s.files.insert(f.path.clone()); } else { s.files.remove(&f.path); }
                            }
                        });
                        row.col(|ui| { ui.add(egui::Label::new(f.name.as_str()).truncate()); });
                        row.col(|ui| { ui.add(egui::Label::new(muted(f.folder_path.as_str())).truncate()); });
                        row.col(|ui| { ui.label(human(f.size)); });
                        row.col(|ui| { ui.label(muted(f.modified.map(sysinfo::format_time).unwrap_or_default())); });
                        row.col(|ui| match f.class {
                            Class::Protected => { status(ui, f.label, pal().red).tip("Protected / System"); }
                            Class::Caution => { status(ui, f.label, pal().amber).tip("Used by a program or synced. Check before deleting"); }
                            Class::Personal => { status(ui, f.label, pal().green); }
                        });
                        row.col(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if theme::icon_button(ui, Icon::FolderOpen, "Open in Explorer", true).clicked() && let Err(e) = show_in_explorer(&f.path) {
                                toast = Some((format!("Cannot open Explorer: {e}"), pal().red));
                            }
                            if theme::icon_button(ui, Icon::Copy, "Copy path", true).clicked() {
                                ui.ctx().copy_text(f.folder_path.clone());
                                toast = Some(("Path copied".into(), pal().green));
                            }
                        });
                    });
                });
        });
        if sort != s.sort {
            s.sort = sort;
            s.resort();
        }
        if let Some((t, c)) = toast {
            self.note(t, c);
        }
    }

    pub(super) fn clean_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.storage.review.take() else { return };
        let files = !r.req.files.is_empty();
        let folders = !r.req.modules.is_empty();
        let recycle = files && !r.req.permanent;
        let bin = r.req.caches.iter().any(|c| c.kind == Kind::RecycleBin);
        let caution = r.req.files.iter().filter(|f| f.class == Class::Caution).count();
        let consent = bin || folders || caution > 0 || (files && r.req.permanent);
        let mut keep = true;
        let height = ctx.content_rect().height();
        let resp = egui::Modal::new(egui::Id::unique("clean")).frame(theme::dialog()).show(ctx, |ui| {
            ui.set_width(620.0);
            if recycle {
                theme::dialog_head(ui, Icon::Recycle, pal().accent, "Move to the Recycle Bin?", "You can restore these files until the bin is emptied.");
            } else {
                theme::dialog_head(ui, Icon::Delete, pal().red, "Delete permanently?", "This cannot be undone.");
            }
            egui::Grid::new("clean-summary").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                for (k, v) in [
                    (if folders { "Folders" } else { "Files" }, r.count.to_string()),
                    (if recycle { "Size" } else { "Space to be freed" }, format!("{} ({} bytes)", human(r.bytes), r.bytes)),
                    ("Mode", if recycle { "Recycle Bin (can be restored)" } else { "Permanent (cannot be undone)" }.to_owned()),
                ] {
                    ui.label(muted(k));
                    ui.label(rich(v));
                    ui.end_row();
                }
            });
            egui::ScrollArea::vertical().max_height((height - 540.0).max(80.0)).auto_shrink([false, true]).show(ui, |ui| {
                for c in &r.req.caches {
                    let b = self.storage.caches.get(c.id).map_or(0, |i| i.bytes);
                    ui.label(muted(format!("{}  {}", human(b), c.name)));
                }
                for m in &r.req.modules {
                    ui.add(egui::Label::new(muted(m.to_string_lossy())).wrap());
                }
                for f in &r.req.files {
                    ui.add(egui::Label::new(muted(format!("{}  {}", human(f.size), f.folder_path))).wrap());
                }
            });
            if recycle {
                ui.add(egui::Label::new(muted("Space is freed only when you empty the Recycle Bin.")).wrap());
                if r.bytes > r.room {
                    notice(ui, Icon::Warning, pal().amber, &format!(
                        "The Recycle Bin has room for {} more. Windows removes its oldest items for good to make space, and files over its limit are skipped.", human(r.room)
                    ));
                }
            } else if folders {
                ui.add(egui::Label::new(muted("Run npm install in a project to get its packages back. Stop its development server first.")).wrap());
            } else if !files {
                ui.add(egui::Label::new(muted("Caches are deleted directly, because moving them to the Recycle Bin would free nothing. Files in use are skipped.")).wrap());
            }
            if caution > 0 {
                notice(ui, Icon::Warning, pal().amber, &format!("Files used by a program, virtual machine or synced folder: {caution}. Deleting them can break it or remove the online copy."));
            }
            if consent {
                ui.checkbox(&mut r.accepted, rich(if recycle { "I have checked these files" } else { "I understand this cannot be undone" }).color(pal().red));
            }
            theme::dialog_foot(ui, |ui| {
                let label = match (self.env.elevated, recycle) {
                    (false, _) => "Delete (needs administrator)",
                    (true, true) => "Move to Recycle Bin",
                    (true, false) => "Delete now",
                };
                if button_as(ui, Icon::Delete, label, if recycle { Look::Primary } else { Look::Danger }, self.can_change() && (r.accepted || !consent)).clicked() {
                    self.console = true;
                    self.start(Job::Clean(r.req.clone()));
                    keep = false;
                }
                if button(ui, Icon::Dismiss, "Cancel", false, true).clicked() {
                    keep = false;
                }
            });
        });
        if keep && !resp.should_close() {
            self.storage.review = Some(r);
        }
    }
}
