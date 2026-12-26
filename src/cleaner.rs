//! Cache cleanup and large-file finder for the Windows drive.
//!
//! The app runs elevated in folders ordinary programs can write to, so a planted junction must
//! never redirect a deletion. Links are not followed, and every permanent delete goes through an
//! open handle whose real path is checked first (see `delete_checked`).

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileDispositionInfoEx, GetFinalPathNameByHandleW,
    GetVolumeNameForVolumeMountPointW, OPEN_EXISTING, SetFileInformationByHandle,
};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SHFILEOPSTRUCTW,
    SHFileOperationW, SHQUERYRBINFO, SHQueryRecycleBinW,
};

use crate::elevation::wide;
use crate::reg::{self, Root};
use crate::sysinfo::{self, Env};
use crate::worker::{Event, Level, Sink};
use crate::{backup, exec, tweaks};

pub const MB: u64 = 1024 * 1024;
const DAY: Duration = Duration::from_secs(24 * 3600);

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", b / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", b / 1_048_576.0),
        _ => format!("{:.2} GB", b / 1_073_741_824.0),
    }
}

// ------------------------------------------------------------------ categories

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Files,
    WindowsUpdate,
    DeliveryOptimization,
    RecycleBin,
    /// Build cache and untagged images, removed by Docker itself.
    Docker,
    /// Shown for information; removed only by Windows' own tool.
    WindowsOld,
}

pub struct Category {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub recommended: bool,
    pub kind: Kind,
    /// Listed under developer caches.
    pub dev: bool,
}

const fn c(id: &'static str, name: &'static str, recommended: bool, kind: Kind, note: &'static str) -> Category {
    Category { id, name, note, recommended, kind, dev: false }
}

/// Everything here is downloaded or built again when a project needs it.
const fn d(id: &'static str, name: &'static str, note: &'static str) -> Category {
    Category { id, name, note, recommended: false, kind: Kind::Files, dev: true }
}

pub static CATEGORIES: &[Category] = &[
    c("user-temp", "Your temporary files", true, Kind::Files, "Only items older than 24 hours, so running installers keep working"),
    c("win-temp", "Windows temporary files", true, Kind::Files, "Only items older than 24 hours"),
    c("thumbs", "Thumbnail & icon cache", true, Kind::Files, "Rebuilt when you open folders. Explorer usually keeps some of these files in use"),
    c("shader", "DirectX & GPU shader cache", false, Kind::Files, "NVIDIA, AMD, Intel. Games may stutter on their next start while shaders are rebuilt"),
    c("chrome", "Google Chrome cache", true, Kind::Files, "Keeps passwords, history and cookies. Close the browser first for best results"),
    c("edge", "Microsoft Edge cache", true, Kind::Files, "Keeps passwords, history and cookies"),
    c("firefox", "Mozilla Firefox cache", true, Kind::Files, "Keeps passwords, history and cookies"),
    c("operagx", "Opera GX cache", true, Kind::Files, "Keeps passwords, history and cookies"),
    c("wu", "Windows Update downloads", false, Kind::WindowsUpdate, "Pauses the update service while cleaning. Skipped if an update is waiting for a restart"),
    c("do", "Delivery Optimization cache", true, Kind::DeliveryOptimization, "Update files kept for sharing. Cleaned by Windows' own command"),
    c("wer", "Windows Error Reporting", true, Kind::Files, "Queued and archived crash reports"),
    c("dumps", "Crash dumps", false, Kind::Files, "Minidumps, MEMORY.DMP and app dumps. Keep them if you are investigating a crash"),
    c("prefetch", "Prefetch", false, Kind::Files, "Rarely worth it: apps start slower until Windows rebuilds it"),
    c("recycle", "Recycle Bin", false, Kind::RecycleBin, "Permanently deletes everything in the Recycle Bin of the Windows drive"),
    c("winold", "Previous Windows (Windows.old)", false, Kind::WindowsOld, "Lets you go back to the earlier version. Remove it only with Windows' own cleanup tool"),
    d("npm", "npm cache", "Downloaded again when you install packages"),
    d("yarn", "Yarn cache", "Downloaded again when you install packages"),
    d("pnpm", "pnpm store", "Projects that are already installed keep working; new installs download again"),
    d("pip", "pip & uv cache", "Python packages kept for reuse. Your environments are not touched"),
    d("cargo", "Cargo registry", "Downloaded crates. The next build needs an internet connection"),
    d("go", "Go build & module cache", "The next build is slower and needs an internet connection"),
    d("nuget", "NuGet packages", "The next restore needs an internet connection"),
    d("gradle", "Gradle caches", "The next Android or Java build is much slower. Close Android Studio first"),
    d("composer", "Composer cache", "PHP packages kept for reuse"),
    Category { id: "docker", name: "Docker build cache", note: "Also removes untagged images. Containers, volumes and named images stay. Docker must be running. Its disk file on Windows may not shrink", recommended: false, kind: Kind::Docker, dev: true },
];

#[cfg(test)]
fn category(id: &str) -> Option<&'static Category> {
    CATEGORIES.iter().find(|c| c.id == id)
}

/// A folder to clean. `names` limits it to matching files directly inside (prefix, suffix).
struct Spot {
    dir: PathBuf,
    names: &'static [(&'static str, &'static str)],
    min_age: Duration,
    /// Also remove links found inside. Only the link goes, never what it points to.
    links: bool,
}

/// Fixed system locations plus the target user's profile (not the elevated account's).
pub struct Places {
    windows: PathBuf,
    drive: PathBuf,
    program_data: PathBuf,
    profile: Option<PathBuf>,
}

