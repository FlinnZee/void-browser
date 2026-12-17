use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer, WM_CLOSE};

use void_core::update;

use crate::app::{self, App, TIMER_UPDATE, WM_UPDATE};
use crate::log::log;
use crate::{info, net, paths, ui};

enum Outcome {
    Staged { version: String, seq: u64 },
    Current,
    Failed(String),
}

static RESULT: Mutex<Option<(Outcome, bool)>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

fn with_suffix(suffix: &str) -> PathBuf {
    let mut p = paths::exe().into_os_string();
    p.push(suffix);
    PathBuf::from(p)
}

/// Hourly tick; the network is touched at most once a day.
pub fn tick(app: &mut App) {
    unsafe {
        let _ = KillTimer(Some(app.hwnd), TIMER_UPDATE);
        SetTimer(Some(app.hwnd), TIMER_UPDATE, 3_600_000, None);
    }
    if app.settings.updates
        && app.smoke.is_none()
        && app::now().saturating_sub(app.settings.last_update_check) >= 86_400
    {
        check(app, false);
    }
}

pub fn check(app: &mut App, manual: bool) {
    if app.update_ready.is_some() {
        if manual {
            ui::toast(app, "An update is ready. Restart to apply it.");
        }
        return;
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    app.settings.last_update_check = app::now();
    app.save_settings();
    let hwnd = app.hwnd.0 as isize;
    let last_seq = app.settings.update_seq;
    std::thread::spawn(move || {
        let outcome = match run(last_seq) {
            Ok(Some((version, seq))) => Outcome::Staged { version, seq },
            Ok(None) => Outcome::Current,
            Err(e) => Outcome::Failed(e),
        };
        *RESULT.lock().unwrap_or_else(|e| e.into_inner()) = Some((outcome, manual));
        BUSY.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as _)), WM_UPDATE, WPARAM(0), LPARAM(0));
        }
    });
}

fn run(last_seq: u64) -> Result<Option<(String, u64)>, String> {
    let body = net::get_bytes(update::MANIFEST_URL, 64 * 1024)?;
    let sig = net::get_bytes(&format!("{}.minisig", update::MANIFEST_URL), 4 * 1024)?;
    let sig = String::from_utf8(sig).map_err(|_| "signature is not text")?;
    let m = match update::verify(
        update::PUBLIC_KEY,
        &body,
        &sig,
        info::VERSION,
        last_seq,
        app::now(),
    ) {
        Ok(m) => m,
        Err(update::Reject::NotNewer) => return Ok(None),
        Err(r) => return Err(format!("manifest rejected: {r:?}")),
    };
    log!("update {} available, downloading", m.version);

    let part = with_suffix(".part");
    let mut file =
        std::fs::File::create(&part).map_err(|e| format!("cannot write next to the exe: {e}"))?;
    let mut hasher = Sha256::new();
    net::get(&m.url, 64 * 1024 * 1024, |chunk| {
        hasher.update(chunk);
        file.write_all(chunk).map_err(|e| e.to_string())
    })?;
    drop(file);
    let got: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !got.eq_ignore_ascii_case(&m.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err("downloaded file does not match the signed hash".into());
    }
    // The signed manifest stays with the staged build so start-up can check
    // the build again before running it.
    std::fs::write(with_suffix(STAGED_MANIFEST), &body).map_err(|e| e.to_string())?;
    std::fs::write(with_suffix(STAGED_SIG), &sig).map_err(|e| e.to_string())?;
    std::fs::rename(&part, with_suffix(".new")).map_err(|e| e.to_string())?;
    Ok(Some((m.version, m.seq)))
}

pub fn on_result(app: &mut App) {
    let Some((outcome, manual)) = RESULT.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    match outcome {
        Outcome::Staged { version, seq } => {
            log!("update {version} staged");
            app.settings.update_seq = seq;
            app.save_settings();
            ui::toast(
                app,
                &format!("Void {version} is ready. It applies on next launch."),
            );
            app.update_ready = Some(version);
        }
        Outcome::Current => {
            if manual {
                ui::toast(app, "Void is up to date");
            }
        }
        Outcome::Failed(e) => {
            log!("update check failed: {e}");
            app.update_note = Some(e);
            if manual {
                ui::toast(app, "Could not check for updates");
            }
        }
    }
    app::touch();
}

const STAGED_MANIFEST: &str = ".new.json";
const STAGED_SIG: &str = ".new.json.minisig";

fn remove_staged() {
    for suffix in [".new", STAGED_MANIFEST, STAGED_SIG] {
        let _ = std::fs::remove_file(with_suffix(suffix));
    }
}

/// Checks the staged build against the signed manifest saved next to it.
fn staged_verified(staged: &std::path::Path) -> Result<String, String> {
    let body = std::fs::read(with_suffix(STAGED_MANIFEST)).map_err(|e| e.to_string())?;
    let sig = std::fs::read_to_string(with_suffix(STAGED_SIG)).map_err(|e| e.to_string())?;
    let mut file = std::fs::File::open(staged).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    let got: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    update::verify_staged(update::PUBLIC_KEY, &body, &sig, info::VERSION, &got)
        .map(|m| m.version)
        .map_err(|r| format!("{r:?}"))
}

/// Start-up: if a verified build is staged, swap it in and start it. Renaming
/// a running exe is allowed on NTFS, so the swap needs no helper process.
pub fn apply_staged() -> bool {
    let exe = paths::exe();
    let staged = with_suffix(".new");
    if !staged.exists() {
        return false;
    }
    match staged_verified(&staged) {
        Ok(version) => log!("staged update {version} verified"),
        Err(e) => {
            log!("staged update rejected ({e}), removing it");
            remove_staged();
            return false;
        }
    }
    let old = with_suffix(".old");
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(&exe, &old) {
        log!("update swap failed: {e}");
        return false;
    }
    if let Err(e) = std::fs::rename(&staged, &exe) {
        log!("update swap failed: {e}, rolling back");
        let _ = std::fs::rename(&old, &exe);
        return false;
    }
    remove_staged();
    log!("update applied");
    relaunch(&exe)
}

fn relaunch(exe: &std::path::Path) -> bool {
    let mut args: Vec<String> = std::env::args()
        .skip(1)
        .scan(false, |skip, a| {
            let out = if *skip { None } else { Some(a.clone()) };
            *skip = a == "--relaunch";
            Some(out)
        })
        .flatten()
        .filter(|a| a != "--relaunch")
        .collect();
    args.push("--relaunch".into());
    args.push(std::process::id().to_string());
    std::process::Command::new(exe).args(args).spawn().is_ok()
}

pub fn cleanup_old() {
    let old = with_suffix(".old");
    if old.exists() {
        let _ = std::fs::remove_file(old);
    }
}

/// The user asked to restart now: start a copy that waits for this process to
/// exit, applies the staged build and starts it.
pub fn restart_now(app: &mut App) {
    if relaunch(&paths::exe()) {
        unsafe {
            let _ = PostMessageW(Some(app.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}
