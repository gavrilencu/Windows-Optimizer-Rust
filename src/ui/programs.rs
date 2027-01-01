//! Programs on Disks: find programs on any drive and make this Windows know them.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use super::theme::{self, Icon, Look, Tip, bold, button, button_as, icon_button, muted, notice, pal, para, rich};
use super::{App, Confirm, page};
use crate::cleaner::human;
use crate::programs::{self, Drive, Found, ICON, Kind, Known, Program, Progress, State};
use crate::worker::Job;

pub(super) const UNDO: &str = "apps-";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Show {
    New,
    Known,
    All,
}

pub(super) struct Row {
    pub program: Program,
    pub state: State,
    icon: Option<egui::TextureHandle>,
}

pub(super) struct Programs {
    /// Read in the background: a sleeping hard disk takes seconds to answer.
    pub drives: Option<Arc<OnceLock<Vec<Drive>>>>,
    defaults: bool,
    pub picked_drives: HashSet<PathBuf>,
    pub rows: Vec<Row>,
    pub picked: HashSet<usize>,
    pub search: String,
    pub show: Show,
    pub kind: Option<Kind>,
    pub to_path: bool,
    pub to_start: bool,
    pub live: Option<Progress>,
    pub scanning: bool,
    scanned: bool,
    partial: bool,
}

impl Default for Programs {
    fn default() -> Self {
        Self {
            drives: None,
            defaults: false,
            picked_drives: HashSet::new(),
            rows: Vec::new(),
            picked: HashSet::new(),
            search: String::new(),
            show: Show::New,
            kind: None,
            to_path: true,
            to_start: true,
            live: None,
            scanning: false,
            scanned: false,
            partial: false,
        }
    }
}

impl Programs {
    pub fn set(&mut self, f: Found, env: &crate::sysinfo::Env) {
        self.rows = f.list.into_iter().map(|program| Row { program, state: State::default(), icon: None }).collect();
        self.picked.clear();
        self.scanned = true;
        self.partial = f.cancelled;
        self.refresh(env);
    }

    /// Check again what Windows knows, after a change.
    pub fn refresh(&mut self, env: &crate::sysinfo::Env) {
        if !self.rows.is_empty() {
            let known = Known::read(env);
            for r in &mut self.rows {
                r.state = known.state(&r.program);
            }
        }
    }

    fn load_drives(&mut self, ctx: &egui::Context) {
        let slot = self.drives.get_or_insert_with(|| {
            let slot = Arc::new(OnceLock::new());
            let (out, ctx) = (slot.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = out.set(programs::drives());
                ctx.request_repaint();
            });
            slot
        });
        if let Some(d) = slot.get().filter(|_| !self.defaults) {
            self.defaults = true;
            self.picked_drives = d.iter().filter(|d| d.fixed && !d.windows).map(|d| d.root.clone()).collect();
        }
    }

    fn shown(&self) -> Vec<usize> {
        let q = self.search.trim().to_lowercase();
        let fits = |r: &Row| {
            let p = &r.program;
            (match self.show {
                Show::New => !r.state.known(),
                Show::Known => r.state.known(),
                Show::All => true,
            }) && self.kind.is_none_or(|k| k == p.kind)
                && (q.is_empty() || [&p.name, &p.publisher].iter().any(|t| t.to_lowercase().contains(&q)) || p.exe.to_string_lossy().to_lowercase().contains(&q))
        };
        (0..self.rows.len()).filter(|i| fits(&self.rows[*i])).collect()
    }
}

fn kind_label(k: Kind) -> (&'static str, Icon) {
    match k {
        Kind::Program => ("Program", Icon::Window),
        Kind::Game => ("Game", Icon::Games),
        Kind::Tool => ("For the terminal", Icon::WindowConsole),
    }
}

fn check_box(ui: &Ui, at: egui::Pos2, on: bool, hot: bool) {
    let r = Rect::from_center_size(at, Vec2::splat(18.0));
    let edge = if on { pal().fill } else if hot { pal().edge_hot } else { pal().edge };
    ui.painter().rect(r, CornerRadius::same(4), if on { pal().fill } else { Color32::TRANSPARENT }, Stroke::new(1.0, edge), StrokeKind::Inside);
    if on {
        theme::paint_icon(ui.painter(), at, Icon::Checkmark, 14.0, Color32::WHITE, true);
    }
}