impl Places {
    pub fn new(env: &Env) -> Self {
        let windows = exec::system_dir().parent().map(Path::to_owned).unwrap_or_else(|| r"C:\Windows".into());
        let drive = windows.parent().map(Path::to_owned).unwrap_or_else(|| r"C:\".into());
        Self {
            program_data: drive.join("ProgramData"),
            profile: env.profile(),
            windows,
            drive,
        }
    }

    fn spots(&self, id: &str) -> Vec<Spot> {
        let all = |dir: PathBuf| Spot { dir, names: &[], min_age: Duration::ZERO, links: false };
        let named = |dir: PathBuf, names| Spot { dir, names, min_age: Duration::ZERO, links: false };
        let win = |p: &str| self.windows.join(p);
        let local = self.profile.as_ref().map(|p| p.join(r"AppData\Local"));
        let in_local = |list: &[&str]| -> Vec<Spot> {
            local.iter().flat_map(|l| list.iter().map(|p| all(l.join(p)))).collect()
        };
        let in_home = |list: &[&str]| -> Vec<Spot> {
            self.profile.iter().flat_map(|h| list.iter().map(|p| all(h.join(p)))).collect()
        };
        // Chromium keeps one cache set per profile folder, plus shared shader caches.
        let chromium = |root: PathBuf| -> Vec<Spot> {
            let mut dirs = vec![root.clone()];
            dirs.extend(real_subdirs(&root).into_iter().filter(|d| {
                d.file_name().is_some_and(|n| {
                    let n = n.to_string_lossy();
                    n == "Default" || n == "Guest Profile" || n.starts_with("Profile ")
                })
            }));
            dirs.iter()
                .flat_map(|d| {
                    ["Cache", "Code Cache", "GPUCache", "ShaderCache", "GrShaderCache", "DawnGraphiteCache", "DawnWebGPUCache"]
                        .map(|n| all(d.join(n)))
                })
                .collect()
        };
        match id {
            "user-temp" => local.iter().map(|l| Spot { min_age: DAY, ..all(l.join("Temp")) }).collect(),
            "win-temp" => vec![Spot { min_age: DAY, ..all(win("Temp")) }],
            "prefetch" => vec![named(win("Prefetch"), &[("", ".pf")])],
            "wu" => vec![all(win(r"SoftwareDistribution\Download"))],
            "do" => vec![all(win(r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache"))],
            "thumbs" => local
                .iter()
                .map(|l| named(l.join(r"Microsoft\Windows\Explorer"), &[("thumbcache_", ".db"), ("iconcache_", ".db")]))
                .collect(),
            "shader" => {
                let mut v = in_local(&[
                    "D3DSCache", r"NVIDIA\DXCache", r"NVIDIA\GLCache", r"AMD\DxCache", r"AMD\DxcCache",
                    r"AMD\Dx9Cache", r"AMD\VkCache", r"AMD\OglCache", r"Intel\ShaderCache",
                ]);
                for p in [r"NVIDIA\PerDriverVersion\DXCache", r"NVIDIA\PerDriverVersion\GLCache", r"Intel\ShaderCache"] {
                    v.extend(self.profile.iter().map(|h| all(h.join(r"AppData\LocalLow").join(p))));
                }
                v
            }
            "chrome" => local.iter().flat_map(|l| chromium(l.join(r"Google\Chrome\User Data"))).collect(),
            "edge" => local.iter().flat_map(|l| chromium(l.join(r"Microsoft\Edge\User Data"))).collect(),
            "operagx" => self
                .profile
                .iter()
                .flat_map(|h| ["Local", "Roaming"].map(|d| h.join("AppData").join(d).join(r"Opera Software\Opera GX Stable")))
                .flat_map(chromium)
                .collect(),
            "firefox" => local
                .iter()
                .flat_map(|l| real_subdirs(&l.join(r"Mozilla\Firefox\Profiles")))
                .flat_map(|p| ["cache2", "startupCache", "shader-cache"].map(|n| all(p.join(n))))
                .collect(),
            "dumps" => {
                let mut v = vec![
                    named(win("Minidump"), &[("", ".dmp")]),
                    named(self.windows.clone(), &[("memory.dmp", "")]),
                    all(win("LiveKernelReports")),
                ];
                v.extend(in_local(&["CrashDumps"]));
                v
            }
            "wer" => {
                let mut v: Vec<Spot> = ["ReportArchive", "ReportQueue"]
                    .map(|n| all(self.program_data.join(r"Microsoft\Windows\WER").join(n)))
                    .into();
                v.extend(in_local(&[r"Microsoft\Windows\WER\ReportArchive", r"Microsoft\Windows\WER\ReportQueue"]));
                v
            }
            "npm" => in_local(&["npm-cache"]),
            "yarn" => in_local(&[r"Yarn\Cache", r"Yarn\Berry\cache"]),
            "pnpm" => in_local(&[r"pnpm\store", "pnpm-cache"]),
            "pip" => in_local(&[r"pip\cache", r"uv\cache"]),
            "go" => {
                let mut v = in_local(&["go-build"]);
                v.extend(in_home(&[r"go\pkg\mod"]));
                v
            }
            "nuget" => {
                let mut v = in_local(&[r"NuGet\v3-cache", r"NuGet\plugins-cache"]);
                v.extend(in_home(&[r".nuget\packages"]));
                v
            }
            "cargo" => in_home(&[r".cargo\registry\cache", r".cargo\registry\src"]),
            "gradle" => in_home(&[r".gradle\caches"]),
            "composer" => in_local(&[r"Composer\files", r"Composer\repo", r"Composer\vcs"]),
            "winold" => vec![all(self.drive.join("Windows.old"))],
            _ => Vec::new(),
        }
    }
}

fn real_subdirs(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        // For junctions and symlinks `is_dir` is false here.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect()
}

#[derive(Default)]
struct Found {
    files: Vec<(PathBuf, u64)>,
    /// Parents come before children; delete in reverse.
    dirs: Vec<PathBuf>,
    bytes: u64,
    denied: bool,
}

fn old_enough(m: &fs::Metadata, min: Duration) -> bool {
    // Extracted files keep old write times, so the creation time counts too.
    min.is_zero()
        || [m.modified(), m.created()]
            .into_iter()
            .flatten()
            .all(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age >= min))
}

/// List what a spot would delete. Never follows links.
fn collect(spot: &Spot, cancel: &AtomicBool, out: &mut Found) {
    // If the folder itself (or a parent) is a link to somewhere else, leave it alone.
    match spot.dir.canonicalize() {
        Ok(real) if same_path(&plain(&real), &spot.dir) => {}
        Ok(_) => return,
        Err(e) => {
            out.denied |= e.kind() == io::ErrorKind::PermissionDenied;
            return;
        }
    }
    let mut stack = vec![spot.dir.clone()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                out.denied |= e.kind() == io::ErrorKind::PermissionDenied;
                continue;
            }
        };
        for e in entries.flatten() {
            let (Ok(t), Ok(m)) = (e.file_type(), e.metadata()) else { continue };
            if t.is_file() {
                let name = e.file_name().to_string_lossy().to_lowercase();
                let wanted = spot.names.is_empty()
                    || spot.names.iter().any(|(a, b)| name.starts_with(a) && name.ends_with(b));
                if wanted && old_enough(&m, spot.min_age) {
                    out.bytes += m.len();
                    out.files.push((e.path(), m.len()));
                }
            } else if t.is_dir() && spot.names.is_empty() {
                if old_enough(&m, spot.min_age) {
                    out.dirs.push(e.path());
                }
                stack.push(e.path());
            } else if t.is_symlink() && spot.links {
                out.files.push((e.path(), 0));
            }
        }
    }
}

// ----------------------------------------------------------------- recycle bin

fn recycle_info(drive: &Path) -> Option<(u64, u64)> {
    let mut i: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
    i.cbSize = size_of::<SHQUERYRBINFO>() as u32;
    let hr = unsafe { SHQueryRecycleBinW(wide(&drive.to_string_lossy()).as_ptr(), &mut i) };
    (hr == 0).then_some((i.i64Size as u64, i.i64NumItems as u64))
}

/// How much the drive's bin can hold. Bigger files would be destroyed instead of recycled.
fn recycle_capacity(drive: &Path, sid: &str) -> u64 {
    let mut buf = [0u16; 64];
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(wide(&drive.to_string_lossy()).as_ptr(), buf.as_mut_ptr(), 64)
    };
    let name = String::from_utf16_lossy(&buf);
    // \\?\Volume{guid}\
    let guid = name.split_once("Volume").and_then(|(_, r)| r.split_once('\\')).map(|(g, _)| g);
    let get = |value: &str| {
        let key = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{}", guid?);
        reg::read(Root::User, sid, &key, value).ok()??.as_dword()
    };
    if ok == 0 || get("NukeOnDelete") == Some(1) {
        return 0;
    }
    // Windows' default is about 5% of the drive or more; assume the low end.
    get("MaxCapacity").map_or_else(|| sysinfo::disk_space().1 / 20, |mb| u64::from(mb) * MB)
}

