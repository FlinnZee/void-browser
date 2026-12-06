use std::path::Path;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::app::{self, App};
use crate::log::log;
use crate::page;
use crate::store::WindowPlace;
use crate::web::hs;
use crate::{info, instance};

pub const CLASS: PCWSTR = w!("VoidBrowserWindow");
const PAGES_CLASS: PCWSTR = w!("VoidPages");
const BG: COLORREF = COLORREF(0x000F0B0A);
const TIMER_SMOKE_DEADLINE: usize = 7;

pub fn scale(hwnd: HWND) -> f64 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 }
}

pub fn client(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    rc
}

pub fn maximized(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() }
}

pub fn show(hwnd: HWND, on: bool) {
    unsafe {
        let _ = ShowWindow(hwnd, if on { SW_SHOWNA } else { SW_HIDE });
    }
}

/// The page host is a child window above the UI view. A rounded region gives
/// the page card its corners.
pub fn place_pages(pages: HWND, rc: RECT, radius: i32) {
    let (w, h) = ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
    unsafe {
        let _ = SetWindowPos(
            pages,
            Some(HWND_TOP),
            rc.left,
            rc.top,
            w,
            h,
            SWP_NOACTIVATE | SWP_NOCOPYBITS,
        );
        if radius > 0 {
            let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius * 2, radius * 2);
            SetWindowRgn(pages, Some(rgn), true);
        } else {
            SetWindowRgn(pages, None, true);
        }
    }
}

pub fn placement(hwnd: HWND) -> Option<WindowPlace> {
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut wp) }.ok()?;
    let r = wp.rcNormalPosition;
    Some(WindowPlace {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
        max: wp.showCmd == SW_SHOWMAXIMIZED.0 as u32,
    })
}

pub fn create(place: Option<WindowPlace>) -> Option<(HWND, HWND)> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let brush = CreateSolidBrush(BG);
        let icon = LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hIcon: icon,
            hIconSm: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: brush,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
        let pages_class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(pages_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: brush,
            lpszClassName: PAGES_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&pages_class);

        let (x, y, w, h) = match place {
            Some(p) if p.w > 200 && p.h > 200 => (p.x, p.y, p.w, p.h),
            _ => (CW_USEDEFAULT, CW_USEDEFAULT, 1280, 820),
        };
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            &hs(info::APP_NAME),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        // A one pixel frame keeps the DWM shadow and snap behavior on a
        // window whose whole area is client.
        let margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 1,
            cyBottomHeight: 0,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let pages = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PAGES_CLASS,
            w!(""),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(hwnd),
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;

        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
        let cmd = if place.is_some_and(|p| p.max) {
            SW_SHOWMAXIMIZED
        } else {
            SW_SHOWNORMAL
        };
        let _ = ShowWindow(hwnd, cmd);
        let _ = UpdateWindow(hwnd);
        if std::env::args().any(|a| a == "--smoke") {
            SetTimer(Some(hwnd), TIMER_SMOKE_DEADLINE, 90_000, None);
        }
        Some((hwnd, pages))
    }
}

fn frame_thickness(hwnd: HWND) -> (i32, i32) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let pad = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        (
            GetSystemMetricsForDpi(SM_CXFRAME, dpi) + pad,
            GetSystemMetricsForDpi(SM_CYFRAME, dpi) + pad,
        )
    }
}

fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let x = (lparam.0 & 0xffff) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
    let mut rc = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut rc);
    }
    if maximized(hwnd) {
        return LRESULT(HTCLIENT as isize);
    }
    let (fx, fy) = frame_thickness(hwnd);
    let left = x < rc.left + fx;
    let right = x >= rc.right - fx;
    let top = y < rc.top + fy;
    let bottom = y >= rc.bottom - fy;
    let hit = match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => HTCLIENT,
    };
    LRESULT(hit as isize)
}

