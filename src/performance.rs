//! Startup manager, GPU and interrupt-mode inspection, gaming session and input settings.
//!
//! This module only reads the system and *describes* changes as `Step`s. The shared engine in
//! `tweaks` applies them, so every change is recorded in a snapshot first and can be undone.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::NetworkManagement::WiFi::DEVPKEY_PciDevice_InterruptSupport;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetPriorityClass, GetProcessTimes, IDLE_PRIORITY_CLASS, OpenProcess,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
};
use windows_sys::Win32::UI::Accessibility::{FILTERKEYS, STICKYKEYS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETFILTERKEYS, SPI_GETSTICKYKEYS, SPI_SETFILTERKEYS, SPI_SETKEYBOARDDELAY,
    SPI_SETKEYBOARDSPEED, SPI_SETMOUSE, SPI_SETSTICKYKEYS, SystemParametersInfoW,
};

use crate::elevation::wide;
use crate::reg::{self, RawVal, Root};
use crate::sysinfo::{self, Env};
use crate::tweaks::{self, Plan, Start, Step};
use crate::worker::QuickItem;
use crate::{exec, installer};

// --------------------------------------------------------------------- startup

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Source {
    Registry,
    RunOnce,
    Folder,
    Service,
    Task,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Registry => "Registry",
            Source::RunOnce => "Run once",
            Source::Folder => "Startup folder",
            Source::Service => "Service",
            Source::Task => "Scheduled task",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum How {
    /// The switch Task Manager uses; the entry itself is never touched.
    Approved { root: Root, path: &'static str, name: String },
    Service(String),
    Task(String),
    ReadOnly,
}

#[derive(Clone, Debug)]
pub struct StartupItem {
    pub id: String,
    pub name: String,
    pub source: Source,
    pub command: String,
    pub publisher: String,
    pub enabled: bool,
    /// Why the entry cannot be changed here.
    pub lock: Option<&'static str>,
    pub tag: Option<&'static str>,
    how: How,
}

impl StartupItem {
    /// The change for this toggle. Locked entries are refused here, not just in the UI.
    pub fn toggle(&self, on: bool) -> Result<Step, String> {
        if let Some(why) = self.lock {
            return Err(format!("{} is locked: {why}", self.name));
        }
        Ok(match &self.how {
            How::Approved { root, path, name } => {
                // 12 bytes: state, then the time it was disabled.
                let mut bytes = vec![if on { 2 } else { 3 }, 0, 0, 0];
                bytes.extend(if on { 0 } else { sysinfo::filetime(SystemTime::now()) }.to_le_bytes());
                Step::Reg { root: *root, path: (*path).into(), name: name.clone(), val: RawVal { kind: 3, bytes } }
            }
            How::Service(name) => Step::Service {
                name: name.clone(),
                start: if on { Start::Auto } else { Start::Disabled },
            },
            How::Task(path) => Step::Task { path: path.clone(), enable: on },
            How::ReadOnly => return Err(format!("{} removes itself after running", self.name)),
        })
    }
}

const TELEMETRY_TASKS: &[&str] = &[
    r"\microsoft\windows\application experience\microsoft compatibility appraiser",
    r"\microsoft\windows\application experience\programdataupdater",
    r"\microsoft\windows\autochk\proxy",
    r"\microsoft\windows\customer experience improvement program\consolidator",
    r"\microsoft\windows\customer experience improvement program\usbceip",
    r"\microsoft\windows\diskdiagnostic\microsoft-windows-diskdiagnosticdatacollector",
];

const SECURITY: &[&str] = &[
    "windows defender", "securityhealth", "avast", "avg ", "avira", "bitdefender", "crowdstrike", "cylance",
    "eset", "f-secure", "withsecure", "fortinet", "gen digital", "norton", "symantec", "kaspersky",
    "malwarebytes", "mcafee", "trellix", "palo alto", "panda security", "sentinel", "sophos",
    "trend micro", "webroot", "carbon black", "checkpoint", "check point", "zscaler", "bitlocker",
];

pub fn security(text: &str) -> bool {
    let t = text.to_lowercase();
    SECURITY.iter().any(|s| t.contains(s))
}

fn tag_for(name: &str, command: &str) -> Option<&'static str> {
    let t = format!("{name} {command}").to_lowercase();
    if ["telemetry", "ceip", "compatibility appraiser", "crashreport", "crash report"].iter().any(|k| t.contains(k)) {
        Some("Telemetry")
    } else if ["update", "updater"].iter().any(|k| t.contains(k)) {
        Some("Updater")
    } else {
        None
    }
}

/// Program path from a command line such as `"C:\a b\x.exe" -q` or `system32\svc.exe -k`.
fn program(command: &str) -> Option<PathBuf> {
    let c = installer::expand_vars(command.trim());
    let c = c.strip_prefix(r"\??\").unwrap_or(&c);
    let path = if let Some(rest) = c.strip_prefix('"') {
        rest.split('"').next()?.to_owned()
    } else {
        let end = c.to_ascii_lowercase().find(".exe").map(|i| i + 4);
        end.map_or_else(|| c.split_whitespace().next().unwrap_or_default(), |e| &c[..e]).to_owned()
    };
    let lower = path.to_ascii_lowercase();
    let windows = exec::system_dir().parent()?.to_owned();
    if let Some(r) = lower.strip_prefix(r"\systemroot\") {
        return Some(windows.join(r));
    }
    if lower.starts_with(r"system32\") {
        return Some(windows.join(path));
    }
    Some(PathBuf::from(path)).filter(|p| p.is_absolute())
}

/// `CompanyName` from a program's version information.
fn company(path: &Path) -> Option<String> {
    let w: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let len = GetFileVersionInfoSizeW(w.as_ptr(), std::ptr::null_mut());
        if len == 0 {
            return None;
        }
        // u32 storage keeps the block aligned.
        let mut buf = vec![0u32; (len as usize).div_ceil(4)];
        if GetFileVersionInfoW(w.as_ptr(), 0, len, buf.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |key: &str| -> Option<(*const u16, u32)> {
            let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
            let ok = VerQueryValueW(buf.as_ptr().cast(), wide(key).as_ptr(), &mut p, &mut n);
            (ok != 0 && !p.is_null() && n > 0).then_some((p.cast_const().cast(), n))
        };
        let (tr, bytes) = query(r"\VarFileInfo\Translation")?;
        if bytes < 4 {
            return None;
        }
        let key = format!(r"\StringFileInfo\{:04x}{:04x}\CompanyName", *tr, *tr.add(1));
        let (s, n) = query(&key)?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(s, n as usize));
        Some(text.trim_end_matches('\0').trim().to_owned()).filter(|t| !t.is_empty())
    }
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_ONCE: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const OK_RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const OK_RUN32: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32";
const OK_FOLDER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";

/// Missing means enabled; otherwise bit 0 of the first byte means disabled.
fn approved(v: Option<&RawVal>) -> bool {
    v.and_then(|v| v.bytes.first()).is_none_or(|b| b & 1 == 0)
}

fn registry_items(env: &Env, out: &mut Vec<StartupItem>) {
    for (root, key, ok) in [
        (Root::User, RUN, Some(OK_RUN)),
        (Root::Machine, RUN, Some(OK_RUN)),
        (Root::Machine, RUN32, Some(OK_RUN32)),
        (Root::User, RUN_ONCE, None),
        (Root::Machine, RUN_ONCE, None),
    ] {
        for (name, command) in reg::text_values(root, &env.sid, key) {
            if name.is_empty() || command.is_empty() {
                continue;
            }
            let publisher = program(&command).and_then(|p| company(&p)).unwrap_or_default();
            let state = ok.and_then(|k| reg::read(root, &env.sid, k, &name).ok().flatten());
            let lock = match ok {
                None => Some("runs once and then removes itself"),
                _ if security(&format!("{name} {command} {publisher}")) => Some("security software"),
                _ => None,
            };
            out.push(StartupItem {
                id: format!("startup:{root:?}:{key}:{name}"),
                source: if ok.is_some() { Source::Registry } else { Source::RunOnce },
                enabled: approved(state.as_ref()),
                tag: tag_for(&name, &command),
                how: ok.map_or(How::ReadOnly, |path| How::Approved { root, path, name: name.clone() }),
                name,
                command,
                publisher,
                lock,
            });
        }
    }
}

fn folder_items(env: &Env, out: &mut Vec<StartupItem>) {
    const REL: &str = r"Microsoft\Windows\Start Menu\Programs\Startup";
    let common = exec::system_dir().ancestors().last().map(|d| d.join("ProgramData").join(REL));
    let mine = env.profile().map(|p| p.join(r"AppData\Roaming").join(REL));
    for (root, dir) in [(Root::User, mine), (Root::Machine, common)] {
        for e in dir.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("desktop.ini") || !e.path().is_file() {
                continue;
            }
            let state = reg::read(root, &env.sid, OK_FOLDER, &name).ok().flatten();
            out.push(StartupItem {
                id: format!("startup:{root:?}:folder:{name}"),
                source: Source::Folder,
                command: e.path().display().to_string(),
                publisher: String::new(),
                enabled: approved(state.as_ref()),
                lock: security(&name).then_some("security software"),
                tag: tag_for(&name, ""),
                how: How::Approved { root, path: OK_FOLDER, name: name.clone() },
                name: name.trim_end_matches(".lnk").to_owned(),
            });
        }
    }
}

fn service_items(out: &mut Vec<StartupItem>) {
    const KEY: &str = r"SYSTEM\CurrentControlSet\Services";
    let windows = exec::system_dir().parent().map(|p| p.to_string_lossy().to_lowercase() + "\\").unwrap_or_default();
    for svc in reg::subkeys(KEY) {
        let key = format!(r"{KEY}\{svc}");
        let kind = reg::dword(&key, "Type").unwrap_or(0);
        let start = reg::dword(&key, "Start").unwrap_or(3);
        // Win32 services that start by themselves or were disabled; no drivers or per-user copies.
        if kind & 0x30 == 0 || kind & 0x40 != 0 || !matches!(start, 2 | 4) {
            continue;
        }
        let command = reg::lm_text(&key, "ImagePath").unwrap_or_default();
        let exe = program(&command);
        let lower = exe.as_ref().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
        let title = reg::lm_text(&key, "DisplayName").filter(|d| !d.starts_with('@')).unwrap_or_else(|| svc.clone());
        let publisher = exe.as_ref().and_then(|p| company(p)).unwrap_or_default();
        let lock = if lower.contains(r"\driverstore\") {
            Some("hardware driver")
        } else if lower.is_empty() || lower.starts_with(&windows) {
            Some("part of Windows")
        } else if security(&format!("{svc} {title} {lower} {publisher}")) {
            Some("security software")
        } else {
            None
        };
        out.push(StartupItem {
            id: format!("startup:service:{svc}"),
            tag: tag_for(&format!("{svc} {title}"), ""),
            name: title,
            source: Source::Service,
            command,
            publisher,
            enabled: start == 2,
            lock,
            how: How::Service(svc),
        });
    }
}

#[derive(Deserialize)]
struct TaskRow {
    p: String,
    n: String,
    e: bool,
    a: Option<String>,
    u: Option<String>,
}

fn parse_tasks(json: &str) -> Result<Vec<StartupItem>, String> {
    let rows: Vec<TaskRow> = serde_json::from_str(json.trim()).map_err(|e| format!("cannot read the task list: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let full = format!("{}{}", r.p, r.n);
            let lower = full.to_lowercase();
            let command = r.a.unwrap_or_default();
            let publisher = r.u.filter(|u| !u.starts_with('$')).unwrap_or_default();
            let telemetry = TELEMETRY_TASKS.contains(&lower.as_str());
            let lock = if telemetry {
                None
            } else if lower.starts_with(r"\microsoft\") && !lower.starts_with(r"\microsoft\office\") {
                Some("part of Windows")
            } else if security(&format!("{full} {command} {publisher}")) {
                Some("security software")
            } else {
                None
            };
            StartupItem {
                id: format!("startup:task:{full}"),
                tag: if telemetry { Some("Telemetry") } else { tag_for(&r.n, &command) },
                name: r.n,
                source: Source::Task,
                command: if command.trim().is_empty() { full.clone() } else { command },
                publisher,
                enabled: r.e,
                lock,
                how: How::Task(full),
            }
        })
        .collect())
}