// ----------------------------------------------------------------- large files

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Class {
    Personal,
    Caution,
    Protected,
}

#[derive(Clone)]
pub struct LargeFile {
    pub path: PathBuf,
    pub name: String,
    pub folder_path: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub class: Class,
    pub label: &'static str,
}

/// Decide whether a file may be deleted, from its real path.
pub fn classify(path: &Path, drive: &Path) -> (Class, &'static str) {
    let p = plain(path).to_string_lossy().to_lowercase().replace('/', "\\");
    let root = drive.to_string_lossy().to_lowercase();
    let Some(rest) = p.strip_prefix(root.trim_end_matches('\\')).and_then(|r| r.strip_prefix('\\')) else {
        return (Class::Protected, "Other drive");
    };
    let parts: Vec<&str> = rest.split('\\').collect();
    let name = parts.last().copied().unwrap_or_default();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    let has = |dir: &str| parts[..parts.len() - 1].contains(&dir);
    if parts.len() == 1 && ["pagefile.sys", "hiberfil.sys", "swapfile.sys", "dumpstack.log", "dumpstack.log.tmp", "bootmgr", "bootnxt"].contains(&name) {
        return (Class::Protected, "Windows memory file");
    }
    match parts[0] {
        "windows" => return (Class::Protected, "Windows"),
        "windows.old" => return (Class::Protected, "Previous Windows"),
        "program files" | "program files (x86)" => return (Class::Protected, "Installed app"),
        "boot" | "efi" | "recovery" | "system volume information" | "$winreagent" | "$sysreset"
        | "$windows.~bt" | "$windows.~ws" | "config.msi" | "msocache" => return (Class::Protected, "System"),
        "$recycle.bin" => return (Class::Protected, "In Recycle Bin"),
        "programdata" if parts.len() > 2 && ["microsoft", "package cache", "packages", "winforge"].contains(&parts[1]) => {
            return (Class::Protected, "System");
        }
        _ => {}
    }
    match ext {
        "sys" | "dll" | "efi" => return (Class::Protected, "System"),
        "vhdx" | "vhd" | "vmdk" | "vdi" | "qcow2" | "avhdx" => return (Class::Caution, "Virtual disk"),
        "pst" | "ost" => return (Class::Caution, "Mailbox"),
        "mdf" | "ldf" | "ndf" | "ibd" | "sqlite" | "db" => return (Class::Caution, "Database"),
        _ => {}
    }
    if parts.iter().any(|d| d.starts_with("onedrive")) {
        return (Class::Caution, "OneDrive");
    }
    if has("appdata") || parts[0] == "programdata" {
        return (Class::Caution, "App data");
    }
    if has("steamapps") {
        return (Class::Caution, "Game");
    }
    (Class::Personal, match ext {
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "ts" => "Video",
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "zst" | "bz2" => "Archive",
        "iso" | "img" | "wim" | "esd" => "Disk image",
        "exe" | "msi" | "msix" | "appx" => "Installer",
        "bak" | "tib" | "gho" => "Backup",
        "gguf" | "safetensors" | "ckpt" | "onnx" | "pt" => "AI model",
        _ => "File",
    })
}

/// A project's downloaded packages, which `npm install` brings back.
#[derive(Clone, Debug)]
pub struct Module {
    pub path: PathBuf,
    pub project: String,
    pub size: u64,
    /// When something in the project itself last changed.
    pub used: Option<SystemTime>,
}

/// Only projects of the user's own: apps and editor extensions ship node_modules they need to run.
fn is_project_module(path: &Path, drive: &Path) -> bool {
    let Some(project) = path.parent() else { return false };
    let own = !project.components().any(|c| {
        let n = c.as_os_str().to_string_lossy().to_lowercase();
        n.starts_with('.') || n == "appdata" || n == "node_modules" || n == "resources" || n == "nodejs"
    });
    let class = classify(&project.join("package.json"), drive).0;
    own && class == Class::Personal
        && path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("node_modules"))
        && project.join("package.json").is_file()
}

fn last_used(project: &Path) -> Option<SystemTime> {
    let own = fs::read_dir(project).ok()?.flatten().filter(|e| !e.file_name().eq_ignore_ascii_case("node_modules"));
    own.filter_map(|e| e.metadata().ok()?.modified().ok()).max()
}

#[derive(Clone)]
pub struct ScanRequest {
    /// `None` scans only the caches.
    pub min_size: Option<u64>,
    pub exclude: Vec<PathBuf>,
}

#[derive(Clone, Copy, Default)]
pub struct Live {
    pub files: u64,
    pub large: u64,
    pub reclaimable: u64,
}

#[derive(Clone, Copy, Default)]
pub struct CacheInfo {
    pub bytes: u64,
    pub files: u64,
    pub denied: bool,
}

