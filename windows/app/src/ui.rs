use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, PostQuitMessage, SetTimer};
use windows::core::{Interface, w};

use void_core::address;
use void_core::shield;

use crate::app::{self, App, Cmd, Insets, TIMER_SMOKE};
use crate::log::log;
use crate::{info, install, page, passwords, scheme, updater, web, window};

pub struct View {
    pub ctl: ICoreWebView2Controller,
    pub wv: ICoreWebView2,
}

impl View {
    pub fn bounds(&self, rc: RECT) {
        unsafe {
            let _ = self.ctl.SetBounds(rc);
        }
    }

    pub fn visible(&self, on: bool) {
        unsafe {
            let _ = self.ctl.SetIsVisible(on);
        }
    }

    pub fn focus(&self) {
        unsafe {
            let _ = self
                .ctl
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    pub fn close(self) {
        unsafe {
            let _ = self.ctl.Close();
        }
    }
}

thread_local! {
    static SNAP_SEQ: Cell<u32> = const { Cell::new(0) };
}

pub fn create(app: &mut App) {
    let Some(env) = app.env.clone() else { return };
    let r = web::create_controller(&env, app.hwnd, false, move |res| {
        app::run(move |app| match res {
            Ok(ctl) => attach(app, ctl),
            Err(e) => {
                log!("ui controller failed: {e}");
                window::fatal(&format!("The interface could not start.\n\n{e}"));
            }
        });
    });
    if let Err(e) = r {
        log!("ui controller call failed: {e}");
    }
}

fn attach(app: &mut App, ctl: ICoreWebView2Controller) {
    let Some(env) = app.env.clone() else { return };
    let wv = match unsafe { ctl.CoreWebView2() } {
        Ok(w) => w,
        Err(e) => {
            log!("ui CoreWebView2 failed: {e}");
            return;
        }
    };
    if let Err(e) = configure(&env, &ctl, &wv) {
        log!("ui configure failed: {e}");
    }
    scheme::ASSETS.with(|a| a.borrow_mut().state = state(app).to_string());
    unsafe {
        let _ = wv.Navigate(w!("void://ui/"));
    }
    app.ui = Some(View { ctl, wv });
    app.layout();
    log!("ui view created");
}

fn configure(
    env: &ICoreWebView2Environment,
    ctl: &ICoreWebView2Controller,
    wv: &ICoreWebView2,
) -> windows::core::Result<()> {
    unsafe {
        if let Ok(c2) = ctl.cast::<ICoreWebView2Controller2>() {
            c2.SetDefaultBackgroundColor(web::BG)?;
        }
        let s = wv.Settings()?;
        s.SetAreDefaultContextMenusEnabled(false)?;
        s.SetIsStatusBarEnabled(false)?;
        s.SetIsZoomControlEnabled(false)?;
        s.SetAreDevToolsEnabled(std::env::var_os("VOID_DEV").is_some())?;
        s.SetAreDefaultScriptDialogsEnabled(false)?;
        if let Ok(s3) = s.cast::<ICoreWebView2Settings3>() {
            s3.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        if let Ok(s5) = s.cast::<ICoreWebView2Settings5>() {
            s5.SetIsPinchZoomEnabled(false)?;
        }
        if let Ok(s4) = s.cast::<ICoreWebView2Settings4>() {
            s4.SetIsPasswordAutosaveEnabled(false)?;
            s4.SetIsGeneralAutofillEnabled(false)?;
        }
        if let Ok(s6) = s.cast::<ICoreWebView2Settings6>() {
            s6.SetIsSwipeNavigationEnabled(false)?;
        }

        let mut token = 0i64;
        let env2 = env.clone();
        wv.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    scheme::serve(&env2, &args);
                }
                Ok(())
            })),
            &mut token,
        )?;
        wv.AddWebResourceRequestedFilter(w!("void://*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;

        wv.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let uri = web::take(|p| args.Uri(p));
                if !uri.starts_with("void://ui/") {
                    args.SetCancel(true)?;
                    if uri.starts_with("http") {
                        app::run(move |app| {
                            app.open(&uri, true, false);
                        });
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                args.SetHandled(true)?;
                let uri = web::take(|p| args.Uri(p));
                if uri.starts_with("https://") {
                    app::run(move |app| {
                        app.open(&uri, true, false);
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;

        wv.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let source = web::take(|p| args.Source(p));
                if !source.starts_with("void://ui/") {
                    return Ok(());
                }
                let json = web::take(|p| args.WebMessageAsJson(p));
                match serde_json::from_str::<Value>(&json) {
                    Ok(v) => app::run(move |app| on_message(app, v)),
                    Err(e) => log!("bad ui message: {e}"),
                }
                Ok(())
            })),
            &mut token,
        )?;

        ctl.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                page::on_accelerator(&args)
            })),
            &mut token,
        )?;

        wv.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(|wv, _| {
                log!("ui process failed, reloading");
                if let Some(wv) = wv {
                    let _ = wv.Reload();
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

pub fn post(app: &App, json: &str) {
    if let (Some(ui), true) = (&app.ui, app.ui_ready) {
        web::post_json(&ui.wv, json);
    }
}

fn send(app: &App, v: Value) {
    post(app, &v.to_string());
}

pub fn toast(app: &App, text: &str) {
    send(app, json!({ "t": "toast", "text": text }));
}

fn tab_json(t: &page::Tab, active: Option<u32>) -> Value {
    let net = t.net.borrow();
    json!({
        "id": t.id,
        "title": if t.title.is_empty() { t.url.as_str() } else { t.title.as_str() },
        "url": t.url,
        "host": t.host(),
        "fav": t.fav,
        "pinned": t.pinned,
        "private": t.private,
        "loading": t.loading,
        "progress": t.progress,
        "audio": t.audio,
        "muted": t.muted,
        "blocked": net.blocked,
        "life": t.life.id(),
        "scroll": t.scroll,
        "active": Some(t.id) == active,
    })
}

pub fn state(app: &App) -> Value {
    let tabs: Vec<Value> = app.tabs.iter().map(|t| tab_json(t, app.active)).collect();
    let nav = app.active_tab().map(|t| {
        let (lead, site, rest) = address::display_parts(&t.url);
        let host = t.host();
        json!({
            "url": t.url,
            "back": t.can_back,
            "fwd": t.can_fwd,
            "lead": lead,
            "site": site,
            "rest": rest,
            "secure": t.url.starts_with("https://"),
            "host": host,
            "paused": shield::paused(&host, &app.settings.paused),
            "blocked": t.net.borrow().blocked,
            "loading": t.loading,
            "private": t.private,
        })
    });
    let s = &app.settings;
    json!({
        "t": "state",
        "tabs": tabs,
        "active": app.active,
        "nav": nav,
        "settings": {
            "engine": s.engine,
            "layout": s.layout,
            "folded": s.folded,
            "theme": s.theme,
            "shield": s.shield,
            "paused": s.paused,
            "gpc": s.gpc,
            "cleanUrls": s.clean_urls,
            "httpsFirst": s.https_first,
            "suspendMinutes": s.suspend_minutes,
            "sleepMinutes": s.sleep_minutes,
            "progressFill": s.progress_fill,
            "updates": s.updates,
            "offerPasswords": s.offer_passwords,
            "saveTo": s.save_to,
            "neverSave": s.never_save,
            "bitwardenHello": s.bitwarden_hello,
        },
        "offer": passwords::offer_json(app),
        "app": {
            "name": info::APP_NAME,
            "version": info::VERSION,
            "credit": info::CREDIT,
            "copyright": info::COPYRIGHT,
            "repo": info::REPO,
            "engine": app.engine_version,
            "installed": app::installed(),
            "askInstall": !app::installed() && !s.install_asked && app.smoke.is_none(),
            "updateReady": app.update_ready,
            "updateNote": app.update_note,
            "max": window::maximized(app.hwnd),
            "closed": app.closed.len(),
        },
    })
}

pub fn push_state(app: &App) {
    if app.ui_ready {
        send(app, state(app));
    }
}

/// Captures the visible page as a JPEG so the UI can draw it while the real
/// view is hidden (windowed WebView2 views cannot be overlapped or animated).
fn capture(app: &mut App, then: impl FnOnce(&mut App, Option<String>) + 'static) {
    let wv = if app.frozen { None } else { app.active_wv() };
    let visible = app.active_tab().is_some_and(|t| t.ctl.is_some()) && !app.minimized;
    let stream = unsafe { CreateStreamOnHGlobal(Default::default(), true) }.ok();
    let (Some(wv), Some(stream), true) = (wv, stream, visible) else {
        then(app, None);
        return;
    };
    type Then = Box<dyn FnOnce(&mut App, Option<String>)>;
    let then: Rc<RefCell<Option<Then>>> = Rc::new(RefCell::new(Some(Box::new(then))));
    let later = then.clone();
    let s2 = stream.clone();
    let handler = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
        let url = hr
            .ok()
            .and_then(|_| web::read_stream(&s2).ok())
            .filter(|b| !b.is_empty())
            .map(|bytes| {
                let n = SNAP_SEQ.with(|s| {
                    s.set(s.get() + 1);
                    s.get()
                });
                scheme::ASSETS.with(|a| a.borrow_mut().snap = Some((n, bytes)));
                format!("void://ui/snap/{n}")
            });
        if let Some(f) = later.borrow_mut().take() {
            app::run(move |app| f(app, url));
        }
        Ok(())
    }));
    let r = unsafe {
        wv.CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG,
            &stream,
            &handler,
        )
    };
    if r.is_err()
        && let Some(f) = then.borrow_mut().take()
    {
        f(app, None);
    }
}

