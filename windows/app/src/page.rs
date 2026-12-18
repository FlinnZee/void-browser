use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Memory::{
    CreateMemoryResourceNotification, LowMemoryResourceNotification,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    INFINITE, RegisterWaitForSingleObject, WT_EXECUTEONLYONCE,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SetTimer};
use windows::core::{BOOL, Interface, Result, w};

use void_core::shield::standard::{self, Kind, MAX_TOKENS, Verdict};
use void_core::shield::{self, Level};
use void_core::{address, domain};

use crate::app::{self, App, PRIVACY};
use crate::log::log;
use crate::store::SavedTab;
use crate::{passwords, paths, scheme, ui, web, window};

pub const TIMER_REARM: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Life {
    Cold,
    Live,
    Suspended,
    Slept,
}

impl Life {
    pub fn id(self) -> &'static str {
        match self {
            Life::Cold => "cold",
            Life::Live => "live",
            Life::Suspended => "suspended",
            Life::Slept => "slept",
        }
    }
}

/// Per-tab state read by the request handler without the app borrow.
#[derive(Default)]
pub struct Net {
    pub top: String,
    /// The top-level URL, which the Standard engine needs as the source of
    /// every subresource.
    pub page: String,
    pub blocked: u32,
    /// The per-navigation Shield script registered with WebView2, and a
    /// counter so a late registration for an old navigation removes itself.
    pub shield_script: Option<String>,
    pub shield_gen: u64,
    /// Classes and ids generic rules must not hide on this page.
    pub shield_exc: Vec<String>,
    /// (https target, original http URL) while an HTTPS-first upgrade loads.
    pub upgraded: Option<(String, String)>,
}

pub struct Tab {
    pub id: u32,
    pub url: String,
    pub title: String,
    pub fav: Option<String>,
    pub pinned: bool,
    pub private: bool,
    pub life: Life,
    pub last_active: Instant,
    pub ctl: Option<ICoreWebView2Controller>,
    pub wv: Option<ICoreWebView2>,
    pub creating: bool,
    pub loading: bool,
    pub progress: f32,
    pub audio: bool,
    pub muted: bool,
    pub can_back: bool,
    pub can_fwd: bool,
    pub scroll: f32,
    pub net: Rc<RefCell<Net>>,
    pub popup: Option<(
        ICoreWebView2NewWindowRequestedEventArgs,
        ICoreWebView2Deferral,
    )>,
}

impl Tab {
    pub fn new(id: u32, url: String, private: bool) -> Tab {
        Tab {
            id,
            url,
            title: String::new(),
            fav: None,
            pinned: false,
            private,
            life: Life::Cold,
            last_active: Instant::now(),
            ctl: None,
            wv: None,
            creating: false,
            loading: false,
            progress: 0.0,
            audio: false,
            muted: false,
            can_back: false,
            can_fwd: false,
            scroll: 0.0,
            net: Rc::default(),
            popup: None,
        }
    }

    pub fn saved(&self) -> SavedTab {
        SavedTab {
            url: self.url.clone(),
            title: self.title.clone(),
            fav: self.fav.clone(),
            pinned: self.pinned,
        }
    }

    pub fn host(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }
}

pub const PIP_EVAL: &str = r#"{"userGesture":true,"awaitPromise":true,"expression":"(async()=>{if(document.pictureInPictureElement){await document.exitPictureInPicture();return 'exit'}const v=[...document.querySelectorAll('video')].filter(v=>v.readyState>0).sort((a,b)=>b.clientWidth*b.clientHeight-a.clientWidth*a.clientHeight);const t=v.find(x=>!x.paused)||v[0];if(!t)return 'none';t.disablePictureInPicture=false;await t.requestPictureInPicture();return 'ok'})()"}"#;

fn page_script(gpc: bool) -> String {
    let gpc = if gpc {
        "try{Object.defineProperty(Navigator.prototype,'globalPrivacyControl',{get(){return true},configurable:true,enumerable:true})}catch(e){}"
    } else {
        ""
    };
    format!(
        "(()=>{{{gpc}if(window.top!==window||!window.chrome||!chrome.webview)return;let q=false,last=-1;const send=()=>{{q=false;const el=document.scrollingElement||document.documentElement;if(!el)return;const max=el.scrollHeight-innerHeight;const r=max>0?Math.min(1,Math.max(0,scrollY/max)):0;if(Math.abs(r-last)<0.002)return;last=r;chrome.webview.postMessage({{t:'scroll',r}})}};addEventListener('scroll',()=>{{if(!q){{q=true;requestAnimationFrame(send)}}}},{{passive:true}});addEventListener('load',send)}})()"
    )
}

