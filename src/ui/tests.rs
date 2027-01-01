//! Headless click-through tests. They scan the real PC read-only and never press Apply.
//! Set `WINFORGE_SHOTS` to a folder to also save what each step looks like. Then run one test
//! per process: several GPU devices torn down on parallel threads crash the graphics driver.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::{Harness, kittest::NodeT, kittest::Queryable};

use super::*;
use crate::backup::{Entry, Prior};
use crate::installer::Listed;
use crate::prefs::Mode;

fn open(tab: Tab, pretend_elevated: bool) -> Harness<'static, App> {
    let mut env = Env::detect(false, None);
    env.elevated = pretend_elevated;
    let mut b = Harness::builder().with_size([1180.0, 780.0]);
    if tab == Tab::Dashboard {
        // The 3D scene needs a graphics device from the start.
        b = b.wgpu();
    }
    let mut h = b.build_eframe(|cc| App::new(cc, Arc::new(env), tab));
    wait(&mut h);
    assert!(h.state().scanned);
    h
}

fn wait(h: &mut Harness<'static, App>) {
    let start = Instant::now();
    h.run_steps(3);
    while h.state().worker.busy {
        assert!(start.elapsed() < Duration::from_secs(45), "job did not finish");
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.run_steps(20);
}

fn shot(h: &mut Harness<'static, App>, name: &str) {
    if let Some(dir) = std::env::var_os("WINFORGE_SHOTS") {
        let img = h.render().expect("render");
        img.save(PathBuf::from(dir).join(format!("ui-{name}.png"))).expect("save");
    }
}

fn preset(index: usize, name: &str) {
    let mut h = open(Tab::Dashboard, false);
    h.get_all_by_label("Preview").nth(index).unwrap().scroll_to_me();
    h.run_steps(20);
    h.get_all_by_label("Preview").nth(index).unwrap().click();
    wait(&mut h);
    if h.state().review.is_none() {
        // Right only when this PC already has the whole preset.
        let s = h.state();
        let p = &catalog::PRESETS[index];
        let done = |id: &&str| !crate::tweaks::find(id).unwrap().applies_to(s.env.build) || matches!(s.state(id), Some(State::Applied | State::Unavailable));
        assert!(p.tweaks.iter().all(done) && s.apps.is_empty(), "the review did not open");
        assert!(s.toast.as_ref().is_some_and(|t| t.0.starts_with("Nothing to change")));
        println!("{name}: already in place");
        return;
    }
    assert!(!h.state().review.as_ref().expect("review opens").restore_point, "restore points are opt-in");
    let plan = &h.state().review.as_ref().expect("review opens").plan;
    assert!(plan.iter().all(|p| !p.changes.is_empty() && p.risk < Risk::Extreme));
    println!("{name}: {} items", plan.len());
    assert!(h.get_by_label("Apply (needs administrator)").accesskit_node().is_disabled());
    shot(&mut h, name);
}

#[test]
fn preset_safe() {
    preset(0, "preset-safe");
}
#[test]
fn preset_fps() {
    preset(1, "preset-fps");
}
#[test]
fn preset_debloat() {
    preset(2, "preset-debloat");
}

/// Every page draws at the default and at the smallest window size.
fn all_pages(prefix: &str, prefs: Prefs) {
    let mut h = open(Tab::Dashboard, true);
    h.state_mut().prefs = prefs;
    for size in [[1180.0, 780.0], [900.0, 600.0]] {
        h.set_size(size.into());
        for (tab, name, title, ..) in Tab::ALL {
            h.state_mut().tab = tab;
            wait(&mut h);
            assert!(h.query_all_by_label(&theme::tr(title)).count() >= 2, "{title}: sidebar and heading");
            shot(&mut h, &format!("{prefix}-{name}-{}", size[0]));
        }
    }
    use super::{dev::Section as D, installer::View, performance::Section as P};
    h.set_size([1180.0, 780.0].into());
    h.state_mut().tab = Tab::Dev;
    for (s, name) in [(D::Path, "path"), (D::Vars, "vars"), (D::Git, "git"), (D::Ports, "ports")] {
        h.state_mut().dev.section = s;
        h.run_steps(5);
        shot(&mut h, &format!("{prefix}-dev-{name}"));
    }
    h.state_mut().tab = Tab::Style;
    h.set_size([1180.0, 1900.0].into());
    h.run_steps(5);
    shot(&mut h, &format!("{prefix}-style-all"));
    h.state_mut().style.section = super::style::Section::Options;
    h.run_steps(5);
    shot(&mut h, &format!("{prefix}-style-options"));
    h.set_size([1180.0, 780.0].into());
    h.state_mut().tab = Tab::Performance;
    for (s, name) in [(P::Gpu, "gpu"), (P::Profiles, "power"), (P::Input, "input")] {
        h.state_mut().perf.section = s;
        h.run_steps(5);
        shot(&mut h, &format!("{prefix}-perf-{name}"));
    }
    h.state_mut().tab = Tab::Installer;
    for (v, name) in [(View::Bundles, "sets"), (View::Installed, "installed"), (View::Updates, "updates"), (View::Group("Databases"), "group")] {
        h.state_mut().pkg_view = v;
        h.run_steps(5);
        shot(&mut h, &format!("{prefix}-{name}"));
    }
    h.state_mut().tab = Tab::System;
    h.state_mut().tweaks.insert("mpo");
    h.state_mut().tweaks.insert("hags");
    let sel = h.state().selection();
    h.state_mut().start(Job::Plan(sel));
    wait(&mut h);
    shot(&mut h, &format!("{prefix}-review"));
    for m in super::lang::MISSING.take() {
        println!("Not translated: {m}");
    }
}

/// Every fixed text of the lists has a translation, even if it is the same word.
#[test]
fn lists_are_translated() {
    super::lang::set_romanian(true);
    let mut all: Vec<&str> = Tab::ALL.iter().flat_map(|t| [t.2, t.4]).chain(Tab::GROUPS.iter().map(|g| g.1)).collect();
    all.extend(catalog::TWEAKS.iter().flat_map(|t| [t.title, t.desc, t.warning, t.group]));
    all.extend(crate::style::THEMES.iter().map(|t| t.name));
    all.extend(crate::walls::CATEGORIES.iter().map(|c| c.name));
    all.extend(crate::style::OPTIONS.iter().flat_map(|o| [o.group, o.title, o.desc].into_iter().chain(o.choices.iter().map(|c| c.1))));
    all.extend(catalog::PRESETS.iter().flat_map(|p| [p.name, p.blurb]));
    all.extend(appx::APPS.iter().flat_map(|a| [a.title, a.note]));
    all.extend(crate::cleaner::CATEGORIES.iter().flat_map(|c| [c.name, c.note]));
    all.extend(crate::installer::CATALOG.iter().flat_map(|p| [p.group, p.note]));
    all.extend(crate::installer::BUNDLES.iter().flat_map(|b| [b.name, b.blurb]));
    for t in all {
        theme::tr(t);
    }
    let missing = super::lang::MISSING.take();
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn all_pages_dark() {
    all_pages("page", Prefs { mode: Mode::Dark, ..Default::default() });
}
#[test]
fn all_pages_light() {
    all_pages("light", Prefs { mode: Mode::Light, accent: 2, ..Default::default() });
}
#[test]
fn all_pages_romanian() {
    all_pages("ro", Prefs { mode: Mode::Dark, romanian: true, ..Default::default() });
}

#[test]
fn extreme_items_need_explicit_consent() {
    let mut h = open(Tab::Debloat, true);
    h.state_mut().tweaks.insert("svc-spooler");
    h.run_steps(3);
    h.get_by_label("Review changes").click();
    wait(&mut h);
    assert!(h.get_by_label("Apply changes").accesskit_node().is_disabled());
    h.get_by_label_contains("I have read the warnings").click();
    h.run_steps(3);
    assert!(!h.get_by_label("Apply changes").accesskit_node().is_disabled());
    shot(&mut h, "extreme");
    h.get_by_label("Close").click();
    h.run_steps(3);
    assert!(h.state().review.is_none());
}

#[test]
fn apply_is_refused_without_elevation() {
    let mut h = open(Tab::System, false);
    let sel = Selection { tweaks: vec![crate::tweaks::find("game-mode").unwrap()], ..Default::default() };
    h.state_mut().start(Job::Apply { sel, restore_point: false });
    wait(&mut h);
    let last = h.state().log.last().unwrap();
    assert!(last.level == Level::Error && last.text.starts_with("Preview mode"), "{}", last.text);
}

#[test]
fn network_search_and_link_to_lab() {
    let mut h = open(Tab::Network, false);
    h.state_mut().search = "nagle".into();
    h.run_steps(3);
    assert!(h.query_all_by_label_contains("Disable Nagle").next().is_some());
    assert!(h.query_all_by_label("Receive Side Scaling on").next().is_none());
    h.state_mut().search.clear();
    h.run_steps(3);
    h.get_by_label("Measure latency and choose DNS").click();
    h.run_steps(3);
    assert!(h.state().tab == Tab::Lab);
}

/// Real pings and DNS queries; nothing is applied or saved.
#[test]
fn lab_before_after_and_dns() {
    let mut h = open(Tab::Lab, false);
    h.state_mut().lab.saved = net_bench::Saved { targets: net_bench::default_targets(), baseline: None };
    h.state_mut().lab.after = None;
    h.state_mut().lab.samples = 10;
    h.run_steps(3);
    assert!(h.get_by_label("Measure after").accesskit_node().is_disabled());
    let targets = net_bench::default_targets();
    h.state_mut().start(Job::Bench { targets: targets.clone(), samples: 10 });
    wait(&mut h);
    let mut before = h.state_mut().lab.after.take().expect("benchmark result");
    println!("{before:#?}");
    assert_eq!(before.stats.len(), targets.len());
    before.stats[2].avg += 25.0;
    h.state_mut().lab.saved.baseline = Some(before);
    h.run_steps(3);
    h.get_by_label("Measure after").click();
    wait(&mut h);
    shot(&mut h, "lab");
    h.get_by_label("Test DNS speed").scroll_to_me();
    h.run_steps(20);
    h.get_by_label("Test DNS speed").click();
    wait(&mut h);
    assert!(h.state().lab.dns.len() >= 4);
    println!("{:#?}", h.state().lab.dns);
    assert_eq!((h.state().bench_log.latency.len(), h.state().bench_log.dns.len()), (2, 1));
    shot(&mut h, "lab-dns");
    for (host, ok) in [("http://x", false), ("-n 5", false), ("play.example.com", true)] {
        // Validation only: `add_target` would save the list for the valid one.
        assert_eq!(net_bench::valid_host(host), ok, "{host}");
    }
}

#[test]
fn lab_can_be_cancelled() {
    let mut h = open(Tab::Lab, false);
    h.state_mut().start(Job::Bench { targets: net_bench::default_targets(), samples: 100 });
    h.run_steps(3);
    h.get_by_label("Cancel test").click();
    let t = Instant::now();
    wait(&mut h);
    assert!(t.elapsed() < Duration::from_secs(8) && h.state().lab.after.is_none());
}

#[test]
fn dashboard_scene() {
    let mut h = open(Tab::Dashboard, true);
    // A made-up load, so that the picture shows more than an idle PC.
    h.run_steps(30);
    h.state_mut().show_load(&[0.9, 0.35, 0.6, 0.2, 0.15, 0.75, 0.1, 0.45, 0.3, 1.0, 0.25, 0.5, 0.05, 0.4, 0.65, 0.12]);
    h.run_steps(12);
    shot(&mut h, "scene");
    h.get_by_label_contains("Memory:").hover();
    h.run_steps(12);
    shot(&mut h, "scene-memory");
    h.get_by_label_contains("Free space:").click();
    h.run_steps(3);
    assert!(h.state().tab == Tab::Storage);
    h.state_mut().tab = Tab::Dashboard;
    h.state_mut().prefs.mode = Mode::Light;
    h.run_steps(12);
    shot(&mut h, "scene-light");
    // Partly scrolled out of the window.
    h.hover_at(egui::pos2(600.0, 650.0));
    h.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -180.0), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown });
    h.run_steps(12);
    shot(&mut h, "scene-scrolled");
    h.state_mut().prefs.motion = false;
    h.run_steps(3);
}

