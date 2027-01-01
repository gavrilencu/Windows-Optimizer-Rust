//! Background jobs. The UI thread never blocks: it sends a `Job` and drains `Event`s.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui;
use serde::Serialize;

use crate::backup::{self, Session, Snapshot};
use crate::cleaner::{self, CleanReport, CleanRequest, Live, ScanRequest, ScanResult};
use crate::devenv::{self, DevInfo};
use crate::exec;
use crate::installer::{self, Action, Installed, Outcome};
use crate::net_bench::{self, BenchRun, DnsResult, Target};
use crate::performance::{self, PerfInfo};
use crate::ports::{self, Listener};
use crate::programs;
use crate::sysinfo::{self, Env};
use crate::style;
use crate::walls::{self, Photo};
use crate::tweaks::{self, AppxMap, Change, Risk, State, Step, Tweak, appx::AppxApp};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
    Output,
}

#[derive(Clone, Serialize)]
pub struct LogLine {
    pub time: String,
    pub level: Level,
    pub text: String,
}

/// What the user ticked.
#[derive(Clone, Default)]
pub struct Selection {
    pub tweaks: Vec<&'static Tweak>,
    pub apps: Vec<&'static AppxApp>,
    pub all_users: bool,
}

pub struct PlanItem {
    pub title: String,
    pub risk: Risk,
    pub warning: &'static str,
    pub reboot: bool,
    pub changes: Vec<Change>,
}

#[derive(Default)]
pub struct Scan {
    pub states: HashMap<&'static str, State>,
    pub appx: AppxMap,
    pub winget: Option<(PathBuf, String)>,
    pub restore_point: Option<String>,
    pub vbs: String,
}

#[derive(Clone, PartialEq, Eq)]
pub enum PkgStatus {
    Queued,
    Running,
    Done(String),
    Failed(String),
}

/// A small group of changes applied straight from a page.
#[derive(Clone)]
pub struct QuickItem {
    pub id: String,
    pub title: String,
    pub steps: Vec<Step>,
    pub reboot: bool,
}

pub enum Job {
    Scan,
    Plan(Selection),
    Apply { sel: Selection, restore_point: bool },
    RestorePoint,
    Undo { snap: Snapshot, only: Option<String> },
    Packages(Action, Vec<String>),
    ScanDev,
    /// Look for programs on these drives.
    FindPrograms(Vec<PathBuf>),
    StopPort(Listener),
    /// Not stored anywhere, and never logged with its passphrase.
    SshKey { name: String, comment: String, passphrase: String },
    RepairWinget,
    ResetSources,
    ScanPerf,
    /// Apply now, with a snapshot; a restore point too if asked.
    Quick { items: Vec<QuickItem>, restore_point: bool },
    /// Index in `style::THEMES`.
    Theme { theme: usize, wallpaper: bool },
    /// Download a picture and put it on the desktop, with a matching accent colour if given.
    Photo { photo: Photo, accent: Option<style::Rgb> },
    RestartExplorer,
    /// Undo everything whose id starts with this, across all snapshots, newest first.
    UndoGroup { prefix: String, reboot: bool },
    Bench { targets: Vec<Target>, samples: u32 },
    DnsBench(Option<std::net::IpAddr>),
    FlushDns,
    WinsockReset,
    ScanStorage(ScanRequest),
    Clean(CleanRequest),
}

