//! Windows file pickers for importing and exporting passwords.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, Interface, PCWSTR};

use crate::log::log;

fn path_of(dialog: &IFileDialog) -> windows::core::Result<PathBuf> {
    unsafe {
        let item = dialog.GetResult()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(PathBuf::from(s))
    }
}

fn setup(dialog: &IFileDialog, title: &str, filters: &[(&str, &str)]) -> windows::core::Result<()> {
    let names: Vec<HSTRING> = filters.iter().map(|f| HSTRING::from(f.0)).collect();
    let specs: Vec<HSTRING> = filters.iter().map(|f| HSTRING::from(f.1)).collect();
    let spec: Vec<COMDLG_FILTERSPEC> = names
        .iter()
        .zip(&specs)
        .map(|(n, s)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(n.as_ptr()),
            pszSpec: PCWSTR(s.as_ptr()),
        })
        .collect();
    unsafe {
        dialog.SetTitle(&HSTRING::from(title))?;
        dialog.SetFileTypes(&spec)?;
        let opts = dialog.GetOptions()?;
        dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR)?;
    }
    Ok(())
}

/// None when the person cancels.
pub fn open(owner: HWND, title: &str, filters: &[(&str, &str)]) -> Option<PathBuf> {
    let run = || -> windows::core::Result<PathBuf> {
        unsafe {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let base: IFileDialog = d.cast()?;
            setup(&base, title, filters)?;
            base.SetOptions(base.GetOptions()? | FOS_FILEMUSTEXIST)?;
            base.Show(Some(owner))?;
            path_of(&base)
        }
    };
    run().map_err(|e| log!("open dialog: {e}")).ok()
}

pub fn save(
    owner: HWND,
    title: &str,
    name: &str,
    ext: &str,
    filters: &[(&str, &str)],
) -> Option<PathBuf> {
    let run = || -> windows::core::Result<PathBuf> {
        unsafe {
            let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            let base: IFileDialog = d.cast()?;
            setup(&base, title, filters)?;
            base.SetOptions(base.GetOptions()? | FOS_OVERWRITEPROMPT)?;
            base.SetFileName(&HSTRING::from(name))?;
            base.SetDefaultExtension(&HSTRING::from(ext))?;
            base.Show(Some(owner))?;
            path_of(&base)
        }
    };
    run().map_err(|e| log!("save dialog: {e}")).ok()
}
