//! Finds programs on any drive and makes this Windows know them: PATH for terminals, and the
//! Start menu and "App Paths" (Win+R) for everything else. Meant for programs on other drives
//! that a fresh Windows has never heard of. Found files are only read, never started.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rayon::prelude::*;
use windows_sys::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, ReleaseDC};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, GetLogicalDrives, GetVolumeInformationW, VerQueryValueW,
};
use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW};
use windows_sys::core::GUID;

use crate::devenv::{self, MACHINE_ENV, USER_ENV};
use crate::elevation::wide;
use crate::reg::{self, RawVal, Root};
use crate::sysinfo::Env;
use crate::tweaks::Step;
use crate::worker::QuickItem;

const APP_PATHS: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
pub const ICON: usize = 48;

// ---------------------------------------------------------------------- drives

#[derive(Clone, Debug)]
pub struct Drive {
    /// Such as `D:\`.
    pub root: PathBuf,
    pub label: String,
    pub free: u64,
    pub total: u64,
    /// Built in, unlike a memory stick.
    pub fixed: bool,
    /// The drive this Windows runs from.
    pub windows: bool,
}

/// Fixed and removable drives that are ready. Network drives are left out: they can hang.
pub fn drives() -> Vec<Drive> {
    let system = crate::exec::system_dir().to_string_lossy().chars().next().unwrap_or('C').to_ascii_uppercase();
    let bits = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|l| bits >> (l - b'A') & 1 == 1)
        .filter_map(|l| {
            let root = format!("{}:\\", l as char);
            let w = wide(&root);
            // 2: removable, 3: fixed.
            let kind = unsafe { GetDriveTypeW(w.as_ptr()) };
            if !matches!(kind, 2 | 3) {
                return None;
            }
            let (mut free, mut total) = (0, 0);
            if unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } == 0 || total == 0 {
                return None;
            }
            let mut name = [0u16; 261];
            let none = std::ptr::null_mut();
            unsafe { GetVolumeInformationW(w.as_ptr(), name.as_mut_ptr(), name.len() as u32, none, none, none, std::ptr::null_mut(), 0) };
            let len = name.iter().position(|c| *c == 0).unwrap_or(0);
            Some(Drive { root: root.into(), label: String::from_utf16_lossy(&name[..len]), free, total, fixed: kind == 3, windows: l as char == system })
        })
        .collect()
}

// ----------------------------------------------------------------------- model

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Program,
    Game,
    /// Made for a terminal; a Start menu entry would only flash a black window.
    Tool,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub kind: Kind,
    pub folder: PathBuf,
    pub exe: PathBuf,
    /// Folders for PATH. None for a file in Downloads or on the desktop.
    pub dirs: Vec<PathBuf>,
    /// Variables such as JAVA_HOME.
    pub vars: Vec<(&'static str, PathBuf)>,
    /// How many other commands are in those folders.
    pub more: usize,
    /// `ICON` x `ICON` pixels as RGBA.
    pub icon: Option<Vec<u8>>,
}

/// What this Windows already knows about a program.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct State {
    pub path: bool,
    pub start: bool,
    /// Listed under installed apps.
    pub installed: bool,
}