pub enum Event {
    Log(LogLine),
    Progress(String, f32),
    Scan(Box<Scan>),
    Plan(Vec<PlanItem>, Selection),
    Package(String, PkgStatus),
    /// `None` if winget could not tell.
    Installed(Option<Installed>),
    Dev(Box<DevInfo>),
    Perf(Box<PerfInfo>),
    States(Vec<(&'static str, State)>),
    Bench(BenchRun),
    Dns(Vec<DnsResult>),
    RebootNeeded,
    StorageLive(Live),
    ProgramsLive(programs::Progress),
    Programs(programs::Found),
    StorageScan(ScanResult),
    /// Running totals of a cleanup.
    Cleaning(String),
    Cleaned(CleanReport),
    Done(Result<String, String>),
}

pub struct Worker {
    env: Arc<Env>,
    ctx: egui::Context,
    tx: Sender<Event>,
    pub rx: Receiver<Event>,
    pub busy: bool,
    cancel: Arc<AtomicBool>,
}

pub struct Sink {
    tx: Sender<Event>,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
    file: Option<std::fs::File>,
}

impl Sink {
    pub fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        self.ctx.request_repaint();
    }
    pub fn log(&mut self, level: Level, text: impl Into<String>) {
        let line = LogLine { time: sysinfo::timestamp(), level, text: text.into() };
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "{} [{level:?}] {}", line.time, line.text);
        }
        self.send(Event::Log(line));
    }
    pub fn progress(&self, label: impl Into<String>, done: usize, total: usize) {
        self.send(Event::Progress(label.into(), done as f32 / total.max(1) as f32));
    }
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    #[cfg(test)]
    pub fn for_test() -> Self {
        Self { tx: channel().0, ctx: egui::Context::default(), cancel: Arc::default(), file: None }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Worker {
    pub fn new(env: Arc<Env>, ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Self { env, ctx, tx, rx, busy: false, cancel: Arc::default() }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Start a job. Only one runs at a time.
    pub fn start(&mut self, job: Job, winget: Option<PathBuf>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.cancel.store(false, Ordering::Relaxed);
        let env = self.env.clone();
        let mut sink = Sink {
            tx: self.tx.clone(),
            ctx: self.ctx.clone(),
            cancel: self.cancel.clone(),
            file: None,
        };
        std::thread::spawn(move || {
            if env.elevated {
                let day = &sysinfo::stamp_id()[..8];
                let path = backup::data_dir().join("logs").join(format!("{day}.log"));
                sink.file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(job, &env, winget.as_deref(), &mut sink)
            }))
            .unwrap_or_else(|_| Err("internal error; the job stopped early".into()));
            match &result {
                Ok(m) if !m.is_empty() => sink.log(Level::Ok, m.clone()),
                Err(e) => sink.log(Level::Error, e.clone()),
                _ => {}
            }
            sink.send(Event::Done(result));
        });
    }
}

