//! The look of Windows: ready-made themes, accent colour, wallpaper, taskbar and File Explorer.
//! Every change is a per-user registry value, so snapshots can bring back the earlier look.

use std::path::{Path, PathBuf};

use rayon::prelude::*;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
};
use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetShellWindow, GetSystemMetrics, GetWindowThreadProcessId, HWND_BROADCAST, SM_CXSCREEN, SM_CYSCREEN, SMTO_ABORTIFHUNG,
    SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SendMessageTimeoutW, SystemParametersInfoW, WM_SETTINGCHANGE,
};

use crate::backup;
use crate::reg::{self, RawVal, Root};
use crate::sysinfo::Env;
use crate::tweaks::Step;
use crate::worker::QuickItem;

pub type Rgb = [u8; 3];

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const ACCENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";
const DWM: &str = r"Software\Microsoft\Windows\DWM";
const DESKTOP: &str = r"Control Panel\Desktop";
const CLASSIC_MENU: &str = r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32";

pub struct Theme {
    /// Also part of the wallpaper's file name.
    pub id: &'static str,
    pub name: &'static str,
    pub light: bool,
    pub accent: Rgb,
    /// Sky at the top and at the horizon, glow, far wave and near wave.
    art: [Rgb; 5],
}

const fn c(hex: u32) -> Rgb {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

const fn theme(id: &'static str, name: &'static str, light: bool, accent: u32, art: [u32; 5]) -> Theme {
    Theme { id, name, light, accent: c(accent), art: [c(art[0]), c(art[1]), c(art[2]), c(art[3]), c(art[4])] }
}

pub static THEMES: &[Theme] = &[
    theme("midnight", "Midnight", false, 0x3B6FE0, [0x070B1A, 0x13214A, 0x3D6BFF, 0x1B3A8F, 0x0A1230]),
    theme("aurora", "Aurora", false, 0x0E8F7E, [0x050E1C, 0x0D3B45, 0x2BE0B0, 0x3A4FB8, 0x081A28]),
    theme("violet", "Neon Violet", false, 0x8B4FE0, [0x0E0720, 0x341059, 0xE04BD8, 0x5B2BC4, 0x140A2E]),
    theme("sunset", "Sunset", false, 0xC9512C, [0x1C0D2B, 0x7A2A4A, 0xFF9A4D, 0xB23A55, 0x24102E]),
    theme("forest", "Forest", false, 0x3B8246, [0x07140F, 0x1B4332, 0xA8D672, 0x2D6A4F, 0x0A1F18]),
    theme("crimson", "Crimson", false, 0xC2304A, [0x12060A, 0x4A0F1E, 0xFF5A5F, 0x8C1C34, 0x1A080E]),
    theme("graphite", "Graphite", false, 0x5F6B7A, [0x0D0F12, 0x2A2F37, 0x8C9AAE, 0x3C444F, 0x14171B]),
    theme("ocean", "Ocean", false, 0x0F7EA8, [0x04121F, 0x0B4A6F, 0x5AD1FF, 0x0E6E99, 0x062033]),
    theme("sky", "Clear Sky", true, 0x1F6FD0, [0x8EC5FF, 0xE3F1FF, 0xFFFFFF, 0xA9CDF5, 0x5F9BE0]),
    theme("lavender", "Lavender", true, 0x7A5CC8, [0xC9B8F5, 0xF3EDFF, 0xFFE3F4, 0xC4B0EE, 0x8F76D6]),
    theme("mint", "Mint", true, 0x1C8468, [0xA5E3CF, 0xECFAF3, 0xFFFFFF, 0x9FDCC6, 0x4FAE92]),
    theme("sand", "Warm Sand", true, 0xA8602A, [0xF4CFA3, 0xFFF3E3, 0xFFFFFF, 0xECBF92, 0xC98A56]),
];

/// Accent colours to choose on their own, next to the colour picker.
pub const COLOURS: &[u32] = &[0x0078D4, 0x3B6FE0, 0x8B4FE0, 0xC239B3, 0xC2304A, 0xC9512C, 0xA8602A, 0x3B8246, 0x0E8F7E, 0x0F7EA8, 0x5F6B7A];

pub const fn colour(hex: u32) -> Rgb {
    c(hex)
}

// --------------------------------------------------------------------- options

#[derive(PartialEq)]
enum Kind {
    Number,
    /// The old menu shows while an empty value covers the new menu's component.
    ClassicMenu,
}

pub struct Opt {
    pub id: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    path: &'static str,
    value: &'static str,
    /// Exactly `0/1` pairs named Off and On are drawn as a switch.
    pub choices: &'static [(u32, &'static str)],
    default: u32,
    build: u32,
    /// Shows only after File Explorer restarts.
    pub restart: bool,
    kind: Kind,
}

