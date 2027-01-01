//! Developer environment: PATH, environment variables, Git settings and SSH keys.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};

use crate::elevation::wide;
use crate::exec;
use crate::installer::expand_vars;
use crate::reg::{self, RawVal, Root};
use crate::sysinfo::Env;
use crate::tweaks::Step;
use crate::worker::QuickItem;

pub const MACHINE_ENV: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
pub const USER_ENV: &str = "Environment";

fn key(root: Root) -> &'static str {
    if root == Root::Machine { MACHINE_ENV } else { USER_ENV }
}

fn scope(root: Root) -> &'static str {
    if root == Root::Machine { "system" } else { "user" }
}

// ------------------------------------------------------------------------ PATH

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Health {
    Ok,
    Missing,
    /// Already listed earlier, so this one is never used.
    Duplicate,
    /// A network or removable drive that is not connected now.
    Offline,
}

pub fn norm(p: &str) -> String {
    expand_vars(p).trim().trim_matches('"').trim_end_matches('\\').replace('/', "\\").to_lowercase()
}

pub fn split_path(raw: &str) -> Vec<String> {
    raw.split(';').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

pub fn read_path(env: &Env, root: Root) -> Vec<String> {
    split_path(&reg::text(root, &env.sid, key(root), "Path").unwrap_or_default())
}

/// `before` holds the entries Windows searches first: the system PATH comes before the user's.
pub fn check(entries: &[String], before: &[String]) -> Vec<Health> {
    let mut seen: HashSet<String> = before.iter().map(|p| norm(p)).collect();
    entries
        .iter()
        .map(|e| {
            let n = norm(e);
            if !seen.insert(n.clone()) {
                return Health::Duplicate;
            }
            // Asking a disconnected server can hang for a long time.
            if n.starts_with(r"\\") {
                return Health::Offline;
            }
            let p = Path::new(&n);
            match p.ancestors().last() {
                _ if p.is_dir() => Health::Ok,
                Some(drive) if p.is_absolute() && !drive.is_dir() => Health::Offline,
                _ => Health::Missing,
            }
        })
        .collect()
}

pub fn check_path_entry(e: &str) -> Result<(), String> {
    if e.contains(['"', '<', '>', '|', '*', '?', ';', '\0']) {
        return Err(format!("\"{e}\" has a character that folders cannot have"));
    }
    if !Path::new(&expand_vars(e)).is_absolute() {
        return Err(format!("\"{e}\" is not a full path"));
    }
    Ok(())
}

/// Add folders at the end of the user's PATH, so commands that work today stay first.
pub fn add_to_path(env: &Env, path: &str, dirs: &[String]) -> Result<(), String> {
    edit_path(env, path, |list| {
        let have: HashSet<String> = list.iter().map(|p| norm(p)).collect();
        list.extend(dirs.iter().filter(|d| !have.contains(&norm(d))).cloned());
    })
}

/// Take out only these folders. Whatever else was added since then stays.
pub fn remove_from_path(env: &Env, path: &str, dirs: &[String]) -> Result<(), String> {
    let gone: HashSet<String> = dirs.iter().map(|d| norm(d)).collect();
    edit_path(env, path, |list| list.retain(|p| !gone.contains(&norm(p))))
}

fn edit_path(env: &Env, path: &str, edit: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
    let old = reg::read(Root::User, &env.sid, path, "Path").map_err(|e| format!("PATH: {e}"))?;
    if old.as_ref().is_some_and(|v| v.as_text().is_none()) {
        return Err("PATH has an unexpected type, so it was left alone".into());
    }
    let before = split_path(&old.as_ref().and_then(RawVal::as_text).unwrap_or_default());
    let mut list = before.clone();
    edit(&mut list);
    if list == before {
        return Ok(());
    }
    let val = RawVal { kind: old.map_or(2, |v| v.kind), bytes: RawVal::sz(&list.join(";")).bytes };
    reg::write(Root::User, &env.sid, path, "Path", &val).map_err(|e| format!("PATH: {e}"))
}

/// `loaded` is what the editor started from; if PATH has changed since, saving would lose that.
pub fn path_item(env: &Env, root: Root, loaded: &[String], entries: &[String]) -> Result<QuickItem, String> {
    if read_path(env, root) != loaded {
        return Err("PATH was changed by another program meanwhile. Discard your edits and try again".into());
    }
    let old: HashSet<&String> = loaded.iter().collect();
    // Odd entries that were already there are left as they are.
    entries.iter().filter(|e| !old.contains(e)).try_for_each(|e| check_path_entry(e))?;
    let system32 = exec::system_dir().to_string_lossy().to_lowercase();
    if root == Root::Machine && !entries.iter().any(|e| norm(e) == system32) {
        return Err("The system PATH must keep the System32 folder".into());
    }
    let text = entries.join(";");
    if text.len() > 30_000 {
        return Err("PATH is too long".into());
    }
    let kind = reg::read(root, &env.sid, key(root), "Path").map_err(|e| e.to_string())?.map_or(2, |v| v.kind);
    let val = RawVal { kind: if text.contains('%') { 2 } else { kind }, bytes: RawVal::sz(&text).bytes };
    Ok(QuickItem {
        id: format!("env-path-{}", scope(root)),
        title: format!("Edit {} PATH", scope(root)),
        steps: vec![Step::Reg { root, path: key(root).into(), name: "Path".into(), val }],
        reboot: false,
    })
}

// ------------------------------------------------------------------- variables

#[derive(Clone, Debug, PartialEq)]
pub struct Var {
    pub root: Root,
    pub name: String,
    pub value: String,
    pub lock: Option<&'static str>,
}

/// Snapshots and logs can be read by every account on the PC, so secrets must not go through them.
pub fn looks_secret(name: &str, value: &str) -> bool {
    let n = name.to_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASS", "PWD", "CRED", "AUTH", "DSN", "CONN"].iter().any(|w| n.contains(w))
        || value.split_once("://").is_some_and(|(_, r)| r.split('/').next().is_some_and(|host| host.contains('@')))
}

const SYSTEM_VARS: &[&str] = &[
    "comspec", "os", "pathext", "windir", "number_of_processors", "psmodulepath", "temp", "tmp", "driverdata", "username",
];

fn lock(root: Root, name: &str, value: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    if root == Root::Machine && (SYSTEM_VARS.contains(&n.as_str()) || n.starts_with("processor_")) {
        Some("Windows needs this variable")
    } else if looks_secret(name, value) {
        Some("Looks like a password or key, so it is hidden. Edit it in the Windows dialog")
    } else {
        None
    }
}

pub fn read_vars(env: &Env) -> Vec<Var> {
    [Root::User, Root::Machine]
        .into_iter()
        .flat_map(|root| {
            let mut v: Vec<Var> = reg::text_values(root, &env.sid, key(root))
                .into_iter()
                .filter(|(n, _)| !n.eq_ignore_ascii_case("path") && !n.is_empty())
                .map(|(name, value)| Var { root, lock: lock(root, &name, &value), name, value })
                .collect();
            v.sort_by_key(|v| v.name.to_lowercase());
            v
        })
        .collect()
}

/// Set a variable, or remove it with `None`.
pub fn var_item(root: Root, name: &str, value: Option<&str>) -> Result<QuickItem, String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 200 || name.contains(['=', '\0', '%']) || name.contains(char::is_whitespace) {
        return Err("Enter a variable name without spaces, = or %".into());
    }
    if name.eq_ignore_ascii_case("path") {
        return Err("PATH has its own editor".into());
    }
    if let Some(why) = lock(root, name, value.unwrap_or_default()) {
        return Err(format!("{name}: {why}"));
    }
    let (path, name) = (key(root).to_owned(), name.to_owned());
    let title = format!("{} {name}", if value.is_some() { "Set variable" } else { "Delete variable" });
    let step = match value {
        Some(v) if v.contains('\0') || v.len() > 30_000 => return Err("The value is too long".into()),
        Some(v) => Step::Reg {
            root,
            path,
            name: name.clone(),
            val: RawVal { kind: if v.contains('%') { 2 } else { 1 }, bytes: RawVal::sz(v).bytes },
        },
        None => Step::RegDelete { root, path, name: name.clone() },
    };
    Ok(QuickItem { id: format!("env-var-{}-{name}", scope(root)), title, steps: vec![step], reboot: false })
}