fn run(job: Job, env: &Env, winget: Option<&Path>, s: &mut Sink) -> Result<String, String> {
    let changes_system = !matches!(job, Job::Scan | Job::ScanDev | Job::FindPrograms(_) | Job::Plan(_) | Job::ScanStorage(_) | Job::ScanPerf | Job::Bench { .. } | Job::DnsBench(_));
    if changes_system && !env.elevated {
        return Err("Preview mode: restart as administrator to make changes".into());
    }
    match job {
        Job::Scan => {
            scan(env, s);
            Ok(String::new())
        }
        Job::Plan(sel) => {
            s.send(Event::Progress("Comparing with this PC".into(), 0.0));
            let appx = if sel.apps.is_empty() { AppxMap::new() } else { tweaks::installed_appx(env)? };
            let plan = work_items(&sel, env, &appx)
                .into_iter()
                .map(|w| PlanItem {
                    changes: w.steps.iter().map(|st| st.change(env)).filter(|c| c.needed).collect(),
                    title: w.title,
                    risk: w.risk,
                    warning: w.warning,
                    reboot: w.reboot,
                })
                .filter(|p| !p.changes.is_empty())
                .collect();
            s.send(Event::Plan(plan, sel));
            Ok(String::new())
        }
        Job::Apply { sel, restore_point } => apply(&sel, restore_point, env, s),
        Job::RestorePoint => {
            s.progress("Creating restore point", 0, 1);
            let n = backup::create_restore_point("WinForge manual")?;
            scan(env, s);
            Ok(format!("Restore point #{n} created"))
        }
        Job::Undo { snap, only } => undo(snap, only.as_deref(), env, winget, s),
        Job::ScanPerf => {
            scan_perf(env, s);
            Ok(String::new())
        }
        Job::Quick { items, restore_point } => quick(&items, restore_point, env, s),
        Job::Theme { theme, wallpaper } => {
            let t = style::THEMES.get(theme).ok_or("unknown theme")?;
            s.progress(format!("Windows theme: {}", t.name), 0, 1);
            quick(&style::theme_items(t, wallpaper)?, false, env, s)
        }
        Job::Photo { photo, accent } => {
            let cancel = s.cancel_flag();
            let file = walls::download(&photo, &cancel, &mut |f| s.send(Event::Progress("Downloading the picture".into(), f)))?;
            let mut items = vec![style::wallpaper_item(&file, &format!("{} ({} × {})", photo.id, photo.width, photo.height))];
            items.extend(accent.map(style::accent_item));
            quick(&items, false, env, s)
        }
        Job::RestartExplorer => {
            s.progress("Restarting Explorer", 0, 1);
            style::restart_explorer()?;
            Ok("Explorer restarted".into())
        }
        Job::UndoGroup { prefix, reboot } => undo_group(&prefix, reboot, env, winget, s),
        Job::Bench { targets, samples } => {
            let r = net_bench::bench(&targets, samples, &s.cancel_flag(), &|f| {
                s.send(Event::Progress("Measuring latency".into(), f));
            })?;
            for t in &r.stats {
                let text = match &t.error {
                    Some(e) => format!("{} ({}): {e}", t.label, t.host),
                    None => format!(
                        "{} ({}) {}: min {:.1} / avg {:.1} / max {:.1} ms, jitter {:.1} ms, loss {:.0}%",
                        t.label, t.host, t.method, t.min, t.avg, t.max, t.jitter, t.loss()
                    ),
                };
                s.log(if t.error.is_some() { Level::Warn } else { Level::Info }, text);
            }
            s.send(Event::Bench(r));
            Ok("Latency benchmark finished".into())
        }
        Job::DnsBench(custom) => {
            s.progress("Timing DNS servers", 0, 1);
            let r = net_bench::dns_bench(custom, &s.cancel_flag())?;
            for d in &r {
                s.log(
                    Level::Info,
                    format!("DNS {} ({}): median {:.1} ms, {} of {} answered", d.name, d.server, d.median, d.answered, d.sent),
                );
            }
            s.send(Event::Dns(r));
            Ok("DNS test finished".into())
        }
        Job::Packages(action, ids) => {
            let r = packages(action, &ids, env, winget, s);
            list_installed(winget, s);
            r
        }
        Job::FindPrograms(roots) => {
            s.send(Event::Progress("Looking for programs".into(), 0.0));
            let r = programs::scan(&roots, &s.cancel_flag(), &|p| s.send(Event::ProgramsLive(p)))?;
            let text = format!("Found {} programs", r.list.len());
            s.send(Event::Programs(r));
            Ok(text)
        }
        Job::ScanDev => {
            s.send(Event::Progress("Reading PATH, Git and ports".into(), 0.0));
            s.send(Event::Dev(Box::new(devenv::scan(env))));
            Ok(String::new())
        }
        Job::StopPort(l) => {
            s.progress(format!("Stopping {}", l.name), 0, 1);
            let r = ports::stop(&l);
            s.send(Event::Dev(Box::new(devenv::scan(env))));
            r.map(|()| format!("{} (process {}) was stopped", l.name, l.pid)).map_err(|e| format!("{}: {e}", l.name))
        }
        Job::SshKey { name, comment, passphrase } => {
            s.progress("Creating the SSH key", 0, 1);
            let r = devenv::create_key(env, &name, &comment, &passphrase);
            s.send(Event::Dev(Box::new(devenv::scan(env))));
            r.map(|p| format!("SSH key created: {}", p.display()))
        }
        Job::RepairWinget => {
            s.progress("Repairing winget", 0, 1);
            let r = installer::repair();
            scan(env, s);
            r.map(|()| "App Installer registered again".into())
                .map_err(|e| format!("Automatic repair failed. Install 'App Installer' from the Microsoft Store. {e}"))
        }
        Job::ResetSources => {
            let w = winget.ok_or("winget is not available")?;
            s.progress("Resetting winget sources", 0, 1);
            for args in [&["source", "reset", "--force"][..], &["source", "update"][..]] {
                let code = exec::stream(w, args, None, &mut |l| {
                    if !installer::is_noise(l) {
                        s.log(Level::Output, l.trim());
                    }
                })
                .map_err(|e| e.to_string())?;
                if code != 0 {
                    return Err(format!("winget {} failed (0x{:08X})", args.join(" "), code as u32));
                }
            }
            Ok("winget sources reset".into())
        }
        Job::ScanStorage(req) => {
            s.progress("Scanning the drive", 0, 1);
            let r = cleaner::scan(&req, env, &s.cancel_flag(), &|l| s.send(Event::StorageLive(l)))?;
            s.log(
                Level::Info,
                format!(
                    "Drive scan {}: {} large files, {} folders unreadable",
                    if r.cancelled { "stopped early" } else { "finished" },
                    r.large.as_ref().map_or(0, Vec::len),
                    r.unreadable
                ),
            );
            s.send(Event::StorageScan(r));
            Ok(String::new())
        }
        Job::Clean(req) => {
            let (r, report) = cleaner::clean(&req, env, s)?;
            let mut msg = format!("{} files deleted, {} freed", r.deleted, cleaner::human(r.freed));
            if r.recycled > 0 {
                msg = format!("{} files moved to the Recycle Bin", r.recycled);
            }
            msg += &format!(", {} skipped. Report: {}", r.skipped, report.display());
            s.send(Event::Cleaned(r));
            // Refresh the cache sizes even if the cleanup was stopped.
            let caches_only = ScanRequest { min_size: None, exclude: Vec::new() };
            s.send(Event::StorageScan(cleaner::scan(&caches_only, env, &AtomicBool::new(false), &|_| {})?));
            Ok(msg)
        }
        Job::FlushDns => {
            exec::tool("ipconfig.exe", &["/flushdns"])?;
            Ok("DNS cache flushed".into())
        }
        Job::WinsockReset => {
            let dump = exec::tool("netsh.exe", &["winsock", "show", "catalog"])?;
            let file = backup::data_dir().join("registry").join(format!("winsock-{}.txt", sysinfo::stamp_id()));
            std::fs::write(&file, dump).map_err(|e| format!("cannot save the Winsock catalog: {e}"))?;
            s.log(Level::Info, format!("Earlier Winsock catalog listed in {}", file.display()));
            exec::tool("netsh.exe", &["winsock", "reset"])?;
            s.send(Event::RebootNeeded);
            Ok("Winsock reset. Restart Windows to finish".into())
        }
    }
}

