//! Saved passwords: the offer to save after signing in, the account picker
//! on login forms, the Passwords panel, CSV import and export, and Bitwarden.
//!
//! Passwords stay in Credential Manager or, for Bitwarden, in memory while
//! the vault is unlocked. The UI view gets one only after Windows Hello, and
//! a page gets one only when the person picks an account on that page.

use std::time::Instant;

use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use void_core::bitwarden::client::{self, Account, Code, Device, Item, Pending, Session, Step};
use void_core::bitwarden::crypto;
use void_core::vault::{self, Login};

use crate::app::{self, App};
use crate::log::log;
use crate::net::Http;
use crate::{clipboard, credentials, dialog, hello, info, ui, web};

const ACCOUNT: &str = "bitwarden";
const ACCOUNT_KEY: &str = "bitwarden-key";
const FORMS: &str = include_str!("forms.js");
/// Bitwarden is synced again when the panel opens after this long.
const STALE: u64 = 5 * 60;

struct Offer {
    tab: u32,
    origin: String,
    username: String,
    password: String,
    update: bool,
    ready: bool,
    at: Instant,
}

impl Drop for Offer {
    fn drop(&mut self) {
        wipe(&mut self.password);
    }
}

fn wipe(s: &mut str) {
    // SAFETY: zero bytes are valid UTF-8.
    crypto::wipe(unsafe { s.as_bytes_mut() });
}

pub struct Passwords {
    /// Shared with the injected form script so a page cannot speak for it.
    nonce: String,
    offers: Vec<Offer>,
    account: Option<Account>,
    has_key: bool,
    session: Option<Box<Session>>,
    items: Vec<Item>,
    failed: usize,
    synced: u64,
    busy: Option<&'static str>,
    pending: Option<Box<Pending>>,
    step: Value,
    error: String,
    last_import: Option<std::path::PathBuf>,
    /// A page asked to unlock Bitwarden: (tab, origin, address) to answer
    /// once the vault is open.
    asked: Option<(u32, String, String)>,
}

impl Passwords {
    pub fn new() -> Passwords {
        let nonce = crypto::random(16)
            .unwrap_or_default()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let account =
            credentials::read_secret(ACCOUNT).and_then(|b| serde_json::from_slice(&b).ok());
        Passwords {
            nonce,
            offers: Vec::new(),
            account,
            has_key: credentials::read_secret(ACCOUNT_KEY).is_some(),
            session: None,
            items: Vec::new(),
            failed: 0,
            synced: 0,
            busy: None,
            pending: None,
            step: Value::Null,
            error: String::new(),
            last_import: None,
            asked: None,
        }
    }

    pub fn script(&self) -> String {
        FORMS.replace("__KEY__", &self.nonce)
    }

    pub fn forget_tab(&mut self, tab: u32) {
        self.offers.retain(|o| o.tab != tab);
    }
}

fn host_of(origin: &str) -> String {
    url::Url::parse(origin)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_else(|| origin.to_string())
}

fn device(app: &mut App) -> Device {
    if app.settings.device_id.is_empty() {
        app.settings.device_id = client::new_device_id();
        app.save_settings();
    }
    Device {
        id: app.settings.device_id.clone(),
        name: info::APP_NAME.into(),
        version: info::VERSION.into(),
    }
}

fn send(app: &App, v: Value) {
    ui::post(app, &v.to_string());
}

/// The offer bar for the active tab, for the UI state.
pub fn offer_json(app: &App) -> Value {
    let Some(tab) = app.active else {
        return Value::Null;
    };
    match app.pw.offers.iter().find(|o| o.tab == tab && o.ready) {
        Some(o) => json!({
            "host": host_of(&o.origin),
            "username": o.username,
            "update": o.update,
            "bitwarden": app.settings.save_to == "bitwarden" && app.pw.session.is_some(),
        }),
        None => Value::Null,
    }
}

