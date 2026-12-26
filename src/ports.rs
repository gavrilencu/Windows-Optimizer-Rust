//! Which program listens on which TCP port, and a careful way to stop it.

use std::collections::{BTreeMap, HashMap};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW, SC_ENUM_PROCESS_INFO,
    SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_WIN32,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

use crate::{exec, performance};

#[derive(Clone, Debug, PartialEq)]
pub struct Listener {
    pub port: u16,
    pub pid: u32,
    /// Start time, which tells a reused process ID apart.
    pub created: u64,
    pub name: String,
    pub path: String,
    /// Set when a Windows service owns the port: stop the service, not the process.
    pub service: Option<String>,
    /// Other devices can connect too, if the firewall lets them.
    pub open: bool,
    pub lock: Option<&'static str>,
}

fn table(family: u32) -> Vec<u32> {
    let mut size = 0u32;
    let mut buf: Vec<u32> = Vec::new();
    // The table can grow between the two calls.
    for _ in 0..5 {
        let p = if buf.is_empty() { std::ptr::null_mut() } else { buf.as_mut_ptr().cast() };
        let rc = unsafe { GetExtendedTcpTable(p, &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if rc == 0 && !buf.is_empty() {
            return buf;
        }
        buf = vec![0; size as usize / 4 + 256];
        size = (buf.len() * 4) as u32;
    }
    Vec::new()
}

/// (port, pid, reachable from outside)
fn sockets() -> Vec<(u16, u32, bool)> {
    let mut out = Vec::new();
    let port = |p: u32| u16::from_be(p as u16);
    unsafe {
        let v4 = table(2);
        if let Some(&n) = v4.first() {
            let rows = v4.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>();
            for r in std::slice::from_raw_parts(rows, n as usize) {
                out.push((port(r.dwLocalPort), r.dwOwningPid, r.dwLocalAddr & 0xff != 127));
            }
        }
        let v6 = table(23);
        if let Some(&n) = v6.first() {
            let rows = v6.as_ptr().add(1).cast::<MIB_TCP6ROW_OWNER_PID>();
            for r in std::slice::from_raw_parts(rows, n as usize) {
                let local = r.ucLocalAddr[..15].iter().all(|b| *b == 0) && r.ucLocalAddr[15] == 1;
                out.push((port(r.dwLocalPort), r.dwOwningPid, !local));
            }
        }
    }
    out
}

/// Running services by process ID.
fn services() -> HashMap<u32, Vec<String>> {
    let mut map: HashMap<u32, Vec<String>> = HashMap::new();
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ENUMERATE_SERVICE);
        if scm.is_null() {
            return map;
        }
        // 256 KB is the most this call accepts; u64 keeps the records aligned.
        let mut buf = vec![0u64; 32 * 1024];
        let (mut need, mut count, mut resume) = (0, 0, 0);
        loop {
            let ok = EnumServicesStatusExW(
                scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_ACTIVE, buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32, &mut need, &mut count, &mut resume, std::ptr::null(),
            );
            let rows = std::slice::from_raw_parts(buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize);
            for r in rows {
                let len = (0..).take_while(|&i| *r.lpServiceName.add(i) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(r.lpServiceName, len));
                map.entry(r.ServiceStatusProcess.dwProcessId).or_default().push(name);
            }
            if ok != 0 || count == 0 || resume == 0 {
                break;
            }
        }
        CloseServiceHandle(scm);
    }
    map
}

fn with<T>(pid: u32, access: u32, f: impl FnOnce(HANDLE) -> T) -> Option<T> {
    unsafe {
        let h = OpenProcess(access, 0, pid);
        if h.is_null() {
            return None;
        }
        let r = f(h);
        CloseHandle(h);
        Some(r)
    }
}

fn started(h: HANDLE) -> u64 {
    unsafe {
        let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
        GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u);
        u64::from(c.dwHighDateTime) << 32 | u64::from(c.dwLowDateTime)
    }
}

