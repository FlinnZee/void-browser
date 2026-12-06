//! Saved passwords live in Windows Credential Manager as generic credentials
//! named `Void:<origin>|<username>`. Windows encrypts them for the signed-in
//! user, and they show up under Windows Credentials where they can be removed.

use windows::Win32::Foundation::FILETIME;
use windows::Win32::Security::Credentials::*;
use windows::core::PWSTR;

use void_core::vault::{self, Login};

use crate::web::hs;

const PREFIX: &str = "Void:";

pub struct Saved {
    pub login: Login,
    /// Unix seconds.
    pub modified: u64,
}

fn target(origin: &str, username: &str) -> String {
    format!("{PREFIX}{origin}|{username}")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn read_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { p.to_string().unwrap_or_default() }
    }
}

fn unix(t: FILETIME) -> u64 {
    let ticks = ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    (ticks / 10_000_000).saturating_sub(11_644_473_600)
}

fn write(name: &str, user: &str, secret: &[u8]) -> Result<(), String> {
    if secret.len() > vault::MAX_SECRET {
        return Err("This password is too long to store.".into());
    }
    let mut name = wide(name);
    let mut user = wide(user);
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        UserName: PWSTR(user.as_mut_ptr()),
        CredentialBlobSize: secret.len() as u32,
        CredentialBlob: secret.as_ptr() as *mut u8,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    unsafe { CredWriteW(&cred, 0) }.map_err(|e| e.message())
}

fn delete(name: &str) -> Result<(), String> {
    match unsafe { CredDeleteW(&hs(name), CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult() => Ok(()),
        Err(e) => Err(e.message()),
    }
}

/// Every saved login, sorted by site then username.
pub fn list() -> Vec<Saved> {
    let mut count = 0u32;
    let mut items: *mut *mut CREDENTIALW = std::ptr::null_mut();
    let filter = hs(&format!("{PREFIX}http*"));
    if unsafe { CredEnumerateW(&filter, None, &mut count, &mut items) }.is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 0..count as usize {
        let c = unsafe { &**items.add(i) };
        if c.Type != CRED_TYPE_GENERIC {
            continue;
        }
        let name = read_pwstr(c.TargetName);
        let Some((origin, username)) = name
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.split_once('|'))
        else {
            continue;
        };
        let bytes = if c.CredentialBlob.is_null() {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) }
        };
        let (password, note) = vault::unpack_secret(bytes);
        out.push(Saved {
            login: Login {
                origin: origin.to_string(),
                username: username.to_string(),
                password,
                note,
            },
            modified: unix(c.LastWritten),
        });
    }
    unsafe { CredFree(items as *const _) };
    out.sort_by(|a, b| {
        (&a.login.origin, &a.login.username).cmp(&(&b.login.origin, &b.login.username))
    });
    out
}

pub fn save(login: &Login) -> Result<(), String> {
    let name = target(&login.origin, &login.username);
    write(
        &name,
        &login.username,
        &vault::pack_secret(&login.password, &login.note),
    )
}

pub fn remove(origin: &str, username: &str) -> Result<(), String> {
    delete(&target(origin, username))
}

/// Other secrets Void keeps, such as the Bitwarden session. Named
/// `Void:<name>`, which never starts with http so they stay out of `list`.
pub fn read_secret(name: &str) -> Option<Vec<u8>> {
    let mut p: *mut CREDENTIALW = std::ptr::null_mut();
    let name = hs(&format!("{PREFIX}{name}"));
    unsafe { CredReadW(&name, CRED_TYPE_GENERIC, None, &mut p) }.ok()?;
    let c = unsafe { &*p };
    let bytes = if c.CredentialBlob.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) }
            .to_vec()
    };
    unsafe { CredFree(p as *const _) };
    Some(bytes)
}

pub fn write_secret(name: &str, label: &str, secret: &[u8]) -> Result<(), String> {
    write(&format!("{PREFIX}{name}"), label, secret)
}

pub fn delete_secret(name: &str) -> Result<(), String> {
    delete(&format!("{PREFIX}{name}"))
}