fn list_installed(winget: Option<&Path>, s: &mut Sink) {
    let Some(w) = winget else { return };
    s.send(Event::Progress("Checking installed apps".into(), 1.0));
    match installer::list(w) {
        Ok(m) => s.send(Event::Installed(Some(m))),
        Err(e) => {
            s.log(Level::Warn, format!("Cannot list installed apps: {e}"));
            s.send(Event::Installed(None));
        }
    }
}

fn scan(env: &Env, s: &mut Sink) {
    s.send(Event::Progress("Scanning this PC".into(), 0.0));
    // Independent slow queries run side by side.
    let (appx, states, vbs, rp) = std::thread::scope(|sc| {
        let appx = sc.spawn(|| tweaks::installed_appx(env));
        let vbs = sc.spawn(vbs_status);
        let rp = sc.spawn(|| env.elevated.then(backup::latest_restore_point).flatten());
        let states: HashMap<_, _> =
            tweaks::catalog::TWEAKS.iter().map(|t| (t.id, tweaks::detect(t, env))).collect();
        (appx.join(), states, vbs.join(), rp.join())
    });
    let appx = match appx {
        Ok(Ok(m)) => m,
        Ok(Err(e)) => {
            s.log(Level::Warn, format!("Cannot list Store apps: {e}"));
            AppxMap::new()
        }
        Err(_) => AppxMap::new(),
    };
    let mut states = states;
    // Without the Widgets app there is nothing to turn off.
    if !appx.is_empty() && !appx.contains_key("MicrosoftWindows.Client.WebExperience") && states.get("widgets") == Some(&tweaks::State::Off) {
        states.insert("widgets", tweaks::State::Unavailable);
    }
    let winget = installer::locate(appx.get("Microsoft.DesktopAppInstaller").map(|p| p.full_name.as_str()));
    s.log(
        Level::Info,
        format!(
            "Scan finished: {} Store packages, winget {}",
            appx.len(),
            winget.as_ref().map_or("not found", |w| w.1.as_str())
        ),
    );
    let exe = winget.as_ref().map(|w| w.0.clone());
    s.send(Event::Scan(Box::new(Scan {
        states,
        appx,
        winget,
        restore_point: rp.unwrap_or(None),
        vbs: vbs.unwrap_or_else(|_| "unknown".into()),
    })));
    list_installed(exe.as_deref(), s);
}