pub fn with_wv(app: &App, f: impl FnOnce(&ICoreWebView2) -> Result<()>) {
    if let Some(wv) = app.active_wv()
        && let Err(e) = f(&wv)
    {
        log!("page call failed: {e}");
    }
}

/// Makes sure the tab has a WebView2. Cold and slept tabs get one here.
pub fn wake(app: &mut App, id: u32) {
    let Some(env) = app.env.clone() else { return };
    let parent = app.pages;
    let Some(tab) = app.tab_mut(id) else { return };
    if tab.ctl.is_some() || tab.creating {
        return;
    }
    tab.creating = true;
    let private = tab.private;
    let r = web::create_controller(&env, parent, private, move |res| {
        app::run(move |app| attach(app, id, res));
    });
    if let Err(e) = r {
        log!("create controller failed: {e}");
        if let Some(tab) = app.tab_mut(id) {
            tab.creating = false;
        }
    }
}

fn attach(app: &mut App, id: u32, res: Result<ICoreWebView2Controller>) {
    let ctl = match res {
        Ok(c) => c,
        Err(e) => {
            log!("controller for tab {id} failed: {e}");
            if let Some(t) = app.tab_mut(id) {
                t.creating = false;
            }
            return;
        }
    };
    let Some(env) = app.env.clone() else { return };
    let Some(tab) = app.tab_mut(id) else {
        unsafe {
            let _ = ctl.Close();
        }
        return;
    };
    tab.creating = false;
    let wv = match unsafe { ctl.CoreWebView2() } {
        Ok(w) => w,
        Err(e) => {
            log!("CoreWebView2 failed: {e}");
            return;
        }
    };
    let net = tab.net.clone();
    if let Err(e) = configure(&env, &ctl, &wv, id, net) {
        log!("configure tab {id} failed: {e}");
    }
    let gpc = app.settings.gpc;
    web::add_script(&wv, &page_script(gpc));
    web::add_script(&wv, &app.pw.script());
    web::color_scheme(&wv, &app.settings.theme);

    let tab = app.tab_mut(id).expect("tab exists");
    tab.ctl = Some(ctl.clone());
    tab.wv = Some(wv.clone());
    tab.life = Life::Live;
    tab.last_active = Instant::now();

    if let Some((args, deferral)) = tab.popup.take() {
        unsafe {
            let _ = args.SetNewWindow(&wv);
            let _ = deferral.Complete();
        }
    } else if !tab.url.is_empty() {
        let url = tab.url.clone();
        unsafe {
            let _ = wv.Navigate(&web::hs(&url));
        }
    }

    if app.active == Some(id) {
        show(app, id);
    } else {
        unsafe {
            let _ = ctl.SetIsVisible(false);
        }
    }
    app.sync_pages_visible();
    app::touch();
}

