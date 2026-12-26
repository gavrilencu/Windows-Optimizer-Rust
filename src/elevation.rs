//! UAC elevation and account identity.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    ConvertStringSidToSidW, GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSID,
    SECURITY_ATTRIBUTES, TOKEN_ELEVATION,
    TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW, SW_SHOWNORMAL};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn with_token<T>(f: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let r = f(token);
        CloseHandle(token);
        r
    }
}

pub fn is_elevated() -> bool {
    with_token(|t| unsafe {
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0;
        let ok = GetTokenInformation(
            t,
            TokenElevation,
            (&raw mut e).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        Some(ok != 0 && e.TokenIsElevated != 0)
    })
    .unwrap_or(false)
}

unsafe fn sid_string(sid: PSID) -> Option<String> {
    unsafe {
        let mut p: *mut u16 = null_mut();
        if ConvertSidToStringSidW(sid, &mut p) == 0 {
            return None;
        }
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        LocalFree(p.cast::<c_void>());
        Some(s)
    }
}

pub fn current_sid() -> Option<String> {
    with_token(|t| unsafe {
        // u64 storage keeps TOKEN_USER correctly aligned.
        let mut buf = [0u64; 64];
        let mut len = 0;
        if GetTokenInformation(t, TokenUser, buf.as_mut_ptr().cast(), 512, &mut len) == 0 {
            return None;
        }
        sid_string((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    })
}

/// Only real user accounts (local/AD or Entra ID) are accepted from the command line.
pub fn valid_user_sid(s: &str) -> bool {
    (s.starts_with("S-1-5-21-") || s.starts_with("S-1-12-1-"))
        && s.len() < 184
        && s[4..].chars().all(|c| c.is_ascii_digit() || c == '-')
}

pub fn account_name(sid: &str) -> Option<String> {
    unsafe {
        let mut psid: PSID = null_mut();
        if ConvertStringSidToSidW(wide(sid).as_ptr(), &mut psid) == 0 {
            return None;
        }
        let (mut name, mut dom) = ([0u16; 256], [0u16; 256]);
        let (mut nl, mut dl, mut kind) = (256u32, 256u32, 0);
        let ok = LookupAccountSidW(
            null(),
            psid,
            name.as_mut_ptr(),
            &mut nl,
            dom.as_mut_ptr(),
            &mut dl,
            &mut kind,
        );
        LocalFree(psid);
        (ok != 0).then(|| {
            format!(
                "{}\\{}",
                String::from_utf16_lossy(&dom[..dl as usize]),
                String::from_utf16_lossy(&name[..nl as usize])
            )
        })
    }
}

/// True when the path belongs to Administrators or SYSTEM, i.e. no ordinary user planted it.
pub fn admin_owned(path: &std::path::Path) -> bool {
    let w: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let (mut owner, mut sd): (PSID, *mut c_void) = (null_mut(), null_mut());
        let rc = GetNamedSecurityInfoW(
            w.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        );
        if rc != 0 {
            return false;
        }
        let sid = sid_string(owner);
        LocalFree(sd);
        matches!(sid.as_deref(), Some("S-1-5-32-544" | "S-1-5-18"))
    }
}

/// Create a folder with its permissions in one step, so there is no moment when others can write.
pub fn create_dir_with_acl(path: &std::path::Path, sddl: &str) -> std::io::Result<()> {
    let w: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let mut sd: *mut c_void = null_mut();
        let ok = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(sddl).as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        );
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let r = if CreateDirectoryW(w.as_ptr(), &sa) == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        };
        LocalFree(sd);
        r
    }
}

/// Ask UAC to start this program again as administrator. `false` if the user declined.
pub fn relaunch_elevated(target_sid: &str, page: Option<&str>) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut args = format!("--target-sid {target_sid}");
    if let Some(p) = page {
        args.push_str(" --page ");
        args.push_str(p);
    }
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            wide("runas").as_ptr(),
            exe.as_ptr(),
            wide(&args).as_ptr(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    rc as isize > 32
}

/// Open a URL, folder or Settings page with its default handler.
pub fn shell_open(target: &str) -> bool {
    let rc = unsafe {
        ShellExecuteW(null_mut(), null(), wide(target).as_ptr(), null(), null(), SW_SHOWNORMAL)
    };
    rc as isize > 32
}

pub fn error_box(text: &str) {
    unsafe {
        MessageBoxW(null_mut(), wide(text).as_ptr(), wide("WinForge").as_ptr(), MB_ICONERROR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_roundtrip() {
        let sid = current_sid().unwrap();
        assert!(valid_user_sid(&sid), "{sid}");
        assert!(account_name(&sid).unwrap().contains('\\'));
    }

    #[test]
    fn folder_gets_exactly_the_requested_acl() {
        let dir = std::env::temp_dir().join(format!("winforge-acl-{}", std::process::id()));
        let sddl = format!("D:P(A;OICI;FA;;;{})(A;OICI;0x1200a9;;;BU)", current_sid().unwrap());
        create_dir_with_acl(&dir, &sddl).unwrap();
        let acl = crate::exec::tool("icacls.exe", &[&dir]).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(acl.matches("(OI)(CI)").count(), 2, "{acl}");
        assert!(!acl.contains("(I)"), "nothing inherited: {acl}");
        assert!(create_dir_with_acl(&dir, "nonsense").is_err());
    }

    #[test]
    fn rejects_bad_sids() {
        for s in ["", "S-1-5-18", r"S-1-5-21-1\..\S-1-5-18", "S-1-5-21-1 --x"] {
            assert!(!valid_user_sid(s), "{s}");
        }
    }
}