fn vbs_status() -> String {
    let q = "$d=Get-CimInstance -Namespace root\\Microsoft\\Windows\\DeviceGuard -ClassName Win32_DeviceGuard;\
             Write-Output ([string]$d.VirtualizationBasedSecurityStatus+'|'+($d.SecurityServicesRunning -contains 2))";
    let Ok(out) = exec::powershell(q) else { return "unknown".into() };
    match out.trim().split_once('|') {
        Some(("2", "True")) => "VBS running, Memory Integrity on".into(),
        Some(("2", _)) => "VBS running, Memory Integrity off".into(),
        Some(("0" | "1", _)) => "VBS not running".into(),
        _ => "unknown".into(),
    }
}

struct Work {
    id: String,
    title: String,
    risk: Risk,
    warning: &'static str,
    reboot: bool,
    steps: Vec<Step>,
}

fn work_items(sel: &Selection, env: &Env, appx: &AppxMap) -> Vec<Work> {
    let mut out: Vec<Work> = sel
        .tweaks
        .iter()
        .map(|t| Work {
            id: t.id.into(),
            title: t.title.into(),
            risk: t.risk,
            warning: t.warning,
            reboot: t.reboot,
            steps: t.steps(env),
        })
        .collect();
    for app in &sel.apps {
        if let Some(pkg) = appx.get(app.name) {
            out.push(Work {
                id: format!("app:{}", app.name),
                title: format!("Remove {}", app.title),
                risk: app.risk,
                warning: if app.risk == Risk::Extreme { app.note } else { "" },
                reboot: false,
                steps: vec![Step::Appx { app, pkg: pkg.clone(), all_users: sel.all_users }],
            });
        }
    }
    out
}

fn apply(sel: &Selection, restore_point: bool, env: &Env, s: &mut Sink) -> Result<String, String> {
    let appx = if sel.apps.is_empty() { AppxMap::new() } else { tweaks::installed_appx(env)? };
    let work = work_items(sel, env, &appx);
    let total = work.len() + 2;

    let rp = if restore_point {
        s.progress("Creating restore point", 0, total);
        let n = backup::create_restore_point("Before WinForge")
            .map_err(|e| format!("Nothing was changed: the restore point you asked for failed ({e}). Untick it to continue with the snapshot alone."))?;
        s.log(Level::Ok, format!("Restore point #{n} created"));
        Some(n)
    } else {
        s.log(Level::Info, "No restore point requested; the snapshot can undo the changes");
        None
    };

    let mut session = Session::start(env, &backup::snapshot_dir(), rp);
    s.progress("Exporting registry backup", 1, total);
    let dir = backup::export_registry(env, &session.snap.id)
        .map_err(|e| format!("Nothing was changed: the registry backup failed ({e})"))?;
    s.log(Level::Ok, format!("Registry backup saved in {}", dir.display()));

    let (mut done, mut failed, mut reboot) = (0, 0, false);
    for (i, w) in work.iter().enumerate() {
        if s.cancelled() {
            s.log(Level::Warn, "Stopped at your request; finished changes can be undone");
            break;
        }
        s.progress(w.title.clone(), i + 2, total);
        let (ok, bad) = run_steps(&w.steps, &w.id, &w.title, env, &mut session, s);
        if bad > 0 {
            failed += 1;
        } else if ok > 0 {
            done += 1;
            s.log(Level::Ok, w.title.clone());
        }
        reboot |= w.reboot && ok > 0;
    }
    if reboot {
        s.send(Event::RebootNeeded);
    }
    scan(env, s);
    summary("applied", done, failed)
}