#[derive(Default)]
pub struct ScanResult {
    pub caches: Vec<(&'static str, CacheInfo)>,
    pub large: Option<Vec<LargeFile>>,
    /// Largest first.
    pub modules: Option<Vec<Module>>,
    pub unreadable: u64,
    pub cancelled: bool,
}

struct Shared<'a> {
    cancel: &'a AtomicBool,
    min: u64,
    exclude: Vec<String>,
    drive: &'a Path,
    files: AtomicU64,
    unreadable: AtomicU64,
    reclaimable: AtomicU64,
    large: Mutex<Vec<LargeFile>>,
    modules: Mutex<Vec<(PathBuf, Arc<AtomicU64>)>>,
    caches: Mutex<Vec<(&'static str, CacheInfo)>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Each folder becomes its own pool task, so idle threads pick up work from big trees.
/// `owner` adds up the size of the node_modules folder we are in.
fn walk<'s>(scope: &rayon::Scope<'s>, dir: PathBuf, owner: Option<Arc<AtomicU64>>, s: &'s Shared<'s>) {
    if s.cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        s.unreadable.fetch_add(1, Ordering::Relaxed);
        return;
    };
    for e in entries.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            let p = e.path();
            if s.exclude.is_empty() || !s.exclude.contains(&p.to_string_lossy().to_lowercase()) {
                let mut owner = owner.clone();
                if owner.is_none() && e.file_name().eq_ignore_ascii_case("node_modules") && is_project_module(&p, s.drive) {
                    let size = Arc::new(AtomicU64::new(0));
                    lock(&s.modules).push((p.clone(), size.clone()));
                    owner = Some(size);
                }
                scope.spawn(move |sc| walk(sc, p, owner, s));
            }
        } else if t.is_file() {
            s.files.fetch_add(1, Ordering::Relaxed);
            // On Windows this comes from the directory listing; no extra disk access.
            let Ok(m) = e.metadata() else { continue };
            if let Some(o) = &owner {
                o.fetch_add(m.len(), Ordering::Relaxed);
            }
            const OFFLINE: u32 = 0x1000 | 0x40000 | 0x40_0000;
            // Online-only cloud files take no space here, and deleting one deletes it online.
            if m.len() < s.min || m.file_attributes() & OFFLINE != 0 {
                continue;
            }
            let path = e.path();
            let (class, label) = classify(&path, s.drive);
            lock(&s.large).push(LargeFile {
                name: e.file_name().to_string_lossy().into_owned(),
                folder_path: path.to_string_lossy().into_owned(),
                path,
                size: m.len(),
                modified: m.modified().ok(),
                class,
                label,
            });
        }
    }
}

fn docker() -> Option<PathBuf> {
    // A fixed place that only administrators can write to.
    Some(PathBuf::from(std::env::var_os("ProgramFiles")?).join(r"Docker\Docker\resources\bin\docker.exe")).filter(|p| p.is_file())
}

/// Docker prints decimal units, such as "1.25GB".
fn docker_size(s: &str) -> Option<u64> {
    let s = s.split_whitespace().next()?;
    let at = s.find(|c: char| c.is_ascii_alphabetic())?;
    let unit = match s[at..].to_uppercase().as_str() {
        "B" => 1.0,
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => return None,
    };
    Some((s[..at].parse::<f64>().ok()? * unit) as u64)
}

fn docker_cache(cancel: &AtomicBool) -> CacheInfo {
    let Some(exe) = docker() else { return CacheInfo::default() };
    let args = ["system", "df", "--format", "{{.Type}}|{{.TotalCount}}|{{.Reclaimable}}"];
    match exec::run_limited(&exe, &args, Duration::from_secs(15), cancel) {
        Ok((0, out)) => out
            .lines()
            .find_map(|l| {
                let mut p = l.strip_prefix("Build Cache|")?.split('|');
                Some(CacheInfo { files: p.next()?.parse().ok()?, bytes: docker_size(p.next()?)?, denied: false })
            })
            .unwrap_or_default(),
        // Installed, but not running.
        _ => CacheInfo { denied: true, ..Default::default() },
    }
}

fn measure(cat: &'static Category, places: &Places, env: &Env, cancel: &AtomicBool) -> CacheInfo {
    if cat.kind == Kind::RecycleBin {
        let (bytes, files) = recycle_info(&places.drive).filter(|_| env.same_user).unwrap_or_default();
        return CacheInfo { bytes, files, denied: !env.same_user };
    }
    if cat.kind == Kind::Docker {
        return docker_cache(cancel);
    }
    let mut f = Found::default();
    for spot in places.spots(cat.id) {
        collect(&spot, cancel, &mut f);
    }
    CacheInfo { bytes: f.bytes, files: f.files.len() as u64, denied: f.denied }
}

pub fn scan(req: &ScanRequest, env: &Env, cancel: &AtomicBool, on_live: &dyn Fn(Live)) -> Result<ScanResult, String> {
    scan_at(req, &Places::new(env), env, cancel, on_live)
}

fn scan_at(req: &ScanRequest, places: &Places, env: &Env, cancel: &AtomicBool, on_live: &dyn Fn(Live)) -> Result<ScanResult, String> {
    let threads = std::thread::available_parallelism().map_or(4, usize::from).clamp(2, 8);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(|e| e.to_string())?;
    let shared = Shared {
        cancel,
        min: req.min_size.unwrap_or(u64::MAX),
        exclude: req
            .exclude
            .iter()
            .map(|p| p.to_string_lossy().trim_end_matches('\\').to_lowercase())
            .collect(),
        drive: &places.drive,
        files: AtomicU64::new(0),
        unreadable: AtomicU64::new(0),
        reclaimable: AtomicU64::new(0),
        large: Mutex::default(),
        modules: Mutex::default(),
        caches: Mutex::default(),
    };
    let live = |s: &Shared| Live {
        files: s.files.load(Ordering::Relaxed),
        large: lock(&s.large).len() as u64,
        reclaimable: s.reclaimable.load(Ordering::Relaxed),
    };
    std::thread::scope(|ts| {
        let s = &shared;
        let job = ts.spawn(move || {
            pool.scope(|sc| {
                for cat in CATEGORIES {
                    sc.spawn(move |_| {
                        let info = measure(cat, places, env, cancel);
                        if !matches!(cat.kind, Kind::WindowsOld | Kind::Docker) {
                            s.reclaimable.fetch_add(info.bytes, Ordering::Relaxed);
                        }
                        lock(&s.caches).push((cat.id, info));
                    });
                }
                if req.min_size.is_some() {
                    sc.spawn(move |sc| walk(sc, s.drive.to_owned(), None, s));
                }
            });
        });
        while !job.is_finished() {
            on_live(live(s));
            std::thread::sleep(Duration::from_millis(100));
        }
        job.join().map_err(|_| "the scan stopped unexpectedly".to_owned())
    })?;
    on_live(live(&shared));
    let mut large = shared.large.into_inner().unwrap_or_default();
    large.sort_by_key(|f| std::cmp::Reverse(f.size));
    let mut modules: Vec<Module> = shared
        .modules
        .into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|(path, size)| Module {
            project: path.parent().unwrap_or(&path).to_string_lossy().into_owned(),
            size: size.load(Ordering::Relaxed),
            used: path.parent().and_then(last_used),
            path,
        })
        .collect();
    modules.sort_by_key(|m| std::cmp::Reverse(m.size));
    Ok(ScanResult {
        modules: req.min_size.map(|_| modules),
        caches: shared.caches.into_inner().unwrap_or_default(),
        large: req.min_size.map(|_| large),
        unreadable: shared.unreadable.into_inner(),
        cancelled: cancel.load(Ordering::Relaxed),
    })
}