pub const SWITCH: &[(u32, &str)] = &[(0, "Off"), (1, "On")];
const MODES: &[(u32, &str)] = &[(0, "Dark"), (1, "Light")];

const fn opt(id: &'static str, group: &'static str, title: &'static str, desc: &'static str, (path, value): (&'static str, &'static str), (choices, default): (&'static [(u32, &'static str)], u32), build: u32) -> Opt {
    Opt { id, group, title, desc, path, value, choices, default, build, restart: false, kind: Kind::Number }
}

const COLOUR: &str = "Colours";
const BAR: &str = "Taskbar";
const FILES: &str = "File Explorer";

pub static OPTIONS: &[Opt] = &[
    opt("apps", COLOUR, "App mode", "Background of apps such as Settings and File Explorer.", (PERSONALIZE, "AppsUseLightTheme"), (MODES, 1), 0),
    opt("system", COLOUR, "Windows mode", "Background of the taskbar, Start and notifications.", (PERSONALIZE, "SystemUsesLightTheme"), (MODES, 1), 18362),
    opt("transparency", COLOUR, "Transparency effects", "Lets the wallpaper shine through the taskbar and Start. Uses the graphics card a little.", (PERSONALIZE, "EnableTransparency"), (SWITCH, 1), 0),
    opt("accent-bar", COLOUR, "Accent colour on the taskbar and Start", "Works only with the dark Windows mode.", (PERSONALIZE, "ColorPrevalence"), (SWITCH, 0), 0),
    opt("accent-title", COLOUR, "Accent colour on window borders", "Colours the title bar and border of many programs.", (DWM, "ColorPrevalence"), (SWITCH, 0), 0),
    opt("align", BAR, "Taskbar icons", "Where Start and the pinned programs sit.", (ADVANCED, "TaskbarAl"), (&[(0, "Left"), (1, "Centre")], 1), 22000),
    opt("search", BAR, "Search on the taskbar", "Win+S works even when it is hidden.", (r"Software\Microsoft\Windows\CurrentVersion\Search", "SearchboxTaskbarMode"), (&[(0, "Hidden"), (1, "Icon"), (2, "Box")], 2), 22000),
    opt("task-view", BAR, "Task View button", "Win+Tab works even when it is hidden.", (ADVANCED, "ShowTaskViewButton"), (SWITCH, 1), 22000),
    opt("combine", BAR, "Combine windows of one program", "Never also shows the window titles.", (ADVANCED, "TaskbarGlomLevel"), (&[(0, "Always"), (1, "When full"), (2, "Never")], 0), 22631),
    opt("seconds", BAR, "Seconds in the clock", "Uses slightly more power.", (ADVANCED, "ShowSecondsInSystemClock"), (SWITCH, 0), 22621),
    opt("end-task", BAR, "End task in the right-click menu", "Closes a frozen program straight from the taskbar.", (r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarDeveloperSettings", "TaskbarEndTask"), (SWITCH, 0), 22631),
    Opt {
        restart: true,
        kind: Kind::ClassicMenu,
        ..opt("classic-menu", FILES, "Classic right-click menu", "Shows all commands at once, like in Windows 10. Not an official setting; an update may remove it.", (CLASSIC_MENU, ""), (SWITCH, 0), 22000)
    },
    opt("start-in", FILES, "Open File Explorer in", "Home shows recent files, This PC shows your drives.", (ADVANCED, "LaunchTo"), (&[(2, "Home"), (1, "This PC")], 2), 0),
    opt("compact", FILES, "Compact lists", "Less space between files, so more fit on the screen.", (ADVANCED, "UseCompactMode"), (SWITCH, 0), 22000),
    opt("hidden", FILES, "Hidden files", "Shows hidden folders such as AppData. Protected system files stay hidden.", (ADVANCED, "Hidden"), (&[(2, "Hide"), (1, "Show")], 2), 0),
];

impl Opt {
    pub fn on(&self, env: &Env) -> bool {
        env.build >= self.build
    }

    fn read(&self, env: &Env) -> u32 {
        let v = reg::read(Root::User, &env.sid, self.path, self.value).ok().flatten();
        match self.kind {
            Kind::ClassicMenu => u32::from(v.is_some()),
            Kind::Number => v.and_then(|v| v.as_dword()).filter(|v| self.choices.iter().any(|c| c.0 == *v)).unwrap_or(self.default),
        }
    }

    pub fn item(&self, value: u32) -> QuickItem {
        let (root, path, name) = (Root::User, self.path.to_owned(), self.value.to_owned());
        let step = match self.kind {
            Kind::ClassicMenu if value == 0 => Step::RegDelete { root, path, name },
            Kind::ClassicMenu => Step::Reg { root, path, name, val: RawVal::sz("") },
            Kind::Number => Step::Reg { root, path, name, val: RawVal::dword(value) },
        };
        QuickItem { id: format!("style-{}", self.id), title: self.title.into(), steps: vec![step], reboot: false }
    }
}

// ------------------------------------------------------------------------ state

#[derive(Default, Clone)]
pub struct Look {
    pub accent: Rgb,
    /// In the order of `OPTIONS`.
    pub values: Vec<u32>,
    pub wallpaper: String,
    /// Undo cannot bring the wallpaper back: a slideshow, Spotlight, or a picture that was deleted.
    pub wallpaper_lost: bool,
}

impl Look {
    pub fn read(env: &Env) -> Self {
        let number = |path, name| reg::read(Root::User, &env.sid, path, name).ok().flatten()?.as_dword();
        let wallpaper = reg::text(Root::User, &env.sid, DESKTOP, "Wallpaper").unwrap_or_default();
        let rotating = matches!(number(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Wallpapers", "BackgroundType"), Some(2 | 3));
        let copy = wallpaper.to_lowercase().contains(r"\microsoft\windows\themes\");
        Self {
            // Stored as ABGR.
            accent: number(DWM, "AccentColor").map_or(c(0x0078D4), |v| [v as u8, (v >> 8) as u8, (v >> 16) as u8]),
            values: OPTIONS.iter().map(|o| o.read(env)).collect(),
            wallpaper_lost: rotating || copy || (!wallpaper.is_empty() && !Path::new(&wallpaper).is_file()),
            wallpaper,
        }
    }

    pub fn value(&self, id: &str) -> Option<u32> {
        self.values.get(OPTIONS.iter().position(|o| o.id == id)?).copied()
    }

    pub fn uses(&self, t: &Theme) -> bool {
        let mode = u32::from(t.light);
        self.accent == t.accent && self.value("apps") == Some(mode) && self.value("system") == Some(mode)
    }
}

// ---------------------------------------------------------------------- changes

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8)
}

/// Windows keeps the accent as eight shades, lightest first, plus copies for Start and window borders.
fn accent_steps(rgb: Rgb) -> Vec<Step> {
    let (white, black) = ([255; 3], [0; 3]);
    let shades = [mix(rgb, white, 0.62), mix(rgb, white, 0.42), mix(rgb, white, 0.2), rgb, mix(rgb, black, 0.18), mix(rgb, black, 0.4), mix(rgb, black, 0.62), c(0xF7630C)];
    let abgr = |c: Rgb| u32::from_le_bytes([c[0], c[1], c[2], 0xFF]);
    let glass = u32::from_be_bytes([0xC4, rgb[0], rgb[1], rgb[2]]);
    let step = |path: &str, name: &str, val| Step::Reg { root: Root::User, path: path.into(), name: name.into(), val };
    vec![
        // Otherwise Windows picks a colour from the wallpaper again.
        step(DESKTOP, "AutoColorization", RawVal::dword(0)),
        step(ACCENT, "AccentPalette", RawVal { kind: 3, bytes: shades.iter().flat_map(|s| [s[0], s[1], s[2], 0]).collect() }),
        step(ACCENT, "StartColorMenu", RawVal::dword(abgr(shades[4]))),
        step(ACCENT, "AccentColorMenu", RawVal::dword(abgr(rgb))),
        step(DWM, "AccentColor", RawVal::dword(abgr(rgb))),
        step(DWM, "ColorizationColor", RawVal::dword(glass)),
        step(DWM, "ColorizationAfterglow", RawVal::dword(glass)),
    ]
}

pub fn accent_item(rgb: Rgb) -> QuickItem {
    QuickItem { id: "style-accent".into(), title: "Accent colour".into(), steps: accent_steps(rgb), reboot: false }
}

/// Colours and, if asked, the wallpaper. Draws the wallpaper file first.
pub fn theme_items(t: &Theme, wallpaper: bool) -> Result<Vec<QuickItem>, String> {
    let mut steps = accent_steps(t.accent);
    for name in ["AppsUseLightTheme", "SystemUsesLightTheme"] {
        steps.push(Step::Reg { root: Root::User, path: PERSONALIZE.into(), name: name.into(), val: RawVal::dword(t.light.into()) });
    }
    let mut out = vec![QuickItem { id: "style-theme".into(), title: format!("Windows theme: {}", t.name), steps, reboot: false }];
    if wallpaper {
        out.push(wallpaper_item(&wallpaper_file(t)?, t.name));
    }
    Ok(out)
}

pub fn wallpaper_item(file: &Path, name: &str) -> QuickItem {
    let step = |name: &str, v: &str| Step::Reg { root: Root::User, path: DESKTOP.into(), name: name.into(), val: RawVal::sz(v) };
    // 10 fills the screen and keeps the proportions.
    let steps = vec![step("Wallpaper", &file.to_string_lossy()), step("WallpaperStyle", "10"), step("TileWallpaper", "0")];
    QuickItem { id: "style-wallpaper".into(), title: format!("Wallpaper: {name}"), steps, reboot: false }
}

/// Make running programs, the taskbar and the desktop take over the new values.
pub fn refresh(env: &Env, wallpaper: bool) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // Setting the picture writes to the profile of whoever runs WinForge, so not with another account.
    if wallpaper && env.same_user {
        let mut path = wide(&reg::text(Root::User, &env.sid, DESKTOP, "Wallpaper").unwrap_or_default());
        unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, path.as_mut_ptr().cast(), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) };
    }
    for what in ["ImmersiveColorSet", "TraySettings"] {
        let what = wide(what);
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, what.as_ptr() as isize, SMTO_ABORTIFHUNG, 1000, std::ptr::null_mut()) };
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
}