/// Caption and resize drags start in the UI view. Releasing capture and
/// posting the matching non-client message hands the drag to Windows, so snap
/// and Aero shake work as with a native caption.
pub fn control(app: &mut App, op: &str, edge: Option<&str>) {
    let hwnd = app.hwnd;
    unsafe {
        match op {
            "min" => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            "max" => {
                let cmd = if maximized(hwnd) {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                let _ = ShowWindow(hwnd, cmd);
            }
            "close" => {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            "drag" | "resize" => {
                let hit = match (op, edge.unwrap_or_default()) {
                    ("drag", _) => HTCAPTION,
                    (_, "l") => HTLEFT,
                    (_, "r") => HTRIGHT,
                    (_, "t") => HTTOP,
                    (_, "b") => HTBOTTOM,
                    (_, "tl") => HTTOPLEFT,
                    (_, "tr") => HTTOPRIGHT,
                    (_, "bl") => HTBOTTOMLEFT,
                    (_, "br") => HTBOTTOMRIGHT,
                    _ => return,
                };
                if op == "resize" && maximized(hwnd) {
                    return;
                }
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let _ = ReleaseCapture();
                let lp = ((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize);
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_NCLBUTTONDOWN,
                    WPARAM(hit as usize),
                    LPARAM(lp),
                );
            }
            "menu" => {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let lp = ((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize);
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(SC_KEYMENU as usize),
                    LPARAM(lp),
                );
            }
            _ => {}
        }
    }
}

/// Page-requested fullscreen (video players). Saves placement and style and
/// covers the monitor with the page alone.
pub fn fullscreen(app: &mut App, on: bool) {
    let hwnd = app.hwnd;
    unsafe {
        if on && app.fullscreen.is_none() {
            let mut wp = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let _ = GetWindowPlacement(hwnd, &mut wp);
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as i32;
            app.fullscreen = Some((wp, style));
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let r = mi.rcMonitor;
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                ((style as u32 & !WS_OVERLAPPEDWINDOW.0) | WS_POPUP.0) as isize,
            );
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
        } else if !on && let Some((wp, style)) = app.fullscreen.take() {
            SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
            let _ = SetWindowPlacement(hwnd, &wp);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
        }
    }
    app.layout();
    app::touch();
}

extern "system" fn pages_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wparam.0 != 0 => {
                if maximized(hwnd) {
                    // A maximized window hangs over the monitor edge by the frame size.
                    let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                    let (fx, fy) = frame_thickness(hwnd);
                    let r = &mut params.rgrc[0];
                    r.left += fx;
                    r.right -= fx;
                    r.top += fy;
                    r.bottom -= fy;
                }
                LRESULT(0)
            }
            WM_NCHITTEST => hit_test(hwnd, lparam),
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let s = scale(hwnd);
                info.ptMinTrackSize = POINT {
                    x: (520.0 * s) as i32,
                    y: (360.0 * s) as i32,
                };
                LRESULT(0)
            }
            WM_SIZE => {
                let min = wparam.0 as u32 == SIZE_MINIMIZED;
                app::run(move |app| {
                    app.on_minimize(min);
                    if !min {
                        app.layout();
                        app::touch();
                    }
                });
                LRESULT(0)
            }
            WM_MOVE | WM_MOVING => {
                app::run(|app| {
                    if let Some(ui) = &app.ui {
                        let _ = ui.ctl.NotifyParentWindowPositionChanged();
                    }
                    if let Some(ctl) = app.active_tab().and_then(|t| t.ctl.clone()) {
                        let _ = ctl.NotifyParentWindowPositionChanged();
                    }
                });
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DPICHANGED => {
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                LRESULT(0)
            }
            WM_SETFOCUS => {
                app::run(|app| {
                    match app
                        .active_tab()
                        .and_then(|t| t.ctl.clone())
                        .filter(|_| !app.frozen)
                    {
                        Some(ctl) => {
                            let _ = ctl.MoveFocus(webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                        }
                        None => {
                            if let Some(ui) = &app.ui {
                                ui.focus();
                            }
                        }
                    }
                });
                LRESULT(0)
            }
            WM_COPYDATA => {
                let cds = &*(lparam.0 as *const COPYDATASTRUCT);
                let url = instance::read_copydata(cds);
                app::run(move |app| {
                    if let Some(url) = url.filter(|u| !u.is_empty()) {
                        app.open(&url, true, false);
                    }
                    instance::bring_to_front(app.hwnd);
                });
                LRESULT(1)
            }
            WM_TIMER => {
                let id = wparam.0;
                if id == TIMER_SMOKE_DEADLINE {
                    log!("smoke deadline hit");
                    PostQuitMessage(2);
                } else if id == page::TIMER_REARM {
                    let _ = KillTimer(Some(hwnd), id);
                    page::watch_memory(hwnd);
                } else {
                    app::run(move |app| app.timer(id));
                }
                LRESULT(0)
            }
            app::WM_FLUSH => {
                app::run(|app| app.flush());
                LRESULT(0)
            }
            app::WM_DRAIN => {
                app::run(|_| {});
                LRESULT(0)
            }
            app::WM_UPDATE => {
                app::run(crate::updater::on_result);
                LRESULT(0)
            }
            app::WM_TASK => {
                app::finish_tasks();
                LRESULT(0)
            }
            app::WM_LATER => {
                app::run_later();
                LRESULT(0)
            }
            app::WM_PRESSURE => {
                app::run(page::on_pressure);
                LRESULT(0)
            }
            WM_CLOSE => {
                app::with_app(|app| app.shutdown());
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

pub fn message_loop() -> i32 {
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    msg.wParam.0 as i32
}

pub fn fatal(text: &str) {
    unsafe {
        MessageBoxW(None, &hs(text), &hs(info::APP_NAME), MB_OK | MB_ICONERROR);
        PostQuitMessage(1);
    }
}

pub fn missing_runtime() {
    let text = "Void needs the Microsoft Edge WebView2 Runtime, which is part of Windows 11 \
                and most Windows 10 installs but is missing here.\n\nOpen the download page now?";
    unsafe {
        let r = MessageBoxW(
            None,
            &hs(text),
            &hs(info::APP_NAME),
            MB_YESNO | MB_ICONINFORMATION,
        );
        if r == IDYES {
            open_external("https://go.microsoft.com/fwlink/p/?LinkId=2124703");
        }
    }
}

pub fn open_external(target: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &hs(target), None, None, SW_SHOWNORMAL);
    }
}

/// Renders the window, child WebView2 content included, into a 32-bit BMP.
pub fn screenshot(hwnd: HWND, path: &Path) -> bool {
    unsafe {
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return false;
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let ok = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if !ok || lines == 0 {
            return false;
        }
        let mut file = Vec::with_capacity(54 + pixels.len());
        let size = 54 + pixels.len() as u32;
        file.extend_from_slice(b"BM");
        file.extend_from_slice(&size.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&54u32.to_le_bytes());
        file.extend_from_slice(&40u32.to_le_bytes());
        file.extend_from_slice(&w.to_le_bytes());
        file.extend_from_slice(&h.to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&32u16.to_le_bytes());
        file.extend_from_slice(&[0u8; 24]);
        file.extend_from_slice(&pixels);
        std::fs::write(path, file).is_ok()
    }
}