#[test]
fn performance_sections() {
    use super::performance::Section;
    let mut h = open(Tab::Performance, false);
    wait(&mut h);
    assert!(h.state().perf.info.is_some());
    shot(&mut h, "perf-startup");
    // The PC running the tests may have a session on.
    let session = if h.state().pending(crate::performance::SESSION) > 0 { "Restore session" } else { "Start gaming session" };
    for (s, name, label) in [
        (Section::Gpu, "perf-gpu", "Official driver page"),
        (Section::Profiles, "perf-power", session),
        (Section::Input, "perf-input", "Disable mouse acceleration"),
    ] {
        h.state_mut().perf.section = s;
        h.run_steps(5);
        assert!(h.query_all_by_label(label).next().is_some(), "{label}");
        shot(&mut h, name);
    }
}

/// Uses a made-up device, and never presses the button that changes anything.
#[test]
fn msi_needs_consent_and_startup_locks_hold() {
    use super::performance::Section;
    let mut h = open(Tab::Performance, true);
    wait(&mut h);
    let info = h.state_mut().perf.info.as_mut().unwrap();
    info.msi = vec![
        crate::performance::MsiDevice { name: "Test GPU".into(), kind: "GPU", instance: r"PCI\TEST\0".into(), support: Some(3), msi: Some(false) },
        crate::performance::MsiDevice { name: "Old NIC".into(), kind: "Network", instance: r"PCI\TEST\1".into(), support: Some(1), msi: None },
    ];
    h.state_mut().perf.section = Section::Gpu;
    h.run_steps(5);
    assert!(h.get_by_label("MSI mode for Old NIC").accesskit_node().is_disabled());
    h.get_by_label("MSI mode for Test GPU").click();
    h.run_steps(5);
    assert!(h.get_by_label("Change and restart later").accesskit_node().is_disabled());
    h.get_by_label_contains("I know how to get back").click();
    h.run_steps(3);
    assert!(!h.get_by_label("Change and restart later").accesskit_node().is_disabled());
    shot(&mut h, "msi");
    assert!(!h.state().perf.msi.as_ref().unwrap().restore_point, "restore points are opt-in");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.state().perf.msi.is_none() && !h.state().worker.busy);
    let locked = h.state().perf.info.as_ref().unwrap().startup.iter().find(|i| i.lock.is_some()).unwrap().clone();
    assert!(locked.toggle(false).is_err());
}

