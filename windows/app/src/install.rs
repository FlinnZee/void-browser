use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_YESNO,
    MessageBoxW, PostMessageW, WM_CLOSE,
};
use windows::core::{Interface, PCWSTR};

use crate::app::App;
use crate::log::log;
use crate::web::hs;
use crate::{credentials, info, passwords, paths, ui, window};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Void";
const CLIENT: &str = r"Software\Clients\StartMenuInternet\Void";
const PROGID: &str = r"Software\Classes\VoidHTML";
const REGISTERED: &str = r"Software\RegisteredApplications";

fn set(path: &str, name: Option<&str>, value: &str) -> bool {
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &hs(path),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
        .is_err()
        {
            return false;
        }
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
        let name = name.map(hs);
        let r = match &name {
            Some(n) => RegSetValueExW(key, n, None, REG_SZ, Some(bytes)),
            None => RegSetValueExW(key, PCWSTR::null(), None, REG_SZ, Some(bytes)),
        };
        let _ = RegCloseKey(key);
        r.is_ok()
    }
}

fn set_dword(path: &str, name: &str, value: u32) {
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &hs(path),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
        .is_ok()
        {
            let _ = RegSetValueExW(key, &hs(name), None, REG_DWORD, Some(&value.to_le_bytes()));
            let _ = RegCloseKey(key);
        }
    }
}

fn delete_tree(path: &str) {
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &hs(path));
    }
}

fn delete_value(path: &str, name: &str) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &hs(path), None, KEY_WRITE, &mut key).is_ok() {
            let _ = RegDeleteValueW(key, &hs(name));
            let _ = RegCloseKey(key);
        }
    }
}

fn start_menu_link() -> PathBuf {
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    appdata.join(r"Microsoft\Windows\Start Menu\Programs\Void.lnk")
}

fn shortcut(target: &Path, link: &Path) -> windows::core::Result<()> {
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        sl.SetPath(&hs(&target.to_string_lossy()))?;
        sl.SetDescription(&hs("A small, fast, quiet web browser"))?;
        sl.SetIconLocation(&hs(&target.to_string_lossy()), 0)?;
        let pf: IPersistFile = sl.cast()?;
        pf.Save(&hs(&link.to_string_lossy()), true)
    }
}