// -------------------------------------------------------------------- deletion

/// Strip the `\\?\` prefix that canonical paths carry.
fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(r) if !r.starts_with("UNC\\") => PathBuf::from(r),
        _ => p.to_owned(),
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn inside(child: &Path, root: &Path) -> bool {
    let (c, r) = (child.to_string_lossy().to_lowercase(), root.to_string_lossy().to_lowercase());
    c.strip_prefix(r.trim_end_matches('\\')).is_some_and(|rest| rest.starts_with('\\') && rest.len() > 1)
}

/// Permanently delete one file or empty folder. The check and the deletion use the same open
/// handle, so swapping a parent folder for a junction in between has no effect.
fn delete_checked(path: &Path, allowed: &dyn Fn(&Path) -> bool) -> io::Result<()> {
    let long: Vec<u16> = r"\\?\".encode_utf16().chain(path.as_os_str().encode_wide()).chain([0]).collect();
    unsafe {
        let h = CreateFileW(
            long.as_ptr(),
            DELETE | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let h = OwnedHandle::from_raw_handle(h);
        let mut buf = vec![0u16; 32768];
        let n = GetFinalPathNameByHandleW(h.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0) as usize;
        if n == 0 || n >= buf.len() {
            return Err(io::Error::last_os_error());
        }
        let real = plain(Path::new(&String::from_utf16_lossy(&buf[..n])));
        if !allowed(&real) {
            return Err(io::Error::other(format!("refused: it really points to {}", real.display())));
        }
        let info = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        let ok = SetFileInformationByHandle(
            h.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        );
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
}

fn reason(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(32 | 33 | 1224) => "in use by another program".into(),
        Some(5) => "access denied".into(),
        Some(2 | 3) => "already gone".into(),
        _ => e.to_string(),
    }
}

/// Move one file to the Recycle Bin. The caller has checked that it fits.
fn recycle(path: &Path) -> Result<(), String> {
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    // WANTNUKEWARNING: if Windows would destroy the file after all, it asks instead.
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING) as _;
    let rc = unsafe { SHFileOperationW(&mut op) };
    if op.fAnyOperationsAborted != 0 {
        return Err("cancelled; the Recycle Bin cannot hold it".into());
    }
    match rc {
        0 if !path.exists() => Ok(()),
        0 => Err("Windows left the file in place".into()),
        32 | 33 => Err("in use by another program".into()),
        5 | 0x78 => Err("access denied".into()),
        rc => Err(format!("the Recycle Bin refused it (code 0x{rc:X})")),
    }
}

#[derive(Clone, Default)]
pub struct CleanRequest {
    pub caches: Vec<&'static Category>,
    pub files: Vec<LargeFile>,
    /// node_modules folders.
    pub modules: Vec<PathBuf>,
    pub permanent: bool,
}

#[derive(Default)]
pub struct CleanReport {
    pub deleted: u64,
    pub freed: u64,
    pub recycled: u64,
    pub recycled_bytes: u64,
    pub skipped: u64,
    pub free_before: u64,
    pub free_after: u64,
    pub removed: HashSet<PathBuf>,
}

/// Running totals plus the on-disk list of everything deleted.
struct Run<'a> {
    r: CleanReport,
    file: io::BufWriter<fs::File>,
    s: &'a mut Sink,
    last: std::time::Instant,
    shown: u32,
}

impl Run<'_> {
    fn write(&mut self, line: String) {
        let _ = writeln!(self.file, "{} {line}", sysinfo::timestamp());
    }
    fn deleted(&mut self, p: &Path, size: u64) {
        self.r.deleted += 1;
        self.r.freed += size;
        self.write(format!("DELETED {size} {}", p.display()));
        self.tick();
    }
    fn skipped(&mut self, p: &Path, why: &str) {
        self.r.skipped += 1;
        self.write(format!("SKIPPED ({why}) {}", p.display()));
        // The console shows the first few per group; the report has them all.
        self.shown += 1;
        if self.shown <= 5 {
            self.s.log(Level::Warn, format!("Skipped, {why}: {}", p.display()));
        } else if self.shown == 6 {
            self.s.log(Level::Warn, "More skipped items are listed in the cleanup report");
        }
        self.tick();
    }
    fn tick(&mut self) {
        if self.last.elapsed() > Duration::from_millis(100) {
            self.last = std::time::Instant::now();
            self.s.send(Event::Cleaning(format!(
                "Deleted {} files, freed {}, skipped {}",
                self.r.deleted + self.r.recycled,
                human(self.r.freed),
                self.r.skipped
            )));
        }
    }
}

fn clean_spot(spot: &Spot, cancel: &AtomicBool, run: &mut Run) {
    let mut f = Found::default();
    collect(spot, cancel, &mut f);
    if f.denied {
        run.skipped(&spot.dir, "access denied");
    }
    let allowed = |real: &Path| inside(real, &spot.dir);
    for (p, size) in &f.files {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match delete_checked(p, &allowed) {
            Ok(()) => run.deleted(p, *size),
            Err(e) if matches!(e.raw_os_error(), Some(2 | 3)) => {}
            Err(e) => run.skipped(p, &reason(&e)),
        }
    }
    // Non-empty folders simply fail here, which is what we want.
    for d in f.dirs.iter().rev() {
        let _ = delete_checked(d, &allowed);
    }
}

/// Starts Windows Update again however the cleanup ends.
struct Restart(bool);
impl Drop for Restart {
    fn drop(&mut self) {
        if self.0 {
            let _ = exec::tool("sc.exe", &["start", "wuauserv"]);
        }
    }
}