#[test]
fn installer_queue_and_custom_ids() {
    let mut h = open(Tab::Installer, true);
    h.state_mut().installed.clear();
    h.state_mut().pkg_view = super::installer::View::Group("Git & diff");
    h.run_steps(5);
    shot(&mut h, "installer-group");
    h.get_by_role_and_label(egui::Role::CheckBox, "Git").click();
    h.run_steps(3);
    assert!(h.state().packages.contains("Git.Git"));
    for (input, ok) in [("--override x", false), ("Some.Package", true)] {
        h.state_mut().custom_input = input.into();
        h.state_mut().add_custom();
        assert_eq!(h.state().custom.len(), usize::from(ok), "{input}");
    }
    h.run_steps(3);
    assert!(!h.get_by_label("Install selected (2)").accesskit_node().is_disabled());
    for (id, st) in [
        ("Python.Python.3.14", PkgStatus::Done("Installed, on PATH".into())),
        ("OpenJS.NodeJS.LTS", PkgStatus::Running),
        ("GoLang.Go", PkgStatus::Failed("no internet connection (0x8A150107)".into())),
    ] {
        h.state_mut().pkg_status.insert(id.into(), st);
    }
    h.state_mut().pkg_view = super::installer::View::All;
    h.state_mut().console = true;
    h.run_steps(5);
    shot(&mut h, "installer");
    h.state_mut().console = false;
    h.state_mut().pkg_search = "postgres".into();
    h.run_steps(5);
    assert!(h.query_by_role_and_label(egui::Role::CheckBox, "pgAdmin 4").is_some());
    assert!(h.query_by_role_and_label(egui::Role::CheckBox, "Git").is_none());
    shot(&mut h, "installer-search");
}

