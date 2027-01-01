//! The tweak engine: expands catalog entries into concrete steps for this PC, and can
//! compare (preview/detect), apply and undo each step.

pub mod appx;
pub mod catalog;

use std::collections::HashMap;
use std::path::PathBuf;

use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STOPPED,
};

use crate::backup::{Prior, Session};
use crate::elevation::wide;
use crate::exec::{self, ps_quote, sys32};
use crate::{devenv, features};
use crate::network;
use crate::performance;
use crate::reg::{self, RawVal, Root};
use crate::sysinfo::Env;
use appx::AppxApp;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Debloat,
    System,
    Network,
    Dev,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Risk {
    Safe,
    Moderate,
    Extreme,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Start {
    Disabled,
    Auto,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plan {
    Balanced,
    High,
    Ultimate,
}

const HIGH_GUID: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
const ULTIMATE_TEMPLATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
/// Fixed GUID for our copy, so applying twice does not add a second plan.
const ULTIMATE_GUID: &str = "5f0e0c11-7a1d-4c1e-9b63-57494e464f52";

impl Plan {
    pub fn guid(self) -> &'static str {
        match self {
            Plan::Balanced => "381b4222-f694-41f0-9685-ff5bb260df2e",
            Plan::High => HIGH_GUID,
            Plan::Ultimate => ULTIMATE_GUID,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Plan::Balanced => "Balanced",
            Plan::High => "High performance",
            Plan::Ultimate => "Ultimate Performance",
        }
    }
}

/// Catalog-level operation; some depend on which adapters this PC has.
pub enum Op {
    Dword(Root, &'static str, &'static str, u32),
    Text(Root, &'static str, &'static str, &'static str),
    Service(&'static str, Start),
    Task(&'static str),
    Power(Plan),
    HibernateOff,
    OneDrive,
    WindowedOpt,
    NagleOff,
    NicPowerOff,
    /// Optional Windows feature, switched on.
    Feature(&'static str),
    /// Advanced adapter property, changed only where the driver already exposes it.
    NicValue(&'static str, &'static str),
}

pub struct Tweak {
    pub id: &'static str,
    pub page: Page,
    pub group: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub risk: Risk,
    pub warning: &'static str,
    pub reboot: bool,
    pub security: bool,
    builds: (u32, u32),
    ops: &'static [Op],
}

const fn t(
    id: &'static str,
    page: Page,
    group: &'static str,
    title: &'static str,
    desc: &'static str,
    risk: Risk,
    ops: &'static [Op],
) -> Tweak {
    Tweak {
        id,
        page,
        group,
        title,
        desc,
        risk,
        ops,
        warning: "",
        reboot: false,
        security: false,
        builds: (0, u32::MAX),
    }
}

impl Tweak {
    const fn warn(mut self, w: &'static str) -> Self {
        self.warning = w;
        self
    }
    const fn reboot(mut self) -> Self {
        self.reboot = true;
        self
    }
    const fn security(mut self) -> Self {
        self.security = true;
        self
    }
    const fn builds(mut self, min: u32, max: u32) -> Self {
        self.builds = (min, max);
        self
    }

    pub fn applies_to(&self, build: u32) -> bool {
        (self.builds.0..=self.builds.1).contains(&build)
    }

    pub fn steps(&self, env: &Env) -> Vec<Step> {
        if !self.applies_to(env.build) {
            return Vec::new();
        }
        self.ops.iter().flat_map(|op| expand(op, env)).collect()
    }
}

pub fn find(id: &str) -> Option<&'static Tweak> {
    catalog::TWEAKS.iter().find(|t| t.id == id)
}

#[derive(Clone, Debug)]
pub struct Installed {
    pub full_name: String,
    pub family: String,
}
pub type AppxMap = HashMap<String, Installed>;

/// One concrete change on this PC.
#[derive(Clone)]
pub enum Step {
    Reg { root: Root, path: String, name: String, val: RawVal },
    Service { name: String, start: Start },
    Task { path: String, enable: bool },
    Power(Plan),
    HibernateOff,
    OneDrive,
    Appx { app: &'static AppxApp, pkg: Installed, all_users: bool },
    /// Comma-separated servers; both empty means automatic.
    Dns { guid: String, nic: String, v4: String, v6: String },
    /// Stop until restored or restarted; the start type stays as it is.
    StopService { name: String },
    PauseProcess { pid: u32, created: u64, name: String },
    RegDelete { root: Root, path: String, name: String },
    Feature { name: String },
    /// One setting in the user's Git configuration file.
    Git { exe: PathBuf, file: String, key: String, value: String },
    /// Folders at the end of the user's PATH.
    AddPath { dirs: Vec<String> },
    Shortcut { link: PathBuf, target: PathBuf },
}

pub struct Change {
    pub target: String,
    pub from: String,
    pub to: String,
    pub needed: bool,
}

fn service_key(name: &str) -> String {
    format!(r"SYSTEM\CurrentControlSet\Services\{name}")
}

fn expand(op: &Op, env: &Env) -> Vec<Step> {
    let lm = |path: String, name: &str, val: RawVal| Step::Reg {
        root: Root::Machine,
        path,
        name: name.into(),
        val,
    };
    match *op {
        Op::Dword(root, path, name, v) => {
            vec![Step::Reg { root, path: path.into(), name: name.into(), val: RawVal::dword(v) }]
        }
        Op::Text(root, path, name, v) => {
            vec![Step::Reg { root, path: path.into(), name: name.into(), val: RawVal::sz(v) }]
        }
        Op::Service(name, start) => reg::dword(&service_key(name), "Start")
            .map(|_| Step::Service { name: name.into(), start })
            .into_iter()
            .collect(),
        Op::Task(path) => task_enabled(path).map(|_| Step::Task { path: path.into(), enable: false }).into_iter().collect(),
        Op::Power(p) => vec![Step::Power(p)],
        Op::HibernateOff => vec![Step::HibernateOff],
        Op::Feature(name) => features::enabled(name).map(|_| Step::Feature { name: name.into() }).into_iter().collect(),
        Op::OneDrive => {
            if onedrive_installed(env) { vec![Step::OneDrive] } else { Vec::new() }
        }
        Op::WindowedOpt => {
            const PATH: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";
            const NAME: &str = "DirectXUserGlobalSettings";
            let cur = reg::text(Root::User, &env.sid, PATH, NAME).unwrap_or_default();
            vec![Step::Reg {
                root: Root::User,
                path: PATH.into(),
                name: NAME.into(),
                val: RawVal::sz(&merge_setting(&cur, "SwapEffectUpgradeEnable", "1")),
            }]
        }
        Op::NagleOff => network::adapters()
            .into_iter()
            .filter(|n| n.connected)
            .flat_map(|n| {
                ["TcpAckFrequency", "TCPNoDelay"]
                    .map(|v| lm(format!(r"{}\{}", network::TCP4, n.guid), v, RawVal::dword(1)))
            })
            .collect(),
        // 0x18 = clear "allow the computer to turn off this device to save power".
        Op::NicPowerOff => network::adapters()
            .into_iter()
            .map(|n| lm(n.key, "PnPCapabilities", RawVal::dword(24)))
            .collect(),
        Op::NicValue(name, v) => network::adapters()
            .into_iter()
            .filter(|n| reg::lm_text(&n.key, name).is_some())
            .map(|n| lm(n.key, name, RawVal::sz(v)))
            .collect(),
    }
}

/// Set one `key=value;` pair and keep the others.
fn merge_setting(cur: &str, key: &str, val: &str) -> String {
    let mut out: String = cur
        .split(';')
        .filter(|p| !p.is_empty() && p.split('=').next() != Some(key))
        .map(|p| format!("{p};"))
        .collect();
    out.push_str(&format!("{key}={val};"));
    out
}

/// `None` if the task does not exist (or cannot be read without elevation).
fn task_enabled(path: &str) -> Option<bool> {
    let (code, xml) = exec::run(&sys32("schtasks.exe"), &["/query", "/tn", path, "/xml"]).ok()?;
    (code == 0).then(|| task_xml_enabled(&xml))
}

fn set_task(path: &str, on: bool) -> Result<(), String> {
    exec::tool("schtasks.exe", &["/change", "/tn", path, if on { "/enable" } else { "/disable" }]).map(drop)
}

/// Triggers have their own `<Enabled>`; only the one inside `<Settings>` counts.
fn task_xml_enabled(xml: &str) -> bool {
    xml.split_once("<Settings>")
        .and_then(|(_, rest)| rest.split_once("</Settings>"))
        .is_none_or(|(settings, _)| !settings.contains("<Enabled>false</Enabled>"))
}

pub fn service_running(name: &str) -> bool {
    service_state(name) == Some(SERVICE_RUNNING)
}

/// True once a service has fully stopped (or does not exist).
pub fn service_stopped(name: &str) -> bool {
    service_state(name).is_none_or(|s| s == SERVICE_STOPPED)
}

fn service_state(name: &str) -> Option<u32> {
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return None;
        }
        let svc = OpenServiceW(scm, wide(name).as_ptr(), SERVICE_QUERY_STATUS);
        let mut st: SERVICE_STATUS = std::mem::zeroed();
        let ok = !svc.is_null() && QueryServiceStatus(svc, &mut st) != 0;
        if !svc.is_null() {
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
        ok.then_some(st.dwCurrentState)
    }
}

fn start_label(start: u32, delayed: bool) -> &'static str {
    match (start, delayed) {
        (2, true) => "delayed-auto",
        (2, false) => "auto",
        (3, _) => "demand",
        (4, _) => "disabled",
        (1, _) => "system",
        _ => "boot",
    }
}

fn service_start(name: &str) -> (u32, bool) {
    let key = service_key(name);
    (reg::dword(&key, "Start").unwrap_or(3), reg::dword(&key, "DelayedAutostart") == Some(1))
}

/// First GUID in a powercfg output line; the text around it is localised.
fn find_guid(s: &str) -> Option<String> {
    s.split(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
        .find(|w| w.len() == 36 && w.matches('-').count() == 4)
        .map(str::to_lowercase)
}

pub fn active_plan() -> Result<String, String> {
    find_guid(&exec::tool("powercfg.exe", &["/getactivescheme"])?)
        .ok_or_else(|| "could not read the active power plan".into())
}

fn plan_exists(guid: &str) -> bool {
    exec::tool("powercfg.exe", &["/list"]).is_ok_and(|o| o.to_lowercase().contains(guid))
}

fn hibernate_on() -> bool {
    const KEY: &str = r"SYSTEM\CurrentControlSet\Control\Power";
    reg::dword(KEY, "HibernateEnabled").or_else(|| reg::dword(KEY, "HibernateEnabledDefault"))
        == Some(1)
}

fn onedrive_installed(env: &Env) -> bool {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OneDriveSetup.exe";
    [Root::User, Root::Machine]
        .iter()
        .any(|&r| matches!(reg::open(r, &env.sid, KEY), Ok(Some(_))))
}

fn onedrive_setup() -> Result<std::path::PathBuf, String> {
    let system = sys32("OneDriveSetup.exe");
    let wow = system.parent().and_then(|p| p.parent()).map(|w| w.join(r"SysWOW64\OneDriveSetup.exe"));
    [Some(system), wow]
        .into_iter()
        .flatten()
        .find(|p| p.exists())
        .ok_or_else(|| "OneDriveSetup.exe is not in the Windows folder; remove OneDrive in Settings > Apps instead".into())
}

impl Step {
    /// Compare the current state with the wanted one. Never changes anything.
    pub fn change(&self, env: &Env) -> Change {
        match self {
            Step::Reg { root, path, name, val } => {
                let cur = reg::read(*root, &env.sid, path, name);
                let hive = if *root == Root::Machine { "HKLM" } else { "HKCU" };
                Change {
                    target: format!(r"{hive}\{path}\{name}"),
                    needed: !matches!(&cur, Ok(Some(c)) if c == val),
                    from: match cur {
                        Ok(Some(v)) => v.show(),
                        Ok(None) => "not set".into(),
                        Err(e) => format!("unreadable ({e})"),
                    },
                    to: val.show(),
                }
            }
            Step::RegDelete { root, path, name } => {
                let cur = reg::read(*root, &env.sid, path, name).ok().flatten();
                Change {
                    target: format!(r"{}\{path}\{name}", if *root == Root::Machine { "HKLM" } else { "HKCU" }),
                    needed: cur.is_some(),
                    from: cur.map_or_else(|| "not set".into(), |v| v.show()),
                    to: "not set".into(),
                }
            }
            Step::Feature { name } => {
                let on = features::enabled(name) == Some(true);
                Change {
                    target: format!("Windows feature {name}"),
                    from: if on { "on" } else { "off" }.into(),
                    to: "on, after a restart".into(),
                    needed: !on,
                }
            }
            Step::Git { exe, file, key, value } => {
                let cur = devenv::git_get(exe, file, key);
                Change {
                    target: format!("Git {key}"),
                    needed: cur.as_ref() != Some(value),
                    from: cur.unwrap_or_else(|| "not set".into()),
                    to: value.clone(),
                }
            }
            Step::AddPath { dirs } => {
                let have: Vec<String> = devenv::read_path(env, Root::User).iter().map(|p| devenv::norm(p)).collect();
                Change {
                    target: "User PATH".into(),
                    from: format!("{} folders", have.len()),
                    to: format!("also {}", dirs.join("; ")),
                    needed: dirs.iter().any(|d| !have.contains(&devenv::norm(d))),
                }
            }
            Step::Shortcut { link, target } => Change {
                target: link.display().to_string(),
                from: if link.exists() { "exists" } else { "not set" }.into(),
                to: target.display().to_string(),
                needed: !link.exists(),
            },
            Step::Service { name, start: want } => {
                let (start, delayed) = service_start(name);
                let off = *want == Start::Disabled;
                Change {
                    target: format!("Service {name}"),
                    from: start_label(start, delayed).into(),
                    to: if off { "disabled, stopped" } else { "auto, from the next restart" }.into(),
                    needed: (start == 4) != off,
                }
            }
            Step::Task { path, enable } => {
                let label = |on| if on { "enabled" } else { "disabled" }.to_owned();
                let on = task_enabled(path).unwrap_or(!enable);
                Change {
                    target: format!("Task {path}"),
                    from: label(on),
                    to: label(*enable),
                    needed: on != *enable,
                }
            }
            Step::StopService { name } => Change {
                target: format!("Service {name}"),
                from: "running".into(),
                to: "stopped for this session".into(),
                needed: service_running(name),
            },
            Step::PauseProcess { pid, created, name } => {
                let cur = performance::process_info(*pid).filter(|i| i.0 == *created);
                Change {
                    target: format!("{name} (process {pid})"),
                    from: "normal speed".into(),
                    to: "lowest priority, efficiency mode".into(),
                    needed: cur.is_some_and(|i| i.1 != performance::PAUSED),
                }
            }
            Step::Power(p) => {
                let cur = active_plan().unwrap_or_default();
                Change {
                    target: "Active power plan".into(),
                    needed: cur != p.guid(),
                    from: cur,
                    to: p.label().into(),
                }
            }
            Step::HibernateOff => {
                let on = hibernate_on();
                Change {
                    target: "Hibernation".into(),
                    from: if on { "on" } else { "off" }.into(),
                    to: "off".into(),
                    needed: on,
                }
            }
            Step::OneDrive => Change {
                target: "OneDrive".into(),
                from: "installed".into(),
                to: "uninstalled".into(),
                needed: true,
            },
            Step::Appx { pkg, all_users, .. } => Change {
                target: format!("App package {}", pkg.full_name),
                from: "installed".into(),
                to: if *all_users {
                    "removed for all users, not added for new accounts"
                } else {
                    "removed for this user"
                }
                .into(),
                needed: true,
            },
            Step::Dns { guid, nic, v4, v6 } => {
                let cur = network::static_dns(guid);
                let want = (v4.clone(), v6.clone());
                let show = |(a, b): &(String, String)| match (a.is_empty(), b.is_empty()) {
                    (true, true) => "automatic (DHCP)".to_owned(),
                    (false, true) => a.clone(),
                    (true, false) => b.clone(),
                    _ => format!("{a},{b}"),
                };
                Change {
                    target: format!("DNS on {nic}"),
                    needed: cur != want,
                    from: show(&cur),
                    to: show(&want),
                }
            }
        }
    }

    /// Save the current state to the session's snapshot, then make the change.
    /// Returns an optional note for the log.
    pub fn apply(&self, env: &Env, s: &mut Session, tweak: &str, title: &str) -> Result<Option<String>, String> {
        match self {
            Step::Reg { root, path, name, val } => {
                let io = |e: std::io::Error| format!("{path}\\{name}: {e}");
                let prior = reg::read(*root, &env.sid, path, name).map_err(io)?;
                let key_existed = reg::open(*root, &env.sid, path).map_err(io)?.is_some();
                s.record(tweak, title, Prior::Reg {
                    root: *root,
                    path: path.clone(),
                    name: name.clone(),
                    prior,
                    key_existed,
                })?;
                if let Err(e) = reg::write(*root, &env.sid, path, name, val) {
                    s.forget_last();
                    return Err(match e.raw_os_error() {
                        // Windows guards a few settings with its own driver, even from administrators.
                        Some(5) if env.elevated && tweak == "widgets" => "Windows protects this setting. Remove 'Widgets platform' from the app list on this page instead".into(),
                        Some(5) if env.elevated => format!("Windows protects this setting and refused the change ({path}\\{name})"),
                        _ => io(e),
                    });
                }
                Ok(None)
            }
            Step::RegDelete { root, path, name } => {
                let io = |e: std::io::Error| format!("{path}\\{name}: {e}");
                let prior = reg::read(*root, &env.sid, path, name).map_err(io)?;
                s.record(tweak, title, Prior::Reg { root: *root, path: path.clone(), name: name.clone(), prior, key_existed: true })?;
                // The empty key alone would still hide the component behind it.
                let keep_key = !path.ends_with("InprocServer32");
                reg::restore(*root, &env.sid, path, name, None, keep_key).map_err(io)?;
                Ok(None)
            }
            Step::Feature { name } => {
                s.record(tweak, title, Prior::Feature { name: name.clone() })?;
                features::set(name, true)?;
                Ok(None)
            }
            Step::AddPath { dirs } => {
                // Undo removes exactly what is new here.
                let have: Vec<String> = devenv::read_path(env, Root::User).iter().map(|p| devenv::norm(p)).collect();
                let new: Vec<String> = dirs.iter().filter(|d| !have.contains(&devenv::norm(d))).cloned().collect();
                s.record(tweak, title, Prior::AddedPath { dirs: new.clone() })?;
                devenv::add_to_path(env, devenv::USER_ENV, &new)?;
                Ok(None)
            }
            Step::Shortcut { link, target } => {
                s.record(tweak, title, Prior::Shortcut { link: link.clone() })?;
                if let Err(e) = crate::programs::create_link(link, target) {
                    s.forget_last();
                    return Err(e);
                }
                Ok(None)
            }
            Step::Git { exe, file, key, value } => {
                let prior = devenv::git_get(exe, file, key);
                s.record(tweak, title, Prior::Git { file: file.clone(), key: key.clone(), prior })?;
                devenv::git_set(exe, file, key, Some(value))?;
                Ok(None)
            }
            Step::Service { name, start: want } => {
                let (start, delayed) = service_start(name);
                let running = service_running(name);
                s.record(tweak, title, Prior::Service {
                    name: name.clone(),
                    start: start_label(start, delayed).into(),
                    running,
                })?;
                if *want == Start::Auto {
                    exec::tool("sc.exe", &["config", name, "start=", "auto"])?;
                    return Ok(None);
                }
                exec::tool("sc.exe", &["config", name, "start=", "disabled"])?;
                if running && let Err(e) = exec::tool("sc.exe", &["stop", name]) {
                    return Ok(Some(format!("{name} is disabled but still running until restart ({e})")));
                }
                Ok(None)
            }
            Step::Task { path, enable } => {
                s.record(tweak, title, Prior::Task { path: path.clone(), enabled: !enable })?;
                set_task(path, *enable)?;
                Ok(None)
            }
            Step::StopService { name } => {
                s.record(tweak, title, Prior::StoppedService { name: name.clone() })?;
                exec::tool("sc.exe", &["stop", name])?;
                Ok(None)
            }
            Step::PauseProcess { pid, created, name } => {
                let Some((_, priority)) = performance::process_info(*pid).filter(|i| i.0 == *created) else {
                    return Ok(None);
                };
                let prior = Prior::PausedProcess { pid: *pid, created: *created, name: name.clone(), priority };
                s.record(tweak, title, prior)?;
                performance::set_process(*pid, performance::PAUSED, true)?;
                Ok(None)
            }
            Step::Power(p) => {
                let guid = p.guid();
                let exists = plan_exists(guid);
                s.record(tweak, title, Prior::Power {
                    guid: active_plan()?,
                    created: (!exists).then(|| guid.to_owned()),
                })?;
                if !exists {
                    let src = if *p == Plan::Ultimate { ULTIMATE_TEMPLATE } else { HIGH_GUID };
                    exec::tool("powercfg.exe", &["/duplicatescheme", src, guid]).map_err(|e| {
                        format!("this PC does not offer the {} plan ({e})", p.label())
                    })?;
                }
                exec::tool("powercfg.exe", &["/setactive", guid])?;
                Ok(None)
            }
            Step::HibernateOff => {
                s.record(tweak, title, Prior::Hibernate)?;
                exec::tool("powercfg.exe", &["/hibernate", "off"])?;
                Ok(None)
            }
            Step::OneDrive => {
                if !env.same_user {
                    return Err("OneDrive is installed per user; sign in with an administrator account to remove it".into());
                }
                let folders = env.onedrive_folders();
                if !folders.is_empty() {
                    return Err(format!(
                        "OneDrive is backing up {}. Turn off folder backup in OneDrive settings first, or those files would seem to vanish",
                        folders.join(", ")
                    ));
                }
                let setup = onedrive_setup()?;
                let (code, out) = exec::run(&setup, &["/uninstall"]).map_err(|e| e.to_string())?;
                if code != 0 {
                    return Err(format!("OneDriveSetup exited with code {code}: {}", exec::one_line(&out)));
                }
                s.record(tweak, title, Prior::OneDrive)?;
                Ok(None)
            }
            Step::Appx { app, pkg, all_users } => {
                let n = ps_quote(app.name);
                let user = user_arg(env);
                let script = if *all_users {
                    format!(
                        "Get-AppxPackage -AllUsers -Name {n} | Remove-AppxPackage -AllUsers;\
                         Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq {n} | \
                         Remove-AppxProvisionedPackage -Online | Out-Null;\
                         if(Get-AppxPackage {user} -Name {n}){{ throw 'the package is still installed' }}"
                    )
                } else {
                    format!(
                        "Remove-AppxPackage -Package {} {user};\
                         if(Get-AppxPackage {user} -Name {n}){{ throw 'the package is still installed' }}",
                        ps_quote(&pkg.full_name)
                    )
                };
                s.record(tweak, title, Prior::Appx {
                    name: app.name.into(),
                    full_name: pkg.full_name.clone(),
                    family: pkg.family.clone(),
                    store_id: app.store_id.into(),
                })?;
                exec::powershell(&script)?;
                Ok(None)
            }
            Step::Dns { guid, nic, v4, v6 } => {
                let (old4, old6) = network::static_dns(guid);
                s.record(tweak, title, Prior::Dns { guid: guid.clone(), nic: nic.clone(), v4: old4, v6: old6 })?;
                network::set_dns(guid, v4, v6)?;
                Ok(None)
            }
        }
    }
}

/// `-User <SID>` is only needed (and allowed) when acting for a different account.
fn user_arg(env: &Env) -> String {
    if env.same_user { String::new() } else { format!("-User {}", ps_quote(&env.sid)) }
}

/// Put back one recorded state.
pub fn undo(p: &Prior, env: &Env, winget: Option<&std::path::Path>) -> Result<(), String> {
    match p {
        Prior::Reg { root, path, name, prior, key_existed } => {
            reg::restore(*root, &env.sid, path, name, prior.as_ref(), *key_existed)
                .map_err(|e| format!("{path}\\{name}: {e}"))
        }
        Prior::Service { name, start, running } => {
            exec::tool("sc.exe", &["config", name, "start=", start])?;
            if *running && !service_running(name) {
                exec::tool("sc.exe", &["start", name])?;
            }
            Ok(())
        }
        Prior::Task { path, enabled } => set_task(path, *enabled),
        Prior::StoppedService { name } => {
            if service_stopped(name) {
                exec::tool("sc.exe", &["start", name])?;
            }
            Ok(())
        }
        Prior::PausedProcess { pid, created, priority, .. } => {
            match performance::process_info(*pid) {
                Some((c, _)) if c == *created => performance::set_process(*pid, *priority, false),
                // Closed since then; nothing to restore.
                _ => Ok(()),
            }
        }
        Prior::Power { guid, created } => {
            exec::tool("powercfg.exe", &["/setactive", guid])?;
            if let Some(c) = created {
                exec::tool("powercfg.exe", &["/delete", c])?;
            }
            Ok(())
        }
        Prior::Feature { name } => features::set(name, false),
        Prior::AddedPath { dirs } => devenv::remove_from_path(env, devenv::USER_ENV, dirs),
        Prior::Shortcut { link } => crate::programs::remove_link(link),
        Prior::Git { file, key, prior } => {
            let exe = devenv::git(env).ok_or("Git for Windows was not found")?;
            devenv::git_set(&exe, file, key, prior.as_deref())
        }
        Prior::Hibernate => exec::tool("powercfg.exe", &["/hibernate", "on"]).map(drop),
        Prior::OneDrive => {
            let (code, out) = exec::run(&onedrive_setup()?, &[] as &[&str]).map_err(|e| e.to_string())?;
            if code == 0 { Ok(()) } else { Err(format!("OneDriveSetup exited with code {code}: {}", exec::one_line(&out))) }
        }
        Prior::Dns { guid, v4, v6, .. } => network::set_dns(guid, v4, v6),
        Prior::Appx { name, full_name, family, store_id } => {
            if !env.same_user {
                return Err(format!("{name}: sign in as {} and reinstall it from the Store", env.user));
            }
            let script = format!(
                "$m=Join-Path $env:ProgramFiles ('WindowsApps\\'+{}+'\\AppxManifest.xml');\
                 if(Test-Path -LiteralPath $m){{ Add-AppxPackage -DisableDevelopmentMode -Register $m }}\
                 else{{ Add-AppxPackage -RegisterByFamilyName -MainPackage {} }}",
                ps_quote(full_name),
                ps_quote(family)
            );
            let Err(local) = exec::powershell(&script) else { return Ok(()) };
            let Some(winget) = winget.filter(|_| !store_id.is_empty()) else {
                return Err(format!("{name} is no longer on this PC; reinstall it from the Microsoft Store ({local})"));
            };
            let args = [
                "install", "--id", store_id, "--source", "msstore", "--silent",
                "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity",
            ];
            let (code, out) = exec::run(winget, &args).map_err(|e| e.to_string())?;
            if crate::installer::outcome(code).is_ok() {
                Ok(())
            } else {
                Err(format!("{name}: Store reinstall failed with code 0x{:08X}: {}", code as u32, exec::one_line(&out)))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off,
    Partial,
    Applied,
    Unavailable,
}

pub fn detect(tweak: &Tweak, env: &Env) -> State {
    let steps = tweak.steps(env);
    if steps.is_empty() {
        return State::Unavailable;
    }
    let needed = steps.iter().filter(|s| s.change(env).needed).count();
    match needed {
        0 => State::Applied,
        n if n == steps.len() => State::Off,
        _ => State::Partial,
    }
}

pub fn installed_appx(env: &Env) -> Result<AppxMap, String> {
    let out = exec::powershell(&format!(
        "Get-AppxPackage {} | ForEach-Object {{ $_.Name+'|'+$_.PackageFullName+'|'+$_.PackageFamilyName }}",
        user_arg(env)
    ))?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut p = l.trim().split('|');
            let name = p.next()?.to_owned();
            Some((name, Installed { full_name: p.next()?.into(), family: p.next()?.into() }))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_is_consistent() {
        let ids: HashSet<_> = catalog::TWEAKS.iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), catalog::TWEAKS.len(), "duplicate tweak id");
        for t in catalog::TWEAKS {
            assert!(t.risk != Risk::Extreme || !t.warning.is_empty(), "{} needs a warning", t.id);
        }
        for p in catalog::PRESETS {
            for id in p.tweaks {
                let t = find(id).unwrap_or_else(|| panic!("{}: unknown id {id}", p.name));
                assert!(!t.security && t.risk < Risk::Extreme, "{}: {id} is too risky", p.name);
            }
            assert!(!(p.tweaks.contains(&"power-high") && p.tweaks.contains(&"power-ultimate")));
        }
        let names: HashSet<_> = appx::APPS.iter().map(|a| a.name.to_lowercase()).collect();
        assert_eq!(names.len(), appx::APPS.len(), "duplicate app");
        for p in appx::PROTECTED {
            assert!(!names.contains(&p.to_lowercase()), "{p} must not be removable");
        }
    }

    #[test]
    fn parsers() {
        assert_eq!(merge_setting("", "A", "1"), "A=1;");
        assert_eq!(merge_setting("V=0;A=0;", "A", "1"), "V=0;A=1;");
        assert_eq!(
            find_guid("GUID schemă: 381b4222-f694-41f0-9685-ff5bb260df2e  (Echilibrat)").unwrap(),
            "381b4222-f694-41f0-9685-ff5bb260df2e"
        );
        let trigger_off = "<Triggers><Enabled>false</Enabled></Triggers><Settings><Enabled>true</Enabled></Settings>";
        assert!(task_xml_enabled(trigger_off));
        assert!(!task_xml_enabled("<Settings><Enabled>false</Enabled></Settings>"));
        assert!(task_xml_enabled("<Settings></Settings>"));
    }

    #[test]
    fn every_tweak_can_be_previewed_read_only() {
        let env = Env::detect(false, None);
        for t in catalog::TWEAKS.iter().filter(|t| !t.id.contains("tasks")) {
            for s in t.steps(&env) {
                assert!(!s.change(&env).target.is_empty());
            }
        }
    }
}