/// Apply steps one by one; an error does not stop the rest. Returns (done, failed).
fn run_steps(steps: &[Step], id: &str, title: &str, env: &Env, session: &mut Session, s: &mut Sink) -> (usize, usize) {
    let (mut ok, mut bad) = (0, 0);
    for step in steps {
        let c = step.change(env);
        if !c.needed {
            continue;
        }
        match step.apply(env, session, id, title) {
            Ok(note) => {
                ok += 1;
                s.log(Level::Info, format!("{}: {} -> {}", c.target, c.from, c.to));
                if let Some(n) = note {
                    s.log(Level::Warn, n);
                }
            }
            Err(e) => {
                bad += 1;
                s.log(Level::Error, format!("{}: {e}", title));
            }
        }
    }
    (ok, bad)
}

fn quick(items: &[QuickItem], restore_point: bool, env: &Env, s: &mut Sink) -> Result<String, String> {
    let rp = if restore_point {
        s.progress("Creating restore point", 0, 1);
        let n = backup::create_restore_point("Before WinForge")
            .map_err(|e| format!("Nothing was changed: the restore point you asked for failed ({e}). Untick it to continue with the snapshot alone."))?;
        s.log(Level::Ok, format!("Restore point #{n} created"));
        Some(n)
    } else {
        None
    };
    let mut session = Session::start(env, &backup::snapshot_dir(), rp);
    for st in items.iter().filter(|q| q.id.starts_with("msi:")).flat_map(|q| &q.steps) {
        if let Step::Reg { path, name, .. } = st {
            let f = backup::export_dword(&session.snap.id, path, name)
                .map_err(|e| format!("Nothing was changed: the registry backup failed ({e})"))?;
            s.log(Level::Ok, format!("Undo file saved: {}", f.display()));
        }
    }
    let (mut done, mut failed) = (0, 0);
    for (i, q) in items.iter().enumerate() {
        s.progress(q.title.clone(), i, items.len());
        let (ok, bad) = run_steps(&q.steps, &q.id, &q.title, env, &mut session, s);
        done += ok;
        failed += bad;
        if q.reboot && ok > 0 {
            s.send(Event::RebootNeeded);
        }
    }
    after_change(items.iter().map(|q| q.id.as_str()), env, s);
    let what = items.first().map_or("", |q| q.title.as_str());
    match (done, failed) {
        (_, 1..) => Err(format!("{what}: {done} changes made, {failed} failed; details are in the log")),
        (0, _) => Ok(format!("{what}: nothing to change")),
        _ => Ok(format!("{what}: done")),
    }
}

/// Refresh what the pages show, and make input settings take effect.
fn after_change<'a>(ids: impl Iterator<Item = &'a str>, env: &Env, s: &mut Sink) {
    let ids: std::collections::BTreeSet<&str> = ids.collect();
    if ids.iter().any(|i| i.starts_with("input-") || *i == "mouse-accel") {
        performance::refresh_input(env);
    }
    let known = ids.iter().filter_map(|i| tweaks::find(i));
    // Startup and profile switches overlap with these catalog entries.
    let related = ["telemetry-tasks", "power-high", "power-ultimate"].iter().filter_map(|i| tweaks::find(i));
    s.send(Event::States(known.chain(related).map(|t| (t.id, tweaks::detect(t, env))).collect()));
    let dev = |i: &&str| ["env-", "git-", "port-", "apps-"].iter().any(|p| i.starts_with(p));
    if ids.iter().any(|i| i.starts_with("env-") || i.starts_with("apps-")) {
        devenv::broadcast();
    }
    if ids.iter().any(dev) {
        s.send(Event::Dev(Box::new(devenv::scan(env))));
    }
    let look = |i: &&str| i.starts_with("style-");
    if ids.iter().any(look) {
        style::refresh(env, ids.contains("style-wallpaper"));
    }
    if ids.iter().any(|i| *i != "dns" && !dev(i) && !look(i)) {
        scan_perf(env, s);
    }
}

fn scan_perf(env: &Env, s: &mut Sink) {
    s.send(Event::Progress("Reading startup, GPU and input settings".into(), 0.0));
    let p = performance::scan(env, &s.cancel_flag());
    if let Some(w) = &p.warning {
        s.log(Level::Warn, w.clone());
    }
    s.send(Event::Perf(Box::new(p)));
}