/// Puts the tab's view in front, sized to the page host.
pub fn show(app: &mut App, id: u32) {
    let size = app.page_size();
    let focus = !app.frozen;
    let Some(tab) = app.tab_mut(id) else { return };
    let Some(ctl) = tab.ctl.clone() else { return };
    tab.life = Life::Live;
    unsafe {
        let _ = ctl.SetBounds(size);
        let _ = ctl.SetIsVisible(true);
        if focus {
            let _ = ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }
}

pub fn navigate(app: &mut App, id: u32, url: &str) {
    if app.internal(url) {
        return;
    }
    load(app, id, url);
    app.select(id);
}

/// Navigates without changing the selected tab, for rewrites of a
/// navigation that is already under way in a background tab.
fn load(app: &mut App, id: u32, url: &str) {
    let Some(tab) = app.tab_mut(id) else { return };
    tab.url = url.to_string();
    match tab.wv.clone() {
        Some(wv) => unsafe {
            let _ = wv.Navigate(&web::hs(url));
        },
        None => wake(app, id),
    }
    app::touch();
}

pub fn dispose(tab: Tab) {
    if let Some((_, deferral)) = tab.popup {
        unsafe {
            let _ = deferral.Complete();
        }
    }
    if let Some(ctl) = tab.ctl {
        unsafe {
            let _ = ctl.Close();
        }
    }
}

/// InPrivate data lives only as long as an InPrivate view exists, so once the
/// last private tab is gone there is nothing left to clear.
pub fn forget_private(_app: &mut App) {}

fn sleep(tab: &mut Tab) {
    if let Some(ctl) = tab.ctl.take() {
        unsafe {
            let _ = ctl.Close();
        }
    }
    tab.wv = None;
    tab.life = Life::Slept;
    tab.loading = false;
    tab.audio = false;
}

fn live_cap() -> usize {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let gb = unsafe { GlobalMemoryStatusEx(&mut m) }
        .map(|_| m.ullTotalPhys / (1 << 30))
        .unwrap_or(8);
    match gb {
        0..=8 => 6,
        9..=16 => 10,
        _ => 16,
    }
}

/// Live -> Suspended -> Slept for hidden tabs. Tabs playing audio or holding a
/// pending popup are left alone.
pub fn lifecycle(app: &mut App, pressure: bool) {
    let now = Instant::now();
    let suspend = Duration::from_secs(app.settings.suspend_minutes.max(1) * 60);
    let sleep_after = Duration::from_secs(app.settings.sleep_minutes.max(1) * 60);
    let active = app.active;
    let mut changed = false;
    for tab in app.tabs.iter_mut() {
        if Some(tab.id) == active || tab.ctl.is_none() || tab.audio || tab.popup.is_some() {
            continue;
        }
        let idle = now.duration_since(tab.last_active);
        if pressure || idle >= sleep_after {
            sleep(tab);
            changed = true;
        } else if idle >= suspend
            && tab.life == Life::Live
            && let Ok(w3) = tab
                .wv
                .as_ref()
                .map_or(Err(windows::core::Error::empty()), |w| {
                    w.cast::<ICoreWebView2_3>()
                })
        {
            let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
            unsafe {
                let _ = w3.TrySuspend(&handler);
            }
            tab.life = Life::Suspended;
            changed = true;
        }
    }
    let cap = live_cap();
    loop {
        let live: Vec<usize> = app
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.ctl.is_some() && Some(t.id) != active && !t.audio && t.popup.is_none()
            })
            .map(|(i, _)| i)
            .collect();
        if live.len() < cap {
            break;
        }
        let oldest = live
            .into_iter()
            .min_by_key(|&i| app.tabs[i].last_active)
            .expect("non-empty");
        sleep(&mut app.tabs[oldest]);
        changed = true;
    }
    if changed {
        log!("lifecycle pass (pressure: {pressure})");
        app::touch();
    }
}

unsafe extern "system" fn on_low_memory(ctx: *mut core::ffi::c_void, _timed_out: bool) {
    let hwnd = HWND(ctx);
    unsafe {
        let _ = PostMessageW(Some(hwnd), app::WM_PRESSURE, WPARAM(0), LPARAM(0));
    }
}

/// Event-driven: the OS signals low memory, we sleep hidden tabs. No polling.
pub fn watch_memory(hwnd: HWND) {
    thread_local! {
        static NOTE: std::cell::Cell<Option<HANDLE>> = const { std::cell::Cell::new(None) };
    }
    let handle = NOTE.with(|n| {
        if n.get().is_none() {
            n.set(unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) }.ok());
        }
        n.get()
    });
    let Some(handle) = handle else { return };
    let mut wait = HANDLE::default();
    unsafe {
        let _ = RegisterWaitForSingleObject(
            &mut wait,
            handle,
            Some(on_low_memory),
            Some(hwnd.0),
            INFINITE,
            WT_EXECUTEONLYONCE,
        );
    }
}

pub fn on_pressure(app: &mut App) {
    lifecycle(app, true);
    unsafe {
        SetTimer(Some(app.hwnd), TIMER_REARM, 60_000, None);
    }
}