impl State {
    pub fn known(self) -> bool {
        self.installed || self.path || self.start
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Progress {
    pub folders: u64,
    pub programs: u64,
}

pub struct Found {
    pub list: Vec<Program>,
    pub cancelled: bool,
}

// ------------------------------------------------------------------------ walk

#[derive(Default)]
struct Node {
    name: String,
    /// Keys are lower case.
    children: BTreeMap<String, Node>,
    /// Programs directly in this folder: name and size.
    files: Vec<(String, u64)>,
    game: bool,
}

struct Listing {
    dir: PathBuf,
    files: Vec<(String, u64)>,
    game: bool,
}

/// Folders that never hold programs to add: Windows itself, build output, caches and installers.
const SKIP: &[&str] = &[
    "node_modules", ".git", ".svn", "target", "obj", "venv", ".venv", "env", "__pycache__", "site-packages", "windowsapps", "modifiablewindowsapps",
    "winsxs", "package cache", "installshield installation information", "_commonredist", "commonredist", "redist", "redistributables", "_redist",
    "directx", "temp", "tmp", "cache", "crashpad", "intermediate", "deriveddatacache", "stagedbuilds", "common files", "edgeupdate", "edgewebview",
    "edgecore", "windows defender", "windows defender advanced threat protection", "windows nt", "windows mail", "windows media player",
    "windows photo viewer", "windows security", "windows sidebar", "windowspowershell", "internet explorer", "reference assemblies", "servicing",
];
/// The same, but only at the top of a drive.
const SKIP_ROOT: &[&str] = &["windows", "windows.old", "programdata", "perflogs", "msocache", "recovery", "boot", "efi", "documents and settings", "config.msi", "system volume information", "msdownld.tmp", "intel", "amd", "nvidia"];

fn skipped(dir: &Path, name: &str) -> bool {
    let n = name.to_lowercase();
    if n.starts_with('$') || SKIP.contains(&n.as_str()) {
        return true;
    }
    let parent = dir.file_name().map(|p| p.to_string_lossy().to_lowercase());
    match parent.as_deref() {
        None => SKIP_ROOT.contains(&n.as_str()),
        Some("bin" | "x64" | "x86" | "build") => matches!(n.as_str(), "debug" | "release"),
        // Of a user's own data only the folder for per-user programs matters.
        Some("appdata") => n != "local",
        Some("local") if dir.parent().is_some_and(|p| p.ends_with("AppData")) => n != "programs",
        _ => false,
    }
}

/// Source code, where programs are parts of a build and not meant to be used.
fn is_project(name: &str) -> bool {
    matches!(name, "package.json" | "cargo.toml" | "pyproject.toml" | "pyvenv.cfg" | "cmakelists.txt" | "build.gradle" | "pubspec.yaml")
        || [".sln", ".slnx", ".csproj", ".vcxproj", ".uproject"].iter().any(|e| name.ends_with(e))
}

/// Helpers, updaters, uninstallers and installers.
fn is_noise(stem: &str) -> bool {
    let s = stem.to_lowercase();
    const PARTS: &[&str] = &[
        "unins", "setup", "install", "update", "crash", "helper", "redist", "report", "vcredist", "vc_red", "dotnet-", "dxweb", "elevat", "notification",
        "broker", "webengineprocess", "subprocess", "cefsharp", "unitycrash", "minidump", "gldriverquery", "vulkandriverquery", "prereq",
        "vconsole", "diagnos", "telemetry", "watchdog", "rustup-init", "maintenancetool", "activation", "repair", "createdump", "apphost", "testhost",
    ];
    const ENDS: &[&str] = &["service", "service64", "svc", "agent", "host", "proxy", "-amd64", "-x86_64-installer", "_be", "_eac"];
    PARTS.iter().any(|p| s.contains(p)) || ENDS.iter().any(|e| s.ends_with(e)) || s.starts_with("vc_") || s.starts_with("easyanticheat") || s == "start_protected_game"
}

struct Shared<'a> {
    cancel: &'a AtomicBool,
    folders: AtomicU64,
    out: Mutex<Vec<Listing>>,
}

fn walk<'s>(scope: &rayon::Scope<'s>, dir: PathBuf, s: &'s Shared<'s>) {
    if s.cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else { return };
    s.folders.fetch_add(1, Ordering::Relaxed);
    // A project file at the top of a drive says nothing about the rest of it.
    let top = dir.parent().is_none();
    let in_bin = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin"));
    let (mut dirs, mut files, mut game) = (Vec::new(), Vec::new(), false);
    for e in entries.flatten() {
        let Ok(t) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let low = name.to_lowercase();
        // Links are neither, so the same program is not found twice.
        if t.is_dir() {
            if low == ".git" && !top {
                return;
            }
            if !skipped(&dir, &name) {
                dirs.push(e.path());
            }
        } else if t.is_file() {
            if is_project(&low) && !top {
                return;
            }
            game |= low.starts_with("steam_api") || low == "unityplayer.dll";
            let (stem, ext) = low.rsplit_once('.').unwrap_or((&low, ""));
            if ext == "exe" && !is_noise(stem) || in_bin && matches!(ext, "cmd" | "bat") {
                files.push((name, e.metadata().map_or(0, |m| m.len())));
            }
        }
    }
    for d in dirs {
        scope.spawn(move |sc| walk(sc, d, s));
    }
    if !files.is_empty() || game {
        s.out.lock().unwrap_or_else(|e| e.into_inner()).push(Listing { dir, files, game });
    }
}

// -------------------------------------------------------------------- grouping

/// Folders that hold many programs side by side.
const SHELVES: &[&str] = &[
    "program files", "program files (x86)", "programs", "program", "programe", "apps", "app", "applications", "aplicatii", "aplicații", "games", "game", "jocuri",
    "tools", "portable", "portableapps", "portable apps", "soft", "software", "softuri", "kit", "kituri", "utils", "utilities", "downloads", "download", "desktop",
    "common", "steamapps", "epic games", "gog games", "xboxgames", "users", "projects", "unreal projects",
];
const GAME_SHELVES: &[&str] = &["common", "epic games", "gog games", "xboxgames", "games", "game", "jocuri"];
/// Folders that are part of a program, so its name comes from further up.
const PARTS: &[&str] = &["bin", "bin64", "bin32", "x64", "x86", "win64", "win32", "amd64", "cmd", "app", "binaries", "engine", "build", "release", "windows", "win", "program", "dist", "usr", "mingw64", "current"];

/// Programs with a known layout: the file that gives them away, and what goes in PATH.
struct Recipe {
    marker: &'static str,
    name: &'static str,
    dirs: &'static [&'static str],
    var: Option<&'static str>,
}
static RECIPES: &[Recipe] = &[
    Recipe { marker: r"platform-tools\adb.exe", name: "Android SDK", dirs: &["platform-tools", "emulator", r"cmdline-tools\latest\bin"], var: Some("ANDROID_HOME") },
    Recipe { marker: r"bin\javac.exe", name: "", dirs: &["bin"], var: Some("JAVA_HOME") },
    Recipe { marker: r"cmd\git.exe", name: "Git", dirs: &["cmd"], var: None },
    Recipe { marker: r"bin\code.cmd", name: "", dirs: &["bin"], var: None },
    Recipe { marker: "blender-launcher.exe", name: "", dirs: &[""], var: None },
    Recipe { marker: "7zfm.exe", name: "7-Zip", dirs: &[""], var: None },
    Recipe { marker: "php.exe", name: "PHP", dirs: &[""], var: None },
    Recipe { marker: "node.exe", name: "Node.js", dirs: &[""], var: None },
    Recipe { marker: "python.exe", name: "", dirs: &["", "Scripts"], var: None },
];