fn undo_group(prefix: &str, reboot: bool, env: &Env, winget: Option<&Path>, s: &mut Sink) -> Result<String, String> {
    let (snaps, _) = backup::load_all(&backup::snapshot_dir());
    let (mut done, mut failed) = (0, 0);
    let mut ids = Vec::new();
    // Newest first, so the oldest recorded state wins.
    for mut snap in snaps.into_iter().filter(|x| x.sid == env.sid) {
        ids.extend(snap.entries.iter().map(|e| e.tweak.clone()).filter(|t| t.starts_with(prefix)));
        let (d, f) = undo_entries(&mut snap, &|t| t.starts_with(prefix), env, winget, s)?;
        done += d;
        failed += f;
    }
    if reboot && done > 0 {
        s.send(Event::RebootNeeded);
    }
    after_change(ids.iter().map(String::as_str), env, s);
    summary("changes restored", done, failed)
}

fn summary(verb: &str, done: usize, failed: usize) -> Result<String, String> {
    if failed == 0 {
        Ok(format!("{done} {verb}, no errors"))
    } else {
        Err(format!("{done} {verb}, {failed} failed; details are in the log"))
    }
}

/// Undo matching entries of one snapshot, last change first. Returns (restored, failed).
fn undo_entries(snap: &mut Snapshot, wanted: &dyn Fn(&str) -> bool, env: &Env, winget: Option<&Path>, s: &mut Sink) -> Result<(usize, usize), String> {
    let dir = backup::snapshot_dir();
    let todo: Vec<usize> = (0..snap.entries.len())
        .rev()
        .filter(|&i| !snap.entries[i].undone && wanted(&snap.entries[i].tweak))
        .collect();
    let (mut done, mut failed) = (0, 0);
    for (n, &i) in todo.iter().enumerate() {
        if s.cancelled() {
            s.log(Level::Warn, "Restore stopped at your request");
            break;
        }
        let e = snap.entries[i].clone();
        s.progress(format!("Restoring {}", e.title), n, todo.len());
        match tweaks::undo(&e.prior, env, winget) {
            Ok(()) => {
                done += 1;
                snap.entries[i].undone = true;
                snap.save(&dir)?;
                s.log(Level::Info, format!("Restored {}", e.prior.describe()));
            }
            Err(err) => {
                failed += 1;
                s.log(Level::Error, format!("{}: {err}", e.title));
            }
        }
    }
    Ok((done, failed))
}

fn undo(mut snap: Snapshot, only: Option<&str>, env: &Env, winget: Option<&Path>, s: &mut Sink) -> Result<String, String> {
    if snap.sid != env.sid {
        return Err(format!("This snapshot belongs to {}; sign in as that user to restore it", snap.user));
    }
    let (done, failed) = undo_entries(&mut snap, &|t| only.is_none_or(|o| t == o), env, winget, s)?;
    after_change(snap.entries.iter().map(|e| e.tweak.as_str()), env, s);
    scan(env, s);
    if done > 0 {
        s.send(Event::RebootNeeded);
    }
    summary("changes restored", done, failed)
}

fn packages(action: Action, ids: &[String], env: &Env, winget: Option<&Path>, s: &mut Sink) -> Result<String, String> {
    let winget = winget.ok_or("winget is not available; use Repair winget first")?;
    for id in ids {
        s.send(Event::Package(id.clone(), PkgStatus::Queued));
    }
    let (mut done, mut failed) = (0, 0);
    for (i, id) in ids.iter().enumerate() {
        if s.cancelled() {
            s.log(Level::Warn, "Queue stopped at your request");
            for rest in &ids[i..] {
                s.send(Event::Package(rest.clone(), PkgStatus::Failed("not started".into())));
            }
            break;
        }
        let (verb, cmd) = match action {
            Action::Install => ("Installing", "install"),
            Action::Upgrade => ("Updating", "upgrade"),
            Action::Uninstall => ("Uninstalling", "uninstall"),
        };
        s.progress(format!("{verb} {id}"), i, ids.len());
        s.send(Event::Package(id.clone(), PkgStatus::Running));
        s.log(Level::Info, format!("winget {cmd} {id}"));
        let r = installer::run(action, winget, id, &mut |l| {
            if !installer::is_noise(l) {
                s.log(Level::Output, l.trim());
            }
        });
        let status = match r {
            Ok(o) => {
                done += 1;
                if o == Outcome::RebootNeeded {
                    s.send(Event::RebootNeeded);
                }
                PkgStatus::Done(match action {
                    Action::Uninstall if installer::is_listed(winget, id) => {
                        s.log(Level::Warn, format!("{id}: the uninstaller finished, but winget still lists it"));
                        "Still listed; a restart may be needed".into()
                    }
                    Action::Uninstall => {
                        s.log(Level::Ok, format!("{id}: uninstalled"));
                        "Uninstalled".into()
                    }
                    _ => check_install(winget, id, &o, env, s),
                })
            }
            Err(e) => {
                failed += 1;
                s.log(Level::Error, format!("{id}: {e}"));
                PkgStatus::Failed(e)
            }
        };
        s.send(Event::Package(id.clone(), status));
    }
    summary(if action == Action::Uninstall { "apps uninstalled" } else { "packages ready" }, done, failed)
}