/// Errors that mean "no usable https here", as opposed to the site being down.
fn tls_failure(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> bool {
    [
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT,
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED,
        COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS,
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED,
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID,
        COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT,
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED,
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET,
        COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED,
        COREWEBVIEW2_WEB_ERROR_STATUS_ERROR_HTTP_INVALID_SERVER_RESPONSE,
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT,
    ]
    .contains(&status)
}

fn host_of(uri: &str) -> Option<String> {
    url::Url::parse(uri).ok()?.host_str().map(str::to_string)
}

fn configure(
    env: &ICoreWebView2Environment,
    ctl: &ICoreWebView2Controller,
    wv: &ICoreWebView2,
    id: u32,
    net: Rc<RefCell<Net>>,
) -> Result<()> {
    unsafe {
        let s = wv.Settings()?;
        s.SetAreDevToolsEnabled(true)?;
        s.SetIsStatusBarEnabled(true)?;
        s.SetIsZoomControlEnabled(true)?;
        // Void keeps passwords itself; the engine's own store stays off.
        if let Ok(s4) = s.cast::<ICoreWebView2Settings4>() {
            s4.SetIsPasswordAutosaveEnabled(false)?;
            s4.SetIsGeneralAutofillEnabled(false)?;
        }

        let mut token = 0i64;

        ctl.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                on_accelerator(&args)
            })),
            &mut token,
        )?;

        let n = net.clone();
        wv.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else { return Ok(()) };
                let uri = web::take(|p| args.Uri(p));
                if uri.starts_with("void://") {
                    args.SetCancel(true)?;
                    app::run(move |app| {
                        app.internal(&uri);
                    });
                    return Ok(());
                }
                let mut back_forward = false;
                if let Ok(a3) = args.cast::<ICoreWebView2NavigationStartingEventArgs3>() {
                    let mut kind = COREWEBVIEW2_NAVIGATION_KIND::default();
                    if a3.NavigationKind(&mut kind).is_ok() {
                        back_forward = kind != COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT;
                    }
                }
                let host = host_of(&uri).unwrap_or_default();
                let mut redirected = BOOL::default();
                let _ = args.IsRedirected(&mut redirected);
                // The upgraded https page sent us back to http on the same
                // host: the site will not serve https, so stop upgrading it
                // or the two redirects would loop forever.
                let downgraded = redirected.as_bool()
                    && uri.starts_with("http://")
                    && n.borrow().upgraded.as_ref().is_some_and(|(_, http)| {
                        host_of(http).is_some_and(|h| h.eq_ignore_ascii_case(&host))
                    });
                let (cleaned, upgrade, gpc) = PRIVACY.with(|p| {
                    let mut p = p.borrow_mut();
                    if downgraded {
                        log!("https redirected back to http, loading over http");
                        p.http_ok.insert(host.clone());
                    }
                    let cleaned = (p.clean && !back_forward)
                        .then(|| p.cleaner.clean(&uri))
                        .flatten();
                    let upgrade = (p.https_first && !back_forward && !p.http_ok.contains(&host))
                        .then(|| address::https_upgrade(&uri))
                        .flatten();
                    (cleaned, upgrade, p.gpc)
                });
                if let Some(clean) = cleaned {
                    log!("cleaned tracking parameters");
                    args.SetCancel(true)?;
                    app::run(move |app| {
                        load(app, id, &clean);
                        if app.active == Some(id) {
                            ui::toast(app, "Removed tracking parameters");
                        }
                    });
                    return Ok(());
                }
                if let Some(https) = upgrade {
                    args.SetCancel(true)?;
                    n.borrow_mut().upgraded = Some((https.clone(), uri));
                    app::run(move |app| load(app, id, &https));
                    return Ok(());
                }
                {
                    let mut n = n.borrow_mut();
                    if n.upgraded.as_ref().is_some_and(|(https, _)| *https != uri) {
                        n.upgraded = None;
                    }
                    n.top = host.clone();
                    n.page = uri.clone();
                    n.blocked = 0;
                }
                if let Some(wv) = sender {
                    shield_navigation(&wv, &n, &uri, &host);
                }
                if gpc && let Ok(h) = args.RequestHeaders() {
                    let _ = h.SetHeader(w!("Sec-GPC"), w!("1"));
                }
                app::run(move |app| {
                    if let Some(t) = app.tab_mut(id) {
                        t.loading = true;
                        t.progress = 0.3;
                        t.scroll = 0.0;
                    }
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_ContentLoading(
            &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                app::run(move |app| {
                    if let Some(t) = app.tab_mut(id) {
                        t.progress = t.progress.max(0.6);
                    }
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        wv.cast::<ICoreWebView2_2>()?.add_DOMContentLoaded(
            &DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
                app::run(move |app| {
                    if let Some(t) = app.tab_mut(id) {
                        t.progress = t.progress.max(0.85);
                    }
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        let n = net.clone();
        wv.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |wv, args| {
                let (mut ok, mut status) =
                    (BOOL::default(), COREWEBVIEW2_WEB_ERROR_STATUS::default());
                if let Some(a) = &args {
                    let _ = a.IsSuccess(&mut ok);
                    let _ = a.WebErrorStatus(&mut status);
                }
                let ok = ok.as_bool();
                let upgraded = n.borrow_mut().upgraded.take();
                if let Some((_, http)) = upgraded.filter(|_| !ok && tls_failure(status)) {
                    log!("https failed with {}, falling back to http", status.0);
                    if let Some(host) = host_of(&http) {
                        PRIVACY.with(|p| p.borrow_mut().http_ok.insert(host));
                    }
                    app::run(move |app| {
                        load(app, id, &http);
                        if app.active == Some(id) {
                            ui::toast(app, "This site does not offer HTTPS");
                        }
                    });
                    return Ok(());
                }
                let url = wv.as_ref().map(web::source).unwrap_or_default();
                let title = wv
                    .as_ref()
                    .map(|w| web::take(|p| w.DocumentTitle(p)))
                    .unwrap_or_default();
                app::run(move |app| {
                    let private = match app.tab_mut(id) {
                        Some(t) => {
                            t.loading = false;
                            t.progress = 1.0;
                            t.private
                        }
                        None => return,
                    };
                    if ok && !private {
                        app.history().visit(&url, &title, app::now());
                        app.history_dirty = true;
                    }
                    if ok {
                        passwords::navigated(app, id);
                    }
                    if app.smoke.is_some() && app.active == Some(id) {
                        ui::smoke_loaded(app);
                    }
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |wv, _| {
                let url = wv.as_ref().map(web::source).unwrap_or_default();
                app::run(move |app| {
                    if let Some(t) = app.tab_mut(id) {
                        t.url = url;
                    }
                    app.session_changed();
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |wv, _| {
                let Some(wv) = wv else { return Ok(()) };
                let (mut back, mut fwd) = (BOOL::default(), BOOL::default());
                let _ = wv.CanGoBack(&mut back);
                let _ = wv.CanGoForward(&mut fwd);
                app::run(move |app| {
                    if let Some(t) = app.tab_mut(id) {
                        t.can_back = back.as_bool();
                        t.can_fwd = fwd.as_bool();
                    }
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |wv, _| {
                let Some(wv) = wv else { return Ok(()) };
                let title = web::take(|p| wv.DocumentTitle(p));
                app::run(move |app| {
                    let Some(t) = app.tab_mut(id) else { return };
                    t.title = title.clone();
                    let (url, private) = (t.url.clone(), t.private);
                    if !private && !title.is_empty() {
                        app.history().set_title(&url, &title);
                        app.history_dirty = true;
                    }
                    app.session_changed();
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let uri = web::take(|p| args.Uri(p));
                let mut user = BOOL::default();
                let _ = args.IsUserInitiated(&mut user);
                let deferral = args.GetDeferral()?;
                app::run(move |app| {
                    let private = app.tab(id).is_some_and(|t| t.private);
                    let new_id = app.next_id;
                    app.next_id += 1;
                    let mut tab = Tab::new(new_id, uri.clone(), private);
                    tab.title = uri;
                    tab.popup = Some((args, deferral));
                    let at = app
                        .tabs
                        .iter()
                        .position(|t| t.id == id)
                        .map_or(app.tabs.len(), |i| i + 1);
                    app.tabs.insert(at, tab);
                    if user.as_bool() {
                        app.select(new_id);
                    } else {
                        wake(app, new_id);
                    }
                    app::touch();
                });
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                app::run(move |app| app.close(id));
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |wv, _| {
                let Some(wv) = wv else { return Ok(()) };
                let mut full = BOOL::default();
                let _ = wv.ContainsFullScreenElement(&mut full);
                app::run(move |app| window::fullscreen(app, full.as_bool()));
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |wv, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut kind)?;
                log!("tab {id} process failed: {}", kind.0);
                if (kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE)
                    && let Some(wv) = wv
                {
                    let _ = wv.Reload();
                }
                Ok(())
            })),
            &mut token,
        )?;

        let n2 = net.clone();
        wv.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else { return Ok(()) };
                let json = web::take(|p| args.WebMessageAsJson(p));
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
                    return Ok(());
                };
                if v["t"] == "vault" {
                    let source = web::take(|p| args.Source(p));
                    app::run(move |app| passwords::on_page(app, id, &source, v));
                    return Ok(());
                }
                if v["t"] == "shield" {
                    let source = web::take(|p| args.Source(p));
                    if let Some(wv) = sender {
                        shield_generic(&wv, &n2, &source, &v);
                    }
                    return Ok(());
                }
                if v["t"] == "scroll" {
                    let r = v["r"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                    app::run(move |app| {
                        if let Some(t) = app.tab_mut(id) {
                            t.scroll = r;
                        }
                        if app.settings.progress_fill {
                            ui::post(app, &format!(r#"{{"t":"scroll","id":{id},"r":{r}}}"#));
                        }
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;

        if let Ok(w8) = wv.cast::<ICoreWebView2_8>() {
            w8.add_IsDocumentPlayingAudioChanged(
                &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |wv, _| {
                    let Some(w8) = wv.and_then(|w| w.cast::<ICoreWebView2_8>().ok()) else {
                        return Ok(());
                    };
                    let mut playing = BOOL::default();
                    let _ = w8.IsDocumentPlayingAudio(&mut playing);
                    app::run(move |app| {
                        if let Some(t) = app.tab_mut(id) {
                            t.audio = playing.as_bool();
                        }
                        app::touch();
                    });
                    Ok(())
                })),
                &mut token,
            )?;
        }

        if let Ok(w15) = wv.cast::<ICoreWebView2_15>() {
            w15.add_FaviconChanged(
                &FaviconChangedEventHandler::create(Box::new(move |wv, _| {
                    let Some(w15) = wv.and_then(|w| w.cast::<ICoreWebView2_15>().ok()) else {
                        return Ok(());
                    };
                    let handler =
                        GetFaviconCompletedHandler::create(Box::new(move |hr, stream| {
                            let Some(stream) = stream.filter(|_| hr.is_ok()) else {
                                return Ok(());
                            };
                            let bytes = web::read_stream(&stream)?;
                            if bytes.is_empty() {
                                return Ok(());
                            }
                            let hash = favicon_store(bytes);
                            app::run(move |app| {
                                if let Some(t) = app.tab_mut(id) {
                                    t.fav = Some(hash);
                                }
                                app.session_changed();
                                app::touch();
                            });
                            Ok(())
                        }));
                    let _ = w15.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &handler);
                    Ok(())
                })),
                &mut token,
            )?;
        }

        let env = env.clone();
        wv.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                filter(&env, &args, &net)
            })),
            &mut token,
        )?;
        match wv.cast::<ICoreWebView2_22>() {
            Ok(w22) => w22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?,
            Err(_) => {
                wv.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?
            }
        }
    }
    Ok(())
}

/// Shield and GPC for every subresource. Must answer synchronously.
fn filter(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    net: &Rc<RefCell<Net>>,
) -> Result<()> {
    let req = unsafe { args.Request()? };
    let uri = web::take(|p| unsafe { req.Uri(p) });
    if !(uri.starts_with("http://") || uri.starts_with("https://")) {
        return Ok(());
    }
    let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
    unsafe {
        let _ = args.ResourceContext(&mut ctx);
    }
    let method = web::take(|p| unsafe { req.Method(p) });
    let host = host_of(&uri).unwrap_or_default();
    let (top, page) = {
        let n = net.borrow();
        (n.top.clone(), n.page.clone())
    };
    let (verdict, gpc) = PRIVACY.with(|p| {
        let p = p.borrow();
        let on = p.level != Level::Off && !shield::paused(&top, &p.paused);
        // The top-level document is never blocked. NavigationStarting runs
        // for it and for each of its redirects before the request, so it is
        // the document whose URL is `page`. Same-site frames still get
        // checked by Standard; Lite never blocks first-party anyway.
        let main_doc = ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
            && (without_fragment(&uri) == without_fragment(&page)
                || p.standard.is_none() && domain::same_site(&host, &top));
        let verdict = if !on || main_doc {
            Verdict::Allow
        } else {
            match (&p.standard, p.level) {
                (Some(s), Level::Standard) => s.check(&uri, &page, kind_of(ctx), &method),
                // Lite, and Standard until its engine is ready.
                _ if p.lite.blocks(&host, &top) => Verdict::Block,
                _ => Verdict::Allow,
            }
        };
        (verdict, p.gpc)
    });
    match verdict {
        Verdict::Allow => {}
        Verdict::Block => {
            web::block(env, args);
            net.borrow_mut().blocked += 1;
            app::touch();
            return Ok(());
        }
        Verdict::Redirect(data) => {
            match standard::decode_data_url(&data) {
                Some((mime, body)) => web::respond(env, args, 200, &mime, &body),
                None => web::block(env, args),
            }
            net.borrow_mut().blocked += 1;
            app::touch();
            return Ok(());
        }
    }
    if gpc {
        unsafe {
            if let Ok(h) = req.Headers() {
                let _ = h.SetHeader(w!("Sec-GPC"), w!("1"));
            }
        }
    }
    Ok(())
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// The engine's name for a WebView2 resource context. Documents reaching
/// the engine are always frames: the top-level document never gets here.
fn kind_of(ctx: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> Kind {
    match ctx {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => Kind::Subdocument,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => Kind::Stylesheet,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => Kind::Image,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => Kind::Media,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => Kind::Font,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => Kind::Script,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => Kind::Xhr,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => Kind::Fetch,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => Kind::Ping,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => Kind::WebSocket,
        _ => Kind::Other,
    }
}

/// Swaps the tab's Shield page script for one made for `url`. Registration
/// is asynchronous but finishes long before the response arrives, so the
/// script is in place when the new document is created.
fn shield_navigation(wv: &ICoreWebView2, net: &Rc<RefCell<Net>>, url: &str, host: &str) {
    let (old, generation) = {
        let mut n = net.borrow_mut();
        n.shield_gen += 1;
        (n.shield_script.take(), n.shield_gen)
    };
    if let Some(id) = old {
        unsafe {
            let _ = wv.RemoveScriptToExecuteOnDocumentCreated(&web::hs(&id));
        }
    }
    let Some((js, exc)) = crate::shield::page_script(url, host) else {
        net.borrow_mut().shield_exc.clear();
        return;
    };
    net.borrow_mut().shield_exc = exc;
    let n = net.clone();
    let w = wv.clone();
    let handler =
        AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |r, id| {
            if r.is_err() {
                return Ok(());
            }
            let mut n = n.borrow_mut();
            if n.shield_gen == generation {
                n.shield_script = Some(id);
            } else {
                // A newer navigation started while this one registered.
                unsafe {
                    let _ = w.RemoveScriptToExecuteOnDocumentCreated(&web::hs(&id));
                }
            }
            Ok(())
        }));
    unsafe {
        let _ = wv.AddScriptToExecuteOnDocumentCreated(&web::hs(&js), &handler);
    }
}

/// Generic hiding: the page reported classes and ids, Void answers with the
/// generic rules for them. Only the current page's own messages count.
fn shield_generic(wv: &ICoreWebView2, net: &Rc<RefCell<Net>>, source: &str, v: &serde_json::Value) {
    let (top, exc) = {
        let n = net.borrow();
        (n.top.clone(), n.shield_exc.clone())
    };
    if host_of(source).as_deref() != Some(top.as_str()) {
        return;
    }
    let strings = |key: &str| -> Vec<String> {
        v[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .take(MAX_TOKENS)
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let sel = crate::shield::generic(&top, &strings("c"), &strings("i"), &exc);
    if sel.is_empty() {
        return;
    }
    let msg = serde_json::json!({ "t": "shield-css", "sel": sel });
    web::post_json(wv, &msg.to_string());
}

/// Favicons are stored once per content hash and served to the UI as
/// `void://ui/fav/<hash>`.
fn favicon_store(bytes: Vec<u8>) -> String {
    let digest = Sha256::digest(&bytes);
    let hash: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    let dir = paths::favicons();
    let file = dir.join(format!("{hash}.png"));
    if !file.exists() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&file, &bytes);
    }
    scheme::ASSETS.with(|a| a.borrow_mut().favs.insert(hash.clone(), bytes));
    hash
}

pub fn on_accelerator(args: &ICoreWebView2AcceleratorKeyPressedEventArgs) -> Result<()> {
    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
    let mut vk = 0u32;
    unsafe {
        args.KeyEventKind(&mut kind)?;
        args.VirtualKey(&mut vk)?;
    }
    let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
        || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
    if let Some(cmd) = app::keymap(vk, down) {
        unsafe {
            args.SetHandled(true)?;
        }
        app::run(move |app| app.command(cmd));
    }
    Ok(())
}
