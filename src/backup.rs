//! Snapshots: the prior state of everything a run touches, written to disk *before* each
//! change so an interrupted run can still be undone. Also restore points and .reg exports.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::elevation;
use crate::exec::{self, ps_quote};
use crate::reg::{self, RawVal, Root};
use crate::sysinfo::{self, Env};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Prior {
    Reg { root: Root, path: String, name: String, prior: Option<RawVal>, key_existed: bool },
    Service { name: String, start: String, running: bool },
    Task {
        path: String,
        /// Older snapshots only ever recorded enabled tasks.
        #[serde(default = "yes")]
        enabled: bool,
    },
    Power { guid: String, created: Option<String> },
    Hibernate,
    OneDrive,
    Appx { name: String, full_name: String, family: String, store_id: String },
    Dns { guid: String, nic: String, v4: String, v6: String },
    /// Stopped for a gaming session; its start type was not changed.
    StoppedService { name: String },
    PausedProcess { pid: u32, created: u64, name: String, priority: u32 },
    /// A Windows feature that was off.
    Feature { name: String },
    Git { file: String, key: String, prior: Option<String> },
    /// Folders that were not in the user's PATH before.
    AddedPath { dirs: Vec<String> },
    /// A shortcut that did not exist before.
    Shortcut { link: PathBuf },
}

fn yes() -> bool {
    true
}

impl Prior {
    pub fn describe(&self) -> String {
        match self {
            Prior::Reg { root, path, name, prior, .. } => format!(
                r"{}\{path}\{name} -> {}",
                if *root == Root::Machine { "HKLM" } else { "HKCU" },
                prior.as_ref().map_or_else(|| "remove value".into(), RawVal::show)
            ),
            Prior::Service { name, start, .. } => format!("Service {name} -> {start}"),
            Prior::Task { path, enabled } => format!("Task {path} -> {}", if *enabled { "enabled" } else { "disabled" }),
            Prior::StoppedService { name } => format!("Service {name} -> running"),
            Prior::PausedProcess { pid, name, .. } => format!("{name} (process {pid}) -> normal speed"),
            Prior::Power { guid, .. } => format!("Power plan -> {guid}"),
            Prior::Feature { name } => format!("Windows feature {name} -> off"),
            Prior::Git { key, prior, .. } => format!("Git {key} -> {}", prior.as_deref().unwrap_or("not set")),
            Prior::AddedPath { dirs } => format!("User PATH -> without {}", dirs.join("; ")),
            Prior::Shortcut { link } => format!("{} -> deleted", link.display()),
            Prior::Hibernate => "Hibernation -> on".into(),
            Prior::OneDrive => "OneDrive -> reinstall".into(),
            Prior::Appx { name, .. } => format!("App {name} -> reinstall"),
            Prior::Dns { nic, v4, v6, .. } if v4.is_empty() && v6.is_empty() => {
                format!("DNS on {nic} -> automatic")
            }
            Prior::Dns { nic, v4, v6, .. } => format!("DNS on {nic} -> {v4} {v6}"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub tweak: String,
    pub title: String,
    pub prior: Prior,
    #[serde(default)]
    pub undone: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: String,
    pub created: String,
    pub os: String,
    pub user: String,
    pub sid: String,
    pub restore_point: Option<u32>,
    pub entries: Vec<Entry>,
}

impl Snapshot {
    pub fn pending(&self) -> usize {
        self.entries.iter().filter(|e| !e.undone).count()
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(format!("{}.json", self.id));
        let tmp = path.with_extension("tmp");
        let write = || -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            serde_json::to_writer_pretty(&mut f, self)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &path)
        };
        write().map_err(|e| format!("cannot save snapshot {}: {e}", path.display()))
    }
}

/// An open snapshot during a run.
pub struct Session {
    pub snap: Snapshot,
    dir: PathBuf,
}

impl Session {
    pub fn start(env: &Env, dir: &Path, restore_point: Option<u32>) -> Self {
        Self {
            snap: Snapshot {
                id: sysinfo::stamp_id(),
                created: sysinfo::timestamp(),
                os: env.os.clone(),
                user: env.user.clone(),
                sid: env.sid.clone(),
                restore_point,
                entries: Vec::new(),
            },
            dir: dir.to_owned(),
        }
    }