impl Node {
    fn insert(&mut self, parts: &[String], l: Listing) {
        match parts {
            [] => {
                self.files = l.files;
                self.game = l.game;
            }
            [first, rest @ ..] => {
                let n = self.children.entry(first.to_lowercase()).or_default();
                n.name.clone_from(first);
                n.insert(rest, l);
            }
        }
    }

    fn has(&self, rel: &str) -> bool {
        match rel.split_once('\\') {
            Some((d, rest)) => self.children.get(d).is_some_and(|c| c.has(rest)),
            None => self.files.iter().any(|f| f.0.eq_ignore_ascii_case(rel)),
        }
    }

    /// A program of its own: something to start right here, or in a folder such as `bin`.
    fn is_program(&self) -> bool {
        !self.files.is_empty() || self.children.iter().any(|(k, c)| PARTS.contains(&k.as_str()) && c.is_program())
    }

    fn game_inside(&self) -> bool {
        self.game || self.children.values().any(Node::game_inside)
    }
}

/// One program before its files are read.
struct Draft {
    folder: PathBuf,
    /// Relative folder depth, full path and size.
    files: Vec<(usize, PathBuf, u64)>,
    recipe: Option<&'static Recipe>,
    game: bool,
    /// A single file lying among others, not a folder of its own.
    loose: bool,
    /// Commands in PATH-worthy folders.
    title: String,
}

fn group(node: &Node, dir: &Path, title: &str, shelf: bool, games: bool, out: &mut Vec<Draft>) {
    let recipe = RECIPES.iter().find(|r| node.has(r.marker));
    // Each folder in a library of games is one game, however deep its files are.
    if !shelf && (games || recipe.is_some() || node.is_program()) {
        let mut files = Vec::new();
        gather(node, dir, 0, &mut files, out);
        if !files.is_empty() {
            out.push(Draft { folder: dir.to_owned(), files, recipe, game: (games || node.game_inside()) && !node.has("steam.exe"), loose: false, title: title.to_owned() });
        }
        return;
    }
    for (name, size) in &node.files {
        let stem = name.rsplit_once('.').map_or(name.as_str(), |s| s.0);
        out.push(Draft { folder: dir.to_owned(), files: vec![(0, dir.join(name), *size)], recipe: None, game: node.game, loose: true, title: stem.to_owned() });
    }
    for (key, c) in &node.children {
        let k = key.as_str();
        // These are also parts of programs, so they count as shelves at the top of a drive only.
        let part = PARTS.contains(&k) || k == "game";
        let shelf_here = SHELVES.contains(&k) && (!part || dir.parent().is_none());
        let plain = part || !k.chars().any(char::is_alphabetic) || k.starts_with("app-");
        let t = if plain && !title.is_empty() { title } else { &c.name };
        // Users\name holds folders such as Downloads, and is not a program.
        let person = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("users")) && dir.parent().is_some_and(|p| p.parent().is_none());
        group(c, &dir.join(&c.name), t, shelf_here || person, (games || shelf_here && GAME_SHELVES.contains(&k)) && k != "launcher", out);
    }
}

/// Everything under a program belongs to it, except a library of games.
fn gather(node: &Node, dir: &Path, depth: usize, files: &mut Vec<(usize, PathBuf, u64)>, out: &mut Vec<Draft>) {
    files.extend(node.files.iter().map(|(n, s)| (depth, dir.join(n), *s)));
    for (k, c) in &node.children {
        let p = dir.join(&c.name);
        if matches!(k.as_str(), "steamapps" | "epic games" | "gog games") {
            group(c, &p, "", true, true, out);
        } else {
            gather(c, &p, if PARTS.contains(&k.as_str()) { depth } else { depth + 1 }, files, out);
        }
    }
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

// --------------------------------------------------------------- reading files

/// `Some(true)` for a windowed program, `Some(false)` for one made for a terminal.
fn windowed(exe: &Path) -> Option<bool> {
    let mut f = File::open(exe).ok()?;
    let mut b = [0u8; 64];
    f.read_exact(&mut b).ok()?;
    let at = u32::from_le_bytes(b[60..64].try_into().ok()?);
    if &b[..2] != b"MZ" || at > 1 << 20 {
        return None;
    }
    f.seek(SeekFrom::Start(u64::from(at))).ok()?;
    let mut h = [0u8; 94];
    f.read_exact(&mut h).ok()?;
    // Signature, 20 bytes of file header, then the subsystem at 68 in the optional header.
    match (&h[..4] == b"PE\0\0", u16::from_le_bytes([h[92], h[93]])) {
        (true, 2) => Some(true),
        (true, 3) => Some(false),
        _ => None,
    }
}

#[derive(Default)]
struct About {
    product: String,
    description: String,
    company: String,
    version: String,
}

fn about(exe: &Path) -> Option<About> {
    let w = wide(&exe.to_string_lossy());
    unsafe {
        let n = GetFileVersionInfoSizeW(w.as_ptr(), std::ptr::null_mut());
        if n == 0 || n > 1 << 20 {
            return None;
        }
        // Aligned for the structures inside.
        let mut data = vec![0u32; (n as usize).div_ceil(4)];
        if GetFileVersionInfoW(w.as_ptr(), 0, n, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |what: &str| -> Option<(*const u16, u32)> {
            let (mut p, mut len) = (std::ptr::null_mut::<c_void>(), 0);
            (VerQueryValueW(data.as_ptr().cast(), wide(what).as_ptr(), &mut p, &mut len) != 0 && !p.is_null() && len > 0).then_some((p as *const u16, len))
        };
        let (lang, page) = query(r"\VarFileInfo\Translation").filter(|t| t.1 >= 4).map_or((0x409, 0x4b0), |(p, _)| (*p, *p.add(1)));
        let text = |name: &str| {
            [(lang, page), (0x409, 0x4b0), (0x409, 0x4e4)].iter().find_map(|(l, c)| query(&format!(r"\StringFileInfo\{l:04x}{c:04x}\{name}"))).map_or_else(String::new, |(p, len)| {
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len as usize));
                s.split('\0').next().unwrap_or_default().replace(['®', '™', '©'], "").replace("(R)", "").replace("(TM)", "").split_whitespace().collect::<Vec<_>>().join(" ")
            })
        };
        Some(About { product: text("ProductName"), description: text("FileDescription"), company: text("CompanyName"), version: text("ProductVersion") })
    }
}