/// End the taskbar's own Explorer process; Windows starts it again by itself.
pub fn restart_explorer() -> Result<(), String> {
    let shell = || {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetShellWindow(), &mut pid) };
        pid
    };
    let exe = crate::exec::sys32("x").ancestors().nth(2).map(|w| w.join("explorer.exe")).ok_or("explorer.exe was not found")?;
    let old = shell();
    if old == 0 {
        return Err("Windows Explorer is not running as the desktop".into());
    }
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, old);
        if h.is_null() {
            return Err(format!("cannot restart Explorer: {}", std::io::Error::last_os_error()));
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let named = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0;
        let same = named && String::from_utf16_lossy(&buf[..n as usize]).eq_ignore_ascii_case(&exe.to_string_lossy());
        // A non-zero exit code tells Windows that the desktop has to come back.
        let ended = same && TerminateProcess(h, 1) != 0;
        CloseHandle(h);
        if !same {
            return Err("another program is used as the desktop, so it was left alone".into());
        }
        if !ended {
            return Err(format!("cannot restart Explorer: {}", std::io::Error::last_os_error()));
        }
    }
    let back = |tries: u32| (0..tries).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        !matches!(shell(), 0) && shell() != old
    });
    if !back(24) {
        std::process::Command::new(&exe).spawn().map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
        if !back(24) {
            return Err("Explorer did not come back. Press Ctrl+Shift+Esc, then Run new task, and type explorer".into());
        }
    }
    Ok(())
}

