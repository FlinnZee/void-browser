use std::path::PathBuf;

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// `VOID_HOME` moves everything under one folder (used by the smoke test).
fn home() -> Option<PathBuf> {
    std::env::var_os("VOID_HOME").map(PathBuf::from)
}

/// Settings, session, history: `%APPDATA%\Void`.
pub fn roaming() -> PathBuf {
    home()
        .map(|h| h.join("roaming"))
        .unwrap_or_else(|| env_dir("APPDATA").join("Void"))
}

/// Engine profile, caches, logs: `%LOCALAPPDATA%\Void`.
pub fn local() -> PathBuf {
    home()
        .map(|h| h.join("local"))
        .unwrap_or_else(|| env_dir("LOCALAPPDATA").join("Void"))
}

pub fn install_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("Programs").join("Void")
}

pub fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("void.exe"))
}

pub fn favicons() -> PathBuf {
    local().join("favs")
}

pub fn is_installed_copy() -> bool {
    let exe = exe();
    let dir = install_dir();
    match (
        exe.parent().and_then(|p| p.canonicalize().ok()),
        dir.canonicalize().ok(),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}