impl App {
    pub(super) fn programs_page(&mut self, ui: &mut Ui) {
        self.programs.load_drives(ui.ctx());
        page(ui, "programs", |ui| {
            self.drive_cards(ui);
            self.find_row(ui);
            let undo = self.pending(UNDO);
            if undo > 0 {
                ui.add_space(8.0);
                theme::notice_with(ui, Icon::CheckmarkCircle, pal().green, "Programs were added to this Windows from here.", 130.0, |ui| {
                    if button(ui, Icon::ArrowUndo, "Undo all", false, self.can_change()).clicked() {
                        self.confirm = Some(Confirm::UndoGroup(UNDO, "PATH and the Start menu entries added from this page"));
                    }
                });
            }
            if self.programs.rows.is_empty() {
                ui.add_space(10.0);
                let p = &self.programs;
                let (title, text) = if p.scanning {
                    ("Looking for programs", "Large hard disks can take a few minutes. You can stop at any time.")
                } else if p.scanned {
                    ("No programs found", "Choose another drive and scan again.")
                } else {
                    ("Bring your programs back after a new Windows", "Choose the drives, scan them, tick your programs, and WinForge adds them to PATH and the Start menu.")
                };
                theme::panel(ui, |ui| theme::empty(ui, Icon::FolderOpen, title, text));
            } else {
                self.program_list(ui);
            }
            ui.add_space(10.0);
            notice(ui, Icon::Info, pal().accent, "Portable programs, tools and most games work straight away. A program that needs its own drivers, services or registry entries must be installed again, into the same folder. WinForge never starts or changes the programs it finds.");
        });
    }