fn clean_windows_update(spots: &[Spot], cancel: &AtomicBool, run: &mut Run) -> Result<(), String> {
    const PENDING: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired";
    if matches!(reg::open(Root::Machine, "", PENDING), Ok(Some(_))) {
        return Err("an update is waiting for a restart; restart Windows first".into());
    }
    let was_running = !tweaks::service_stopped("wuauserv");
    let _restart = Restart(was_running);
    if was_running {
        run.s.log(Level::Info, "Pausing Windows Update");
        exec::tool("sc.exe", &["stop", "wuauserv"])?;
        let start = std::time::Instant::now();
        while !tweaks::service_stopped("wuauserv") {
            if start.elapsed() > Duration::from_secs(30) {
                return Err("Windows Update is busy and did not pause".into());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    for s in spots {
        clean_spot(s, cancel, run);
    }
    Ok(())
}

fn clean_category(cat: &'static Category, places: &Places, env: &Env, cancel: &AtomicBool, run: &mut Run) -> Result<(), String> {
    let spots = places.spots(cat.id);
    match cat.kind {
        Kind::Files => spots.iter().for_each(|s| clean_spot(s, cancel, run)),
        Kind::WindowsUpdate => clean_windows_update(&spots, cancel, run)?,
        Kind::DeliveryOptimization => {
            let before = measure(cat, places, env, cancel);
            exec::powershell("Delete-DeliveryOptimizationCache -Force")?;
            let after = measure(cat, places, env, cancel);
            run.r.deleted += before.files.saturating_sub(after.files);
            run.r.freed += before.bytes.saturating_sub(after.bytes);
            run.write(format!("DELETED {} Delivery Optimization cache", before.bytes.saturating_sub(after.bytes)));
        }
        Kind::Docker => {
            let exe = docker().ok_or("Docker Desktop was not found")?;
            for args in [["builder", "prune", "--force"], ["image", "prune", "--force"]] {
                let (code, out) = exec::run_limited(&exe, &args, Duration::from_secs(600), cancel).map_err(|e| format!("Docker: {e}"))?;
                if code != 0 {
                    return Err(format!("Docker: {}", exec::one_line(&out)));
                }
                // Not counted as freed: Docker's disk file on Windows keeps its size for now.
                let total = out.lines().find(|l| l.starts_with("Total")).unwrap_or("nothing to remove").to_owned();
                run.write(format!("DOCKER {} {}: {total}", args[0], args[1]));
                run.s.log(Level::Info, format!("Docker {}: {total}", args[0]));
            }
        }
        Kind::RecycleBin => {
            if !env.same_user {
                return Err(format!("sign in as {} to empty that Recycle Bin", env.user));
            }
            let (bytes, items) = recycle_info(&places.drive).unwrap_or_default();
            if items > 0 {
                let flags = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
                let root = wide(&places.drive.to_string_lossy());
                let hr = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), root.as_ptr(), flags) };
                if hr != 0 {
                    return Err(format!("Windows could not empty it (0x{hr:08X})"));
                }
                run.r.deleted += items;
                run.r.freed += bytes;
                run.write(format!("EMPTIED Recycle Bin, {items} items, {bytes} bytes"));
            }
        }
        Kind::WindowsOld => return Err("use Windows' own cleanup tool for this".into()),
    }
    Ok(())
}

/// Remove one node_modules folder. The project next to it is never touched.
fn remove_module(path: &Path, places: &Places, cancel: &AtomicBool, run: &mut Run) -> Result<(), String> {
    let real = plain(&path.canonicalize().map_err(|e| reason(&e))?);
    if !same_path(&real, path) || !is_project_module(&real, &places.drive) {
        return Err("refused: not a project's node_modules folder".into());
    }
    clean_spot(&Spot { dir: path.to_owned(), names: &[], min_age: Duration::ZERO, links: true }, cancel, run);
    if cancel.load(Ordering::Relaxed) {
        return Err("stopped before it was finished; run npm install in this project".into());
    }
    delete_checked(path, &|p| same_path(p, path)).map_err(|e| format!("some files are still there: {}", reason(&e)))
}

/// Every check runs again here; what the UI allowed is not trusted.
fn remove_large(f: &LargeFile, permanent: bool, places: &Places, env: &Env) -> Result<(), String> {
    let meta = fs::symlink_metadata(&f.path).map_err(|e| reason(&e))?;
    if !meta.is_file() || meta.len() != f.size || meta.modified().ok() != f.modified {
        return Err("changed since the scan; scan again".into());
    }
    let ok = |real: &Path| classify(real, &places.drive).0 != Class::Protected && same_path(real, &f.path);
    if permanent {
        return delete_checked(&f.path, &ok).map_err(|e| reason(&e));
    }
    let real = plain(&f.path.canonicalize().map_err(|e| reason(&e))?);
    if !ok(&real) {
        return Err(format!("refused: protected or linked location {}", real.display()));
    }
    if !env.same_user {
        return Err("the Recycle Bin belongs to another account; use permanent delete".into());
    }
    let cap = recycle_capacity(&places.drive, &env.sid);
    if f.size >= cap {
        return Err(format!("too big for the Recycle Bin (limit {}); use permanent delete", human(cap)));
    }
    recycle(&f.path)
}

/// Bytes the bin can still take before Windows drops older items to make room.
pub fn recycle_room(env: &Env) -> u64 {
    let drive = Places::new(env).drive;
    recycle_capacity(&drive, &env.sid).saturating_sub(recycle_info(&drive).unwrap_or_default().0)
}

pub fn clean(req: &CleanRequest, env: &Env, s: &mut Sink) -> Result<(CleanReport, PathBuf), String> {
    clean_at(req, &Places::new(env), env, &backup::data_dir().join("reports"), s)
}