fn icon(exe: &Path) -> Option<Vec<u8>> {
    let text = exe.to_string_lossy();
    // The function takes at most 260 characters.
    let mut name = [0u16; 260];
    let w: Vec<u16> = text.encode_utf16().collect();
    if w.len() >= name.len() {
        return None;
    }
    name[..w.len()].copy_from_slice(&w);
    let side = ICON as i32;
    unsafe {
        let mut h: HICON = std::ptr::null_mut();
        let n = PrivateExtractIconsW(name.as_ptr(), 0, side, side, &mut h, std::ptr::null_mut(), 1, 0);
        if n == 0 || n == u32::MAX || h.is_null() {
            return None;
        }
        let mut info: ICONINFO = std::mem::zeroed();
        let ok = GetIconInfo(h, &mut info) != 0;
        DestroyIcon(h);
        if !ok {
            return None;
        }
        let mut px = vec![0u8; ICON * ICON * 4];
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: side, biHeight: -side, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..std::mem::zeroed() };
        let dc = GetDC(std::ptr::null_mut());
        let lines = if info.hbmColor.is_null() { 0 } else { GetDIBits(dc, info.hbmColor, 0, ICON as u32, px.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS) };
        let mut mask = vec![0u8; ICON * ICON * 4];
        let masked = GetDIBits(dc, info.hbmMask, 0, ICON as u32, mask.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(std::ptr::null_mut(), dc);
        for b in [info.hbmColor, info.hbmMask] {
            if !b.is_null() {
                DeleteObject(b);
            }
        }
        if lines != side {
            return None;
        }
        // Old icons have no transparency of their own; the mask has it.
        let plain = px.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        for (p, m) in px.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0) {
            p.swap(0, 2);
            if plain {
                p[3] = if masked == side && m[0] > 0 { 0 } else { 255 };
            }
        }
        Some(px)
    }
}

/// Words that name a toolkit or a runtime, not the program.
fn is_vague(product: &str) -> bool {
    let p = norm(product);
    p.len() < 2
        || ["electron", "unrealengine", "unity", "nwjs", "todoproductname", "bootstrappackagedgame", "application", "product", "qt5", "qt6", "godotengine"].contains(&p.as_str())
        || product.contains("<") || p.contains("windowsoperatingsystem")
}

