//! Copying text, with passwords kept out of clipboard history and cloud
//! clipboard and cleared again after a short while.

use std::cell::Cell;

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
use windows::core::w;

use crate::app::TIMER_CLIPBOARD;

const CF_UNICODETEXT: u32 = 13;
pub const CLEAR_SECONDS: u32 = 30;

thread_local! {
    /// Clipboard sequence number right after a password was copied.
    static SECRET_SEQ: Cell<Option<u32>> = const { Cell::new(None) };
}

fn put(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else {
            return false;
        };
        let p = GlobalLock(h);
        if p.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(h);
        SetClipboardData(format, Some(HANDLE(h.0))).is_ok()
    }
}

fn open(hwnd: HWND) -> bool {
    for _ in 0..5 {
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

pub fn copy(hwnd: HWND, text: &str, secret: bool) -> bool {
    if !open(hwnd) {
        return false;
    }
    let mut ok = unsafe { EmptyClipboard() }.is_ok();
    let wide: Vec<u8> = text
        .encode_utf16()
        .chain(Some(0))
        .flat_map(|u| u.to_le_bytes())
        .collect();
    ok &= put(CF_UNICODETEXT, &wide);
    if secret {
        unsafe {
            let zero = 0u32.to_le_bytes();
            put(
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
                &zero,
            );
            put(
                RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
                &zero,
            );
            put(
                RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
                &zero,
            );
        }
    }
    let _ = unsafe { CloseClipboard() };
    if secret && ok {
        SECRET_SEQ.with(|s| s.set(Some(unsafe { GetClipboardSequenceNumber() })));
        unsafe {
            SetTimer(Some(hwnd), TIMER_CLIPBOARD, CLEAR_SECONDS * 1000, None);
        }
    }
    ok
}

/// Clears a copied password unless something else was copied since.
pub fn expire(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_CLIPBOARD);
    }
    let Some(seq) = SECRET_SEQ.with(|s| s.take()) else {
        return;
    };
    if unsafe { GetClipboardSequenceNumber() } == seq && open(hwnd) {
        unsafe {
            let _ = EmptyClipboard();
            let _ = CloseClipboard();
        }
    }
}
