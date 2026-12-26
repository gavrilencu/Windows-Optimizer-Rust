//! Setup files: which apps and settings to put on another PC. Loading one only fills in the
//! selection; nothing is changed until the user reviews it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

use crate::elevation::wide;
use crate::installer;
use crate::tweaks::{self, appx};

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    /// Always "winforge-setup", so other JSON files are not taken for one.
    pub format: String,
    pub version: u32,
    pub created: String,
    pub packages: Vec<String>,
    pub settings: Vec<String>,
    pub removed_apps: Vec<String>,
}

/// `winget export` files work too.
#[derive(Deserialize)]
struct WingetFile {
    #[serde(rename = "Sources")]
    sources: Vec<WingetSource>,
}
#[derive(Deserialize)]
struct WingetSource {
    #[serde(rename = "Packages")]
    packages: Vec<WingetPackage>,
}
#[derive(Deserialize)]
struct WingetPackage {
    #[serde(rename = "PackageIdentifier")]
    id: String,
}

const FORMAT: &str = "winforge-setup";

/// Returns the setup and how many entries were dropped as unknown or unsafe.
pub fn parse(bytes: &[u8]) -> Result<(Setup, usize), String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut s = match serde_json::from_slice::<WingetFile>(bytes) {
        Ok(w) => Setup {
            packages: w.sources.into_iter().flat_map(|s| s.packages).map(|p| p.id).collect(),
            ..Default::default()
        },
        Err(_) => {
            let s: Setup = serde_json::from_slice(bytes).map_err(|_| "This is not a WinForge setup file")?;
            if s.format != FORMAT {
                return Err("This is not a WinForge setup file".into());
            }
            if s.version > 1 {
                return Err("This file was made by a newer WinForge".into());
            }
            s
        }
    };
    let before = s.packages.len() + s.settings.len() + s.removed_apps.len();
    s.packages.retain(|p| installer::valid_id(p));
    s.settings.retain(|t| tweaks::find(t).is_some());
    s.removed_apps.retain(|a| appx::APPS.iter().any(|x| x.name == a));
    for list in [&mut s.packages, &mut s.settings, &mut s.removed_apps] {
        let mut seen = std::collections::HashSet::new();
        list.retain(|x| seen.insert(x.to_lowercase()));
    }
    let after = s.packages.len() + s.settings.len() + s.removed_apps.len();
    Ok((s, before - after))
}

pub fn load(path: &Path) -> Result<(Setup, usize), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > 4 * 1024 * 1024 {
        return Err("This is not a WinForge setup file".into());
    }
    parse(&std::fs::read(path).map_err(|e| e.to_string())?)
}

pub fn save(path: &Path, s: &Setup) -> Result<(), String> {
    let s = Setup { format: FORMAT.into(), version: 1, ..s.clone() };
    let json = serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Windows' own file dialog. Blocks, so call it from its own thread.
pub fn pick(save: bool) -> Option<PathBuf> {
    let filter = wide("WinForge setup (*.json)\0*.json\0");
    let ext = wide("json");
    let mut file = vec![0u16; 4096];
    if save {
        let name = wide("winforge-setup.json");
        file[..name.len()].copy_from_slice(&name);
    }
    unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut o: OPENFILENAMEW = std::mem::zeroed();
        o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = file.as_mut_ptr();
        o.nMaxFile = file.len() as u32;
        o.lpstrDefExt = ext.as_ptr();
        o.Flags = OFN_EXPLORER | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST };
        let ok = if save { GetSaveFileNameW(&mut o) } else { GetOpenFileNameW(&mut o) };
        if com >= 0 {
            CoUninitialize();
        }
        let len = file.iter().position(|c| *c == 0)?;
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&file[..len])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bad_input() {
        let s = Setup {
            packages: vec!["Git.Git".into(), "git.git".into(), "--override x".into()],
            settings: vec!["telemetry".into(), "no-such-setting".into()],
            removed_apps: vec![appx::APPS[0].name.into(), "Microsoft.WindowsStore.Fake".into()],
            ..Default::default()
        };
        let f = std::env::temp_dir().join(format!("winforge-setup-{}.json", std::process::id()));
        save(&f, &s).unwrap();
        let (got, dropped) = load(&f).unwrap();
        std::fs::remove_file(f).unwrap();
        assert_eq!((got.packages.as_slice(), got.settings.len(), got.removed_apps.len(), dropped), (&["Git.Git".to_owned()][..], 1, 1, 4));
        let winget = br#"{"Sources":[{"Packages":[{"PackageIdentifier":"7zip.7zip","Version":"1"}],"SourceDetails":{}}]}"#;
        assert_eq!(parse(winget).unwrap().0.packages, ["7zip.7zip"]);
        for bad in ["", "{}", "[]", r#"{"format":"x"}"#, r#"{"format":"winforge-setup","version":9}"#] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