fn finish(d: Draft) -> Option<Program> {
    let titles = [norm(&d.title), norm(&d.folder.file_name().unwrap_or_default().to_string_lossy())];
    let stem = |p: &Path| norm(&p.file_stem().unwrap_or_default().to_string_lossy());
    let close = |p: &Path| {
        let s = stem(p);
        let bare = s.trim_end_matches("64").trim_end_matches("32").trim_end_matches("win");
        titles.iter().map(|t| {
            if t.len() < 2 || bare.len() < 2 { 0.0 }
            else if t == bare || *t == s { 60.0 }
            else if t.starts_with(bare) || bare.starts_with(t.as_str()) { 40.0 }
            else if bare.len() > 3 && t.contains(bare) || bare.contains(t.as_str()) { 25.0 }
            else { 0.0 }
        }).fold(0.0, f32::max)
    };
    let is_exe = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let mut ranked: Vec<(f32, &PathBuf)> = d.files.iter().map(|(depth, p, size)| {
        let mb = *size as f32 / 1e6;
        let exe = if is_exe(p) { 0.0 } else { -30.0 };
        (close(p) - 14.0 * *depth as f32 + (mb + 1.0).log2() * 2.0 + exe, p)
    }).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    // Only the likely ones are opened.
    let mut best: Option<(f32, PathBuf, bool)> = None;
    let marker = d.recipe.map(|r| d.folder.join(r.marker)).filter(|m| !m.ends_with(r"bin\code.cmd")).map(|m| {
        // Spelled as on the disk.
        d.files.iter().find(|f| f.1.as_os_str().eq_ignore_ascii_case(&m)).map_or(m, |f| f.1.clone())
    });
    if let Some(m) = marker {
        let gui = windowed(&m) == Some(true);
        best = Some((0.0, m, gui));
    } else {
        for (score, p) in ranked.iter().take(10) {
            let gui = if is_exe(p) { let Some(g) = windowed(p) else { continue }; g } else { false };
            let score = score + if gui { 18.0 } else { 0.0 };
            if best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((score, (*p).clone(), gui));
            }
        }
    }
    let (_, exe, gui) = best?;
    let a = about(&exe).unwrap_or_default();
    // Anything that calls itself an installer is one.
    if d.loose && [&a.product, &a.description].iter().any(|t| ["setup", "installer", "installation"].iter().any(|w| t.to_lowercase().contains(w))) {
        return None;
    }
    let home = exe.parent()?.to_owned();
    let mut dirs: Vec<PathBuf> = match d.recipe {
        Some(r) => r.dirs.iter().map(|s| if s.is_empty() { d.folder.clone() } else { d.folder.join(s) }).filter(|p| p.is_dir()).collect(),
        // Downloaded files land there, and anything in PATH can be started by name.
        None if d.loose && home.file_name().is_some_and(|n| n.eq_ignore_ascii_case("downloads") || n.eq_ignore_ascii_case("desktop")) => Vec::new(),
        None => {
            let bin = d.folder.join("bin");
            let extra = !d.loose && bin != home && d.files.iter().any(|f| f.1.parent() == Some(&bin) && windowed(&f.1) != Some(true));
            std::iter::once(home.clone()).chain(extra.then_some(bin)).collect()
        }
    };
    dirs.dedup();
    let kind = if d.game && gui { Kind::Game } else if gui { Kind::Program } else { Kind::Tool };
    let commands = d.files.iter().filter(|f| f.1.parent().is_some_and(|p| dirs.iter().any(|d| d == p))).count();
    let name = match d.recipe {
        Some(r) if !r.name.is_empty() => r.name.to_owned(),
        Some(r) if r.var.is_some() => format!("Java ({})", d.title),
        // A box of tools is better known by its folder than by one of them.
        _ if kind == Kind::Game && !d.loose || kind == Kind::Tool && commands > 3 && d.recipe.is_none() => d.title.clone(),
        _ if !is_vague(&a.product) => a.product.clone(),
        _ if !is_vague(&a.description) => a.description.clone(),
        _ => d.title.clone(),
    };
    let version = a.version.split([' ', '+', ',']).next().unwrap_or_default().chars().take(20).collect();
    Some(Program {
        name: name.chars().take(60).collect::<String>().trim().to_owned(),
        publisher: a.company.chars().take(60).collect(),
        version,
        kind,
        vars: d.recipe.and_then(|r| r.var).map(|v| (v, d.folder.clone())).into_iter().collect(),
        more: if d.loose { 0 } else { commands.saturating_sub(1) },
        icon: icon(&exe),
        folder: d.folder,
        exe,
        dirs,
    })
}

/// Look through whole drives or folders. Reads only.
pub fn scan(roots: &[PathBuf], cancel: &AtomicBool, live: &dyn Fn(Progress)) -> Result<Found, String> {
    let threads = std::thread::available_parallelism().map_or(4, usize::from).clamp(2, 8);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(|e| e.to_string())?;
    let shared = Shared { cancel, folders: AtomicU64::new(0), out: Mutex::default() };
    let done = AtomicU64::new(0);
    let mut list = std::thread::scope(|ts| {
        let (s, done) = (&shared, &done);
        let job = ts.spawn(move || {
            pool.scope(|sc| {
                for r in roots {
                    sc.spawn(move |sc| walk(sc, r.clone(), s));
                }
            });
            let found = std::mem::take(&mut *s.out.lock().unwrap_or_else(|e| e.into_inner()));
            let mut drafts = Vec::new();
            for r in roots {
                let mut tree = Node::default();
                for l in found.iter().filter(|l| l.dir.starts_with(r)) {
                    let parts: Vec<String> = l.dir.strip_prefix(r).map(|p| p.iter().map(|c| c.to_string_lossy().into_owned()).collect()).unwrap_or_default();
                    tree.insert(&parts, Listing { dir: l.dir.clone(), files: l.files.clone(), game: l.game });
                }
                group(&tree, r, "", true, false, &mut drafts);
            }
            pool.install(|| drafts.into_par_iter().filter_map(|d| {
                if s.cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let p = finish(d);
                done.fetch_add(u64::from(p.is_some()), Ordering::Relaxed);
                p
            }).collect::<Vec<_>>())
        });
        while !job.is_finished() {
            live(Progress { folders: s.folders.load(Ordering::Relaxed), programs: done.load(Ordering::Relaxed) });
            std::thread::sleep(Duration::from_millis(100));
        }
        job.join().map_err(|_| "the scan stopped unexpectedly".to_owned())
    })?;
    list.sort_by_cached_key(|p| (p.name.to_lowercase(), p.folder.clone()));
    unique_names(&mut list);
    live(Progress { folders: shared.folders.into_inner(), programs: list.len() as u64 });
    Ok(Found { list, cancelled: cancel.load(Ordering::Relaxed) })
}