    fn drive_cards(&mut self, ui: &mut Ui) {
        let Some(drives) = self.programs.drives.as_ref().and_then(|d| d.get().cloned()) else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(muted("Reading the drives"));
            });
            return;
        };
        let columns = ((ui.available_width() / 190.0) as usize).clamp(1, 4).min(drives.len().max(1));
        let (p, idle) = (&mut self.programs, !self.worker.busy);
        theme::cells(ui, columns, drives.len(), 88.0, |i, ui, rect| {
            let d = &drives[i];
            let on = p.picked_drives.contains(&d.root);
            let letter = d.root.to_string_lossy().trim_end_matches('\\').to_owned();
            let r = ui.interact(rect, ui.scope_id().with(("drive", i)), if idle { Sense::click() } else { Sense::hover() });
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, idle, on, format!("{} {letter}", theme::tr("Drive"))));
            let hot = idle && (r.hovered() || r.has_focus());
            if on || hot {
                let edge = if on { pal().accent } else { pal().edge_hot };
                ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, edge), StrokeKind::Inside);
            }
            check_box(ui, pos2(rect.right() - 24.0, rect.top() + 25.0), on, hot);
            ui.horizontal(|ui| {
                ui.label(theme::icon(Icon::HardDrive, 20.0, if on { pal().accent } else { pal().muted }));
                let width = ui.available_width() - 30.0;
                let title = match (d.windows, d.label.as_str()) {
                    (true, _) => format!("{letter}  Windows"),
                    (_, "") => letter.clone(),
                    (_, l) => format!("{letter}  {l}"),
                };
                ui.allocate_ui(vec2(width, 20.0), |ui| ui.add(egui::Label::new(theme::name(title, 14.5)).truncate().selectable(false)));
            });
            ui.add_space(1.0);
            let text = format!("{} free of {}", human(d.free), human(d.total));
            ui.add(egui::Label::new(muted(text)).truncate().selectable(false));
            let used = 1.0 - d.free as f32 / d.total as f32;
            theme::meter(ui, used, if used > 0.9 { pal().red } else { pal().accent }, 5.0);
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !p.picked_drives.remove(&d.root) {
                p.picked_drives.insert(d.root.clone());
            }
        });
    }

    fn find_row(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if self.programs.scanning {
                if button(ui, Icon::Dismiss, "Cancel scan", false, true).clicked() {
                    self.worker.cancel();
                }
            } else {
                let ready = !self.worker.busy && !self.programs.picked_drives.is_empty();
                if button(ui, Icon::Search, "Find programs", true, ready).clicked() {
                    let mut roots: Vec<PathBuf> = self.programs.picked_drives.iter().cloned().collect();
                    roots.sort();
                    let p = &mut self.programs;
                    p.rows.clear();
                    p.picked.clear();
                    p.scanning = true;
                    p.live = Some(Progress::default());
                    self.start(Job::FindPrograms(roots));
                }
                if icon_button(ui, Icon::ArrowSync, "Read the drives again", !self.worker.busy).clicked() {
                    self.programs.drives = None;
                    self.programs.defaults = false;
                }
            }
            if let Some(l) = self.programs.live {
                if self.programs.scanning {
                    ui.spinner();
                }
                let early = if self.programs.partial && !self.programs.scanning { " (stopped early)" } else { "" };
                ui.label(rich(format!("Looked in {} folders, found {} programs{early}", l.folders, l.programs)).size(13.0).color(pal().muted));
            }
        });
    }

    fn program_list(&mut self, ui: &mut Ui) {
        ui.add_space(12.0);
        let p = &mut self.programs;
        let known = p.rows.iter().filter(|r| r.state.known()).count();
        ui.horizontal_wrapped(|ui| {
            let labels = [format!("Not known to Windows ({})", p.rows.len() - known), format!("Already known ({known})"), format!("All ({})", p.rows.len())];
            theme::choice(ui, &mut p.show, &[(Show::New, labels[0].as_str()), (Show::Known, &labels[1]), (Show::All, &labels[2])]);
            theme::choice(ui, &mut p.kind, &[(None, "Everything"), (Some(Kind::Program), "Programs"), (Some(Kind::Game), "Games"), (Some(Kind::Tool), "Tools")]);
        });
        ui.add_space(4.0);
        let shown = ui.horizontal(|ui| {
            theme::search(ui, &mut p.search, "Search by name or folder", 280.0);
            let shown = p.shown();
            let all = !shown.is_empty() && shown.iter().all(|i| p.picked.contains(i));
            if button_as(ui, Icon::CheckmarkCircle, "Select all", Look::Plain, !all && !shown.is_empty()).clicked() {
                p.picked.extend(&shown);
            }
            if button_as(ui, Icon::Dismiss, "Clear", Look::Quiet, !p.picked.is_empty()).clicked() {
                p.picked.clear();
            }
            shown
        }).inner;
        ui.add_space(6.0);
        let mut open = None;
        theme::list(ui, |ui| {
            if shown.is_empty() {
                theme::empty(ui, Icon::Search, "Nothing here", "Change the filter or the search.");
            }
            for (n, &i) in shown.iter().enumerate() {
                let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::click());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                if p.program_row(ui, rect, &r, i, n > 0) {
                    open = Some(p.rows[i].program.exe.parent().unwrap_or(&p.rows[i].program.folder).to_owned());
                }
                if r.clicked() && !p.picked.remove(&i) {
                    p.picked.insert(i);
                }
            }
        });
        if let Some(f) = open {
            self.open_folder(f);
        }
    }

    /// Bottom bar: where the ticked programs go.
    pub(super) fn programs_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let n = self.programs.picked.len();
            if n == 0 {
                ui.label(rich("Tick the programs that Windows should know.").color(pal().muted));
            } else {
                ui.label(bold(format!("{n} selected"), 14.5));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let p = &mut self.programs;
                let any = p.to_path || p.to_start;
                let ready = n > 0 && any && self.env.elevated && !self.worker.busy;
                let add = button(ui, Icon::Add, "Add to Windows", true, ready);
                let add = if self.env.elevated { add } else { add.tip("Restart as admin first") };
                ui.add_space(6.0);
                ui.label(rich("Start menu")).tip("Adds the program to the Start menu and search, and lets you start it with Win+R. Tools for the terminal are left out.");
                theme::toggle(ui, &mut p.to_start, "Add to the Start menu");
                ui.add_space(6.0);
                ui.label(rich("PATH")).tip("Lets you start the program by name in a terminal. Folders go at the end of your own PATH, so nothing that works today changes.");
                theme::toggle(ui, &mut p.to_path, "Add to PATH");
                if add.clicked() {
                    self.add_programs();
                }
            });
        });
    }

    fn add_programs(&mut self) {
        let p = &mut self.programs;
        let mut picked: Vec<usize> = p.picked.iter().copied().collect();
        picked.sort_unstable();
        let list: Vec<&Program> = picked.iter().map(|i| &p.rows[*i].program).collect();
        match programs::items(&list, p.to_path, p.to_start, &self.env) {
            Ok(items) if items.is_empty() => self.note("Nothing to add: these programs are there already, or are single files in Downloads or on the desktop, which do not belong in PATH", pal().green),
            Ok(items) => {
                p.picked.clear();
                self.start(Job::Quick { items, restore_point: false });
            }
            Err(e) => self.note(e, pal().red),
        }
    }
}