/// Tell running programs, so new terminals see the change without signing out.
pub fn broadcast() {
    let what = wide("Environment");
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, what.as_ptr() as isize, SMTO_ABORTIFHUNG, 2000, std::ptr::null_mut());
    }
}

// ------------------------------------------------------------------------- Git

/// Git for Windows as its installer registered it. A copy installed only for the user sits in a
/// folder any program can write to, so it is never run with administrator rights.
pub fn git(env: &Env) -> Option<PathBuf> {
    const KEY: &str = r"SOFTWARE\GitForWindows";
    let user = || if env.elevated { None } else { reg::text(Root::User, &env.sid, KEY, "InstallPath") };
    let dir = reg::lm_text(KEY, "InstallPath").or_else(user)?;
    Some(PathBuf::from(dir).join(r"cmd\git.exe")).filter(|p| p.is_absolute() && p.is_file())
}

/// A link here could send our administrator rights to some other file.
pub fn no_link(p: &Path) -> Result<(), String> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => Err(format!("{} is a link; WinForge does not write through links", p.display())),
        _ => Ok(()),
    }
}

pub fn git_get(git: &Path, file: &str, key: &str) -> Option<String> {
    let (code, out) = exec::run(git, &["config", "--file", file, "--get", key]).ok()?;
    (code == 0).then(|| out.trim().to_owned())
}

