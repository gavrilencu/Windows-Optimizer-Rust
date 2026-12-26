//! Appearance and language, kept in the user's registry so both the normal and the administrator
//! window see the same choice.

use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

use crate::reg::{self, RawVal, Root};
use crate::sysinfo::Env;

const KEY: &str = r"Software\WinForge";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    System,
    Dark,
    Light,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Prefs {
    pub romanian: bool,
    pub mode: Mode,
    pub accent: usize,
    /// Move the 3D scene on the dashboard.
    pub motion: bool,
    /// Settings the user no longer wants to be told about after an update.
    pub ignored: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { romanian: false, mode: Mode::Dark, accent: 0, motion: true, ignored: Vec::new() }
    }
}

impl Prefs {
    pub fn load(env: &Env) -> Self {
        // Tests look for English labels and must not depend on this account.
        if cfg!(test) {
            return Self::default();
        }
        Self::read(env, KEY)
    }

    fn read(env: &Env, key: &str) -> Self {
        let get = |n| reg::text(Root::User, &env.sid, key, n);
        // The primary language of 0x0418 (Romanian) and 0x0818 (Moldova) is 0x18.
        let system = || unsafe { GetUserDefaultUILanguage() } & 0x3ff == 0x18;
        Self {
            romanian: get("Language").map_or_else(system, |l| l == "ro"),
            mode: match get("Theme").as_deref() {
                Some("light") => Mode::Light,
                Some("system") => Mode::System,
                _ => Mode::Dark,
            },
            accent: get("Accent").and_then(|a| a.parse().ok()).unwrap_or(0),
            motion: get("Motion").as_deref() != Some("off"),
            ignored: get("Ignored").unwrap_or_default().split(';').filter(|s| !s.is_empty()).map(str::to_owned).collect(),
        }
    }

    pub fn save(&self, env: &Env) -> Result<(), String> {
        if cfg!(test) {
            return Ok(());
        }
        self.write(env, KEY)
    }

    fn write(&self, env: &Env, key: &str) -> Result<(), String> {
        let theme = match self.mode {
            Mode::System => "system",
            Mode::Dark => "dark",
            Mode::Light => "light",
        };
        for (name, v) in [
            ("Language", if self.romanian { "ro" } else { "en" }),
            ("Theme", theme),
            ("Accent", &self.accent.to_string()),
            ("Motion", if self.motion { "on" } else { "off" }),
            ("Ignored", &self.ignored.join(";")),
        ] {
            reg::write(Root::User, &env.sid, key, name, &RawVal::sz(v)).map_err(|e| format!("Your choice could not be saved: {e}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn round_trip() {
    const KEY: &str = r"Software\WinForgePrefsTest";
    let env = Env::detect(false, None);
    let p = Prefs { romanian: true, mode: Mode::Light, accent: 3, motion: false, ignored: vec!["a@1".into(), "b@2".into()] };
    p.write(&env, KEY).unwrap();
    assert_eq!(Prefs::read(&env, KEY), p);
    for n in ["Language", "Theme", "Accent", "Motion", "Ignored"] {
        reg::restore(Root::User, &env.sid, KEY, n, None, false).unwrap();
    }
    assert!(reg::open(Root::User, &env.sid, KEY).unwrap().is_none());
}