/// Registers Void as a browser candidate for the current user. Windows does not
/// let apps make themselves the default; the user picks it in Settings.
fn register(exe: &Path) {
    let exe_s = exe.to_string_lossy();
    let open = format!("\"{exe_s}\" \"%1\"");
    let icon = format!("{exe_s},0");

    set(PROGID, None, "Void HTML Document");
    set(
        &format!(r"{PROGID}\Application"),
        Some("ApplicationName"),
        info::APP_NAME,
    );
    set(
        &format!(r"{PROGID}\Application"),
        Some("ApplicationIcon"),
        &icon,
    );
    set(&format!(r"{PROGID}\DefaultIcon"), None, &icon);
    set(&format!(r"{PROGID}\shell\open\command"), None, &open);

    set(CLIENT, None, info::APP_NAME);
    set(&format!(r"{CLIENT}\DefaultIcon"), None, &icon);
    set(
        &format!(r"{CLIENT}\shell\open\command"),
        None,
        &format!("\"{exe_s}\""),
    );
    let caps = format!(r"{CLIENT}\Capabilities");
    set(&caps, Some("ApplicationName"), info::APP_NAME);
    set(
        &caps,
        Some("ApplicationDescription"),
        "A small, fast, quiet web browser",
    );
    set(&caps, Some("ApplicationIcon"), &icon);
    for scheme in ["http", "https"] {
        set(
            &format!(r"{caps}\URLAssociations"),
            Some(scheme),
            "VoidHTML",
        );
    }
    for ext in [".htm", ".html", ".xhtml", ".svg", ".pdf"] {
        set(&format!(r"{caps}\FileAssociations"), Some(ext), "VoidHTML");
    }
    set(REGISTERED, Some("Void"), &caps);

    set(UNINSTALL, Some("DisplayName"), info::APP_NAME);
    set(UNINSTALL, Some("DisplayVersion"), info::VERSION);
    set(UNINSTALL, Some("Publisher"), info::PUBLISHER);
    set(UNINSTALL, Some("DisplayIcon"), &icon);
    set(
        UNINSTALL,
        Some("InstallLocation"),
        &paths::install_dir().to_string_lossy(),
    );
    set(
        UNINSTALL,
        Some("UninstallString"),
        &format!("\"{exe_s}\" --uninstall"),
    );
    set(UNINSTALL, Some("URLInfoAbout"), info::REPO);
    set_dword(UNINSTALL, "NoModify", 1);
    set_dword(UNINSTALL, "NoRepair", 1);
    if let Ok(meta) = std::fs::metadata(exe) {
        set_dword(UNINSTALL, "EstimatedSize", (meta.len() / 1024) as u32);
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn copy_self() -> Result<PathBuf, String> {
    let dir = paths::install_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join("void.exe");
    let src = paths::exe();
    let same = src.canonicalize().ok() == dest.canonicalize().ok();
    if !same {
        std::fs::copy(&src, &dest).map_err(|e| format!("copy failed: {e}"))?;
    }
    Ok(dest)
}

fn do_install() -> Result<PathBuf, String> {
    let dest = copy_self()?;
    register(&dest);
    if let Err(e) = shortcut(&dest, &start_menu_link()) {
        log!("shortcut failed: {e}");
    }
    log!("installed to {}", dest.display());
    Ok(dest)
}

/// `void.exe --install`
pub fn install(launch: bool) -> i32 {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok();
    }
    match do_install() {
        Ok(dest) => {
            if launch {
                let _ = std::process::Command::new(dest).spawn();
            }
            0
        }
        Err(e) => {
            unsafe {
                MessageBoxW(
                    None,
                    &hs(&format!("Install failed: {e}")),
                    &hs(info::APP_NAME),
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            1
        }
    }
}

/// Install from the running portable copy, then hand over to the installed one.
pub fn install_from_app(app: &mut App) {
    match do_install() {
        Ok(dest) => {
            let spawned = std::process::Command::new(&dest)
                .args(["--relaunch", &std::process::id().to_string()])
                .spawn()
                .is_ok();
            if spawned {
                unsafe {
                    let _ = PostMessageW(Some(app.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        Err(e) => ui::toast(app, &format!("Install failed: {e}")),
    }
}

/// `void.exe --uninstall`
pub fn uninstall() -> i32 {
    delete_tree(UNINSTALL);
    delete_tree(CLIENT);
    delete_tree(PROGID);
    delete_value(REGISTERED, "Void");
    let _ = std::fs::remove_file(start_menu_link());
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };

    let wipe = unsafe {
        MessageBoxW(
            None,
            &hs("Void was removed. Also delete your Void history, settings and site data?"),
            &hs(info::APP_NAME),
            MB_YESNO | MB_ICONQUESTION,
        )
    } == IDYES;
    let mut dirs = vec![paths::install_dir()];
    if wipe {
        dirs.push(paths::roaming());
        dirs.push(paths::local());
        passwords::forget_account();
        forget_passwords();
    }
    // The running exe cannot delete itself; a short-lived shell does it after we exit.
    let list: Vec<String> = dirs
        .iter()
        .map(|d| format!("rmdir /s /q \"{}\"", d.display()))
        .collect();
    let script = format!("ping 127.0.0.1 -n 3 > nul & {}", list.join(" & "));
    let _ = std::process::Command::new("cmd")
        .args(["/c", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    0
}

/// Saved logins are kept unless the user says otherwise, so a later install
/// finds them again in Credential Manager.
fn forget_passwords() {
    let saved = credentials::list();
    let n = saved.len();
    if n == 0 {
        return;
    }
    let what = if n == 1 {
        "the password".to_string()
    } else {
        format!("the {n} passwords")
    };
    let ask = format!(
        "Also delete {what} Void saved? Choose No to keep them in Windows Credential Manager, where Void finds them again if you install it later."
    );
    let yes = unsafe {
        MessageBoxW(
            None,
            &hs(&ask),
            &hs(info::APP_NAME),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    } == IDYES;
    if yes {
        for s in saved {
            let _ = credentials::remove(&s.login.origin, &s.login.username);
        }
    }
}

pub fn open_default_apps() {
    window::open_external("ms-settings:defaultapps?registeredAppUser=Void");
}