/// Opens an overlay (command bar, palette, settings) over a snapshot of the page.
pub fn open(app: &mut App, what: &str) {
    if !app.ui_ready || app.fullscreen.is_some() {
        return;
    }
    let was_frozen = app.frozen;
    let what = what.to_string();
    if let Some(ui) = &app.ui {
        ui.focus();
    }
    capture(app, move |app, snap| {
        app.frozen = true;
        let snap = if was_frozen {
            json!("keep")
        } else {
            json!(snap)
        };
        send(app, json!({ "t": "open", "what": what, "snap": snap }));
    });
}

/// Layout change (fold, vertical/horizontal) animated over a snapshot.
pub fn morph(app: &mut App) {
    if !app.ui_ready {
        app.insets = Insets::for_mode(&app.settings.layout, app.settings.folded);
        app.layout();
        return;
    }
    let was_frozen = app.frozen;
    capture(app, move |app, snap| {
        app.frozen = true;
        let snap = if was_frozen {
            json!("keep")
        } else {
            json!(snap)
        };
        send(
            app,
            json!({
                "t": "morph",
                "snap": snap,
                "layout": app.settings.layout,
                "folded": app.settings.folded,
            }),
        );
    });
}

fn insets(v: &Value) -> Option<Insets> {
    let i = &v["insets"];
    Some(Insets {
        l: i["l"].as_f64()?,
        t: i["t"].as_f64()?,
        r: i["r"].as_f64()?,
        b: i["b"].as_f64()?,
    })
}

