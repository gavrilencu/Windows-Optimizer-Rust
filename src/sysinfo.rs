//! Read-only facts about the machine and the account being tuned.

use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessorPerformanceInformation};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION;
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};

use crate::elevation::{self, wide};
use crate::reg::{self, Root};

pub struct Env {
    pub elevated: bool,
    /// SID of the person whose per-user settings are changed.
    pub sid: String,
    pub user: String,
    /// False when UAC was answered with a different administrator's credentials.
    pub same_user: bool,
    pub build: u32,
    pub os: String,
    pub cpu: String,
    pub threads: usize,
    pub gpus: Vec<String>,
    pub ram_gb: f64,
    pub domain: Option<String>,
}

const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const DISPLAY: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

impl Env {
    pub fn detect(elevated: bool, target_sid: Option<String>) -> Self {
        let own = elevation::current_sid().unwrap_or_default();
        let sid = target_sid.unwrap_or_else(|| own.clone());
        let build: u32 =
            reg::lm_text(NT, "CurrentBuildNumber").and_then(|b| b.parse().ok()).unwrap_or(0);
        // ProductName still says "Windows 10" on Windows 11.
        let mut product = reg::lm_text(NT, "ProductName").unwrap_or_else(|| "Windows".into());
        if build >= 22000 {
            product = product.replace("Windows 10", "Windows 11");
        }
        let os = format!(
            "{product} {} (build {build}.{})",
            reg::lm_text(NT, "DisplayVersion").unwrap_or_default(),
            reg::dword(NT, "UBR").unwrap_or(0)
        );
        let mut gpus: Vec<String> = reg::subkeys(DISPLAY)
            .iter()
            .filter(|k| k.starts_with('0'))
            .filter_map(|k| reg::lm_text(&format!(r"{DISPLAY}\{k}"), "DriverDesc"))
            .collect();
        gpus.sort();
        gpus.dedup();

        let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        mem.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        unsafe { GlobalMemoryStatusEx(&mut mem) };
        const GB: f64 = 1_073_741_824.0;
        Self {
            elevated,
            user: elevation::account_name(&sid).unwrap_or_else(|| sid.clone()),
            same_user: own == sid,
            sid,
            build,
            os,
            cpu: reg::lm_text(
                r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
                "ProcessorNameString",
            )
            .map_or_else(|| "Unknown CPU".into(), |s| s.trim().to_owned()),
            threads: std::thread::available_parallelism().map_or(1, usize::from),
            gpus,
            ram_gb: mem.ullTotalPhys as f64 / GB,
            domain: reg::lm_text(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters", "Domain")
                .filter(|d| !d.is_empty()),
        }
    }

    /// Profile folder of the target user.
    pub fn profile(&self) -> Option<std::path::PathBuf> {
        let key = format!(r"{NT}\ProfileList\{}", self.sid);
        reg::lm_text(&key, "ProfileImagePath").map(std::path::PathBuf::from).filter(|p| p.is_absolute())
    }

    /// Folder names such as Desktop that OneDrive has taken over.
    pub fn onedrive_folders(&self) -> Vec<&'static str> {
        const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders";
        [("Desktop", "Desktop"), ("Personal", "Documents"), ("My Pictures", "Pictures")]
            .into_iter()
            .filter(|(v, _)| {
                reg::text(Root::User, &self.sid, KEY, v)
                    .is_some_and(|p| p.to_lowercase().contains("onedrive"))
            })
            .map(|(_, label)| label)
            .collect()
    }
}

/// (used, total) bytes of memory.
pub fn memory() -> (u64, u64) {
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    unsafe { GlobalMemoryStatusEx(&mut mem) };
    (mem.ullTotalPhys - mem.ullAvailPhys, mem.ullTotalPhys)
}

/// How busy each thread of the processor is, from 0 to 1.
#[derive(Default)]
pub struct Load {
    pub threads: Vec<f32>,
    /// Idle and total time of each thread at the last reading.
    last: Vec<(i64, i64)>,
}

impl Load {
    /// Work out the load since the last call. Takes a few microseconds.
    pub fn sample(&mut self) {
        // One processor group, which is at most 64 threads.
        let mut raw: [SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION; 64] = unsafe { std::mem::zeroed() };
        let mut len = 0;
        let status = unsafe {
            NtQuerySystemInformation(SystemProcessorPerformanceInformation, raw.as_mut_ptr().cast(), size_of_val(&raw) as u32, &mut len)
        };
        if status < 0 {
            return;
        }
        let n = (len as usize / size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>()).min(raw.len());
        // Kernel time includes idle time.
        let now: Vec<_> = raw[..n].iter().map(|p| (p.IdleTime, p.KernelTime + p.UserTime)).collect();
        self.threads = now.iter().enumerate().map(|(i, (idle, all))| {
            let Some((idle0, all0)) = self.last.get(i) else { return 0.0 };
            let all = (all - all0).max(1) as f32;
            (1.0 - (idle - idle0) as f32 / all).clamp(0.0, 1.0)
        }).collect();
        self.last = now;
    }

    pub fn total(&self) -> f32 {
        self.threads.iter().sum::<f32>() / self.threads.len().max(1) as f32
    }
}

#[cfg(test)]
#[test]
fn load_is_measured() {
    let mut l = Load::default();
    l.sample();
    assert!(!l.threads.is_empty() && l.total() == 0.0);
    // Keep one thread busy, so that the load cannot be zero.
    let t = std::time::Instant::now();
    while t.elapsed().as_millis() < 200 {
        std::hint::spin_loop();
    }
    l.sample();
    assert!(l.total() > 0.0 && l.threads.iter().all(|t| (0.0..=1.0).contains(t)));
    let (used, total) = memory();
    assert!(used > 0 && used < total);
}

/// (free, total) bytes of the Windows drive.
pub fn disk_space() -> (u64, u64) {
    let dir = crate::exec::system_dir();
    let (mut free, mut total) = (0u64, 0u64);
    unsafe {
        GetDiskFreeSpaceExW(wide(&dir.to_string_lossy()).as_ptr(), &mut free, &mut total, std::ptr::null_mut())
    };
    (free, total)
}

/// Windows' own time format: 100 ns ticks since 1601.
pub fn filetime(t: std::time::SystemTime) -> u64 {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    secs * 10_000_000 + 116_444_736_000_000_000
}

/// `2026-01-31 14:05` in local time.
pub fn format_time(t: std::time::SystemTime) -> String {
    let ticks = filetime(t);
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    unsafe {
        let (mut utc, mut l): (SYSTEMTIME, SYSTEMTIME) = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut l) == 0
        {
            return String::new();
        }
        format!("{:04}-{:02}-{:02} {:02}:{:02}", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute)
    }
}

fn local_time() -> SYSTEMTIME {
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    t
}

/// `2026-01-31 14:05:09`
pub fn timestamp() -> String {
    let t = local_time();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// `20260131-140509-123`, sortable and usable as a file name.
pub fn stamp_id() -> String {
    let t = local_time();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}
