//! Registry access. "User" keys go to `HKEY_USERS\<SID>` of the person who launched the
//! app, not to `HKCU`: after UAC with another admin's credentials those are different hives.

use std::borrow::Cow;
use std::io;

use serde::{Deserialize, Serialize};
use winreg::enums::*;
use winreg::{RegKey, RegValue};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Root {
    Machine,
    User,
}

/// A registry value with its exact type and bytes, so a restore is bit-identical.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct RawVal {
    pub kind: u32,
    pub bytes: Vec<u8>,
}

impl RawVal {
    pub fn dword(v: u32) -> Self {
        Self { kind: 4, bytes: v.to_le_bytes().to_vec() }
    }

    pub fn sz(s: &str) -> Self {
        let bytes = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        Self { kind: 1, bytes }
    }

    pub fn as_dword(&self) -> Option<u32> {
        (self.kind == 4).then(|| self.bytes.get(..4)?.try_into().ok().map(u32::from_le_bytes))?
    }

    pub fn as_text(&self) -> Option<String> {
        if !matches!(self.kind, 1 | 2 | 7) {
            return None;
        }
        let wide: Vec<u16> =
            self.bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let sep = if self.kind == 7 { "," } else { "" };
        Some(String::from_utf16_lossy(&wide).trim_end_matches('\0').replace('\0', sep))
    }

    pub fn show(&self) -> String {
        match (self.as_dword(), self.as_text()) {
            (Some(d), _) if d > 9999 => format!("0x{d:x}"),
            (Some(d), _) => d.to_string(),
            (_, Some(t)) => format!("\"{t}\""),
            _ => format!("{} bytes", self.bytes.len()),
        }
    }
}

fn vtype(kind: u32) -> io::Result<RegType> {
    Ok(match kind {
        0 => REG_NONE,
        1 => REG_SZ,
        2 => REG_EXPAND_SZ,
        3 => REG_BINARY,
        4 => REG_DWORD,
        7 => REG_MULTI_SZ,
        11 => REG_QWORD,
        k => return Err(io::Error::other(format!("unsupported registry type {k}"))),
    })
}

fn full(root: Root, sid: &str, path: &str) -> (RegKey, String) {
    match root {
        Root::Machine => (RegKey::predef(HKEY_LOCAL_MACHINE), path.to_owned()),
        Root::User => (RegKey::predef(HKEY_USERS), format!(r"{sid}\{path}")),
    }
}

fn missing<T>(e: io::Error) -> io::Result<Option<T>> {
    if e.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(e) }
}

pub fn open(root: Root, sid: &str, path: &str) -> io::Result<Option<RegKey>> {
    let (hive, path) = full(root, sid, path);
    hive.open_subkey(path).map(Some).or_else(missing)
}

pub fn read(root: Root, sid: &str, path: &str, name: &str) -> io::Result<Option<RawVal>> {
    let Some(key) = open(root, sid, path)? else { return Ok(None) };
    key.get_raw_value(name)
        .map(|v| Some(RawVal { kind: v.vtype as u32, bytes: v.bytes.into_owned() }))
        .or_else(missing)
}

pub fn write(root: Root, sid: &str, path: &str, name: &str, val: &RawVal) -> io::Result<()> {
    let (hive, path) = full(root, sid, path);
    let (key, _) = hive.create_subkey(path)?;
    key.set_raw_value(name, &RegValue { bytes: Cow::Borrowed(&val.bytes), vtype: vtype(val.kind)? })
}

/// Put a value back to its earlier state. Removes the key too if we created it and it is empty.
pub fn restore(
    root: Root,
    sid: &str,
    path: &str,
    name: &str,
    prior: Option<&RawVal>,
    key_existed: bool,
) -> io::Result<()> {
    if let Some(v) = prior {
        return write(root, sid, path, name, v);
    }
    let (hive, path) = full(root, sid, path);
    let key = match hive.open_subkey_with_flags(&path, KEY_READ | KEY_WRITE) {
        Ok(k) => k,
        Err(e) => return missing::<()>(e).map(|_| ()),
    };
    key.delete_value(name).or_else(|e| missing::<()>(e).map(|_| ()))?;
    let info = key.query_info()?;
    if !key_existed && info.sub_keys == 0 && info.values == 0 {
        drop(key);
        hive.delete_subkey(&path)?;
    }
    Ok(())
}

/// All string values directly in a key.
pub fn text_values(root: Root, sid: &str, path: &str) -> Vec<(String, String)> {
    let Ok(Some(key)) = open(root, sid, path) else { return Vec::new() };
    key.enum_values()
        .flatten()
        .filter_map(|(n, v)| Some((n, RawVal { kind: v.vtype as u32, bytes: v.bytes.into_owned() }.as_text()?)))
        .collect()
}

pub fn text(root: Root, sid: &str, path: &str, name: &str) -> Option<String> {
    read(root, sid, path, name).ok().flatten()?.as_text()
}

pub fn dword(path: &str, name: &str) -> Option<u32> {
    read(Root::Machine, "", path, name).ok().flatten()?.as_dword()
}

pub fn lm_text(path: &str, name: &str) -> Option<String> {
    text(Root::Machine, "", path, name)
}

pub fn keys(root: Root, sid: &str, path: &str) -> Vec<String> {
    open(root, sid, path).ok().flatten().map(|k| k.enum_keys().flatten().collect()).unwrap_or_default()
}

pub fn subkeys(path: &str) -> Vec<String> {
    match open(Root::Machine, "", path) {
        Ok(Some(k)) => k.enum_keys().flatten().collect(),
        _ => Vec::new(),
    }
}