/// (start time, full path)
fn identify(pid: u32) -> Option<(u64, String)> {
    with(pid, PROCESS_QUERY_LIMITED_INFORMATION, |h| unsafe {
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0;
        (started(h), if ok { String::from_utf16_lossy(&buf[..n as usize]) } else { String::new() })
    })
}

fn lock_reason(pid: u32, path: &str) -> Option<&'static str> {
    let windows = exec::system_dir().parent().map(|w| w.to_string_lossy().to_lowercase() + "\\").unwrap_or_default();
    if pid <= 4 || path.is_empty() || path.to_lowercase().starts_with(&windows) {
        Some("part of Windows")
    } else if pid == std::process::id() {
        Some("this is WinForge")
    } else if performance::security(path) {
        Some("security software")
    } else {
        None
    }
}

pub fn list() -> Vec<Listener> {
    let names: HashMap<u32, String> = performance::processes().into_iter().collect();
    let services = services();
    let mut found: BTreeMap<(u16, u32), bool> = BTreeMap::new();
    for (port, pid, open) in sockets() {
        *found.entry((port, pid)).or_default() |= open;
    }
    found
        .into_iter()
        .map(|((port, pid), open)| {
            let (created, path) = identify(pid).unwrap_or_default();
            let own = services.get(&pid);
            Listener {
                port,
                pid,
                created,
                name: if pid <= 4 { "System".into() } else { names.get(&pid).cloned().unwrap_or_else(|| "?".into()) },
                lock: lock_reason(pid, &path).or_else(|| own.is_some_and(|s| s.len() > 1).then_some("shared by several services")),
                path,
                service: own.and_then(|s| s.first()).cloned(),
                open,
            }
        })
        .collect()
}

/// End the process behind a port. Everything is checked again, because process IDs are reused.
pub fn stop(l: &Listener) -> Result<(), String> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
    let (created, path) = identify(l.pid).ok_or("it has already closed, or Windows protects it")?;
    if created != l.created {
        return Err("it has already closed".into());
    }
    if let Some(why) = lock_reason(l.pid, &path) {
        return Err(format!("locked: {why}"));
    }
    with(l.pid, access, |h| unsafe {
        if started(h) != l.created {
            return Err("it has already closed".to_owned());
        }
        if TerminateProcess(h, 1) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if WaitForSingleObject(h, 5000) == WAIT_OBJECT_0 { Ok(()) } else { Err("it did not close in time".into()) }
    })
    .unwrap_or_else(|| Err("access denied".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_our_own_port_and_refuses_to_stop_us() {
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = s.local_addr().unwrap().port();
        let all = list();
        let me = all.iter().find(|l| l.port == port).expect("own listener");
        assert_eq!((me.pid, me.open, me.lock), (std::process::id(), false, Some("this is WinForge")));
        assert!(stop(me).unwrap_err().contains("locked"));
        assert!(all.iter().filter(|l| l.pid <= 4).all(|l| l.lock.is_some()));
    }

    /// Stops a child process we started ourselves.
    #[test]
    fn stops_only_the_process_it_was_shown() {
        // A copy outside the Windows folder, because everything inside it is locked.
        let exe = std::env::temp_dir().join(format!("winforge-port-{}.exe", std::process::id()));
        std::fs::copy(exec::sys32("ping.exe"), &exe).unwrap();
        let mut child = std::process::Command::new(&exe).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let (created, path) = identify(child.id()).unwrap();
        let mut l = Listener { port: 1, pid: child.id(), created: created + 1, name: String::new(), path, service: None, open: false, lock: None };
        assert!(stop(&l).unwrap_err().contains("already closed"));
        assert!(child.try_wait().unwrap().is_none(), "a wrong start time must not stop it");
        l.created = created;
        stop(&l).unwrap();
        assert!(child.wait().unwrap().code() == Some(1));
        std::fs::remove_file(exe).unwrap();
    }
}