/// The name is also the Start menu entry, so two programs cannot share it.
fn unique_names(list: &mut [Program]) {
    let mut count: HashMap<String, usize> = HashMap::new();
    for p in list.iter() {
        *count.entry(p.name.to_lowercase()).or_default() += 1;
    }
    let mut used = HashSet::new();
    for p in list {
        if count[&p.name.to_lowercase()] > 1 {
            let place = p.folder.file_name().map_or_else(|| p.folder.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
            if norm(&place) != norm(&p.name) {
                p.name = format!("{} ({place})", p.name);
            }
        }
        let base = p.name.clone();
        let mut n = 2;
        while !used.insert(p.name.to_lowercase()) {
            p.name = format!("{base} {n}");
            n += 1;
        }
    }
}

// ------------------------------------------------------- what Windows knows now

pub struct Known {
    path: HashSet<String>,
    /// Lower-case file name to full path.
    app_paths: HashMap<String, String>,
    installed: Vec<String>,
    start: Option<PathBuf>,
}

fn flat(p: &Path) -> String {
    devenv::norm(&p.to_string_lossy())
}

impl Known {
    pub fn read(env: &Env) -> Self {
        let path = [Root::Machine, Root::User].iter().flat_map(|r| devenv::read_path(env, *r)).map(|p| devenv::norm(&p)).collect();
        let places = [(Root::Machine, APP_PATHS), (Root::User, APP_PATHS)];
        let app_paths = places.iter().flat_map(|(r, k)| {
            reg::keys(*r, &env.sid, k).into_iter().filter_map(move |n| Some((n.to_lowercase(), devenv::norm(&reg::text(*r, &env.sid, &format!(r"{k}\{n}"), "")?))))
        }).collect();
        let lists = [(Root::Machine, UNINSTALL), (Root::Machine, r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"), (Root::User, UNINSTALL)];
        let mut installed: Vec<String> = lists.iter().flat_map(|(r, k)| {
            reg::keys(*r, &env.sid, k).into_iter().filter_map(move |n| {
                let key = format!(r"{k}\{n}");
                let place = reg::text(*r, &env.sid, &key, "InstallLocation").filter(|p| p.len() > 3).or_else(|| {
                    let icon = reg::text(*r, &env.sid, &key, "DisplayIcon")?;
                    let file = icon.rsplit_once(',').map_or(icon.as_str(), |i| i.0).trim_matches('"').to_owned();
                    Some(Path::new(&file).parent()?.to_string_lossy().into_owned())
                })?;
                Some(devenv::norm(&place))
            })
        }).filter(|p| p.matches('\\').count() > 0 && p.len() > 3).collect();
        installed.sort_unstable();
        installed.dedup();
        Self { path, app_paths, installed, start: start_menu(env) }
    }

    pub fn state(&self, p: &Program) -> State {
        let (folder, exe) = (flat(&p.folder), flat(&p.exe));
        let under = |a: &str, b: &str| a == b || a.strip_prefix(b).is_some_and(|r| r.starts_with('\\'));
        State {
            path: !p.dirs.is_empty() && p.dirs.iter().all(|d| self.path.contains(&flat(d))),
            start: self.app_paths.values().any(|v| *v == exe) || self.start.as_ref().is_some_and(|s| s.join(link_name(&p.name)).is_file()),
            installed: self.installed.iter().any(|i| under(&exe, i) && (under(i, &folder) || under(&folder, i))),
        }
    }
}

// --------------------------------------------------------------------- changes

fn start_menu(env: &Env) -> Option<PathBuf> {
    Some(env.profile()?.join(r"AppData\Roaming\Microsoft\Windows\Start Menu\Programs"))
}

fn link_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}.lnk", clean.trim_end_matches('.'))
}

/// The changes that add these programs. Nothing that is already there is added twice.
pub fn items(list: &[&Program], path: bool, start: bool, env: &Env) -> Result<Vec<QuickItem>, String> {
    let known = Known::read(env);
    let mut out = Vec::new();
    if path {
        let mut dirs: Vec<String> = Vec::new();
        for d in list.iter().flat_map(|p| &p.dirs) {
            let text = d.to_string_lossy().trim_end_matches('\\').to_owned();
            // A drive needs its backslash: "D:" alone means the current folder there.
            let text = if text.ends_with(':') { text + "\\" } else { text };
            if !known.path.contains(&flat(d)) && !dirs.iter().any(|o| o.eq_ignore_ascii_case(&text)) {
                devenv::check_path_entry(&text)?;
                dirs.push(text);
            }
        }
        let now: usize = [Root::Machine, Root::User].iter().flat_map(|r| devenv::read_path(env, *r)).map(|p| crate::installer::expand_vars(&p).len() + 1).sum();
        // The Command Prompt ignores a PATH that is longer than this.
        if now + dirs.iter().map(|d| d.len() + 1).sum::<usize>() > 8000 {
            return Err("PATH would become too long for Windows. Select fewer programs, or leave out PATH for some of them".into());
        }
        let mut steps = Vec::new();
        if !dirs.is_empty() {
            steps.push(Step::AddPath { dirs });
        }
        for (name, dir) in list.iter().flat_map(|p| &p.vars) {
            let set = [(Root::User, USER_ENV), (Root::Machine, MACHINE_ENV)].iter().any(|(r, k)| reg::text(*r, &env.sid, k, name).is_some());
            let planned = steps.iter().any(|s| matches!(s, Step::Reg { name: n, .. } if n == name));
            if !set && !planned {
                steps.push(Step::Reg { root: Root::User, path: USER_ENV.into(), name: (*name).into(), val: RawVal::sz(&dir.to_string_lossy()) });
            }
        }
        if !steps.is_empty() {
            out.push(QuickItem { id: "apps-path".into(), title: "Add programs to PATH".into(), steps, reboot: false });
        }
    }
    if start {
        let menu = start_menu(env).ok_or("no profile folder")?;
        for p in list.iter().filter(|p| p.kind != Kind::Tool) {
            let mut steps = Vec::new();
            let link = menu.join(link_name(&p.name));
            if !link.exists() {
                steps.push(Step::Shortcut { link, target: p.exe.clone() });
            }
            let file = p.exe.file_name().unwrap_or_default().to_string_lossy().into_owned();
            // Another program of the same file name keeps its entry.
            let taken = known.app_paths.get(&file.to_lowercase()).is_some_and(|t| Path::new(t).is_file());
            if !taken {
                let key = format!(r"{APP_PATHS}\{file}");
                let value = |name: &str, v: &Path| Step::Reg { root: Root::User, path: key.clone(), name: name.into(), val: RawVal::sz(&v.to_string_lossy()) };
                steps.push(value("", &p.exe));
                steps.extend(p.exe.parent().map(|d| value("Path", d)));
            }
            if !steps.is_empty() {
                out.push(QuickItem { id: format!("apps-start-{}", p.name), title: format!("Add to Start: {}", p.name), steps, reboot: false });
            }
        }
    }
    Ok(out)
}

/// Create a shortcut. An existing file is never replaced.
pub fn create_link(link: &Path, target: &Path) -> Result<(), String> {
    const SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    const SHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
    const PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);
    type Query = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;
    type SetText = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;
    type Save = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;

    let dir = link.parent().ok_or("no folder for the shortcut")?;
    devenv::no_link(dir)?;
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    if fs::symlink_metadata(link).is_ok() {
        return Err(format!("{} already exists", link.display()));
    }
    let home = target.parent().ok_or("no folder for the program")?;
    unsafe {
        // Entry `n` of a COM object's table of functions.
        let entry = |obj: *mut c_void, n: usize| *(*(obj as *const *const *const c_void)).add(n);
        let release = |obj| { std::mem::transmute::<*const c_void, Release>(entry(obj, 2))(obj); };
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut obj = std::ptr::null_mut();
        let mut hr = CoCreateInstance(&SHELL_LINK, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &SHELL_LINK_W, &mut obj);
        if hr >= 0 {
            // SetPath, and SetWorkingDirectory, as many programs look for their files there.
            for (n, text) in [(20, target), (9, home)] {
                if hr >= 0 {
                    hr = std::mem::transmute::<*const c_void, SetText>(entry(obj, n))(obj, wide(&text.to_string_lossy()).as_ptr());
                }
            }
            let mut file = std::ptr::null_mut();
            if hr >= 0 {
                hr = std::mem::transmute::<*const c_void, Query>(entry(obj, 0))(obj, &PERSIST_FILE, &mut file);
            }
            if hr >= 0 {
                hr = std::mem::transmute::<*const c_void, Save>(entry(file, 6))(file, wide(&link.to_string_lossy()).as_ptr(), 1);
                release(file);
            }
            release(obj);
        }
        if com >= 0 {
            CoUninitialize();
        }
        if hr < 0 { Err(format!("Windows could not create the shortcut (0x{hr:08X})")) } else { Ok(()) }
    }
}