fn task_items(cancel: &AtomicBool) -> Result<Vec<StartupItem>, String> {
    let out = exec::powershell_limited(
        "$r=@(Get-ScheduledTask | ForEach-Object { [pscustomobject]@{\
           p=[string]$_.TaskPath; n=[string]$_.TaskName; e=([string]$_.State -ne 'Disabled');\
           a=[string](($_.Actions | ForEach-Object { ([string]$_.Execute+' '+[string]$_.Arguments).Trim() }) -join '; ');\
           u=[string]$_.Author } });\
         ConvertTo-Json -Compress -InputObject $r",
        Duration::from_secs(40),
        cancel,
    )?;
    parse_tasks(&out)
}

// ------------------------------------------------------------------------- GPU

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl Vendor {
    pub fn driver_page(self) -> Option<&'static str> {
        match self {
            Vendor::Nvidia => Some("https://www.nvidia.com/en-us/drivers/"),
            Vendor::Amd => Some("https://www.amd.com/en/support/download/drivers.html"),
            Vendor::Intel => Some("https://www.intel.com/content/www/us/en/download-center/home.html"),
            Vendor::Other => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Gpu {
    pub name: String,
    pub vendor: Vendor,
    /// Version as the vendor writes it, e.g. 560.94.
    pub version: String,
    pub windows_version: String,
    pub date: String,
    pub age_days: Option<i64>,
}

/// NVIDIA's public version is the last five digits: 32.0.15.6094 is 560.94.
fn nvidia_version(v: &str) -> Option<String> {
    let digits: String = v.split('.').skip(2).collect();
    let tail = digits.get(digits.len().checked_sub(5)?..)?;
    Some(format!("{}.{}", &tail[..3], &tail[3..]))
}

/// Days since 1970-01-01 for a calendar date.
fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn gpus() -> Vec<Gpu> {
    const KEY: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let mut out: Vec<Gpu> = Vec::new();
    for k in reg::subkeys(KEY).iter().filter(|k| k.starts_with('0')) {
        let get = |v: &str| reg::lm_text(&format!(r"{KEY}\{k}"), v);
        let Some(name) = get("DriverDesc") else { continue };
        let id = get("MatchingDeviceId").unwrap_or_default().to_lowercase();
        let vendor = match () {
            () if id.contains("ven_10de") => Vendor::Nvidia,
            () if id.contains("ven_1002") => Vendor::Amd,
            () if id.contains("ven_8086") => Vendor::Intel,
            () => Vendor::Other,
        };
        let windows_version = get("DriverVersion").unwrap_or_default();
        let version = match vendor {
            Vendor::Nvidia => nvidia_version(&windows_version),
            Vendor::Amd => get("RadeonSoftwareVersion"),
            _ => None,
        }
        .unwrap_or_else(|| windows_version.clone());
        let mdy: Vec<i64> = get("DriverDate").unwrap_or_default().split('-').filter_map(|p| p.parse().ok()).collect();
        let (date, age_days) = match mdy[..] {
            [m, d, y] => {
                let today = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64 / 86_400);
                (format!("{y:04}-{m:02}-{d:02}"), Some(today - day_number(y, m, d)))
            }
            _ => (String::new(), None),
        };
        if !out.iter().any(|g| g.name == name && g.windows_version == windows_version) {
            out.push(Gpu { name, vendor, version, windows_version, date, age_days });
        }
    }
    out.sort_by_key(|g| g.vendor == Vendor::Other);
    out
}

// ------------------------------------------------------------------- MSI mode

#[derive(Clone, Debug)]
pub struct MsiDevice {
    pub name: String,
    pub kind: &'static str,
    pub instance: String,
    /// What the hardware reports: 1 line-based, 2 MSI, 4 MSI-X. `None` if unknown.
    pub support: Option<u32>,
    /// `MSISupported`; `None` when the driver leaves it unset.
    pub msi: Option<bool>,
}

impl MsiDevice {
    pub fn key(&self) -> String {
        format!(
            r"SYSTEM\CurrentControlSet\Enum\{}\Device Parameters\Interrupt Management\MessageSignaledInterruptProperties",
            self.instance
        )
    }

    /// Only modes the hardware says it supports are offered; the wrong one can stop Windows booting.
    pub fn can_set(&self, on: bool) -> Result<(), &'static str> {
        match self.support {
            None => Err("the device does not report which interrupt modes it supports"),
            Some(s) if on && s & 6 == 0 => Err("this hardware does not support MSI"),
            Some(s) if !on && s & 1 == 0 => Err("this hardware works only with MSI"),
            _ => Ok(()),
        }
    }

    pub fn toggle(&self, on: bool) -> Result<QuickItem, String> {
        self.can_set(on).map_err(str::to_owned)?;
        Ok(QuickItem {
            id: format!("msi:{}", self.instance),
            title: format!("MSI mode {} for {}", if on { "on" } else { "off" }, self.name),
            steps: vec![Step::Reg {
                root: Root::Machine,
                path: self.key(),
                name: "MSISupported".into(),
                val: RawVal::dword(u32::from(on)),
            }],
            reboot: true,
        })
    }
}