pub fn git_set(git: &Path, file: &str, key: &str, value: Option<&str>) -> Result<(), String> {
    no_link(Path::new(file))?;
    let args = match value {
        Some(v) => vec!["config", "--file", file, "--replace-all", key, v],
        None => vec!["config", "--file", file, "--unset-all", key],
    };
    let (code, out) = exec::run(git, &args).map_err(|e| format!("cannot start Git: {e}"))?;
    // 5: the setting to remove was not there.
    if code == 0 || (value.is_none() && code == 5) { Ok(()) } else { Err(format!("git config failed with code {code}: {}", exec::one_line(&out))) }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct GitForm {
    pub name: String,
    pub email: String,
    pub branch: String,
    pub long_paths: bool,
}

pub fn valid_email(e: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || c.is_control() || "<>\"'\\".contains(c));
    e.split_once('@').is_some_and(|(a, b)| ok(a) && ok(b) && !b.contains('@'))
}

pub fn git_item(env: &Env, old: &GitForm, new: &GitForm) -> Result<QuickItem, String> {
    let exe = git(env).ok_or("Git for Windows was not found")?;
    let file = env.profile().ok_or("no profile folder")?.join(".gitconfig");
    no_link(&file)?;
    let (name, email, branch) = (new.name.trim(), new.email.trim(), new.branch.trim());
    if name.is_empty() || name.contains(|c: char| c.is_control() || "<>".contains(c)) {
        return Err("Enter your name".into());
    }
    if !valid_email(email) {
        return Err("Enter a valid email address".into());
    }
    if !branch.is_empty() && (branch.starts_with(['-', '/']) || !branch.chars().all(|c| c.is_ascii_alphanumeric() || "-_/".contains(c))) {
        return Err("The branch name can have letters, digits, - and _".into());
    }
    let mut steps = Vec::new();
    let mut set = |key: &str, from: &str, to: &str| {
        if from != to && !to.is_empty() {
            steps.push(Step::Git { exe: exe.clone(), file: file.to_string_lossy().into_owned(), key: key.into(), value: to.into() });
        }
    };
    set("user.name", &old.name, name);
    set("user.email", &old.email, email);
    set("init.defaultBranch", &old.branch, branch);
    set("core.longpaths", &old.long_paths.to_string(), &new.long_paths.to_string());
    Ok(QuickItem { id: "git-config".into(), title: "Git settings".into(), steps, reboot: false })
}