/// Confirm the result independently of the installer's exit code.
fn check_install(winget: &Path, id: &str, o: &Outcome, env: &Env, s: &mut Sink) -> String {
    let base = match o {
        Outcome::Installed => "Installed",
        Outcome::AlreadyPresent => "Already up to date",
        Outcome::RebootNeeded => "Installed, restart needed",
    };
    let probes = installer::find(id).map_or(&[][..], |p| p.probes);
    if probes.is_empty() {
        if installer::is_listed(winget, id) {
            s.log(Level::Ok, format!("{id}: {base}"));
            return base.into();
        }
        s.log(Level::Warn, format!("{id}: winget reports success but does not list it yet"));
        return format!("{base}, not confirmed");
    }
    let path = installer::fresh_path(env);
    let mut missing = Vec::new();
    for (cmd, arg) in probes {
        match installer::verify(cmd, arg, &path) {
            Ok(v) => s.log(Level::Ok, format!("PATH check: {v}")),
            Err(e) => {
                s.log(Level::Warn, format!("PATH check: {e}"));
                missing.push(*cmd);
            }
        }
    }
    if missing.is_empty() {
        format!("{base}, on PATH")
    } else {
        format!("{base}, but {} not usable from PATH", missing.join(", "))
    }
}

/// Every benchmark of this session, plus the saved baseline.
#[derive(Default, Serialize)]
pub struct Benchmarks {
    pub baseline: Option<BenchRun>,
    pub latency: Vec<BenchRun>,
    pub dns: Vec<Vec<DnsResult>>,
}

/// Write the log, and optionally the plan state, as .json or .log.
pub fn export(env: &Env, log: &[LogLine], snaps: &[Snapshot], bench: &Benchmarks, json: bool) -> Result<PathBuf, String> {
    let dir = if env.elevated {
        backup::data_dir().join("reports")
    } else {
        std::env::temp_dir().join("WinForge")
    };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("report-{}.{}", sysinfo::stamp_id(), if json { "json" } else { "log" }));
    let body = if json {
        #[derive(Serialize)]
        struct Report<'a> {
            app: &'static str,
            created: String,
            os: &'a str,
            cpu: &'a str,
            gpus: &'a [String],
            log: &'a [LogLine],
            benchmarks: &'a Benchmarks,
            snapshots: &'a [Snapshot],
        }
        serde_json::to_string_pretty(&Report {
            app: concat!("WinForge ", env!("CARGO_PKG_VERSION")),
            created: sysinfo::timestamp(),
            os: &env.os,
            cpu: &env.cpu,
            gpus: &env.gpus,
            log,
            benchmarks: bench,
            snapshots: snaps,
        })
        .map_err(|e| e.to_string())?
    } else {
        let mut t = format!("WinForge {} - {}\r\n{}\r\n\r\n", env!("CARGO_PKG_VERSION"), sysinfo::timestamp(), env.os);
        for l in log {
            t.push_str(&format!("{} [{:?}] {}\r\n", l.time, l.level, l.text));
        }
        t
    };
    std::fs::write(&file, body).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(file)
}
