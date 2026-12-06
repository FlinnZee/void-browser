use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::log::log;
use crate::window;

const COPY_URL: usize = 0x564f_4944;

pub struct Guard(HANDLE);

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// One instance per user session. A second launch hands its URLs to the
/// first window and exits.
pub fn acquire(urls: &[String]) -> Option<Guard> {
    if std::env::args().any(|a| a == "--smoke") {
        return Some(Guard(HANDLE::default()));
    }
    let handle = unsafe { CreateMutexW(None, false, w!("Local\\VoidBrowserInstance")) }.ok()?;
    if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return Some(Guard(handle));
    }
    unsafe {
        let _ = CloseHandle(handle);
    }
    let Ok(hwnd) = (unsafe { FindWindowW(window::CLASS, None) }) else {
        log!("another instance holds the lock but has no window yet");
        return None;
    };
    let list: Vec<&str> = if urls.is_empty() {
        vec![""]
    } else {
        urls.iter().map(String::as_str).collect()
    };
    for url in list {
        let data: Vec<u16> = url.encode_utf16().collect();
        let cds = COPYDATASTRUCT {
            dwData: COPY_URL,
            cbData: (data.len() * 2) as u32,
            lpData: data.as_ptr() as *mut _,
        };
        unsafe {
            SendMessageW(
                hwnd,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(LPARAM(&cds as *const _ as isize)),
            );
        }
    }
    None
}

pub fn read_copydata(cds: &COPYDATASTRUCT) -> Option<String> {
    if cds.dwData != COPY_URL || cds.lpData.is_null() {
        return None;
    }
    let len = cds.cbData as usize / 2;
    let slice = unsafe { std::slice::from_raw_parts(cds.lpData as *const u16, len) };
    Some(String::from_utf16_lossy(slice))
}

pub fn bring_to_front(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Used after an update or install: the new process waits for the old one to
/// release the profile and the instance lock.
pub fn wait_for_exit(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, 10_000);
            let _ = CloseHandle(h);
        }
    }
}