    /// Persist the prior state. If this fails the caller must not make the change.
    pub fn record(&mut self, tweak: &str, title: &str, prior: Prior) -> Result<(), String> {
        self.snap.entries.push(Entry {
            tweak: tweak.into(),
            title: title.into(),
            prior,
            undone: false,
        });
        self.snap.save(&self.dir)
    }

    /// Drop the newest record, because Windows refused that change and nothing is different.
    pub fn forget_last(&mut self) {
        self.snap.entries.pop();
        // A record that stays by accident only restores what is already there.
        let _ = if self.snap.entries.is_empty() {
            fs::remove_file(self.dir.join(format!("{}.json", self.snap.id))).map_err(|e| e.to_string())
        } else {
            self.snap.save(&self.dir)
        };
    }
}

/// `%ProgramData%\WinForge`
pub fn data_dir() -> PathBuf {
    std::env::var_os("ProgramData")
        .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from)
        .join("WinForge")
}

pub fn snapshot_dir() -> PathBuf {
    data_dir().join("snapshots")
}

/// Create the data folder writable by administrators only. Snapshots are replayed with admin
/// rights, so a folder an ordinary user could edit would be a privilege-escalation hole.
pub fn prepare_data_dir() -> Result<(), String> {
    let dir = data_dir();
    if dir.exists() && !elevation::admin_owned(&dir) {
        let aside = dir.with_file_name(format!("WinForge.untrusted-{}", sysinfo::stamp_id()));
        fs::rename(&dir, &aside).map_err(|e| format!("cannot set aside untrusted {}: {e}", dir.display()))?;
    }
    if !dir.exists() {
        // Owner Administrators; SYSTEM and Administrators full control, Users read only.
        const ACL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
        elevation::create_dir_with_acl(&dir, ACL)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    for sub in ["snapshots", "registry", "reports", "logs"] {
        fs::create_dir_all(dir.join(sub)).map_err(|e| format!("cannot create {sub} folder: {e}"))?;
    }
    Ok(())
}

/// Newest first. Unreadable files are reported, not silently dropped.
pub fn load_all(dir: &Path) -> (Vec<Snapshot>, Vec<String>) {
    let (mut ok, mut bad) = (Vec::new(), Vec::new());
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = f.path();
        if p.extension().is_none_or(|e| e != "json") {
            continue;
        }
        match fs::read(&p).map_err(|e| e.to_string()).and_then(|b| {
            serde_json::from_slice::<Snapshot>(&b).map_err(|e| e.to_string())
        }) {
            Ok(s) => ok.push(s),
            Err(e) => bad.push(format!("{}: {e}", p.display())),
        }
    }
    ok.sort_by(|a, b| b.id.cmp(&a.id));
    (ok, bad)
}

/// System Restore is switched off by a Windows policy, so no program can create a restore point.
pub fn restore_blocked() -> bool {
    reg::dword(r"SOFTWARE\Policies\Microsoft\Windows NT\SystemRestore", "DisableSR") == Some(1)
}

/// Create a restore point and confirm it really exists: Windows silently skips a second one
/// within 24 hours unless the frequency limit is lifted, so lift it for this call only.
pub fn create_restore_point(label: &str) -> Result<u32, String> {
    if restore_blocked() {
        return Err("System Restore is turned off by a Windows policy on this PC".into());
    }
    let out = exec::powershell(&format!(
        "$k='HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\SystemRestore';\
         $n='SystemRestorePointCreationFrequency';\
         $old=(Get-ItemProperty -Path $k).$n;\
         try{{\
           Set-ItemProperty -Path $k -Name $n -Value 0 -Type DWord;\
           Enable-ComputerRestore -Drive ($env:SystemDrive+'\\');\
           $a=[int](Get-ComputerRestorePoint | Measure-Object SequenceNumber -Maximum).Maximum;\
           Checkpoint-Computer -Description {} -RestorePointType MODIFY_SETTINGS -WarningAction SilentlyContinue;\
           $b=[int](Get-ComputerRestorePoint | Measure-Object SequenceNumber -Maximum).Maximum;\
           if($b -le $a){{ throw 'Windows did not create the restore point' }};\
           Write-Output ('RP='+$b)\
         }}finally{{\
           if($null -eq $old){{ Remove-ItemProperty -Path $k -Name $n -ErrorAction SilentlyContinue }}\
           else{{ Set-ItemProperty -Path $k -Name $n -Value $old -Type DWord }}\
         }}",
        ps_quote(label)
    ))?;
    out.lines()
        .find_map(|l| l.trim().strip_prefix("RP=")?.parse().ok())
        .ok_or_else(|| "could not confirm the restore point".into())
}

