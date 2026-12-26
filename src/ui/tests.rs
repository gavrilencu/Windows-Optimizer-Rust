//! Headless click-through tests. They scan the real PC read-only and never press Apply.
//! Set `WINFORGE_SHOTS` to a folder to also save what each step looks like. Then run one test
//! per process: several GPU devices torn down on parallel threads crash the graphics driver.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::{Harness, kittest::NodeT, kittest::Queryable};

use super::*;
use crate::backup::{Entry, Prior};

fn open(tab: Tab, pretend_elevated: bool) -> Harness<'static, App> {
    let mut env = Env::detect(false, None);
    env.elevated = pretend_elevated;
    let mut h = Harness::builder()
        .with_size([1180.0, 780.0])
        .build_eframe(|cc| App::new(cc, Arc::new(env), tab));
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
    h.get_all_by_label("Preview").nth(index).unwrap().click();
    wait(&mut h);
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
#[test]
fn all_pages() {
    let mut h = open(Tab::Dashboard, true);
    for size in [[1180.0, 780.0], [900.0, 600.0]] {
        h.set_size(size.into());
        for (tab, name, title, ..) in Tab::ALL {
            h.state_mut().tab = tab;
            wait(&mut h);
            assert!(h.query_all_by_label(title).count() >= 2, "{title}: sidebar and heading");
            shot(&mut h, &format!("page-{name}-{}", size[0]));
        }
    }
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
fn performance_sections() {
    use super::performance::Section;
    let mut h = open(Tab::Performance, false);
    wait(&mut h);
    assert!(h.state().perf.info.is_some());
    shot(&mut h, "perf-startup");
    for (s, name, label) in [
        (Section::Gpu, "perf-gpu", "Official driver page"),
        (Section::Profiles, "perf-power", "Start gaming session"),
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