/// Scans the real drive read-only, then checks the dialog on made-up entries.
#[test]
fn storage_scan_locks_and_confirmation() {
    use crate::cleaner::{Class, LargeFile};
    let mut h = open(Tab::Storage, false);
    h.get_by_label("Scan drive").click();
    h.run_steps(3);
    assert!(h.query_by_label("Cancel scan").is_some());
    let t = Instant::now();
    wait(&mut h);
    let s = &h.state().storage;
    let live = s.live.unwrap();
    println!("scan: {:.1}s, {} files, {} large, {} unreadable, {} reclaimable", t.elapsed().as_secs_f32(),
        live.files, s.large.len(), s.unreadable, crate::cleaner::human(live.reclaimable));
    assert!(live.files > 1000 && s.large.is_sorted_by_key(|f| std::cmp::Reverse(f.size)));
    assert!(s.large.iter().any(|f| f.name == "pagefile.sys" && f.class == Class::Protected) || s.large.iter().all(|f| f.name != "pagefile.sys"));
    shot(&mut h, "storage");

    let file = |path: &str, size: u64| {
        let p = PathBuf::from(path);
        let (class, label) = crate::cleaner::classify(&p, std::path::Path::new("C:\\"));
        LargeFile { name: p.file_name().unwrap().to_string_lossy().into(), folder_path: path.into(), path: p, size, modified: Some(std::time::SystemTime::now()), class, label }
    };
    const GB: u64 = 1 << 30;
    h.state_mut().storage.large = vec![
        file(r"C:\pagefile.sys", 16 * GB),
        file(r"C:\Users\me\VMs\linux.vhdx", 9 * GB),
        file(r"C:\Users\me\Videos\holiday.mkv", 3 * GB),
        file(r"C:\Program Files\Game\data.pak", 2 * GB),
    ];
    h.run_steps(5);
    h.get_by_label("Deselect all").scroll_to_me();
    h.run_steps(20);
    assert!(h.query_by_label("Select pagefile.sys").is_none(), "locked files have no checkbox");
    h.get_by_label("Select all").click();
    h.run_steps(3);
    assert_eq!(h.state().storage.files.len(), 2);
    shot(&mut h, "storage-table");
    h.get_by_label("Move selected to Recycle Bin...").click();
    h.run_steps(5);
    let r = h.state().storage.review.as_ref().unwrap();
    assert!((r.count, r.bytes, r.req.permanent) == (2, 12 * GB, false));
    assert!(h.get_by_label("Delete (needs administrator)").accesskit_node().is_disabled());
    shot(&mut h, "storage-confirm");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.state().storage.review.is_none());
}