/// Interrupt modes of a device that is present, or `Err` if it is not plugged in.
fn interrupt_support(instance: &str) -> Result<Option<u32>, ()> {
    unsafe {
        let mut node = 0;
        if CM_Locate_DevNodeW(&mut node, wide(instance).as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS {
            return Err(());
        }
        let (mut kind, mut val, mut len) = (0, 0u32, 4u32);
        let rc = CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_PciDevice_InterruptSupport,
            &mut kind,
            (&raw mut val).cast(),
            &mut len,
            0,
        );
        Ok((rc == CR_SUCCESS && len == 4).then_some(val))
    }
}

fn msi_devices() -> Vec<MsiDevice> {
    const PCI: &str = r"SYSTEM\CurrentControlSet\Enum\PCI";
    let mut out = Vec::new();
    for dev in reg::subkeys(PCI) {
        for inst in reg::subkeys(&format!(r"{PCI}\{dev}")) {
            let instance = format!(r"PCI\{dev}\{inst}");
            let key = format!(r"SYSTEM\CurrentControlSet\Enum\{instance}");
            let kind = match reg::lm_text(&key, "ClassGUID").unwrap_or_default().to_lowercase().as_str() {
                "{4d36e968-e325-11ce-bfc1-08002be10318}" => "GPU",
                "{4d36e972-e325-11ce-bfc1-08002be10318}" => "Network",
                _ => continue,
            };
            let Ok(support) = interrupt_support(&instance) else { continue };
            let name = reg::lm_text(&key, "FriendlyName").or_else(|| reg::lm_text(&key, "DeviceDesc")).unwrap_or_default();
            let mut d = MsiDevice {
                // "@oem1.inf,%x%;Real name"
                name: name.rsplit(';').next().unwrap_or_default().to_owned(),
                kind,
                instance,
                support,
                msi: None,
            };
            d.msi = reg::dword(&d.key(), "MSISupported").map(|v| v != 0);
            out.push(d);
        }
    }
    out.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    out
}