// ------------------------------------------------------------------------- SSH

#[derive(Clone, Debug, PartialEq)]
pub struct SshKey {
    pub file: String,
    pub kind: String,
    pub comment: String,
    /// The public half, safe to share.
    pub text: String,
}

fn ssh_dir(env: &Env) -> Option<PathBuf> {
    Some(env.profile()?.join(".ssh"))
}

fn ssh_keys(dir: &Path) -> Vec<SshKey> {
    let mut v: Vec<SshKey> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pub") && e.metadata().is_ok_and(|m| m.is_file() && m.len() < 20_000))
        .filter_map(|e| {
            let text = fs::read_to_string(e.path()).ok()?.trim().to_owned();
            let mut p = text.splitn(3, ' ');
            let (kind, _) = (p.next()?.to_owned(), p.next()?);
            (kind.starts_with("ssh-") || kind.starts_with("ecdsa-") || kind.starts_with("sk-")).then(|| SshKey {
                file: e.file_name().to_string_lossy().into_owned(),
                kind,
                comment: p.next().unwrap_or_default().to_owned(),
                text: text.clone(),
            })
        })
        .collect();
    v.sort_by(|a, b| a.file.cmp(&b.file));
    v
}

pub fn valid_key_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 60 && !n.starts_with('-') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !["config", "known_hosts", "authorized_keys"].contains(&n)
}

fn keygen(env: &Env) -> Option<PathBuf> {
    let from_git = || Some(git(env)?.parent()?.parent()?.join(r"usr\bin\ssh-keygen.exe"));
    Some(exec::sys32(r"OpenSSH\ssh-keygen.exe")).filter(|p| p.is_file()).or_else(|| from_git().filter(|p| p.is_file()))
}

/// Create a key pair. An existing file is never overwritten.
pub fn create_key(env: &Env, name: &str, comment: &str, passphrase: &str) -> Result<PathBuf, String> {
    create_key_in(&ssh_dir(env).ok_or("no profile folder")?, env, name, comment, passphrase)
}

fn create_key_in(dir: &Path, env: &Env, name: &str, comment: &str, passphrase: &str) -> Result<PathBuf, String> {
    if !valid_key_name(name) {
        return Err("The key name can have letters, digits, - and _".into());
    }
    if !passphrase.is_empty() && passphrase.chars().count() < 5 {
        return Err("A passphrase needs at least 5 characters".into());
    }
    let tool = keygen(env).ok_or("ssh-keygen was not found. Install Git, or OpenSSH Client in Windows' optional features")?;
    no_link(dir)?;
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let file = dir.join(name);
    if [file.clone(), file.with_extension("pub")].iter().any(|p| fs::symlink_metadata(p).is_ok()) {
        return Err(format!("{} already exists. Choose another name", file.display()));
    }
    let path = file.to_string_lossy();
    let args = ["-q", "-t", "ed25519", "-C", comment.trim(), "-f", &path, "-N", passphrase];
    let (code, out) = exec::run(&tool, &args).map_err(|e| format!("cannot start ssh-keygen: {e}"))?;
    if code != 0 || !file.is_file() {
        return Err(format!("ssh-keygen failed with code {code}: {}", exec::one_line(&out)));
    }
    // Made by an administrator, but it must belong to the user; OpenSSH rejects keys others can read.
    let me = format!("*{}", env.sid);
    let mine = format!("{me}:F");
    exec::tool("icacls.exe", &[&*path, "/inheritance:r", "/grant:r", &mine, "*S-1-5-18:F", "*S-1-5-32-544:F"])?;
    if env.elevated {
        for p in [dir.to_string_lossy(), path.clone(), file.with_extension("pub").to_string_lossy()] {
            exec::tool("icacls.exe", &[&*p, "/setowner", &me])?;
        }
    }
    Ok(file)
}