fn id_of(v: &Value) -> Option<u32> {
    v["id"].as_u64().map(|n| n as u32)
}

fn set(app: &mut App, key: &str, v: &Value) {
    let s = &mut app.settings;
    match key {
        "engine" => s.engine = v.as_str().unwrap_or("google").into(),
        "theme" => {
            s.theme = v.as_str().unwrap_or("dark").into();
            let theme = s.theme.clone();
            for wv in app.tabs.iter().filter_map(|t| t.wv.as_ref()) {
                web::color_scheme(wv, &theme);
            }
        }
        "shield" => {
            if let Some(level) = v.as_str() {
                s.shield = shield::Level::from_id(level).id().into();
            }
        }
        "gpc" => s.gpc = v.as_bool().unwrap_or(true),
        "cleanUrls" => s.clean_urls = v.as_bool().unwrap_or(true),
        "httpsFirst" => s.https_first = v.as_bool().unwrap_or(true),
        "progressFill" => s.progress_fill = v.as_bool().unwrap_or(true),
        "updates" => s.updates = v.as_bool().unwrap_or(true),
        "suspendMinutes" => s.suspend_minutes = v.as_u64().unwrap_or(5).clamp(1, 240),
        "sleepMinutes" => s.sleep_minutes = v.as_u64().unwrap_or(30).clamp(5, 1440),
        "unpause" => {
            let host = v.as_str().unwrap_or_default().to_string();
            s.paused.retain(|h| *h != host);
        }
        "offerPasswords" => s.offer_passwords = v.as_bool().unwrap_or(true),
        "saveTo" => s.save_to = if v == "bitwarden" { "bitwarden" } else { "pc" }.into(),
        "unnever" => {
            let origin = v.as_str().unwrap_or_default().to_string();
            s.never_save.retain(|o| *o != origin);
        }
        "bitwardenHello" => {
            s.bitwarden_hello = v.as_bool().unwrap_or(true);
            app.save_settings();
            passwords::hello_changed(app);
            passwords::refresh(app);
            return;
        }
        _ => {
            log!("unknown setting {key}");
            return;
        }
    }
    app.save_settings();
}