// ------------------------------------------------------------ gaming session

/// Snapshot tag of a running session; its pending entries are what Restore Session puts back.
pub const SESSION: &str = "session";

#[derive(Clone, Copy)]
pub struct SessionOptions {
    pub power: bool,
    pub browsers: bool,
    pub apps: bool,
    pub indexing: bool,
    pub updates: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self { power: true, browsers: true, apps: true, indexing: true, updates: true }
    }
}

const BROWSERS: &[&str] = &["chrome.exe", "msedge.exe", "firefox.exe", "opera.exe", "brave.exe", "vivaldi.exe"];
const APPS: &[&str] = &[
    "onedrive.exe", "dropbox.exe", "googledrivefs.exe", "teams.exe", "ms-teams.exe", "slack.exe", "adobe desktop service.exe",
    "creative cloud.exe",
];

pub fn processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            out.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase()));
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

fn with_process<T>(pid: u32, f: impl FnOnce(HANDLE) -> T) -> Option<T> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let r = f(h);
        CloseHandle(h);
        Some(r)
    }
}

/// (start time, priority class). The start time tells a reused process ID apart.
pub fn process_info(pid: u32) -> Option<(u64, u32)> {
    with_process(pid, |h| unsafe {
        let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0;
        let prio = GetPriorityClass(h);
        (ok && prio != 0).then_some((u64::from(c.dwHighDateTime) << 32 | u64::from(c.dwLowDateTime), prio))
    })?
}