/// Undo `create_link`. Anything that is not a small shortcut file is left alone.
pub fn remove_link(link: &Path) -> Result<(), String> {
    match fs::symlink_metadata(link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", link.display())),
        Ok(m) if m.is_file() && m.len() < 1 << 20 && link.extension().is_some_and(|e| e == "lnk") => {
            fs::remove_file(link).map_err(|e| format!("cannot delete {}: {e}", link.display()))
        }
        Ok(_) => Err(format!("{} is no longer the shortcut WinForge made, so it was left alone", link.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("winforge-programs-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_and_groups_programs() {
        let d = temp("scan");
        let (gui, cli) = (crate::exec::system_dir().with_file_name("explorer.exe"), crate::exec::sys32("ping.exe"));
        let put = |rel: &str, from: &Path| {
            let to = d.join(rel);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(from, to).unwrap();
        };
        put(r"Paint Tool\1.2\painttool.exe", &gui);
        put(r"Paint Tool\1.2\helper\painthelper.exe", &gui);
        put(r"Paint Tool\1.2\unins000.exe", &gui);
        put(r"Java\jdk-21\bin\java.exe", &cli);
        put(r"Java\jdk-21\bin\javac.exe", &cli);
        put(r"Steam\steam.exe", &gui);
        put(r"Steam\steamapps\common\Space Game\bin\x64\spacegame.exe", &gui);
        put(r"code\myapp\out\myapp.exe", &gui);
        fs::write(d.join(r"code\myapp\package.json"), "{}").unwrap();
        put(r"Sdk\platform-tools\adb.exe", &cli);
        put(r"Sdk\emulator\emulator.exe", &cli);
        put(r"Broken\broken.exe", &cli);
        fs::write(d.join(r"Broken\broken.exe"), "not a program").unwrap();
        let r = scan(std::slice::from_ref(&d), &AtomicBool::new(false), &|_| {}).unwrap();
        let at = |rel: &str| r.list.iter().find(|p| p.folder == d.join(rel)).unwrap_or_else(|| panic!("{rel}: {:#?}", r.list.iter().map(|p| &p.folder).collect::<Vec<_>>()));
        assert_eq!(r.list.len(), 5, "{:#?}", r.list.iter().map(|p| (&p.name, &p.exe)).collect::<Vec<_>>());
        assert!(at(r"Paint Tool\1.2").exe.ends_with("painttool.exe") && at(r"Paint Tool\1.2").kind == Kind::Program);
        let java = at(r"Java\jdk-21");
        assert_eq!((java.kind, &java.dirs, java.vars[0].0), (Kind::Tool, &vec![d.join(r"Java\jdk-21\bin")], "JAVA_HOME"));
        assert_eq!(java.name, "Java (jdk-21)");
        let game = at(r"Steam\steamapps\common\Space Game");
        assert_eq!((game.kind, game.name.as_str()), (Kind::Game, "Space Game"));
        assert!(game.icon.as_ref().is_some_and(|i| i.len() == ICON * ICON * 4 && i.iter().any(|v| *v > 0)));
        assert_eq!((at("Sdk").name.as_str(), at("Sdk").dirs.len()), ("Android SDK", 2));
        let stopped = scan(std::slice::from_ref(&d), &AtomicBool::new(true), &|_| {}).unwrap();
        assert!(stopped.cancelled && stopped.list.is_empty());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn shortcut_points_at_the_program_and_can_be_removed() {
        let d = temp("link");
        // Letters outside the Western code page.
        let link = d.join("Încercare Новый.lnk");
        let target = crate::exec::sys32("ping.exe");
        create_link(&link, &target).unwrap();
        assert!(create_link(&link, &target).unwrap_err().contains("already exists"));
        let bytes = fs::read(&link).unwrap();
        let wide: Vec<u8> = "ping.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(bytes.windows(wide.len()).any(|w| w.eq_ignore_ascii_case(&wide)));
        remove_link(&link).unwrap();
        assert!(!link.exists() && remove_link(&link).is_ok());
        // The same as a change that is recorded and undone later.
        let env = Env::detect(false, None);
        let snaps = d.join("snapshots");
        fs::create_dir(&snaps).unwrap();
        let mut s = crate::backup::Session::start(&env, &snaps, None);
        Step::Shortcut { link: link.clone(), target }.apply(&env, &mut s, "apps-start-x", "x").unwrap();
        assert!(link.is_file() && s.snap.entries.len() == 1);
        crate::tweaks::undo(&s.snap.entries[0].prior, &env, None).unwrap();
        assert!(!link.exists());
        fs::create_dir(&link).unwrap();
        assert!(remove_link(&link).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn items_skip_what_is_known() {
        let env = Env::detect(false, None);
        let system = crate::exec::system_dir();
        let mut p = Program {
            name: r#"A: "b" / c."#.into(), publisher: String::new(), version: String::new(), kind: Kind::Tool, folder: system.clone(), exe: system.join("ping.exe"),
            dirs: vec![system], vars: vec![("WINFORGE_TEST_HOME", r"D:\x".into())], more: 0, icon: None,
        };
        // System32 is in PATH already, so only the variable is left. Tools get no Start entry.
        let i = items(&[&p], true, true, &env).unwrap();
        assert!(i.len() == 1 && matches!(&i[0].steps[..], [Step::Reg { name, .. }] if name == "WINFORGE_TEST_HOME"));
        assert!(Known::read(&env).state(&p).path);
        p.kind = Kind::Program;
        p.exe = r"Q:\none\winforge-test-none.exe".into();
        p.dirs = vec![r"Q:\none".into(), r"Q:\".into()];
        p.vars.clear();
        let i = items(&[&p], true, true, &env).unwrap();
        assert!(matches!(&i[0].steps[..], [Step::AddPath { dirs }] if dirs == &[r"Q:\none", r"Q:\"]));
        assert!(matches!(&i[1].steps[..], [Step::Shortcut { link, .. }, Step::Reg { .. }, Step::Reg { .. }] if link.ends_with("A b c.lnk")));
        p.dirs = (0..200).map(|n| PathBuf::from(format!(r"Q:\{n}-{}", "x".repeat(60)))).collect();
        assert!(items(&[&p], true, false, &env).is_err_and(|e| e.contains("too long")));
    }

    /// Lists what is found on the drives named in `WINFORGE_SCAN`, such as `E:\;F:\`.
    #[test]
    fn real_drives() {
        let Ok(v) = std::env::var("WINFORGE_SCAN") else { return };
        let env = Env::detect(false, None);
        let t = std::time::Instant::now();
        let roots: Vec<PathBuf> = v.split(';').map(PathBuf::from).collect();
        let r = scan(&roots, &AtomicBool::new(false), &|_| {}).unwrap();
        let known = Known::read(&env);
        println!("{} programs in {:?}", r.list.len(), t.elapsed());
        for p in &r.list {
            println!("{:?} | {} | {} | {} | {} | +{} | {:?} | icon {} | {:?}", p.kind, p.name, p.version, p.exe.display(), p.dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(";"), p.more, p.vars, p.icon.is_some(), known.state(p));
        }
    }
}
