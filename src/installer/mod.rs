//! winget front end: catalog, detection, install and post-install PATH verification.

mod bundles;
mod catalog;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::exec;
use crate::reg::{self, Root};
use crate::sysinfo::Env;

pub use bundles::BUNDLES;
pub use catalog::CATALOG;

pub struct Package {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub group: &'static str,
    /// Command and version argument to verify on PATH afterwards.
    pub probes: &'static [(&'static str, &'static str)],
    pub custom_args: &'static str,
}

const fn p(
    id: &'static str,
    name: &'static str,
    group: &'static str,
    note: &'static str,
    probes: &'static [(&'static str, &'static str)],
) -> Package {
    Package { id, name, note, group, probes, custom_args: "" }
}

pub fn find(id: &str) -> Option<&'static Package> {
    CATALOG.iter().find(|p| p.id.eq_ignore_ascii_case(id))
}

/// winget IDs are `Publisher.Package`; anything that could be read as an option is refused.
pub fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// Locate a working winget. Only its two genuine locations are tried, never the current folder.
pub fn locate(app_installer: Option<&str>) -> Option<(PathBuf, String)> {
    let alias = std::env::var_os("LOCALAPPDATA")
        .map(|l| PathBuf::from(l).join(r"Microsoft\WindowsApps\winget.exe"));
    let direct = app_installer.and_then(|full| {
        Some(PathBuf::from(std::env::var_os("ProgramFiles")?).join("WindowsApps").join(full).join("winget.exe"))
    });
    let probe = |p: &PathBuf| {
        let (code, out) = exec::run(p, &["--version"]).ok()?;
        (code == 0).then(|| (p.clone(), out.trim().to_owned()))
    };
    // Starting a packaged app can fail briefly while Windows is updating or busy.
    let candidates: Vec<PathBuf> = [alias, direct].into_iter().flatten().collect();
    (0..3).find_map(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        candidates.iter().find_map(probe)
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    AlreadyPresent,
    RebootNeeded,
}

/// Translate winget's documented exit codes.
pub fn outcome(code: i32) -> Result<Outcome, String> {
    let why = match code as u32 {
        0 => return Ok(Outcome::Installed),
        0x8A15_002B | 0x8A15_0061 | 0x8A15_010D => return Ok(Outcome::AlreadyPresent),
        0x8A15_0109 => return Ok(Outcome::RebootNeeded),
        0x8A15_010A => "restart Windows, then install it again",
        0x8A15_0014 => "no package with this ID was found",
        0x8A15_0010 => "no installer fits this PC",
        0x8A15_000F | 0x8A15_0045 => "winget's package list is missing or damaged; use Repair winget",
        0x8A15_0008 => "the download failed; check your connection",
        0x8A15_0011 => "the installer failed its hash check, so it was not run",
        0x8A15_0101 => "the app is running; close it and try again",
        0x8A15_0102 => "another installation is in progress; try again later",
        0x8A15_0105 => "not enough disk space",
        0x8A15_0107 => "no internet connection",
        0x8A15_010C => "the installation was cancelled",
        0x8A15_010F => "blocked by your organization's policy",
        0x8A15_0016 => "several versions are installed; use Settings > Apps",
        _ => "the installer reported an error; see the log above",
    };
    Err(format!("{why} (0x{:08X})", code as u32))
}

/// winget repaints spinners and bars; keep only lines worth logging.
pub fn is_noise(line: &str) -> bool {
    let l = line.trim();
    l.is_empty() || l.chars().all(|c| "-\\|/ ".contains(c)) || l.contains(['█', '▒', '░'])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Install,
    Upgrade,
    Uninstall,
}

/// Parts of Windows or shared runtimes that other programs rely on.
pub fn removal_lock(id: &str) -> Option<&'static str> {
    const SHARED: &[&str] = &["Microsoft.AppInstaller", "Microsoft.Edge", "Microsoft.EdgeWebView2Runtime", "Microsoft.WindowsAppRuntime", "Microsoft.UI.Xaml", "Microsoft.VCLibs"];
    let hit = |s: &&str| id.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)) && id[s.len()..].chars().next().is_none_or(|c| c == '.');
    SHARED.iter().any(hit).then_some("Windows and other apps need it")
}

pub fn run(action: Action, winget: &Path, id: &str, on_line: &mut dyn FnMut(&str)) -> Result<Outcome, String> {
    if !valid_id(id) {
        return Err("not a valid package ID".into());
    }
    match action {
        Action::Install => return install(winget, id, on_line),
        Action::Uninstall if removal_lock(id).is_some() => return Err("Windows and other apps need it".into()),
        _ => {}
    }
    let mut args = vec![
        if action == Action::Upgrade { "upgrade" } else { "uninstall" },
        "--id", id, "--exact", "--source", "winget", "--silent", "--accept-source-agreements", "--disable-interactivity",
    ];
    if action == Action::Upgrade {
        args.push("--accept-package-agreements");
    }
    let code = exec::stream(winget, &args, None, on_line).map_err(|e| format!("cannot start winget: {e}"))?;
    outcome(code)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub version: String,
    /// A newer version, if winget knows one.
    pub available: Option<String>,
}