/// Lowest priority plus Windows' efficiency mode, or back to normal scheduling.
pub fn set_process(pid: u32, priority: u32, throttle: bool) -> Result<(), String> {
    with_process(pid, |h| unsafe {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            // A zero control mask hands the decision back to Windows.
            ControlMask: if throttle { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
            StateMask: if throttle { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        };
        // Efficiency mode needs Windows 10 1709+; priority alone still helps without it.
        SetProcessInformation(h, ProcessPowerThrottling, (&raw const state).cast(), size_of_val(&state) as u32);
        if SetPriorityClass(h, priority) == 0 { Err(std::io::Error::last_os_error().to_string()) } else { Ok(()) }
    })
    .unwrap_or_else(|| Err("access denied or already closed".into()))
}

pub const PAUSED: u32 = IDLE_PRIORITY_CLASS;

pub fn session_item(o: SessionOptions) -> QuickItem {
    let mut steps = Vec::new();
    if o.power {
        steps.push(Step::Power(Plan::High));
    }
    for (pid, name) in processes() {
        let hit = (o.browsers && BROWSERS.contains(&name.as_str())) || (o.apps && APPS.contains(&name.as_str()));
        if hit && let Some((created, _)) = process_info(pid) {
            steps.push(Step::PauseProcess { pid, created, name });
        }
    }
    for (on, services) in [(o.indexing, &["WSearch"][..]), (o.updates, &["wuauserv", "BITS"][..])] {
        if on {
            steps.extend(services.iter().filter(|s| tweaks::service_running(s)).map(|s| Step::StopService { name: (*s).into() }));
        }
    }
    QuickItem { id: SESSION.into(), title: "Gaming session".into(), steps, reboot: false }
}

const KERNEL: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\kernel";

/// Holds a 1 ms timer for as long as it lives.
pub struct TimerGuard(());

impl TimerGuard {
    /// `None` where it would do nothing for games: since Windows 10 2004 the request counts only
    /// for the process that makes it, unless Windows 11 is told to use the old global behaviour.
    pub fn acquire(global: bool) -> Option<Self> {
        (global && unsafe { timeBeginPeriod(1) } == 0).then_some(Self(()))
    }
}
impl Drop for TimerGuard {
    fn drop(&mut self) {
        unsafe { timeEndPeriod(1) };
    }
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryTimerResolution(min: *mut u32, max: *mut u32, current: *mut u32) -> i32;
}

/// Current timer interval in milliseconds.
pub fn timer_resolution() -> Option<f32> {
    let (mut a, mut b, mut cur) = (0, 0, 0);
    (unsafe { NtQueryTimerResolution(&mut a, &mut b, &mut cur) } >= 0).then_some(cur as f32 / 10_000.0)
}

pub fn global_timer_item(on: bool) -> QuickItem {
    QuickItem {
        id: "timer-global".into(),
        title: format!("System-wide timer requests {}", if on { "on" } else { "off" }),
        steps: vec![Step::Reg {
            root: Root::Machine,
            path: KERNEL.into(),
            name: "GlobalTimerResolutionRequests".into(),
            val: RawVal::dword(u32::from(on)),
        }],
        reboot: true,
    }
}

pub fn profile_item(p: Plan) -> QuickItem {
    QuickItem {
        id: "power-profile".into(),
        title: if p == Plan::Balanced { "Desktop / Coding profile" } else { "Gaming profile" }.into(),
        steps: vec![Step::Power(p)],
        reboot: false,
    }
}

// ----------------------------------------------------------------------- input

const STICKY: &str = r"Control Panel\Accessibility\StickyKeys";
const FILTER: &str = r"Control Panel\Accessibility\Keyboard Response";
const KEYBOARD: &str = r"Control Panel\Keyboard";
const MOUSE: &str = r"Control Panel\Mouse";
/// Bit 0: feature on. Bit 2: the shortcut (5x Shift, hold right Shift) can turn it on.
const ACTIVE_BITS: u32 = 1 | 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InputState {
    pub acceleration: bool,
    /// Sticky or Filter Keys, or their shortcuts, are on.
    pub sticky: bool,
    /// One of the two features itself is in use, not just its shortcut.
    pub sticky_in_use: bool,
    /// 0 (about 250 ms) to 3 (about 1 s).
    pub delay: u32,
    /// 0 (about 2 per second) to 31 (about 30 per second).
    pub rate: u32,
}

fn user_number(env: &Env, path: &str, name: &str, default: u32) -> u32 {
    reg::text(Root::User, &env.sid, path, name).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

pub fn input_state(env: &Env) -> InputState {
    let (s, f) = (user_number(env, STICKY, "Flags", 510), user_number(env, FILTER, "Flags", 126));
    InputState {
        acceleration: user_number(env, MOUSE, "MouseSpeed", 1) != 0,
        sticky: (s | f) & ACTIVE_BITS != 0,
        sticky_in_use: (s | f) & 1 != 0,
        delay: user_number(env, KEYBOARD, "KeyboardDelay", 1).min(3),
        rate: user_number(env, KEYBOARD, "KeyboardSpeed", 31).min(31),
    }
}

fn user_text(path: &str, name: &str, v: impl ToString) -> Step {
    Step::Reg { root: Root::User, path: path.into(), name: name.into(), val: RawVal::sz(&v.to_string()) }
}

pub fn acceleration_item(on: bool) -> QuickItem {
    let v = if on { [1, 6, 10] } else { [0, 0, 0] };
    QuickItem {
        id: "mouse-accel".into(),
        title: format!("Enhance pointer precision {}", if on { "on" } else { "off" }),
        steps: ["MouseSpeed", "MouseThreshold1", "MouseThreshold2"].iter().zip(v).map(|(n, v)| user_text(MOUSE, n, v)).collect(),
        reboot: false,
    }
}

pub fn sticky_item(env: &Env, on: bool) -> QuickItem {
    let set = |path, default| {
        let cur = user_number(env, path, "Flags", default);
        // Turning it back on restores only the shortcut, which is Windows' default.
        user_text(path, "Flags", if on { cur | 4 } else { cur & !ACTIVE_BITS })
    };
    QuickItem {
        id: "input-sticky".into(),
        title: format!("Sticky Keys & Filter Keys {}", if on { "shortcuts on" } else { "off" }),
        steps: vec![set(STICKY, 510), set(FILTER, 126)],
        reboot: false,
    }
}

pub fn keyboard_item(delay: u32, rate: u32) -> QuickItem {
    QuickItem {
        id: "input-keyboard".into(),
        title: format!("Keyboard repeat: delay {}, rate {}", delay.min(3), rate.min(31)),
        steps: vec![user_text(KEYBOARD, "KeyboardDelay", delay.min(3)), user_text(KEYBOARD, "KeyboardSpeed", rate.min(31))],
        reboot: false,
    }
}

/// Make Windows use the values now in the registry, without signing out.
pub fn refresh_input(env: &Env) {
    let s = input_state(env);
    let mut mouse = [
        user_number(env, MOUSE, "MouseThreshold1", 6) as i32,
        user_number(env, MOUSE, "MouseThreshold2", 10) as i32,
        user_number(env, MOUSE, "MouseSpeed", 1) as i32,
    ];
    unsafe {
        SystemParametersInfoW(SPI_SETMOUSE, 0, mouse.as_mut_ptr().cast(), 0);
        SystemParametersInfoW(SPI_SETKEYBOARDDELAY, s.delay, std::ptr::null_mut(), 0);
        SystemParametersInfoW(SPI_SETKEYBOARDSPEED, s.rate, std::ptr::null_mut(), 0);
        let mut k = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, dwFlags: 0 };
        if SystemParametersInfoW(SPI_GETSTICKYKEYS, k.cbSize, (&raw mut k).cast(), 0) != 0 {
            k.dwFlags = user_number(env, STICKY, "Flags", 510);
            SystemParametersInfoW(SPI_SETSTICKYKEYS, k.cbSize, (&raw mut k).cast(), 0);
        }
        let mut f: FILTERKEYS = std::mem::zeroed();
        f.cbSize = size_of::<FILTERKEYS>() as u32;
        if SystemParametersInfoW(SPI_GETFILTERKEYS, f.cbSize, (&raw mut f).cast(), 0) != 0 {
            f.dwFlags = user_number(env, FILTER, "Flags", 126);
            SystemParametersInfoW(SPI_SETFILTERKEYS, f.cbSize, (&raw mut f).cast(), 0);
        }
    }
}

// ------------------------------------------------------------------------ scan

pub struct PerfInfo {
    pub startup: Vec<StartupItem>,
    pub gpus: Vec<Gpu>,
    pub msi: Vec<MsiDevice>,
    pub plan: String,
    pub input: InputState,
    pub timer_ms: Option<f32>,
    /// Timer requests from one program affect the whole system.
    pub timer_global: bool,
    pub warning: Option<String>,
}

pub fn scan(env: &Env, cancel: &AtomicBool) -> PerfInfo {
    let (tasks, mut startup, msi) = std::thread::scope(|sc| {
        let tasks = sc.spawn(|| task_items(cancel));
        let msi = sc.spawn(msi_devices);
        let mut v = Vec::new();
        registry_items(env, &mut v);
        folder_items(env, &mut v);
        service_items(&mut v);
        (tasks.join().unwrap_or_else(|_| Err("task scan failed".into())), v, msi.join().unwrap_or_default())
    });
    let mut warning = None;
    match tasks {
        Ok(t) => startup.extend(t),
        Err(e) => warning = Some(format!("Scheduled tasks are missing from the list: {e}")),
    }
    startup.sort_by_cached_key(|i| (i.lock.is_some(), i.source, i.name.to_lowercase()));
    PerfInfo {
        startup,
        gpus: gpus(),
        msi,
        plan: tweaks::active_plan().unwrap_or_default(),
        input: input_state(env),
        timer_ms: timer_resolution(),
        timer_global: env.build < 19041
            || (env.build >= 22000 && reg::dword(KERNEL, "GlobalTimerResolutionRequests") == Some(1)),
        warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_dates_and_commands() {
        assert_eq!(nvidia_version("32.0.15.6094").unwrap(), "560.94");
        assert_eq!(nvidia_version("31.0.15.3623").unwrap(), "536.23");
        assert!(nvidia_version("1.2").is_none());
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2024, 3, 1) - day_number(2024, 2, 28), 2);
        assert_eq!(program(r#""C:\a b\x.exe" -q"#).unwrap(), Path::new(r"C:\a b\x.exe"));
        assert_eq!(program(r"C:\Program Files\A\b.exe --x").unwrap(), Path::new(r"C:\Program Files\A\b.exe"));
        assert!(program(r"system32\svchost.exe -k x").unwrap().exists());
        assert!(program(r"\SystemRoot\system32\svchost.exe").unwrap().exists());
        assert!(program("rundll32 x").is_none());
        assert_eq!(company(&exec::sys32("cmd.exe")).unwrap(), "Microsoft Corporation");
    }

    #[test]
    fn approved_flag() {
        let v = |b: u8| RawVal { kind: 3, bytes: vec![b, 0, 0, 0] };
        assert!(approved(None) && approved(Some(&v(2))) && approved(Some(&v(6))));
        assert!(!approved(Some(&v(3))) && !approved(Some(&v(7))));
    }

    #[test]
    fn task_locks_and_tags() {
        let t = parse_tasks(r#"[
            {"p":"\\Microsoft\\Windows\\Defrag\\","n":"ScheduledDefrag","e":true,"a":"defrag.exe","u":null},
            {"p":"\\Microsoft\\Windows\\Application Experience\\","n":"Microsoft Compatibility Appraiser","e":true,"a":"","u":"$(@x)"},
            {"p":"\\","n":"GoogleUpdaterTaskSystem","e":false,"a":"updater.exe","u":"Google"},
            {"p":"\\","n":"Avast Emergency Update","e":true,"a":"a.exe","u":""}]"#).unwrap();
        assert_eq!(t.iter().map(|i| i.lock.is_some()).collect::<Vec<_>>(), [true, false, false, true]);
        assert_eq!(t[1].tag, Some("Telemetry"));
        assert_eq!((t[2].tag, t[2].enabled), (Some("Updater"), false));
        assert!(t[0].toggle(false).is_err() && t[2].toggle(true).is_ok());
    }

    #[test]
    fn msi_only_offers_supported_modes() {
        let d = |support| MsiDevice { name: "x".into(), kind: "GPU", instance: "PCI\\X".into(), support, msi: None };
        assert!(d(None).toggle(true).is_err());
        assert!(d(Some(1)).toggle(true).is_err() && d(Some(1)).toggle(false).is_ok());
        assert!(d(Some(2)).toggle(false).is_err() && d(Some(2)).toggle(true).is_ok());
        assert!(d(Some(3)).toggle(true).is_ok());
    }

    #[test]
    fn real_scan_locks_windows() {
        let env = Env::detect(false, None);
        let p = scan(&env, &AtomicBool::new(false));
        assert!(p.warning.is_none(), "{:?}", p.warning);
        let find = |id: &str| p.startup.iter().find(|i| i.id.eq_ignore_ascii_case(id));
        for s in ["startup:service:RpcSs", "startup:service:EventLog", "startup:service:WinDefend"] {
            assert!(find(s).is_none_or(|i| i.lock.is_some()), "{s}");
        }
        assert!(find("startup:service:EventLog").is_some());
        for i in p.startup.iter().filter(|i| i.lock.is_none()) {
            println!("{:<15} {:<5} {:?} {} | {}", i.source.label(), i.enabled, i.tag, i.name, i.publisher);
        }
        println!("{:?}\n{:?}\ntimer {:?}, {:?}", p.gpus, p.msi, p.timer_ms, p.input);
        assert!(p.timer_ms.is_some_and(|t| t > 0.1 && t < 20.0));
        let ids: std::collections::HashSet<_> = p.startup.iter().map(|i| &i.id).collect();
        assert_eq!(ids.len(), p.startup.len(), "ids are unique");
    }
}