#[test]
fn storage_scan_can_be_cancelled() {
    let mut h = open(Tab::Storage, false);
    h.get_by_label("Scan drive").click();
    h.run_steps(3);
    h.get_by_label("Cancel scan").click();
    let t = Instant::now();
    wait(&mut h);
    assert!(t.elapsed() < Duration::from_secs(5) && h.state().storage.partial);
}

#[test]
fn rollback_asks_first() {
    let mut h = open(Tab::Logs, true);
    let entry = |tweak: &str, title: &str, name: &str| Entry {
        tweak: tweak.into(),
        title: title.into(),
        prior: Prior::Service { name: name.into(), start: "auto".into(), running: true },
        undone: false,
    };
    let sid = h.state().env.sid.clone();
    h.state_mut().snapshots = vec![Snapshot {
        id: "test".into(),
        created: "2026-01-31 12:00:00".into(),
        os: "test".into(),
        user: "PC\\User".into(),
        sid,
        restore_point: Some(12),
        entries: vec![entry("telemetry", "Minimum diagnostic data", "DiagTrack"), entry("sysmain", "Disable SysMain", "SysMain")],
    }];
    h.run_steps(3);
    h.get_by_label("Details").click();
    h.run_steps(20);
    shot(&mut h, "logs");
    h.get_all_by_label("Undo this").nth(1).unwrap().click();
    h.run_steps(5);
    assert!(matches!(&h.state().confirm, Some(Confirm::Undo(_, Some(t))) if t == "sysmain"));
    shot(&mut h, "confirm");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.state().confirm.is_none() && !h.state().worker.busy);
}

fn listed(id: &str, name: &str, version: &str, available: Option<&str>) -> (String, Listed) {
    (id.to_lowercase(), Listed { id: id.into(), name: name.into(), version: version.into(), available: available.map(Into::into) })
}

/// Made-up installed apps; no button that changes anything is confirmed.
#[test]
fn installed_apps_updates_and_sets() {
    use super::installer::View;
    let mut h = open(Tab::Installer, true);
    h.state_mut().installed = [
        listed("Git.Git", "Git", "2.50.0", Some("2.52.0")),
        listed("OpenJS.NodeJS.LTS", "Node.js (LTS)", "24.1.0", None),
        listed("Odd.App", "Odd app", "Unknown", Some("3.0")),
        listed("Microsoft.AppInstaller", "App Installer", "1.28", None),
    ]
    .into();
    h.state_mut().pkg_view = View::Group("Git & diff");
    h.run_steps(5);
    assert!(h.query_by_role_and_label(egui::Role::CheckBox, "Git").is_none(), "installed apps cannot be picked again");
    assert!(h.query_by_label("2.50.0, update to 2.52.0").is_some());
    shot(&mut h, "installed-card");
    h.state_mut().pkg_view = View::Updates;
    h.run_steps(5);
    assert!(!h.get_by_label("Update all (1)").accesskit_node().is_disabled(), "unknown versions are left out");
    shot(&mut h, "updates");
    h.state_mut().pkg_view = View::Installed;
    h.run_steps(5);
    assert!(h.query_by_label("Uninstall App Installer").is_none(), "winget itself is locked");
    shot(&mut h, "installed");
    h.get_by_label("Uninstall Git").click();
    h.run_steps(5);
    assert!(matches!(&h.state().confirm, Some(Confirm::Run(a)) if a.danger));
    shot(&mut h, "uninstall");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.state().confirm.is_none() && !h.state().worker.busy);

    h.state_mut().pkg_view = View::Bundles;
    h.run_steps(5);
    shot(&mut h, "bundles");
    let front = &crate::installer::BUNDLES[0];
    let left = front.ids.iter().filter(|id| !h.state().is_installed(id)).count();
    assert!(left < front.ids.len());
    h.get_all_by_label(&format!("Select {left}")).next().unwrap().click();
    h.run_steps(5);
    assert!(h.state().packages.len() == left && h.state().pkg_view == View::Selected);
    shot(&mut h, "bundle-selected");
}

#[test]
fn setup_file_fills_the_selection_only() {
    use crate::setup_file::Setup;
    let mut h = open(Tab::Settings, true);
    h.state_mut().installed = [listed("Git.Git", "Git", "2.52.0", None)].into();
    h.state_mut().scan.states.insert("game-mode", State::Off);
    h.run_steps(3);
    h.get_by_label("Save setup").click();
    h.run_steps(5);
    let c = super::settings::SaveChoice { selected: true, installed: true, settings: true };
    let made = h.state().build_setup(&c);
    assert_eq!(made.packages, ["Git.Git"]);
    shot(&mut h, "setup-save");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    let file = Setup { packages: vec!["git.git".into(), "GoLang.Go".into(), "Some.Other".into()], settings: vec!["game-mode".into()], ..Default::default() };
    h.state_mut().setup.load = Some((file, 1));
    h.run_steps(5);
    shot(&mut h, "setup-load");
    h.get_by_label("Add to selection").click();
    h.run_steps(5);
    let s = h.state();
    assert_eq!(s.packages, ["GoLang.Go".to_owned(), "Some.Other".to_owned()].into());
    assert!(s.tweaks.contains("game-mode") && s.custom == ["Some.Other"] && !s.worker.busy);
}