// -------------------------------------------------------------------- wallpaper

fn wallpaper_file(t: &Theme) -> Result<PathBuf, String> {
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let (w, h) = (w.clamp(1280, 3840) as u32, h.clamp(720, 2400) as u32);
    let dir = backup::data_dir().join("wallpapers");
    let file = dir.join(format!("{}-{w}x{h}.png", t.id));
    if !file.is_file() {
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let tmp = file.with_extension("tmp");
        let save = || std::fs::write(&tmp, png(t, w, h)?).and_then(|()| std::fs::rename(&tmp, &file));
        save().map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    }
    Ok(file)
}

fn png(t: &Theme, w: u32, h: u32) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    let mut e = e.write_header().map_err(std::io::Error::other)?;
    e.write_image_data(&render(t, w as usize, h as usize)).map_err(std::io::Error::other)?;
    e.finish().map_err(std::io::Error::other)?;
    Ok(out)
}

/// Soft waves under a glowing sky, as RGB bytes. The same at any size.
pub fn render(t: &Theme, w: usize, h: usize) -> Vec<u8> {
    const WAVES: usize = 5;
    /// Ordered dithering: hides the bands that smooth dark gradients show on a screen.
    const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let f = |c: Rgb| c.map(f32::from);
    let lerp = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t) };
    let [top, low, glow, far, near] = t.art.map(f);
    let seed = t.id.bytes().map(f32::from).sum::<f32>();
    let ratio = w as f32 / h as f32;
    let soft = 1.5 / h as f32;
    let mut out = vec![0; w * h * 3];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(py, row)| {
        let y = py as f32 / h as f32;
        for (px, out) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let x = px as f32 / w as f32;
            let mut c = lerp(top, low, (y * 1.5).min(1.0));
            let (dx, dy) = ((x - 0.7) * ratio, y - 0.42);
            c = lerp(c, glow, 0.62 * (-(dx * dx + dy * dy * 1.6) * 5.5).exp());
            for i in 0..WAVES {
                let k = i as f32;
                let edge = 0.46 + k * 0.105
                    + 0.055 * (x * (3.1 + k * 0.7) + seed * 0.37 + k * 1.9).sin()
                    + 0.022 * (x * (7.3 - k * 0.6) + seed * 0.71 + k * 0.8).sin();
                let cover = ((y - edge) / soft + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    let body = lerp(far, near, k / (WAVES - 1) as f32);
                    // Light catches the crest and fades with depth.
                    let crest = (-(y - edge).max(0.0) * 13.0).exp() * (0.34 - k * 0.035);
                    let lit = lerp(body, glow, crest * (0.45 + 0.55 * (-(x - 0.7).powi(2) * 5.0).exp()));
                    c = lerp(c, lit, cover * 0.93);
                }
            }
            let d = f32::from(BAYER[py % 4][px % 4]) / 16.0;
            *out = c.map(|v| (v + d) as u8);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_matches_what_windows_writes() {
        let find = |name: &str| {
            accent_steps(c(0x0078D4)).into_iter().find_map(|s| match s {
                Step::Reg { name: n, val, .. } if n == name => Some(val),
                _ => None,
            }).unwrap()
        };
        // Taken from a Windows 11 PC with the default blue.
        assert_eq!(find("AccentColor").as_dword(), Some(4_292_114_432));
        assert_eq!(find("AccentColorMenu").as_dword(), Some(4_292_114_432));
        assert_eq!(find("ColorizationColor").as_dword(), Some(3_288_365_268));
        let p = find("AccentPalette");
        assert_eq!((p.kind, p.bytes.len(), &p.bytes[12..16]), (3, 32, &[0, 0x78, 0xD4, 0][..]));
        assert_eq!(find("StartColorMenu").as_dword().unwrap().to_le_bytes()[..3], p.bytes[16..19]);
    }

    #[test]
    fn themes_and_options_are_sound() {
        let mut ids: Vec<_> = THEMES.iter().map(|t| t.id).chain(OPTIONS.iter().map(|o| o.id)).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n);
        let lum = |c: Rgb| {
            let v = c.map(|v| { let v = f32::from(v) / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } });
            0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
        };
        for t in THEMES {
            let white = 1.05 / (lum(t.accent) + 0.05);
            assert!(white >= 4.0, "{}: white text on the accent is hard to read ({white:.1})", t.name);
            assert_eq!(render(t, 64, 36).len(), 64 * 36 * 3);
        }
        for o in OPTIONS {
            assert!(o.choices.iter().any(|c| c.0 == o.default), "{}", o.id);
        }
        assert!(Look::read(&Env::detect(false, None)).values.len() == OPTIONS.len());
    }

    #[test]
    fn wallpaper_is_a_valid_picture() {
        let bytes = png(&THEMES[1], 160, 90).unwrap();
        let mut r = png::Decoder::new(std::io::Cursor::new(&bytes)).read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        r.next_frame(&mut buf).unwrap();
        assert_eq!(buf, render(&THEMES[1], 160, 90));
        if let Some(dir) = std::env::var_os("WINFORGE_SHOTS") {
            for t in THEMES {
                std::fs::write(PathBuf::from(&dir).join(format!("wall-{}.png", t.id)), png(t, 960, 540).unwrap()).unwrap();
            }
        }
    }
}