fn clean_at(req: &CleanRequest, places: &Places, env: &Env, reports: &Path, s: &mut Sink) -> Result<(CleanReport, PathBuf), String> {
    let report = reports.join(format!("cleanup-{}.log", sysinfo::stamp_id()));
    let file = fs::File::create_new(&report)
        .map_err(|e| format!("Nothing was deleted: cannot create the report {}: {e}", report.display()))?;
    let cancel = s.cancel_flag();
    let total = req.caches.len() + req.files.len() + req.modules.len();
    let mut run = Run {
        r: CleanReport { free_before: sysinfo::disk_space().0, ..Default::default() },
        file: io::BufWriter::new(file),
        s,
        last: std::time::Instant::now(),
        shown: 0,
    };
    // Caches first: emptying the Recycle Bin must not destroy files recycled in this same run.
    for (i, cat) in req.caches.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        run.s.progress(format!("Cleaning {}", cat.name), i, total);
        run.shown = 0;
        let (n, bytes) = (run.r.deleted, run.r.freed);
        match clean_category(cat, places, env, &cancel, &mut run) {
            Ok(()) => {
                let msg = format!("{}: {} files, {} freed", cat.name, run.r.deleted - n, human(run.r.freed - bytes));
                run.s.log(Level::Ok, msg);
            }
            Err(e) => {
                run.r.skipped += 1;
                run.write(format!("SKIPPED ({e}) {}", cat.name));
                run.s.log(Level::Error, format!("{}: {e}", cat.name));
            }
        }
    }
    for (i, f) in req.files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        run.s.progress(format!("Deleting {}", f.name), req.caches.len() + i, total);
        match remove_large(f, req.permanent, places, env) {
            Ok(()) => {
                run.r.removed.insert(f.path.clone());
                if req.permanent {
                    run.deleted(&f.path, f.size);
                } else {
                    run.r.recycled += 1;
                    run.r.recycled_bytes += f.size;
                    run.write(format!("RECYCLED {} {}", f.size, f.path.display()));
                }
                let verb = if req.permanent { "Deleted" } else { "Moved to Recycle Bin" };
                run.s.log(Level::Info, format!("{verb}: {} ({})", f.path.display(), human(f.size)));
            }
            Err(e) => {
                run.shown = 0;
                run.skipped(&f.path, &e);
            }
        }
    }
    for (i, m) in req.modules.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        run.s.progress(format!("Deleting {}", m.display()), req.caches.len() + req.files.len() + i, total);
        run.shown = 0;
        let before = run.r.freed;
        match remove_module(m, places, &cancel, &mut run) {
            Ok(()) => {
                run.r.removed.insert(m.clone());
                let msg = format!("Deleted: {} ({})", m.display(), human(run.r.freed - before));
                run.s.log(Level::Info, msg);
            }
            Err(e) => run.skipped(m, &e),
        }
    }
    if cancel.load(Ordering::Relaxed) {
        run.s.log(Level::Warn, "Cleanup stopped at your request");
    }
    run.r.free_after = sysinfo::disk_space().0;
    let totals = format!(
        "TOTAL deleted {} ({} bytes), recycled {} ({} bytes), skipped {}",
        run.r.deleted, run.r.freed, run.r.recycled, run.r.recycled_bytes, run.r.skipped
    );
    run.write(totals);
    if let Err(e) = run.file.flush() {
        run.s.log(Level::Warn, format!("The cleanup report may be incomplete: {e}"));
    }
    Ok((run.r, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    /// A private folder in Temp, by its real long path.
    fn sandbox(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("winforge-clean-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        plain(&d.canonicalize().unwrap())
    }

    fn put(p: &Path, len: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![1u8; len]).unwrap();
    }

    fn junction(link: &Path, target: &Path) {
        let args = ["/c", "mklink", "/J", &link.to_string_lossy(), &target.to_string_lossy()];
        exec::tool("cmd.exe", &args).unwrap();
    }

    /// Places redirected into the sandbox, so category cleaning never touches real caches.
    fn fake(root: &Path) -> Places {
        Places {
            windows: root.join("Windows"),
            drive: root.to_owned(),
            program_data: root.join("ProgramData"),
            profile: Some(root.join("Users").join("me")),
        }
    }

    fn large(p: &Path, drive: &Path) -> LargeFile {
        let m = fs::metadata(p).unwrap();
        let (class, label) = classify(p, drive);
        LargeFile {
            path: p.into(), name: "x".into(), folder_path: String::new(), size: m.len(),
            modified: m.modified().ok(), class, label,
        }
    }

    #[test]
    fn protected_locations() {
        let d = Path::new(r"C:\");
        for p in [
            r"C:\pagefile.sys", r"c:\HIBERFIL.SYS", r"C:\swapfile.sys", r"C:\Windows\System32\a.bin",
            r"C:\WINDOWS\WinSxS\x", r"C:\Program Files\App\big.pak", r"C:\Program Files (x86)\Steam\a",
            r"C:\Windows.old\x.wim", r"C:\ProgramData\Microsoft\x.edb", r"C:\Users\a\driver.sys",
            r"D:\movie.mkv", r"\\?\C:\Windows\x", r"C:\$Recycle.Bin\S-1\x.iso", "C:/Windows/x",
        ] {
            assert_eq!(classify(Path::new(p), d).0, Class::Protected, "{p}");
        }
        for (p, c) in [
            (r"C:\Users\a\Videos\m.mkv", Class::Personal),
            (r"C:\WindowsBackup\m.zip", Class::Personal),
            (r"C:\Users\a\pagefile.sys.zip", Class::Personal),
            (r"C:\Users\a\AppData\Local\x.bin", Class::Caution),
            (r"C:\VMs\linux.vhdx", Class::Caution),
            (r"C:\Users\a\OneDrive - Work\v.mp4", Class::Caution),
        ] {
            assert_eq!(classify(Path::new(p), d).0, c, "{p}");
        }
    }

    #[test]
    fn cleaning_spares_new_locked_linked_and_unrelated_files() {
        let root = sandbox("cats");
        let (places, env) = (fake(&root), Env::detect(false, None));
        let me = root.join(r"Users\me\AppData\Local");
        let precious = root.join(r"precious\keep.txt");
        put(&precious, 10);
        put(&me.join(r"Temp\fresh.tmp"), 10);
        let cache = me.join(r"Google\Chrome\User Data\Default\Cache");
        put(&cache.join(r"a\b\data_1"), 5000);
        put(&cache.join("locked"), 100);
        let mut ro = fs::metadata(cache.join(r"a\b\data_1")).unwrap().permissions();
        ro.set_readonly(true);
        fs::set_permissions(cache.join(r"a\b\data_1"), ro).unwrap();
        put(&me.join(r"Google\Chrome\User Data\Default\Login Data"), 10);
        junction(&cache.join("link"), &root.join("precious"));
        // A whole cache folder replaced by a junction.
        fs::create_dir_all(me.join(r"NVIDIA")).unwrap();
        junction(&me.join(r"NVIDIA\DXCache"), &root.join("precious"));
        put(&me.join(r"Microsoft\Windows\Explorer\thumbcache_96.db"), 10);
        put(&me.join(r"Microsoft\Windows\Explorer\other.dat"), 10);
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(cache.join("locked")).unwrap();

        let req = CleanRequest {
            caches: ["user-temp", "chrome", "shader", "thumbs"].iter().map(|i| category(i).unwrap()).collect(),
            ..Default::default()
        };
        let mut sink = Sink::for_test();
        let (r, report) = clean_at(&req, &places, &env, &root, &mut sink).unwrap();
        drop(held);
        assert_eq!((r.deleted, r.freed, r.skipped), (2, 5010, 1));
        assert!(!cache.join("a").exists(), "emptied folders go too");
        assert!(cache.join("locked").exists() && precious.exists());
        assert!(me.join(r"Temp\fresh.tmp").exists());
        assert!(me.join(r"Google\Chrome\User Data\Default\Login Data").exists());
        assert!(me.join(r"Microsoft\Windows\Explorer\other.dat").exists());
        let text = fs::read_to_string(report).unwrap();
        assert!(text.contains("data_1") && text.contains("in use by another program"), "{text}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn delete_through_junction_is_refused() {
        let root = sandbox("junction");
        put(&root.join(r"system\important.dll"), 10);
        fs::create_dir_all(root.join("cache")).unwrap();
        junction(&root.join(r"cache\sub"), &root.join("system"));
        let e = delete_checked(&root.join(r"cache\sub\important.dll"), &|p| inside(p, &root.join("cache"))).unwrap_err();
        assert!(e.to_string().contains("really points to"), "{e}");
        assert!(root.join(r"system\important.dll").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn large_file_checks_are_enforced_in_the_backend() {
        let root = sandbox("large");
        let (places, env) = (fake(&root), Env::detect(false, None));
        let (sys, movie, edited) = (root.join(r"Windows\a.bin"), root.join("m.mkv"), root.join("e.zip"));
        for p in [&sys, &movie, &edited] {
            put(p, 4096);
        }
        let mut files: Vec<_> = [&sys, &movie, &edited].map(|p| large(p, &root)).into();
        files[0].class = Class::Personal; // a UI bug must not matter
        fs::write(&edited, b"new content").unwrap();
        let mut sink = Sink::for_test();
        let req = CleanRequest { files, permanent: true, ..Default::default() };
        let (r, _) = clean_at(&req, &places, &env, &root, &mut sink).unwrap();
        assert_eq!((r.deleted, r.skipped), (1, 2));
        assert!(sys.exists() && edited.exists() && !movie.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    /// Uses the real Recycle Bin for one tiny file, then removes just that item again.
    #[test]
    fn recycle_is_recoverable() {
        let root = sandbox("bin");
        let f = root.join("winforge-recycle-test.txt");
        put(&f, 77);
        recycle(&f).unwrap();
        assert!(!f.exists());
        let env = Env::detect(false, None);
        let bin = f.ancestors().last().unwrap().join("$Recycle.Bin").join(&env.sid);
        let needle: Vec<u8> = f.to_string_lossy().encode_utf16().flat_map(u16::to_le_bytes).collect();
        let info = fs::read_dir(&bin).unwrap().flatten().map(|e| e.path()).find(|p| {
            p.file_name().unwrap().to_string_lossy().starts_with("$I")
                && fs::read(p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle))
        });
        let info = info.expect("file is in the Recycle Bin");
        let data = info.with_file_name(info.file_name().unwrap().to_string_lossy().replacen("$I", "$R", 1));
        assert_eq!(fs::read(&data).unwrap().len(), 77);
        fs::remove_file(data).unwrap();
        fs::remove_file(info).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn scan_finds_sorts_excludes_and_cancels() {
        let root = sandbox("scan");
        let (places, env) = (fake(&root), Env::detect(false, None));
        put(&root.join(r"a\b\big.iso"), 9000);
        put(&root.join("mid.zip"), 6000);
        put(&root.join("small.txt"), 10);
        put(&root.join(r"skip\huge.iso"), 20000);
        junction(&root.join("loop"), &root);
        let req = ScanRequest { min_size: Some(5000), exclude: vec![root.join("SKIP\\")] };
        let go = AtomicBool::new(false);
        let r = scan_at(&req, &places, &env, &go, &|_| {}).unwrap();
        let names: Vec<_> = r.large.unwrap().into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["big.iso", "mid.zip"]);
        assert_eq!(r.caches.len(), CATEGORIES.len());
        go.store(true, Ordering::Relaxed);
        let r = scan_at(&req, &places, &env, &go, &|_| {}).unwrap();
        assert!(r.cancelled && r.large.unwrap().is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn node_modules_are_found_and_removed_without_following_links() {
        // The sandbox is inside AppData, which real scans leave alone, so use the build folder.
        let root = plain(&Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap()).join("target").join(format!("wf-modules-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let (places, env) = (fake(&root), Env::detect(false, None));
        let app = root.join(r"code\app");
        put(&app.join("package.json"), 2);
        put(&app.join(r"src\main.js"), 5);
        put(&app.join(r"node_modules\a\index.js"), 3000);
        put(&app.join(r"node_modules\a\node_modules\b\package.json"), 10);
        put(&root.join(r"code\lib\index.js"), 7);
        junction(&app.join(r"node_modules\lib"), &root.join(r"code\lib"));
        put(&root.join(r"code\noproject\node_modules\x.js"), 9);
        for p in [r"Users\me\.vscode\extensions\e", r"Program Files\tool", r"Users\me\AppData\Roaming\npm"] {
            put(&root.join(p).join("package.json"), 2);
            put(&root.join(p).join(r"node_modules\k.js"), 2);
        }
        let go = AtomicBool::new(false);
        let r = scan_at(&ScanRequest { min_size: Some(1 << 40), exclude: vec![] }, &places, &env, &go, &|_| {}).unwrap();
        let found = r.modules.unwrap();
        assert_eq!(found.iter().map(|m| (m.path.clone(), m.size)).collect::<Vec<_>>(), [(app.join("node_modules"), 3010)]);
        assert!(found[0].used.is_some());

        let bad = root.join(r"Program Files\tool\node_modules");
        let req = CleanRequest { modules: vec![app.join("node_modules"), bad.clone(), app.join("src")], permanent: true, ..Default::default() };
        let (r, _) = clean_at(&req, &places, &env, &root, &mut Sink::for_test()).unwrap();
        assert!(!app.join("node_modules").exists() && app.join(r"src\main.js").exists() && app.join("package.json").exists());
        assert!(root.join(r"code\lib\index.js").exists(), "the target of a link stays");
        assert!(bad.join("k.js").exists());
        assert_eq!((r.removed.len(), r.skipped, r.freed), (1, 2, 3010));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn docker_sizes() {
        assert_eq!(docker_size("1.5GB (30%)"), Some(1_500_000_000));
        assert_eq!((docker_size("0B"), docker_size("12.3kB"), docker_size("x")), (Some(0), Some(12_300), None));
    }

    #[test]
    fn sizes_and_capacity() {
        assert_eq!(human(1536 * MB), "1.50 GB");
        assert_eq!(human(500 * MB), "500.0 MB");
        let env = Env::detect(false, None);
        assert!(recycle_capacity(&Places::new(&env).drive, &env.sid) > 0);
    }
}
