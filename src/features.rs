//! Optional Windows features such as WSL and Hyper-V.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::exec;

type States = HashMap<String, bool>;
static CACHE: Mutex<Option<(Instant, States)>> = Mutex::new(None);

/// Listing features takes a second or two, and several tweaks ask in a row.
fn states() -> States {
    let mut c = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, s)) = &*c
        && at.elapsed() < Duration::from_secs(10)
    {
        return s.clone();
    }
    // 1 = on, 2 = off, 3 = its files are not on this PC. Unlike DISM, this works without elevation.
    let out = exec::powershell("Get-CimInstance Win32_OptionalFeature | ForEach-Object { $_.Name+'|'+$_.InstallState }").unwrap_or_default();
    let s: States = out
        .lines()
        .filter_map(|l| {
            let (name, state) = l.trim().split_once('|')?;
            Some((name.to_owned(), state == "1"))
        })
        .collect();
    *c = Some((Instant::now(), s.clone()));
    s
}

/// `None` if this Windows edition does not have the feature.
pub fn enabled(name: &str) -> Option<bool> {
    states().get(name).copied()
}

/// Takes effect after a restart. Can run for several minutes.
pub fn set(name: &str, on: bool) -> Result<(), String> {
    let feature = format!("/FeatureName:{name}");
    let mut args = vec!["/English", "/Online", if on { "/Enable-Feature" } else { "/Disable-Feature" }, &feature, "/NoRestart", "/Quiet"];
    if on {
        args.push("/All");
    }
    let r = exec::run(&exec::sys32("Dism.exe"), &args);
    *CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    match r.map_err(|e| format!("cannot start DISM: {e}"))? {
        // 3010: done, restart needed.
        (0 | 3010, _) => Ok(()),
        (code, out) => Err(format!("DISM exited with code {code}: {}", exec::one_line(&out))),
    }
}