fn on_message(app: &mut App, v: Value) {
    let t = v["t"].as_str().unwrap_or_default();
    match t {
        "ready" => {
            app.ui_ready = true;
            log!("ui ready");
            push_state(app);
            app.layout();
            if app.smoke.is_some() {
                smoke_arm(app);
            }
        }
        "hide" => app.sync_pages_visible(),
        "thaw" => {
            app.frozen = false;
            if let Some(i) = insets(&v) {
                app.insets = i;
            }
            app.layout();
            if let Some(id) = app.active {
                page::show(app, id);
            }
            scheme::ASSETS.with(|a| a.borrow_mut().snap = None);
            send(app, json!({ "t": "thawed" }));
        }
        "layout" => {
            if let Some(i) = insets(&v) {
                app.insets = i;
                app.layout();
            }
        }
        "nav" => {
            let input = v["input"].as_str().unwrap_or_default();
            let mode = v["mode"].as_str().unwrap_or("edit");
            let Some(url) = app.resolve(input) else {
                return;
            };
            if app.internal(&url) {
                return;
            }
            match mode {
                "edit" if app.active.is_some() => app.navigate_active(&url),
                "private" => {
                    app.open(&url, true, true);
                }
                _ => {
                    app.open(&url, true, false);
                }
            }
        }
        "switch" => {
            if let Some(id) = id_of(&v) {
                app.select(id);
            }
        }
        "close" => {
            if let Some(id) = id_of(&v) {
                app.close(id);
            }
        }
        "pin" => {
            if let Some(t) = id_of(&v).and_then(|id| app.tab_mut(id)) {
                t.pinned = !t.pinned;
                let tab = t.id;
                // Pinned tabs stay together at the top.
                app.tabs.sort_by_key(|t| !t.pinned);
                let _ = tab;
                app.session_changed();
                app::touch();
            }
        }
        "move" => {
            let (Some(id), Some(to)) = (id_of(&v), v["to"].as_u64()) else {
                return;
            };
            if let Some(from) = app.tabs.iter().position(|t| t.id == id) {
                let tab = app.tabs.remove(from);
                let to = (to as usize).min(app.tabs.len());
                app.tabs.insert(to, tab);
                app.session_changed();
                app::touch();
            }
        }
        "mute" => {
            if let Some(t) = id_of(&v).and_then(|id| app.tab_mut(id)) {
                t.muted = !t.muted;
                let muted = t.muted;
                if let Some(w8) = t.wv.as_ref().and_then(|w| w.cast::<ICoreWebView2_8>().ok()) {
                    unsafe {
                        let _ = w8.SetIsMuted(muted);
                    }
                }
                app::touch();
            }
        }
        "cmd" => {
            let cmd = match v["name"].as_str().unwrap_or_default() {
                "back" => Cmd::Back,
                "forward" => Cmd::Forward,
                "reload" => Cmd::Reload,
                "stop" => {
                    page::with_wv(app, |wv| unsafe { wv.Stop() });
                    return;
                }
                "new" => Cmd::NewTab,
                "edit" => Cmd::Focus,
                "private" => Cmd::Private,
                "palette" => Cmd::Palette,
                "settings" => Cmd::Settings,
                "fold" => Cmd::Fold,
                "layout" => Cmd::ToggleLayout,
                "reopen" => Cmd::Reopen,
                "duplicate" => Cmd::Duplicate,
                "pip" => Cmd::Pip,
                "downloads" => Cmd::Downloads,
                "passwords" => Cmd::Passwords,
                other => {
                    log!("unknown command {other}");
                    return;
                }
            };
            app.command(cmd);
        }
        "complete" => {
            let q = v["q"].as_str().unwrap_or_default().to_string();
            let seq = v["seq"].clone();
            let now = app::now();
            let items: Vec<Value> = app
                .history()
                .complete(&q, now, 6)
                .into_iter()
                .map(|e| json!({ "url": e.url, "title": e.title }))
                .collect();
            send(app, json!({ "t": "complete", "seq": seq, "items": items }));
        }
        "recent" => {
            let mut items: Vec<_> = app.history().entries().to_vec();
            items.sort_by_key(|e| std::cmp::Reverse(e.last));
            let items: Vec<Value> = items
                .into_iter()
                .take(30)
                .map(|e| json!({ "url": e.url, "title": e.title }))
                .collect();
            send(app, json!({ "t": "recent", "items": items }));
        }
        "set" => {
            let key = v["key"].as_str().unwrap_or_default().to_string();
            set(app, &key, &v["value"]);
            if key == "shield" {
                crate::shield::start(app);
            }
            app::touch();
        }
        "pause" => {
            let Some(host) = app.active_tab().map(|t| t.host()).filter(|h| !h.is_empty()) else {
                return;
            };
            let site = void_core::domain::site(&host);
            let s = &mut app.settings;
            let paused = if s.paused.contains(&site) {
                s.paused.retain(|p| *p != site);
                false
            } else {
                s.paused.push(site.clone());
                true
            };
            app.save_settings();
            toast(
                app,
                &format!("Shield {} on {site}", if paused { "paused" } else { "on" }),
            );
            page::with_wv(app, |wv| unsafe { wv.Reload() });
            app::touch();
        }
        "win" => window::control(
            app,
            v["op"].as_str().unwrap_or_default(),
            v["edge"].as_str(),
        ),
        "update" => match v["op"].as_str().unwrap_or_default() {
            "restart" => updater::restart_now(app),
            "check" => updater::check(app, true),
            _ => {}
        },
        "install" => {
            app.settings.install_asked = true;
            app.save_settings();
            install::install_from_app(app);
        }
        "portable" => {
            app.settings.install_asked = true;
            app.save_settings();
            app::touch();
        }
        "default" => install::open_default_apps(),
        "clearHistory" => {
            app.history().clear();
            app.history_dirty = true;
            app.save_history();
            toast(app, "History cleared");
        }
        "open" => {
            if let Some(url) = v["url"].as_str().filter(|u| u.starts_with("https://")) {
                app.open(url, true, false);
            }
        }
        "overlay" => {
            if v["what"] == "menu" {
                open(app, "menu");
            }
        }
        "pw" => passwords::on_ui(app, v),
        "smoke" => smoke_step(app),
        other => log!("unknown ui message {other}"),
    }
}