/// Installed packages that winget can manage, by lower-case ID.
pub type Installed = HashMap<String, Listed>;

pub fn list(winget: &Path) -> Result<Installed, String> {
    // winget fails now and then while another program is using it.
    let first = list_once(winget);
    if first.is_ok() {
        return first;
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    list_once(winget)
}

fn list_once(winget: &Path) -> Result<Installed, String> {
    let args = ["list", "--source", "winget", "--accept-source-agreements", "--disable-interactivity"];
    let (code, out) = exec::run(winget, &args).map_err(|e| format!("cannot start winget: {e}"))?;
    match code as u32 {
        0 => Ok(parse_list(&out).into_iter().map(|l| (l.id.to_lowercase(), l)).collect()),
        // Nothing installed that winget knows.
        0x8A15_0014 => Ok(Installed::new()),
        c => Err(format!("winget list failed (0x{c:08X})")),
    }
}

/// Columns a character takes in winget's table.
fn cells(c: char) -> usize {
    let wide = matches!(c as u32, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF);
    1 + usize::from(wide)
}

/// winget has no machine-readable list. Its headings are translated, so the columns are found by
/// where each heading starts, above the line of dashes.
fn parse_list(out: &str) -> Vec<Listed> {
    let lines: Vec<&str> = out.lines().collect();
    let Some(rule) = lines.iter().position(|l| l.len() > 20 && l.trim_end().chars().all(|c| c == '-')) else { return Vec::new() };
    let Some(head) = rule.checked_sub(1).map(|i| lines[i]) else { return Vec::new() };
    let (mut starts, mut at, mut gap) = (Vec::new(), 0, true);
    for c in head.chars() {
        if c != ' ' && gap {
            starts.push(at);
        }
        gap = c == ' ';
        at += cells(c);
    }
    if starts.len() < 3 {
        return Vec::new();
    }
    let column = |line: &str, n: usize| -> String {
        let (from, to) = (starts[n], starts.get(n + 1).copied().unwrap_or(usize::MAX));
        let mut at = 0;
        let mut s = String::new();
        for c in line.chars() {
            if at >= from && at < to {
                s.push(c);
            }
            at += cells(c);
        }
        s.trim().to_owned()
    };
    lines[rule + 1..]
        .iter()
        .map(|l| Listed {
            name: column(l, 0),
            id: column(l, 1),
            version: column(l, 2),
            available: Some(if starts.len() > 3 { column(l, 3) } else { String::new() }).filter(|a| !a.is_empty()),
        })
        .filter(|l| valid_id(&l.id) && l.id.contains('.'))
        .collect()
}

fn install(winget: &Path, id: &str, on_line: &mut dyn FnMut(&str)) -> Result<Outcome, String> {
    let mut args = vec![
        "install", "--id", id, "--exact", "--source", "winget", "--silent",
        "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity",
    ];
    if let Some(extra) = find(id).map(|p| p.custom_args).filter(|a| !a.is_empty()) {
        args.extend(["--custom", extra]);
    }
    let code = exec::stream(winget, &args, None, on_line).map_err(|e| format!("cannot start winget: {e}"))?;
    outcome(code)
}

/// PATH as a newly opened terminal would see it, straight from the registry.
pub fn fresh_path(env: &Env) -> String {
    let machine = reg::lm_text(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment", "Path");
    let user = reg::text(Root::User, &env.sid, "Environment", "Path");
    let joined = [machine, user].into_iter().flatten().collect::<Vec<_>>().join(";");
    expand_vars(&joined)
}

pub fn expand_vars(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        match after.split_once('%') {
            Some((name, tail)) if !name.is_empty() && std::env::var(name).is_ok() => {
                out.push_str(&std::env::var(name).unwrap_or_default());
                rest = tail;
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

fn which(cmd: &str, path: &str) -> Option<PathBuf> {
    path.split(';')
        .map(|d| d.trim().trim_matches('"'))
        // WindowsApps holds the fake python.exe that only opens the Store.
        .filter(|d| Path::new(d).is_absolute() && !d.to_lowercase().ends_with(r"microsoft\windowsapps"))
        .flat_map(|d| ["exe", "cmd"].map(|x| Path::new(d).join(format!("{cmd}.{x}"))))
        .find(|p| p.is_file())
}

/// Look a command up on the fresh PATH and run its version switch.
pub fn verify(cmd: &str, arg: &str, path: &str) -> Result<String, String> {
    let exe = which(cmd, path).ok_or_else(|| format!("{cmd} is not on PATH"))?;
    let mut out = String::new();
    let code = exec::stream(&exe, &[arg], Some(path), &mut |l| {
        if out.is_empty() {
            out = l.trim().to_owned();
        }
    })
    .map_err(|e| format!("{cmd} does not start: {e}"))?;
    if code == 0 {
        Ok(format!("{cmd}: {out} ({})", exe.display()))
    } else {
        Err(format!("{cmd} was found at {} but exited with code {code}: {out}", exe.display()))
    }
}

/// True when winget lists the package as installed.
pub fn is_listed(winget: &Path, id: &str) -> bool {
    let args = ["list", "--id", id, "--exact", "--accept-source-agreements", "--disable-interactivity"];
    exec::run(winget, &args).is_ok_and(|(code, _)| code == 0)
}

/// Re-register App Installer for this user, which fixes most "winget not found" cases.
pub fn repair() -> Result<(), String> {
    exec::powershell(
        "Add-AppxPackage -RegisterByFamilyName -MainPackage Microsoft.DesktopAppInstaller_8wekyb3d8bbwe",
    )
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_validation() {
        for ok in ["Git.Git", "Notepad++.Notepad++", "7zip.7zip", "astral-sh.uv"] {
            assert!(valid_id(ok), "{ok}");
        }
        for bad in ["", "--override", "-e", "a b", "Git.Git;calc", "a\"b", "a&b", "../x"] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert!(CATALOG.iter().all(|p| valid_id(p.id)));
        let ids: std::collections::HashSet<_> = CATALOG.iter().map(|p| p.id.to_lowercase()).collect();
        assert_eq!(ids.len(), CATALOG.len(), "duplicate IDs");
        let groups: Vec<_> = CATALOG.chunk_by(|a, b| a.group == b.group).map(|g| g[0].group).collect();
        assert_eq!(groups.len(), groups.iter().collect::<std::collections::HashSet<_>>().len(), "a group is split");
    }

    #[test]
    fn bundles_use_catalog_entries() {
        for b in BUNDLES {
            for id in b.ids {
                assert!(find(id).is_some(), "{}: {id}", b.name);
            }
        }
    }

    #[test]
    fn list_parsing() {
        let t = "   - \nName                 Id           Version  Available\n-----------------------------------------------------\n\
                 7-Zip 26 (x64)       7zip.7zip    26.06    \n\
                 Git                  Git.Git      2.56.0   2.56.1\n\
                 微信开发             Tencent.Dev  1.0      1.1\n\
                 Python Launcher      Py.Launcher  < 3.15.2 3.15.3\n";
        let l = parse_list(t);
        assert_eq!(l.len(), 4, "{l:?}");
        assert_eq!((l[0].id.as_str(), l[0].version.as_str(), &l[0].available), ("7zip.7zip", "26.06", &None));
        assert_eq!((l[2].id.as_str(), l[2].available.as_deref()), ("Tencent.Dev", Some("1.1")));
        assert_eq!((l[3].version.as_str(), l[3].available.as_deref()), ("< 3.15.2", Some("3.15.3")));
        assert!(parse_list("No installed package found").is_empty());
    }

    #[test]
    fn shared_components_cannot_be_removed() {
        for id in ["Microsoft.AppInstaller", "microsoft.edge", "Microsoft.UI.Xaml.2.8"] {
            assert!(removal_lock(id).is_some(), "{id}");
            assert!(run(Action::Uninstall, Path::new("unused"), id, &mut |_| {}).is_err());
        }
        assert!(removal_lock("Microsoft.EdgeDriver").is_none() && removal_lock("Git.Git").is_none());
    }

    #[test]
    fn exit_codes() {
        assert_eq!(outcome(0), Ok(Outcome::Installed));
        assert_eq!(outcome(-1978335189), Ok(Outcome::AlreadyPresent));
        assert!(outcome(-1978335212).unwrap_err().contains("no package"));
        assert!(outcome(1).is_err());
    }

    #[test]
    fn output_filter_and_vars() {
        assert!(is_noise("  \\ ") && is_noise("███▒▒ 40%") && is_noise(""));
        assert!(!is_noise("Downloading https://example.com/a-b.exe"));
        assert_eq!(expand_vars("100%;%NoSuchVar_X%;a"), "100%;%NoSuchVar_X%;a");
        assert!(!expand_vars(r"%SystemRoot%\x").contains('%'));
    }

    #[test]
    fn verify_uses_registry_path() {
        let path = fresh_path(&Env::detect(false, None));
        assert!(verify("definitely-not-a-command", "-v", &path).is_err());
        assert!(which("cmd", &path).is_some(), "{path}");
    }
}