impl Programs {
    /// Returns whether the folder should be opened.
    fn program_row(&mut self, ui: &mut Ui, rect: Rect, r: &egui::Response, i: usize, line: bool) -> bool {
        let on = self.picked.contains(&i);
        let row = &mut self.rows[i];
        let (p, state) = (&row.program, row.state);
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, &p.name));
        let hot = r.hovered() || r.has_focus();
        if on || hot {
            ui.painter().rect_filled(rect.shrink(1.0), CornerRadius::same(6), if on { pal().accent.gamma_multiply(0.10) } else { pal().raised.gamma_multiply(0.5) });
        }
        if line {
            ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, pal().border));
        }
        let y = rect.center().y;
        check_box(ui, pos2(rect.left() + 25.0, y), on, hot);
        let (label, glyph) = kind_label(p.kind);
        let art = Rect::from_center_size(pos2(rect.left() + 62.0, y), Vec2::splat(32.0));
        if row.icon.is_none() {
            row.icon = p.icon.as_ref().map(|px| {
                let img = egui::ColorImage::from_rgba_unmultiplied([ICON, ICON], px);
                ui.ctx().load_texture("program", img, egui::TextureOptions::LINEAR)
            });
        }
        match &row.icon {
            Some(t) => { ui.painter().image(t.id(), art, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE); }
            None => theme::paint_icon(ui.painter(), art.center(), glyph, 24.0, pal().muted, false),
        }

        let wide = rect.width() > 760.0;
        let trail = if wide { 210.0 } else { 52.0 };
        let text = Rect::from_min_max(pos2(rect.left() + 90.0, rect.top() + 10.0), pos2(rect.right() - trail, rect.bottom()));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(text).layout(Layout::top_down(Align::Min)));
        c.spacing_mut().item_spacing = vec2(10.0, 2.0);
        c.spacing_mut().interact_size.y = 18.0;
        c.horizontal(|ui| {
            let marks: Vec<&str> = [(state.installed, "Installed"), (state.path, "In PATH"), (state.start, "In Start")].iter().filter(|m| m.0).map(|m| m.1).collect();
            let room = ui.available_width() - 92.0 * marks.len() as f32;
            ui.scope(|ui| {
                ui.set_max_width(room.max(60.0));
                ui.add(egui::Label::new(theme::name(p.name.as_str(), 14.5)).truncate().selectable(false));
            });
            for m in marks {
                theme::status(ui, m, pal().green);
            }
        });
        let path = egui::RichText::new(p.exe.to_string_lossy()).size(12.5).color(pal().muted);
        c.add(egui::Label::new(path).truncate().selectable(false));

        if wide {
            let area = Rect::from_min_max(pos2(rect.right() - 200.0, rect.top() + 12.0), pos2(rect.right() - 56.0, rect.bottom()));
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Max)));
            c.spacing_mut().item_spacing.y = 3.0;
            c.add(egui::Label::new(rich(label).size(12.5)).selectable(false));
            let more = if p.more > 0 { format!("and {} other commands", p.more) } else { String::new() };
            let second = if p.kind == Kind::Tool && p.more > 0 { theme::tr(&more).into_owned() } else { p.version.clone() };
            c.add(egui::Label::new(egui::RichText::new(second).size(12.0).color(pal().muted)).truncate().selectable(false));
        }
        r.clone().on_hover_ui(|ui| {
            ui.set_max_width(520.0);
            ui.label(theme::name(p.name.as_str(), 14.0));
            if !p.publisher.is_empty() {
                ui.label(muted(format!("Publisher: {}", p.publisher)));
            }
            if !p.dirs.is_empty() {
                para(ui, rich(format!("For PATH: {}", p.dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join("; "))).size(12.5));
            }
            for (name, dir) in &p.vars {
                para(ui, rich(format!("Also sets {name} = {}", dir.display())).size(12.5));
            }
        });
        let at = Rect::from_center_size(pos2(rect.right() - 30.0, y), Vec2::splat(30.0));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(at).id_salt(("open", i)));
        icon_button(&mut c, Icon::FolderOpen, "Open folder", true).clicked()
    }
}