/// Description of the newest restore point, if any. Needs elevation.
pub fn latest_restore_point() -> Option<String> {
    let out = exec::powershell(
        "Get-ComputerRestorePoint | Sort-Object SequenceNumber | Select-Object -Last 1 | \
         ForEach-Object { '#'+$_.SequenceNumber+' '+$_.Description+' ('+\
         $_.ConvertToDateTime($_.CreationTime).ToString('yyyy-MM-dd HH:mm')+')' }",
    )
    .ok()?;
    Some(out.trim().to_owned()).filter(|s| !s.is_empty())
}

/// A .reg file that puts one machine-wide DWORD back as it is now, or removes it if it is not set.
/// It works without WinForge, for example from Safe Mode.
pub fn export_dword(id: &str, path: &str, name: &str) -> Result<PathBuf, String> {
    let old = reg::read(Root::Machine, "", path, name).map_err(|e| e.to_string())?;
    let dir = data_dir().join("registry").join(id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("undo-msi-mode.reg");
    fs::write(&file, dword_reg(path, name, old.as_ref())?).map_err(|e| e.to_string())?;
    Ok(file)
}

fn dword_reg(path: &str, name: &str, old: Option<&RawVal>) -> Result<String, String> {
    let val = match old {
        None => "-".to_owned(),
        Some(v) if v.kind == 4 && v.bytes.len() == 4 => {
            format!("dword:{:08x}", u32::from_le_bytes([v.bytes[0], v.bytes[1], v.bytes[2], v.bytes[3]]))
        }
        Some(_) => return Err(format!("{name} has an unexpected type")),
    };
    Ok(format!("Windows Registry Editor Version 5.00\r\n\r\n[HKEY_LOCAL_MACHINE\\{path}]\r\n\"{name}\"={val}\r\n"))
}

/// Export the service database and policy keys as .reg files for manual recovery.
pub fn export_registry(env: &Env, id: &str) -> Result<PathBuf, String> {
    let dir = data_dir().join("registry").join(id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let user_pol = format!(r"HKU\{}\Software\Policies", env.sid);
    for (key, file, required) in [
        (r"HKLM\SYSTEM\CurrentControlSet\Services", "services.reg", true),
        (r"HKLM\SOFTWARE\Policies", "machine-policies.reg", true),
        (user_pol.as_str(), "user-policies.reg", false),
    ] {
        let out = dir.join(file);
        let r = exec::tool("reg.exe", &["export", key, &out.to_string_lossy(), "/y"]);
        if required {
            r?;
        }
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tweaks::{self, Step};

    /// Applies and undoes real registry writes, confined to a throw-away HKCU key.
    #[test]
    fn apply_then_undo_restores_registry_exactly() {
        const PATH: &str = r"Software\WinForgeSelfTest";
        let env = Env::detect(false, None);
        let dir = std::env::temp_dir().join(format!("winforge-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let user = |p: &str, n: &str| crate::reg::read(Root::User, &env.sid, p, n).unwrap();
        let sub = format!(r"{PATH}\New");
        let expand = RawVal { kind: 2, bytes: RawVal::sz("%TEMP%").bytes };
        crate::reg::write(Root::User, &env.sid, PATH, "existing", &expand).unwrap();

        let mut s = Session::start(&env, &dir, None);
        for (path, name) in [(PATH, "existing"), (sub.as_str(), "fresh")] {
            let step = Step::Reg { root: Root::User, path: path.into(), name: name.into(), val: RawVal::dword(7) };
            assert!(step.change(&env).needed);
            step.apply(&env, &mut s, "test", "Test").unwrap();
            assert!(!step.change(&env).needed);
        }

        let (loaded, bad) = load_all(&dir);
        assert!(bad.is_empty() && loaded.len() == 1 && loaded[0].pending() == 2);
        for e in loaded[0].entries.iter().rev() {
            tweaks::undo(&e.prior, &env, None).unwrap();
        }
        assert_eq!(user(PATH, "existing"), Some(expand));
        assert!(crate::reg::open(Root::User, &env.sid, &sub).unwrap().is_none(), "created key is removed");

        crate::reg::restore(Root::User, &env.sid, PATH, "existing", None, false).unwrap();
        assert!(crate::reg::open(Root::User, &env.sid, PATH).unwrap().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Runs the real scripts against things that do not exist: proves they parse and
    /// that failures come back as errors, without changing the PC.
    #[test]
    fn scripts_fail_cleanly_on_missing_targets() {
        let env = Env::detect(false, None);
        std::thread::scope(|sc| {
            sc.spawn(|| {
                let e = crate::network::set_dns("{no-such-adapter}", "1.1.1.1", "").unwrap_err();
                assert!(e.contains("network adapter not found"), "{e}");
            });
            sc.spawn(|| {
                let p = Prior::Appx {
                    name: "No.Such".into(),
                    full_name: "No.Such_1_x64__abc".into(),
                    family: "No.Such_8wekyb3d8bbwe".into(),
                    store_id: String::new(),
                };
                let e = tweaks::undo(&p, &env, None).unwrap_err();
                assert!(e.contains("no longer on this PC") && e.contains("0x80073"), "{e}");
            });
            // Elevated, this one would create a real restore point.
            if !elevation::is_elevated() {
                sc.spawn(|| {
                    let e = create_restore_point("test").unwrap_err();
                    // Refused by policy, or by the registry ACL at the first write; not by the parser.
                    assert!(if restore_blocked() { e.contains("policy") } else { e.contains("code 1") && !e.contains("token") }, "{e}");
                });
            }
        });
    }

    #[test]
    fn msi_undo_file() {
        let f = |v: Option<RawVal>| dword_reg(r"SYSTEM\X", "MSISupported", v.as_ref());
        assert_eq!(
            f(Some(RawVal::dword(1))).unwrap(),
            "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_LOCAL_MACHINE\\SYSTEM\\X]\r\n\"MSISupported\"=dword:00000001\r\n"
        );
        assert!(f(None).unwrap().ends_with("\"MSISupported\"=-\r\n"));
        assert!(f(Some(RawVal::sz("1"))).is_err());
    }

    #[test]
    fn older_snapshots_still_load() {
        let p: Prior = serde_json::from_str(r#"{"Task":{"path":"x"}}"#).unwrap();
        assert_eq!(p, Prior::Task { path: "x".into(), enabled: true });
    }

    /// Slows down and restores a child process we started ourselves.
    #[test]
    fn pause_and_resume_process() {
        let env = Env::detect(false, None);
        let dir = std::env::temp_dir().join(format!("winforge-pause-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut child = std::process::Command::new(exec::sys32("ping.exe"))
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let (created, before) = crate::performance::process_info(child.id()).unwrap();
        let mut s = Session::start(&env, &dir, None);
        let step = Step::PauseProcess { pid: child.id(), created, name: "ping.exe".into() };
        assert!(step.change(&env).needed);
        step.apply(&env, &mut s, "session", "t").unwrap();
        let paused = crate::performance::process_info(child.id()).unwrap().1;
        tweaks::undo(&s.snap.entries[0].prior, &env, None).unwrap();
        let after = crate::performance::process_info(child.id()).unwrap().1;
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!((paused, after), (crate::performance::PAUSED, before));
        // Gone, or the ID reused by something else: nothing to restore, and not an error.
        tweaks::undo(&s.snap.entries[0].prior, &env, None).unwrap();
    }

    #[test]
    fn corrupt_snapshot_is_reported() {
        let dir = std::env::temp_dir().join(format!("winforge-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("x.json"), "{").unwrap();
        let (ok, bad) = load_all(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert!(ok.is_empty() && bad.len() == 1);
    }
}