fn bw_json(app: &App) -> Value {
    let p = &app.pw;
    let state = if p.busy.is_some() {
        "busy"
    } else if p.session.is_some() {
        "open"
    } else if p.pending.is_some() {
        "step"
    } else if p.account.is_some() {
        "locked"
    } else {
        "out"
    };
    json!({
        "state": state,
        "busy": p.busy,
        "email": p.account.as_ref().map(|a| a.email.as_str()),
        "server": p.account.as_ref().map(|a| a.server.as_str()),
        "count": p.items.len(),
        "failed": p.failed,
        "synced": p.synced,
        "error": p.error,
        "step": p.step,
        "hello": app.settings.bitwarden_hello && p.has_key,
    })
}

fn first_web_uri(item: &Item) -> Option<&str> {
    item.uris
        .iter()
        .map(|(u, _)| u.as_str())
        .find(|u| vault::origin(u).is_some())
}

fn list_json(app: &App) -> Value {
    let mut items: Vec<Value> = credentials::list()
        .into_iter()
        .map(|s| {
            let l = &s.login;
            json!({
                "id": format!("l:{}|{}", l.origin, l.username),
                "origin": l.origin,
                "host": host_of(&l.origin),
                "username": l.username,
                "note": l.note,
                "source": "pc",
                "modified": s.modified,
            })
        })
        .collect();
    for it in &app.pw.items {
        let origin = first_web_uri(it).and_then(vault::origin);
        items.push(json!({
            "id": format!("b:{}", it.id),
            "origin": origin,
            "host": origin.as_deref().map(host_of).unwrap_or_else(|| it.name.clone()),
            "name": it.name,
            "username": it.username,
            "source": if it.org { "org" } else { "bitwarden" },
            "reprompt": it.reprompt,
        }));
    }
    json!({ "t": "pw", "op": "list", "items": items, "bw": bw_json(app) })
}

pub fn refresh(app: &App) {
    send(app, list_json(app));
}