// ------------------------------------------------------------------------ scan

#[derive(Default)]
pub struct DevInfo {
    pub machine_path: Vec<String>,
    pub user_path: Vec<String>,
    pub vars: Vec<Var>,
    pub git: Option<String>,
    pub config: GitForm,
    pub keys: Vec<SshKey>,
    pub ports: Vec<crate::ports::Listener>,
}

pub fn scan(env: &Env) -> DevInfo {
    let exe = git(env);
    let file = env.profile().map(|p| p.join(".gitconfig").to_string_lossy().into_owned()).unwrap_or_default();
    let get = |k: &str| exe.as_deref().and_then(|g| git_get(g, &file, k)).unwrap_or_default();
    DevInfo {
        machine_path: read_path(env, Root::Machine),
        user_path: read_path(env, Root::User),
        vars: read_vars(env),
        config: GitForm {
            name: get("user.name"),
            email: get("user.email"),
            branch: get("init.defaultBranch"),
            long_paths: get("core.longpaths") == "true",
        },
        git: exe.as_deref().and_then(|g| exec::run(g, &["--version"]).ok()).map(|(_, v)| v.trim().replace("git version ", "")),
        keys: ssh_dir(env).map(|d| ssh_keys(&d)).unwrap_or_default(),
        ports: crate::ports::list(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("winforge-dev-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn path_health() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = v(&[r"%SystemRoot%\System32", r"C:\WINDOWS\system32\", r"C:\no-such-folder-x", r"\\server\share\bin", r"Q:\tools", "relative"]);
        assert_eq!(
            check(&list, &[]),
            [Health::Ok, Health::Duplicate, Health::Missing, Health::Offline, Health::Offline, Health::Missing]
        );
        assert_eq!(check(&v(&[r"C:\Windows"]), &v(&[r"c:\windows\"])), [Health::Duplicate]);
        assert_eq!(split_path(r" C:\a ;; C:\b;"), [r"C:\a", r"C:\b"]);
    }

    #[test]
    fn path_edits_are_checked() {
        let env = Env::detect(false, None);
        let now = read_path(&env, Root::Machine);
        assert!(path_item(&env, Root::Machine, &now, &[]).err().unwrap().contains("System32"));
        assert!(path_item(&env, Root::Machine, &["x".into()], &now).err().unwrap().contains("meanwhile"));
        for bad in ["tools", r"C:\a|b", r#"C:\"x""#] {
            let with = [now.clone(), vec![bad.to_owned()]].concat();
            assert!(path_item(&env, Root::Machine, &now, &with).is_err(), "{bad}");
        }
        let it = path_item(&env, Root::Machine, &now, &now).unwrap();
        assert_eq!(it.id, "env-path-system");
    }

    #[test]
    fn variables() {
        assert!(looks_secret("OPENAI_API_KEY", "x") && looks_secret("DATABASE_URL", "postgres://me:pw@host/db"));
        assert!(!looks_secret("JAVA_HOME", r"C:\jdk") && !looks_secret("PROXY", "http://host:80/a@b"));
        for (root, name, ok) in [
            (Root::User, "JAVA_HOME", true), (Root::User, "A B", false), (Root::User, "Path", false), (Root::User, "MY_TOKEN", false),
            (Root::Machine, "ComSpec", false), (Root::User, "TEMP", true), (Root::User, "a=b", false),
        ] {
            assert_eq!(var_item(root, name, Some("v")).is_ok(), ok, "{name}");
        }
    }

    #[test]
    fn git_round_trip_in_a_scratch_file() {
        let env = Env::detect(false, None);
        let Some(exe) = git(&env) else { return };
        let dir = temp("git");
        let f = dir.join("cfg").to_string_lossy().into_owned();
        git_set(&exe, &f, "user.name", Some("Ana Maria Ș")).unwrap();
        assert_eq!(git_get(&exe, &f, "user.name").as_deref(), Some("Ana Maria Ș"));
        git_set(&exe, &f, "user.name", None).unwrap();
        git_set(&exe, &f, "user.name", None).unwrap();
        assert_eq!(git_get(&exe, &f, "user.name"), None);
        fs::remove_dir_all(dir).unwrap();
        assert!(valid_email("a.b@c.ro") && !valid_email("a@b@c") && !valid_email("a b@c") && !valid_email("x"));
    }

    #[test]
    fn ssh_key_is_private_and_never_overwritten() {
        let env = Env::detect(false, None);
        let dir = temp("ssh");
        let f = create_key_in(&dir, &env, "id_test", "me@example.com", "").unwrap();
        let before = fs::read(&f).unwrap();
        let keys = ssh_keys(&dir);
        assert_eq!((keys.len(), keys[0].kind.as_str(), keys[0].comment.as_str()), (1, "ssh-ed25519", "me@example.com"));
        assert!(create_key_in(&dir, &env, "id_test", "x", "").unwrap_err().contains("already exists"));
        assert_eq!(fs::read(&f).unwrap(), before);
        let acl = exec::tool("icacls.exe", &[&f]).unwrap();
        assert!(!acl.contains("(I)") && acl.matches(":(F)").count() == 3, "{acl}");
        for bad in ["", "..\\x", "config", "-f", "a b"] {
            assert!(create_key_in(&dir, &env, bad, "", "").is_err(), "{bad}");
        }
        assert!(create_key_in(&dir, &env, "other", "", "abc").is_err());
        create_key_in(&dir, &env, "other", "with pass", "long enough").unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn path_entries_are_added_and_removed_alone() {
        let env = Env::detect(false, None);
        let key = r"Software\WinForgePathTest";
        let (hive, full) = (winreg::RegKey::predef(winreg::enums::HKEY_USERS), format!(r"{}\{key}", env.sid));
        let _ = hive.delete_subkey_all(&full);
        let now = || reg::read(Root::User, &env.sid, key, "Path").unwrap().unwrap();
        let first = RawVal { kind: 2, bytes: RawVal::sz(r"%USERPROFILE%\bin;D:\One\").bytes };
        reg::write(Root::User, &env.sid, key, "Path", &first).unwrap();
        add_to_path(&env, key, &[r"d:\one".into(), r"E:\Two".into(), r"E:\Three".into()]).unwrap();
        assert_eq!((now().kind, now().as_text().unwrap().as_str()), (2, r"%USERPROFILE%\bin;D:\One\;E:\Two;E:\Three"));
        // Added by another program in the meantime.
        let later = RawVal { kind: 2, bytes: RawVal::sz(r"%USERPROFILE%\bin;D:\One\;E:\Two;E:\Three;F:\Later").bytes };
        reg::write(Root::User, &env.sid, key, "Path", &later).unwrap();
        remove_from_path(&env, key, &[r"E:\Two".into(), r"E:\Three".into()]).unwrap();
        assert_eq!(now().as_text().unwrap(), r"%USERPROFILE%\bin;D:\One\;F:\Later");
        reg::write(Root::User, &env.sid, key, "Path", &RawVal::dword(1)).unwrap();
        assert!(add_to_path(&env, key, &[r"E:\Two".into()]).is_err());
        hive.delete_subkey_all(&full).unwrap();
    }
}
