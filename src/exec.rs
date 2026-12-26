//! Child-process helpers. System tools are always started by absolute path so a
//! planted `powershell.exe` next to the app or on PATH is never run elevated.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// `C:\Windows\System32`, asked from the OS rather than the environment.
pub fn system_dir() -> PathBuf {
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..len]))
}

pub fn sys32(exe: &str) -> PathBuf {
    system_dir().join(exe)
}

/// Quote a value as a PowerShell single-quoted literal.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Console tools print either UTF-8 or the OEM code page.
fn decode(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let mut wide = vec![0u16; bytes.len() * 2];
    let n = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            wide.as_mut_ptr(),
            wide.len() as i32,
        )
    };
    if n > 0 {
        String::from_utf16_lossy(&wide[..n as usize])
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn pump(mut src: impl Read + Send + 'static, tx: mpsc::Sender<String>) {
    std::thread::spawn(move || {
        let mut line = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = src.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                // '\r' redraws progress bars, so treat it as a line end as well.
                if b == b'\n' || b == b'\r' {
                    if !line.is_empty() {
                        let _ = tx.send(decode(&line));
                        line.clear();
                    }
                } else {
                    line.push(b);
                }
            }
        }
        if !line.is_empty() {
            let _ = tx.send(decode(&line));
        }
    });
}

/// Run a hidden process, handing each stdout/stderr line to `on_line`; returns the exit code.
pub fn stream<S: AsRef<OsStr>>(
    exe: &Path,
    args: &[S],
    path_env: Option<&str>,
    on_line: &mut dyn FnMut(&str),
) -> io::Result<i32> {
    stream_limited(exe, args, path_env, None, on_line)
}

fn stream_limited<S: AsRef<OsStr>>(
    exe: &Path,
    args: &[S],
    path_env: Option<&str>,
    limit: Option<(Duration, &AtomicBool)>,
    on_line: &mut dyn FnMut(&str),
) -> io::Result<i32> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(p) = path_env {
        cmd.env("PATH", p);
    }
    let mut child = cmd.spawn()?;
    let (tx, rx) = mpsc::channel();
    if let Some(o) = child.stdout.take() {
        pump(o, tx.clone());
    }
    if let Some(e) = child.stderr.take() {
        pump(e, tx.clone());
    }
    drop(tx);
    let start = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => on_line(&line),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some((max, cancel)) = limit
            && (start.elapsed() > max || cancel.load(Ordering::Relaxed))
        {
            child.kill()?;
            child.wait()?;
            let why = if cancel.load(Ordering::Relaxed) { "cancelled" } else { "timed out" };
            return Err(io::Error::other(why));
        }
    }
    Ok(child.wait()?.code().unwrap_or(-1))
}

/// Like `stream`, but stops when `cancel` is set.
pub fn stream_until<S: AsRef<OsStr>>(exe: &Path, args: &[S], cancel: &AtomicBool, on_line: &mut dyn FnMut(&str)) -> io::Result<i32> {
    stream_limited(exe, args, None, Some((Duration::from_secs(1200), cancel)), on_line)
}

/// Run a hidden process and keep its output as raw bytes, apart from its error text.
pub fn capture<S: AsRef<OsStr>>(exe: &Path, args: &[S]) -> io::Result<(i32, Vec<u8>, String)> {
    let o = Command::new(exe).args(args).stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW).output()?;
    Ok((o.status.code().unwrap_or(-1), o.stdout, decode(&o.stderr)))
}

/// Like `run`, but gives up after `max`, for tools that wait on a background program.
pub fn run_limited<S: AsRef<OsStr>>(exe: &Path, args: &[S], max: Duration, cancel: &AtomicBool) -> io::Result<(i32, String)> {
    let mut out = String::new();
    let code = stream_limited(exe, args, None, Some((max, cancel)), &mut |l| {
        out.push_str(l);
        out.push('\n');
    })?;
    Ok((code, out))
}

/// Run a process and capture the merged output.
pub fn run<S: AsRef<OsStr>>(exe: &Path, args: &[S]) -> io::Result<(i32, String)> {
    let mut out = String::new();
    let code = stream(exe, args, None, &mut |l| {
        out.push_str(l);
        out.push('\n');
    })?;
    Ok((code, out))
}

/// Run a System32 tool; a non-zero exit code becomes an error carrying the tool's output.
pub fn tool<S: AsRef<OsStr>>(exe: &str, args: &[S]) -> Result<String, String> {
    let (code, out) = run(&sys32(exe), args).map_err(|e| format!("cannot start {exe}: {e}"))?;
    if code == 0 {
        Ok(out)
    } else {
        Err(format!("{exe} exited with code {code}: {}", one_line(&out)))
    }
}

/// Run a PowerShell script. Any terminating error is reported as `Err`.
pub fn powershell(script: &str) -> Result<String, String> {
    powershell_inner(script, None)
}

/// Like `powershell`, but stopped after `max` or when `cancel` is set. For read-only scripts.
pub fn powershell_limited(script: &str, max: Duration, cancel: &AtomicBool) -> Result<String, String> {
    powershell_inner(script, Some((max, cancel)))
}

fn powershell_inner(script: &str, limit: Option<(Duration, &AtomicBool)>) -> Result<String, String> {
    let wrapped = format!(
        "$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';\
         [Console]::OutputEncoding=[Text.Encoding]::UTF8;\
         try{{ {script} }}catch{{ [Console]::Out.WriteLine($_.Exception.Message); exit 1 }}"
    );
    let exe = sys32(r"WindowsPowerShell\v1.0\powershell.exe");
    let args = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &wrapped,
    ];
    let mut out = String::new();
    let code = stream_limited(&exe, &args, None, limit, &mut |l| {
        out.push_str(l);
        out.push('\n');
    })
    .map_err(|e| format!("PowerShell: {e}"))?;
    if code == 0 {
        Ok(out)
    } else {
        Err(format!("PowerShell exited with code {code}: {}", one_line(&out)))
    }
}

pub fn one_line(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() > 400 {
        joined.chars().take(400).chain("…".chars()).collect()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_reports_failure_and_success() {
        assert_eq!(powershell("Write-Output ('a'+'b')").unwrap().trim(), "ab");
        let e = powershell("throw 'boom'").unwrap_err();
        assert!(e.contains("boom") && e.contains("code 1"), "{e}");
    }

    #[test]
    fn limit_stops_a_hanging_script() {
        let t = Instant::now();
        let go = AtomicBool::new(false);
        let e = powershell_limited("Start-Sleep 30", Duration::from_secs(1), &go).unwrap_err();
        assert!(e.contains("timed out") && t.elapsed().as_secs() < 10, "{e}");
        go.store(true, Ordering::Relaxed);
        assert!(powershell_limited("Start-Sleep 30", Duration::from_secs(20), &go).unwrap_err().contains("cancelled"));
    }

    #[test]
    fn quoting_neutralises_injection() {
        let evil = "x'; exit 9; '";
        let out = powershell(&format!("Write-Output {}", ps_quote(evil))).unwrap();
        assert_eq!(out.trim(), evil);
    }

    #[test]
    fn tool_surfaces_exit_code() {
        let e = tool("cmd.exe", &["/c", "exit 7"]).unwrap_err();
        assert!(e.contains("code 7"), "{e}");
    }
}