/// Real data for reading; edits stay in memory.
#[test]
fn dev_sections() {
    use super::dev::Section;
    use crate::devenv::Var;
    use crate::reg::Root;
    let mut h = open(Tab::Dev, true);
    wait(&mut h);
    shot(&mut h, "dev-features");
    let info = h.state_mut().dev.info.as_mut().expect("developer scan");
    info.user_path = vec![r"C:\Windows".into(), r"C:\No\Such\Folder".into(), r"c:\windows\".into()];
    info.machine_path = vec![r"C:\Windows\System32".into()];
    info.vars = vec![
        Var { root: Root::User, name: "JAVA_HOME".into(), value: r"C:\Java".into(), lock: None },
        Var { root: Root::User, name: "MY_API_KEY".into(), value: "sk-very-secret".into(), lock: Some("Looks like a password or key") },
    ];
    h.state_mut().dev.section = Section::Path;
    h.run_steps(5);
    shot(&mut h, "dev-path");
    h.get_by_label("Remove 2 unneeded").click();
    h.run_steps(5);
    assert_eq!(h.state().dev.user_path.as_deref(), Some(&[r"C:\Windows".to_owned()][..]));
    assert!(!h.get_by_label("Save PATH").accesskit_node().is_disabled());
    shot(&mut h, "dev-path-edited");
    h.get_by_label("Discard edits").click();
    h.run_steps(5);
    assert!(h.state().dev.user_path.is_none());
    h.state_mut().dev.section = Section::Vars;
    h.run_steps(5);
    assert!(h.query_by_label_contains("very-secret").is_none() && h.query_by_label("Edit MY_API_KEY").is_none());
    shot(&mut h, "dev-vars");
    h.get_by_label("Delete JAVA_HOME").click();
    h.run_steps(5);
    assert!(matches!(h.state().confirm, Some(Confirm::Run(_))));
    h.get_by_label("Cancel").click();
    h.state_mut().dev.section = Section::Git;
    h.run_steps(5);
    shot(&mut h, "dev-git");
    h.state_mut().dev.section = Section::Ports;
    h.state_mut().dev.show_system = true;
    // Only rows in view are drawn, and this PC may have any number of them.
    let tall = 1000.0 + 44.0 * h.state().dev.info.as_ref().unwrap().ports.len() as f32;
    h.set_size([1180.0, tall].into());
    h.run_steps(5);
    let ports = &h.state().dev.info.as_ref().unwrap().ports;
    let locked = ports.iter().filter(|p| p.lock.is_some()).count();
    assert!(ports.iter().any(|p| p.port == 135 && p.lock.is_some()), "RPC is part of Windows");
    assert_eq!(h.query_all_by_label("Locked").count(), locked);
    h.set_size([1180.0, 780.0].into());
    h.run_steps(5);
    shot(&mut h, "dev-ports");
}

#[test]
fn settings_that_did_not_stay() {
    let mut h = open(Tab::Dashboard, true);
    let sid = h.state().env.sid.clone();
    let title = crate::tweaks::find("game-mode").unwrap().title;
    let entry = |undone| Entry {
        tweak: "game-mode".into(),
        title: title.into(),
        prior: Prior::Service { name: "x".into(), start: "auto".into(), running: true },
        undone,
    };
    let snap = |id: &str, undone| Snapshot {
        id: id.into(), created: "2026-01-31 12:00:00".into(), os: "older Windows".into(), user: "PC\\User".into(), sid: sid.clone(), restore_point: None, entries: vec![entry(undone)],
    };
    h.state_mut().snapshots = vec![snap("a", true)];
    h.state_mut().scan.states.insert("game-mode", State::Off);
    assert!(h.state().resets().is_empty(), "undone on purpose");
    h.state_mut().snapshots = vec![snap("a", false)];
    h.run_steps(5);
    assert_eq!(h.state().resets().len(), 1);
    shot(&mut h, "resets");
    h.get_by_label("Ignore").click();
    h.run_steps(5);
    assert!(h.state().resets().is_empty());
    h.state_mut().prefs.ignored.clear();
    h.state_mut().scan.states.insert("game-mode", State::Applied);
    assert!(h.state().resets().is_empty());
}

#[test]
fn node_modules_need_consent() {
    use crate::cleaner::Module;
    let mut h = open(Tab::Storage, true);
    let old = std::time::SystemTime::now() - Duration::from_secs(200 * 24 * 3600);
    let module = |p: &str, used| Module { path: PathBuf::from(p).join("node_modules"), project: p.into(), size: 400 << 20, used: Some(used) };
    h.state_mut().storage.scanned_large = true;
    h.state_mut().storage.modules = vec![module(r"D:\old-shop", old), module(r"D:\current", std::time::SystemTime::now())];
    h.run_steps(5);
    h.get_by_label("Select unused for 90 days (1)").scroll_to_me();
    h.run_steps(20);
    h.get_by_label("Select unused for 90 days (1)").click();
    h.run_steps(5);
    shot(&mut h, "modules");
    h.get_by_label("Delete selected folders...").scroll_to_me();
    h.run_steps(20);
    h.get_by_label("Delete selected folders...").click();
    h.run_steps(5);
    let r = h.state().storage.review.as_ref().unwrap();
    assert_eq!(r.req.modules, [PathBuf::from(r"D:\old-shop\node_modules")]);
    assert!(r.req.permanent && r.req.files.is_empty());
    assert!(h.get_by_label("Delete now").accesskit_node().is_disabled(), "needs the tick first");
    shot(&mut h, "modules-confirm");
}

/// Read-only: looks at the page and the questions, and never confirms one.
#[test]
fn picture_gallery() {
    use crate::walls::Photo;
    let mut h = open(Tab::Style, true);
    h.state_mut().style.section = super::style::Section::Pictures;
    h.state_mut().style.gallery.show(vec![Photo::sample("abc123", 7680, 4320), Photo::sample("abc124", 3840, 2160)]);
    h.state_mut().style.look.wallpaper = r"C:\ProgramData\WinForge\wallpapers\wallhaven-abc124.jpg".into();
    h.run_steps(5);
    // The one on the desktop says so, and only the 8K one is marked.
    assert!(h.query_by_label("In use").is_some() && h.query_all_by_label("Apply").count() == 1);
    h.state_mut().env = Arc::new(Env::detect(false, None));
    h.run_steps(3);
    assert!(h.get_by_label("Apply").accesskit_node().is_disabled(), "preview mode changes nothing");
    if std::env::var_os("WINFORGE_SHOTS").is_none() {
        return;
    }
    // Pictures from the internet, for looking at.
    h.state_mut().env = Arc::new({ let mut e = Env::detect(false, None); e.elevated = true; e });
    h.state_mut().prefs.romanian = true;
    h.set_size([1180.0, 1000.0].into());
    let ctx = h.ctx.clone();
    for (i, name) in [(0, "cars"), (2, "weapons"), (7, "space"), (11, "hackers")] {
        h.state_mut().style.gallery.pick(&ctx, i);
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(15) && h.state().style.gallery.loading() {
            std::thread::sleep(Duration::from_millis(50));
            h.step();
        }
        h.run_steps(5);
        shot(&mut h, &format!("photos-{name}"));
    }
}

#[test]
fn style_page() {
    let mut h = open(Tab::Style, true);
    let t = &crate::style::THEMES[1];
    let ids = |id: &str| crate::style::OPTIONS.iter().position(|o| o.id == id).unwrap();
    let look = &mut h.state_mut().style.look;
    look.accent = t.accent;
    look.values[ids("apps")] = 0;
    look.values[ids("system")] = 0;
    look.wallpaper_lost = true;
    h.run_steps(5);
    assert!(h.query_by_label("In use").is_some() && h.query_by_label_contains("Undo cannot bring back").is_some());
    h.get_by_role_and_label(egui::Role::CheckBox, "Also change the wallpaper").click();
    h.run_steps(5);
    assert!(h.query_by_label_contains("Undo cannot bring back").is_none());
    h.get_by_label("Restart Explorer").click();
    h.run_steps(5);
    assert!(matches!(&h.state().confirm, Some(Confirm::Run(a)) if matches!(a.job, Job::RestartExplorer)));
    h.get_by_label("Cancel").click();
    h.run_steps(5);
    h.state_mut().env = Arc::new(Env::detect(false, None));
    h.run_steps(5);
    assert!(h.query_all_by_label("Apply").all(|b| b.accesskit_node().is_disabled()), "preview mode changes nothing");
}

fn sample_programs() -> crate::programs::Found {
    use crate::programs::{Kind, Program};
    let p = |name: &str, kind, folder: &str, exe: &str, more| Program {
        name: name.into(), publisher: "Example".into(), version: "1.2.3".into(), kind, folder: folder.into(), exe: PathBuf::from(folder).join(exe),
        dirs: vec![folder.into()], vars: Vec::new(), more, icon: None,
    };
    let mut list = vec![
        p("Blender", Kind::Program, r"Q:\Blender\blender-5.3.1", "blender-launcher.exe", 1),
        p("Java (jdk-21)", Kind::Tool, r"Q:\Java\jdk-21\bin", "javac.exe", 30),
        p("Space Game with quite a long name that does not fit: Definitive Edition", Kind::Game, r"Q:\Games\Space Game", "space.exe", 0),
    ];
    list.extend((0..400).map(|n| p(&format!("Tool {n}"), Kind::Tool, &format!(r"Q:\Tools\{n}"), "tool.exe", 0)));
    // In PATH on every PC.
    let mut ping = p("Ping", Kind::Tool, "", "ping.exe", 0);
    ping.folder = crate::exec::system_dir();
    ping.dirs = vec![ping.folder.clone()];
    ping.exe = ping.folder.join("ping.exe");
    list.push(ping);
    crate::programs::Found { list, cancelled: false }
}

#[test]
fn programs_page() {
    let mut h = open(Tab::Programs, true);
    let start = Instant::now();
    while h.state().programs.drives.as_ref().is_none_or(|d| d.get().is_none()) {
        assert!(start.elapsed() < Duration::from_secs(40));
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.run_steps(5);
    let drives = h.state().programs.drives.as_ref().unwrap().get().unwrap().clone();
    assert!(drives.iter().filter(|d| d.windows).count() == 1);
    assert!(h.state().programs.picked_drives.iter().all(|p| drives.iter().any(|d| d.root == *p && !d.windows)));
    let letter = drives[0].root.to_string_lossy().trim_end_matches('\\').to_owned();
    let before = h.state().programs.picked_drives.contains(&drives[0].root);
    h.get_by_label(&format!("Drive {letter}")).click();
    h.run_steps(3);
    assert_ne!(h.state().programs.picked_drives.contains(&drives[0].root), before);
    h.state_mut().programs.picked_drives.clear();
    h.run_steps(3);
    assert!(h.get_by_label("Find programs").accesskit_node().is_disabled());
    assert!(h.query_by_label("Add to Windows").is_none());

    let has = |h: &Harness<'static, App>, name| h.query_by_role_and_label(egui::Role::CheckBox, name).is_some();
    let env = h.state().env.clone();
    h.state_mut().programs.set(sample_programs(), &env);
    h.run_steps(5);
    assert!(!has(&h, "Ping") && has(&h, "Blender"));
    assert!(h.get_by_label("Add to Windows").accesskit_node().is_disabled());
    h.get_by_label("Already known (1)").click();
    h.run_steps(5);
    assert!(has(&h, "Ping") && !has(&h, "Blender"));
    h.get_by_label("Not known to Windows (403)").click();
    h.run_steps(5);
    h.get_by_role_and_label(egui::Role::CheckBox, "Blender").click();
    h.run_steps(5);
    assert!(h.state().programs.picked.len() == 1 && !h.get_by_label("Add to Windows").accesskit_node().is_disabled());
    shot(&mut h, "programs-sample");
    h.set_size([900.0, 600.0].into());
    h.run_steps(5);
    shot(&mut h, "programs-sample-900");
    h.state_mut().programs.search = "jdk".into();
    h.run_steps(3);
    h.get_by_label("Select all").click();
    h.run_steps(3);
    assert_eq!(h.state().programs.picked.len(), 2);
    for t in ["Add to PATH", "Add to the Start menu"] {
        h.get_by_role_and_label(egui::Role::CheckBox, t).click();
    }
    h.run_steps(3);
    assert!(h.get_by_label("Add to Windows").accesskit_node().is_disabled(), "nowhere to add to");
    h.get_by_role_and_label(egui::Role::CheckBox, "Add to PATH").click();
    h.state_mut().env = Arc::new(Env::detect(false, None));
    h.run_steps(3);
    assert!(h.get_by_label("Add to Windows").accesskit_node().is_disabled(), "preview mode changes nothing");
}

/// Real programs, for pictures: `WINFORGE_SCAN` names the drives.
#[test]
fn programs_real() {
    let Ok(v) = std::env::var("WINFORGE_SCAN") else { return };
    let mut h = open(Tab::Programs, true);
    h.state_mut().start(Job::FindPrograms(v.split(';').map(PathBuf::from).collect()));
    wait(&mut h);
    assert!(!h.state().programs.rows.is_empty());
    h.state_mut().programs.show = super::programs::Show::All;
    h.state_mut().programs.picked.extend([1, 3]);
    for (name, mode, romanian, size) in [("dark", Mode::Dark, false, [1180.0, 1000.0]), ("light", Mode::Light, false, [1180.0, 1000.0]), ("ro", Mode::Dark, true, [900.0, 700.0])] {
        h.state_mut().prefs = Prefs { mode, romanian, ..Default::default() };
        h.set_size(size.into());
        h.run_steps(10);
        shot(&mut h, &format!("programs-real-{name}"));
    }
    for m in super::lang::MISSING.take() {
        println!("Not translated: {m}");
    }
}