pub fn smoke_loaded(app: &mut App) {
    if let Some(s) = app.smoke.as_mut()
        && s.step == 0
    {
        s.step = 1;
        smoke_arm(app);
    }
}

fn smoke_arm(app: &App) {
    let ready = app.ui_ready && app.smoke.as_ref().is_some_and(|s| s.step >= 1);
    if ready {
        unsafe {
            SetTimer(Some(app.hwnd), TIMER_SMOKE, 1500, None);
        }
    }
}

/// CI smoke run: page loaded, then a few screenshots of the main states.
pub fn smoke_step(app: &mut App) {
    unsafe {
        let _ = KillTimer(Some(app.hwnd), TIMER_SMOKE);
    }
    let Some(s) = app.smoke.as_mut() else { return };
    let out = s.out.clone();
    let step = s.step;
    s.step += 1;
    let elapsed = s.started.elapsed().as_secs();
    log!("smoke step {step} at {elapsed}s");
    let shot = |name: &str| {
        let _ = std::fs::create_dir_all(&out);
        let ok = window::screenshot(app.hwnd, &out.join(name));
        log!("screenshot {name}: {ok}");
    };
    let hwnd = app.hwnd;
    let next = move |ms: u32| unsafe {
        SetTimer(Some(hwnd), TIMER_SMOKE, ms, None);
    };
    match step {
        1 => {
            shot("browser.bmp");
            app.command(Cmd::NewTab);
            send(app, json!({ "t": "smoke", "type": "void" }));
            next(1200);
        }
        2 => {
            shot("command.bmp");
            send(app, json!({ "t": "smoke", "close": true }));
            next(800);
        }
        3 => {
            app.command(Cmd::Settings);
            next(1200);
        }
        4 => {
            shot("settings.bmp");
            send(app, json!({ "t": "smoke", "close": true }));
            next(800);
        }
        5 => {
            app.command(Cmd::ToggleLayout);
            next(1500);
        }
        6 => {
            shot("horizontal.bmp");
            app.command(Cmd::ToggleLayout);
            next(800);
        }
        7 => {
            if !passwords::smoke_roundtrip() {
                fail(app, 4);
            }
            // A sign-in on a real page: the form script reports it and the
            // save offer appears once the next page loads.
            let form = "document.body.insertAdjacentHTML('beforeend','<form id=vf action=/ method=get><input type=email value=smoke@void.test><input type=password value=\"s3cret smoke\"><button>Sign in</button></form>');document.getElementById('vf').requestSubmit()";
            let params = json!({ "expression": form }).to_string();
            page::with_wv(app, |wv| {
                web::cdp(wv, "Runtime.evaluate", &params);
                Ok(())
            });
            next(3000);
        }
        8 => {
            shot("save-offer.bmp");
            if passwords::offer_json(app).is_null() {
                log!("smoke: no save offer");
                fail(app, 5);
            }
            passwords::offer_act(app, "save");
            if !passwords::smoke_has("https://example.com") {
                log!("smoke: offer did not save");
                fail(app, 6);
            }
            app.command(Cmd::Passwords);
            next(1500);
        }
        9 => {
            shot("passwords.bmp");
            passwords::smoke_forget("https://example.com", "smoke@void.test");
            send(app, json!({ "t": "smoke", "close": true }));
            next(800);
        }
        _ => {
            let healthy = app.tabs.iter().any(|t| t.wv.is_some());
            let code = app.smoke.as_ref().map_or(0, |s| s.code);
            log!("smoke done, healthy: {healthy}, code {code}");
            unsafe { PostQuitMessage(if !healthy { 3 } else { code }) };
        }
    }
}

fn fail(app: &mut App, code: i32) {
    if let Some(s) = app.smoke.as_mut()
        && s.code == 0
    {
        s.code = code;
    }
}