/// Username and password behind a list id.
fn secret_of(app: &App, id: &str) -> Option<(String, String)> {
    if let Some(key) = id.strip_prefix("l:") {
        let (origin, username) = key.split_once('|')?;
        return credentials::list()
            .into_iter()
            .find(|s| s.login.origin == origin && s.login.username == username)
            .map(|s| (s.login.username.clone(), s.login.password.clone()));
    }
    let id = id.strip_prefix("b:")?;
    app.pw
        .items
        .iter()
        .find(|i| i.id == id)
        .map(|i| (i.username.clone(), i.password.clone()))
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

/// Messages from the Passwords panel.
pub fn on_ui(app: &mut App, v: Value) {
    let op = v["op"].as_str().unwrap_or_default();
    match op {
        "list" => {
            refresh(app);
            if app.pw.session.is_some() && app::now().saturating_sub(app.pw.synced) > STALE {
                sync(app);
            }
        }
        "reveal" => {
            let id = text(&v, "id");
            hello::verify(app, "Show a saved password", move |app, ok| {
                if ok && let Some((_, mut password)) = secret_of(app, &id) {
                    send(
                        app,
                        json!({ "t": "pw", "op": "secret", "id": id, "password": password }),
                    );
                    wipe(&mut password);
                }
            });
        }
        "copy" => {
            let id = text(&v, "id");
            if v["what"] == "username" {
                if let Some((user, _)) = secret_of(app, &id) {
                    clipboard::copy(app.hwnd, &user, false);
                    ui::toast(app, "Username copied");
                }
                return;
            }
            hello::verify(app, "Copy a saved password", move |app, ok| {
                if ok && let Some((_, mut password)) = secret_of(app, &id) {
                    if clipboard::copy(app.hwnd, &password, true) {
                        ui::toast(
                            app,
                            &format!(
                                "Password copied. It clears in {} seconds.",
                                clipboard::CLEAR_SECONDS
                            ),
                        );
                    }
                    wipe(&mut password);
                }
            });
        }
        "save" => save_from_panel(app, &v),
        "delete" => {
            if let Some((origin, username)) = text(&v, "id")
                .strip_prefix("l:")
                .and_then(|k| k.split_once('|'))
            {
                match credentials::remove(origin, username) {
                    Ok(()) => ui::toast(app, "Password deleted"),
                    Err(e) => ui::toast(app, &format!("Could not delete: {e}")),
                }
            }
            refresh(app);
        }
        "import" => import(app),
        "shred" => {
            if let Some(p) = app.pw.last_import.take() {
                match std::fs::remove_file(&p) {
                    Ok(()) => ui::toast(app, "File deleted"),
                    Err(e) => ui::toast(app, &format!("Could not delete the file: {e}")),
                }
            }
        }
        "export" => export(app),
        "offer" => offer_act(app, v["act"].as_str().unwrap_or_default()),
        "bw-signin" => {
            let (server, email) = (text(&v, "server"), text(&v, "email"));
            let password = text(&v, "password");
            sign_in(app, server, email, password);
        }
        "bw-code" => {
            let token = text(&v, "code");
            let code = match v["provider"].as_u64() {
                Some(p) => Code::TwoFactor {
                    provider: p as u32,
                    token,
                },
                None => Code::NewDevice(token),
            };
            verify_code(app, code);
        }
        "bw-email" => send_email(app),
        "bw-cancel" => {
            app.pw.pending = None;
            app.pw.step = Value::Null;
            app.pw.error.clear();
            refresh(app);
        }
        "bw-unlock" => unlock(app, v["password"].as_str().map(str::to_string)),
        "bw-sync" => sync(app),
        "bw-lock" => {
            lock(app);
            refresh(app);
        }
        "bw-signout" => {
            sign_out(app);
            refresh(app);
        }
        other => log!("unknown passwords message {other}"),
    }
}

fn save_from_panel(app: &mut App, v: &Value) {
    let Some(origin) = vault::origin(&text(v, "origin")) else {
        ui::toast(app, "Enter a website address, like https://example.com");
        return;
    };
    let username = text(v, "username");
    let mut password = text(v, "password");
    let was = text(v, "was");
    let old = was.strip_prefix("l:").and_then(|k| k.split_once('|'));
    if password.is_empty() {
        match old.and_then(|_| secret_of(app, &was)) {
            Some((_, p)) => password = p,
            None => {
                ui::toast(app, "Enter a password");
                return;
            }
        }
    }
    let note = text(v, "note");
    let login = Login {
        origin,
        username,
        password,
        note,
    };
    match credentials::save(&login) {
        Ok(()) => {
            if let Some((o, u)) = old
                && (o != login.origin || u != login.username)
            {
                let _ = credentials::remove(o, u);
            }
            ui::toast(app, "Password saved");
        }
        Err(e) => ui::toast(app, &format!("Could not save: {e}")),
    }
    refresh(app);
}

fn import(app: &mut App) {
    let hwnd = app.hwnd;
    app::later(move || {
        let filters = [
            ("Passwords (CSV or Bitwarden JSON)", "*.csv;*.json"),
            ("All files", "*.*"),
        ];
        if let Some(path) = dialog::open(hwnd, "Import passwords", &filters) {
            app::run(move |app| import_file(app, path));
        }
    });
}

fn import_file(app: &mut App, path: std::path::PathBuf) {
    send(app, json!({ "t": "pw", "op": "importing" }));
    let file = path.clone();
    app::spawn(
        move || -> Result<(usize, usize, &'static str), String> {
            let meta = std::fs::metadata(&file).map_err(|e| e.to_string())?;
            if meta.len() > 32 << 20 {
                return Err("That file is too large to be a password export.".into());
            }
            let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
            let parsed = vault::parse_import(&String::from_utf8_lossy(&bytes))?;
            let mut saved = 0;
            let mut skipped = parsed.skipped;
            for l in &parsed.logins {
                match credentials::save(l) {
                    Ok(()) => saved += 1,
                    Err(_) => skipped += 1,
                }
            }
            Ok((saved, skipped, parsed.format))
        },
        move |app, r| {
            match r {
                Ok((saved, skipped, format)) => {
                    app.pw.last_import = Some(path);
                    send(
                        app,
                        json!({ "t": "pw", "op": "imported", "saved": saved, "skipped": skipped, "format": format }),
                    );
                }
                Err(e) => ui::toast(app, &format!("Import failed: {e}")),
            }
            refresh(app);
        },
    );
}

fn export(app: &mut App) {
    hello::verify(app, "Export saved passwords", |app, ok| {
        if !ok {
            return;
        }
        let hwnd = app.hwnd;
        app::later(move || {
            let filters = [("CSV file", "*.csv")];
            if let Some(path) = dialog::save(
                hwnd,
                "Export passwords",
                "void-passwords.csv",
                "csv",
                &filters,
            ) {
                app::run(move |app| export_file(app, &path));
            }
        });
    });
}

fn export_file(app: &mut App, path: &std::path::Path) {
    let logins: Vec<Login> = credentials::list().into_iter().map(|s| s.login).collect();
    let mut csv = vault::export_csv(&logins);
    let r = std::fs::write(path, csv.as_bytes());
    wipe(&mut csv);
    match r {
        Ok(()) => ui::toast(
            app,
            &format!(
                "Exported {} passwords. Keep the file somewhere safe and delete it when done.",
                logins.len()
            ),
        ),
        Err(e) => ui::toast(app, &format!("Export failed: {e}")),
    }
}

/// Messages from the form script in a page. `source` is the page's address
/// as WebView2 reports it, never what the page claims.
pub fn on_page(app: &mut App, tab: u32, source: &str, v: Value) {
    if v["k"].as_str() != Some(app.pw.nonce.as_str()) {
        return;
    }
    let Some(origin) = vault::origin(source) else {
        return;
    };
    match v["op"].as_str().unwrap_or_default() {
        "query" => answer(app, tab, &origin, source),
        "fill" => fill(app, tab, &origin, source, &text(&v, "key")),
        "submit" => {
            let (username, password) = (text(&v, "u"), text(&v, "p"));
            submitted(app, tab, origin, username, password, v["gone"] == true);
        }
        "manage" => ui::open(app, "passwords"),
        "unlock" => {
            app.pw.asked = Some((tab, origin, source.to_string()));
            if app.pw.has_key && app.settings.bitwarden_hello {
                unlock(app, None);
            } else {
                ui::open(app, "passwords");
            }
        }
        _ => {}
    }
}

fn tab_view(app: &App, tab: u32, origin: &str) -> Option<ICoreWebView2> {
    let wv = app.tab(tab)?.wv.clone()?;
    // The page may have moved on since it asked.
    (vault::origin(&web::source(&wv)).as_deref() == Some(origin)).then_some(wv)
}

fn answer(app: &App, tab: u32, origin: &str, page: &str) {
    let Some(wv) = tab_view(app, tab, origin) else {
        return;
    };
    let mut items: Vec<Value> = credentials::list()
        .into_iter()
        .filter(|s| s.login.origin == origin)
        .map(|s| json!({ "key": format!("l:{}|{}", s.login.origin, s.login.username), "u": s.login.username, "s": "This PC" }))
        .collect();
    for it in &app.pw.items {
        if !it.password.is_empty()
            && it
                .uris
                .iter()
                .any(|(u, rule)| vault::bitwarden_matches(u, *rule, page))
        {
            let u = if it.username.is_empty() {
                &it.name
            } else {
                &it.username
            };
            items.push(json!({ "key": format!("b:{}", it.id), "u": u, "s": "Bitwarden" }));
        }
    }
    let locked = app.pw.account.is_some() && app.pw.session.is_none();
    web::post_json(
        &wv,
        &json!({ "t": "vault-list", "items": items, "locked": locked }).to_string(),
    );
}

fn fill(app: &mut App, tab: u32, origin: &str, page: &str, key: &str) {
    let allowed = if let Some(k) = key.strip_prefix("l:") {
        k.split_once('|').is_some_and(|(o, _)| o == origin)
    } else if let Some(id) = key.strip_prefix("b:") {
        app.pw.items.iter().any(|i| {
            i.id == id
                && i.uris
                    .iter()
                    .any(|(u, r)| vault::bitwarden_matches(u, *r, page))
        })
    } else {
        false
    };
    if !allowed {
        return;
    }
    let reprompt = key
        .strip_prefix("b:")
        .is_some_and(|id| app.pw.items.iter().any(|i| i.id == id && i.reprompt));
    let (key, origin) = (key.to_string(), origin.to_string());
    let deliver = move |app: &mut App, ok: bool| {
        if !ok {
            return;
        }
        let (Some(wv), Some((user, mut password))) =
            (tab_view(app, tab, &origin), secret_of(app, &key))
        else {
            return;
        };
        web::post_json(
            &wv,
            &json!({ "t": "vault-fill", "u": user, "p": password }).to_string(),
        );
        wipe(&mut password);
    };
    if reprompt {
        hello::verify(app, "Fill a protected login", deliver);
    } else {
        deliver(app, true);
    }
}

fn submitted(
    app: &mut App,
    tab: u32,
    origin: String,
    username: String,
    mut password: String,
    gone: bool,
) {
    let private = app.tab(tab).is_none_or(|t| t.private);
    let s = &app.settings;
    if private || !s.offer_passwords || password.is_empty() || s.never_save.contains(&origin) {
        wipe(&mut password);
        return;
    }
    let mut update = false;
    if let Some(saved) = credentials::list()
        .into_iter()
        .find(|s| s.login.origin == origin && s.login.username == username)
    {
        if saved.login.password == password {
            wipe(&mut password);
            return;
        }
        update = true;
    }
    let known = app.pw.items.iter().any(|i| {
        i.username == username
            && i.password == password
            && i.uris
                .iter()
                .any(|(u, _)| vault::origin(u).as_deref() == Some(&origin))
    });
    if known {
        wipe(&mut password);
        return;
    }
    app.pw
        .offers
        .retain(|o| o.tab != tab && o.at.elapsed().as_secs() < 600);
    app.pw.offers.push(Offer {
        tab,
        origin,
        username,
        password,
        update,
        ready: gone,
        at: Instant::now(),
    });
    if gone {
        app::touch();
    }
}

/// A page in `tab` finished loading: a pending sign-in went through.
pub fn navigated(app: &mut App, tab: u32) {
    if let Some(o) = app.pw.offers.iter_mut().find(|o| o.tab == tab && !o.ready)
        && o.at.elapsed().as_secs() < 60
    {
        o.ready = true;
        app::touch();
    }
}

pub fn offer_act(app: &mut App, act: &str) {
    let Some(tab) = app.active else { return };
    let Some(i) = app.pw.offers.iter().position(|o| o.tab == tab && o.ready) else {
        return;
    };
    let offer = app.pw.offers.remove(i);
    match act {
        "save" => {
            if app.settings.save_to == "bitwarden" && app.pw.session.is_some() {
                save_to_bitwarden(app, &offer);
            } else {
                let login = Login {
                    origin: offer.origin.clone(),
                    username: offer.username.clone(),
                    password: offer.password.clone(),
                    note: String::new(),
                };
                match credentials::save(&login) {
                    Ok(()) => ui::toast(
                        app,
                        if offer.update {
                            "Password updated"
                        } else {
                            "Password saved"
                        },
                    ),
                    Err(e) => ui::toast(app, &format!("Could not save: {e}")),
                }
                let Login { mut password, .. } = login;
                wipe(&mut password);
            }
        }
        "never" => {
            app.settings.never_save.push(offer.origin.clone());
            app.save_settings();
            ui::toast(
                app,
                &format!(
                    "Void won't offer to save passwords on {}",
                    host_of(&offer.origin)
                ),
            );
        }
        _ => {}
    }
    app::touch();
}

fn save_to_bitwarden(app: &mut App, offer: &Offer) {
    let Some(mut s) = app.pw.session.take() else {
        return;
    };
    let dev = device(app);
    let (name, uri) = (host_of(&offer.origin), offer.origin.clone());
    let (user, pass) = (offer.username.clone(), offer.password.clone());
    app.pw.busy = Some("Saving");
    app::spawn(
        move || {
            let mut pass = pass;
            let r = client::create(&Http, &dev, &mut s, &name, &uri, &user, &pass);
            wipe(&mut pass);
            (s, r)
        },
        |app, (s, r)| {
            app.pw.busy = None;
            keep_account(app, &s.account);
            app.pw.session = Some(s);
            match r {
                Ok(item) => {
                    app.pw.items.push(item);
                    ui::toast(app, "Saved to Bitwarden");
                }
                Err(e) => fail(app, e),
            }
            refresh(app);
        },
    );
}

fn keep_account(app: &mut App, account: &Account) {
    let same = app.pw.account.as_ref().is_some_and(|a| {
        a.refresh_token == account.refresh_token
            && a.remember == account.remember
            && a.user_id == account.user_id
    });
    if !same {
        if let Ok(bytes) = serde_json::to_vec(account)
            && let Err(e) = credentials::write_secret(ACCOUNT, &account.email, &bytes)
        {
            log!("could not keep the bitwarden account: {e}");
        }
        app.pw.account = Some(account.clone());
    }
}

fn fail(app: &mut App, e: String) {
    if e.contains("signed this device out") {
        sign_out(app);
    }
    app.pw.error = e;
}

fn sign_in(app: &mut App, server: String, email: String, password: String) {
    if app.pw.busy.is_some() {
        return;
    }
    if let Err(e) = client::endpoints(&server) {
        app.pw.error = e;
        refresh(app);
        return;
    }
    let dev = device(app);
    let remember = app
        .pw
        .account
        .as_ref()
        .filter(|a| a.email.eq_ignore_ascii_case(email.trim()))
        .and_then(|a| a.remember.clone());
    app.pw.busy = Some("Signing in");
    app.pw.error.clear();
    refresh(app);
    app::spawn(
        move || {
            let mut password = password;
            let r = client::start(&Http, &dev, &server, &email, &password, remember.as_deref());
            wipe(&mut password);
            r
        },
        |app, r| {
            app.pw.busy = None;
            match r {
                Ok((step, pending)) => on_step(app, step, Box::new(pending)),
                Err(e) => fail(app, e),
            }
            refresh(app);
        },
    );
}

fn on_step(app: &mut App, step: Step, pending: Box<Pending>) {
    match step {
        Step::Done(session) => {
            app.pw.pending = None;
            app.pw.step = Value::Null;
            opened(app, session);
        }
        Step::TwoFactor(providers) => {
            app.pw.step = json!({ "kind": "code", "providers": providers });
            app.pw.pending = Some(pending);
        }
        Step::NewDevice => {
            app.pw.step = json!({ "kind": "device" });
            app.pw.pending = Some(pending);
        }
    }
}

fn verify_code(app: &mut App, code: Code) {
    let Some(mut pending) = app.pw.pending.take() else {
        return;
    };
    let dev = device(app);
    app.pw.busy = Some("Checking the code");
    app.pw.error.clear();
    refresh(app);
    app::spawn(
        move || {
            let r = client::finish(&Http, &dev, &mut pending, code);
            (r, pending)
        },
        |app, (r, pending)| {
            app.pw.busy = None;
            match r {
                Ok(step) => on_step(app, step, pending),
                Err(e) => {
                    app.pw.pending = Some(pending);
                    fail(app, e);
                }
            }
            refresh(app);
        },
    );
}

fn send_email(app: &mut App) {
    let Some(pending) = app.pw.pending.take() else {
        return;
    };
    let dev = device(app);
    app.pw.busy = Some("Sending the code");
    refresh(app);
    app::spawn(
        move || {
            let r = client::send_email_code(&Http, &dev, &pending);
            (r, pending)
        },
        |app, (r, pending)| {
            app.pw.busy = None;
            app.pw.pending = Some(pending);
            match r {
                Ok(()) => ui::toast(app, "Code sent. Check your email."),
                Err(e) => fail(app, e),
            }
            refresh(app);
        },
    );
}

/// A session is open: keep what is needed to come back, then sync.
fn opened(app: &mut App, session: Box<Session>) {
    keep_account(app, &session.account);
    if app.settings.bitwarden_hello {
        let mut key = session.user_key_bytes();
        app.pw.has_key =
            credentials::write_secret(ACCOUNT_KEY, &session.account.email, &key).is_ok();
        crypto::wipe(&mut key);
    }
    app.pw.error.clear();
    app.pw.session = Some(session);
    sync(app);
}

fn unlock(app: &mut App, password: Option<String>) {
    if app.pw.busy.is_some() || app.pw.session.is_some() {
        return;
    }
    let Some(account) = app.pw.account.clone() else {
        return;
    };
    match password {
        Some(password) => {
            app.pw.busy = Some("Unlocking");
            app.pw.error.clear();
            refresh(app);
            app::spawn(
                move || {
                    let mut password = password;
                    let r = client::unlock(&account, &password);
                    wipe(&mut password);
                    r
                },
                |app, r| {
                    app.pw.busy = None;
                    match r {
                        Ok(s) => opened(app, Box::new(s)),
                        Err(e) => app.pw.error = e,
                    }
                    refresh(app);
                },
            );
        }
        None => hello::verify(app, "Unlock Bitwarden", move |app, ok| {
            if !ok {
                return;
            }
            let Some(mut key) = credentials::read_secret(ACCOUNT_KEY) else {
                app.pw.has_key = false;
                refresh(app);
                return;
            };
            let r = client::unlock_with_key(&account, &key);
            crypto::wipe(&mut key);
            match r {
                Ok(s) => opened(app, Box::new(s)),
                Err(e) => {
                    app.pw.error = e;
                    refresh(app);
                }
            }
        }),
    }
}

fn sync(app: &mut App) {
    if app.pw.busy.is_some() {
        return;
    }
    let Some(mut s) = app.pw.session.take() else {
        return;
    };
    let dev = device(app);
    app.pw.busy = Some("Syncing");
    refresh(app);
    app::spawn(
        move || {
            let r = client::sync(&Http, &dev, &mut s);
            (s, r)
        },
        |app, (s, r)| {
            app.pw.busy = None;
            keep_account(app, &s.account);
            app.pw.session = Some(s);
            match r {
                Ok((items, failed)) => {
                    app.pw.items = items;
                    app.pw.failed = failed;
                    app.pw.synced = app::now();
                    app.pw.error.clear();
                    if let Some((tab, origin, page)) = app.pw.asked.take() {
                        answer(app, tab, &origin, &page);
                    }
                }
                Err(e) => fail(app, e),
            }
            refresh(app);
        },
    );
}

fn lock(app: &mut App) {
    app.pw.session = None;
    app.pw.items.clear();
    app.pw.failed = 0;
    hello::forget();
}

fn sign_out(app: &mut App) {
    lock(app);
    app.pw.account = None;
    app.pw.pending = None;
    app.pw.step = Value::Null;
    app.pw.has_key = false;
    forget_account();
}

/// Removes the stored Bitwarden session and Hello unlock key.
pub fn forget_account() {
    let _ = credentials::delete_secret(ACCOUNT);
    let _ = credentials::delete_secret(ACCOUNT_KEY);
}

/// The "Unlock with Windows Hello" setting changed.
pub fn hello_changed(app: &mut App) {
    if !app.settings.bitwarden_hello {
        let _ = credentials::delete_secret(ACCOUNT_KEY);
        app.pw.has_key = false;
    } else if let Some(s) = &app.pw.session {
        let mut key = s.user_key_bytes();
        app.pw.has_key = credentials::write_secret(ACCOUNT_KEY, &s.account.email, &key).is_ok();
        crypto::wipe(&mut key);
    }
}

/// Smoke test: a save and delete through Credential Manager.
pub fn smoke_roundtrip() -> bool {
    let login = Login {
        origin: "https://smoke.void.test".into(),
        username: "smoke".into(),
        password: "p4ss w0rd ü".into(),
        note: "note".into(),
    };
    let saved = credentials::save(&login).is_ok();
    let found = credentials::list().into_iter().any(|s| {
        s.login.origin == login.origin
            && s.login.password == login.password
            && s.login.note == "note"
    });
    let removed = credentials::remove(&login.origin, &login.username).is_ok();
    let gone = !credentials::list()
        .into_iter()
        .any(|s| s.login.origin == login.origin);
    log!("vault smoke: saved {saved}, found {found}, removed {removed}, gone {gone}");
    saved && found && removed && gone
}

pub fn smoke_has(origin: &str) -> bool {
    credentials::list()
        .into_iter()
        .any(|s| s.login.origin == origin)
}

pub fn smoke_forget(origin: &str, username: &str) {
    let _ = credentials::remove(origin, username);
}
