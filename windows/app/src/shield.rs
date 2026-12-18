//! The Standard Shield level in the app: filter lists downloaded and cached
//! under `%LOCALAPPDATA%\Void\shield`, the compiled engine, the signed
//! scriptlet bundle, and the per-navigation page script.
//!
//! Lite covers the gap until the engine is ready. Nothing here runs at
//! startup: the cached engine loads on a worker a moment after the window is
//! up, and lists are refreshed in the background when they expire.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use void_core::shield::Level;
use void_core::shield::filters::{self, ListInfo};
use void_core::shield::standard::{self, Cosmetic, Source, Standard};
use void_core::update;

use crate::app::{self, App, PRIVACY};
use crate::log::log;
use crate::{info, net, paths};

pub const TIMER_SHIELD: usize = 8;

const TEMPLATE: &str = include_str!("shield.js");

/// The scriptlet bundle, built by CI from a pinned uBlock Origin release and
/// signed with the release key. See `.github/workflows/shield-data.yml`.
const RESOURCES_URL: &str =
    "https://github.com/FlinnZee/void-browser/releases/download/shield-data/resources.json";
const RESOURCES_MAX: usize = 4 << 20;
/// How often the bundle and lists without an `Expires` header are refreshed.
const DEFAULT_HOURS: u64 = 4 * 24;
/// After a failed download, wait this long before trying again.
const RETRY_SECS: u64 = 3 * 3600;

static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Meta {
    /// Void version and list ids the cached engine was built with.
    engine: String,
    lists: BTreeMap<String, ListMeta>,
    resources_fetched: u64,
    last_failure: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct ListMeta {
    fetched: u64,
    expires_hours: u64,
    source: String,
}

fn dir() -> PathBuf {
    paths::local().join("shield")
}

fn list_path(id: &str) -> PathBuf {
    dir().join("lists").join(format!("{id}.txt"))
}

fn read_meta() -> Meta {
    std::fs::read(dir().join("meta.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn write_meta(m: &Meta) {
    if let Ok(b) = serde_json::to_vec_pretty(m)
        && let Err(e) = write_file(&dir().join("meta.json"), &b)
    {
        log!("shield: cannot save meta: {e}");
    }
}

fn engine_key(catalog: &[ListInfo]) -> String {
    let ids: Vec<&str> = catalog.iter().map(|l| l.id.as_str()).collect();
    format!("{} {}", info::VERSION, ids.join(","))
}

/// The cached scriptlet bundle, if its signature checks out.
fn cached_resources() -> Option<Vec<u8>> {
    let body = std::fs::read(dir().join("resources.json")).ok()?;
    let sig = std::fs::read_to_string(dir().join("resources.json.minisig")).ok()?;
    standard::signed(update::PUBLIC_KEY, &body, &sig).then_some(body)
}

fn with_resources(mut s: Standard) -> Standard {
    if let Some(res) = cached_resources() {
        match s.use_resources(&res) {
            Ok(n) => log!("shield: {n} scriptlet and redirect resources"),
            Err(e) => log!("shield: bundle unreadable: {e}"),
        }
    }
    s
}

/// Builds the engine from the cached lists. `None` when a list is missing.
fn build_from_cache(catalog: &[ListInfo]) -> Option<Standard> {
    let mut sources = Vec::with_capacity(catalog.len());
    for l in catalog {
        let text = std::fs::read_to_string(list_path(&l.id)).ok()?;
        sources.push(Source {
            text,
            trusted: l.trusted,
        });
    }
    let t = std::time::Instant::now();
    let s = Standard::build(sources);
    log!("shield: engine built in {:?}", t.elapsed());
    let mut meta = read_meta();
    // The key only names a cache file that was actually written, so a
    // failed write can never pair the new key with an older engine.bin.
    meta.engine = match write_file(&dir().join("engine.bin"), &s.serialize()) {
        Ok(()) => engine_key(catalog),
        Err(e) => {
            log!("shield: cannot cache engine: {e}");
            String::new()
        }
    };
    write_meta(&meta);
    Some(s)
}

/// The cached engine, compiled or rebuilt from cached lists.
fn load() -> Option<Standard> {
    let catalog = filters::catalog();
    let meta = read_meta();
    if meta.engine == engine_key(&catalog)
        && let Ok(bytes) = std::fs::read(dir().join("engine.bin"))
        && let Some(s) = Standard::deserialize(&bytes)
    {
        log!("shield: cached engine loaded");
        return Some(with_resources(s));
    }
    build_from_cache(&catalog).map(with_resources)
}

fn stale(m: &ListMeta, now: u64) -> bool {
    let hours = if m.expires_hours == 0 {
        DEFAULT_HOURS
    } else {
        m.expires_hours
    };
    now.saturating_sub(m.fetched) >= hours * 3600
}

/// Does anything need downloading?
fn due(now: u64) -> bool {
    let meta = read_meta();
    if now.saturating_sub(meta.last_failure) < RETRY_SECS {
        return false;
    }
    let lists = filters::catalog()
        .iter()
        .any(|l| !list_path(&l.id).exists() || meta.lists.get(&l.id).is_none_or(|m| stale(m, now)));
    lists || now.saturating_sub(meta.resources_fetched) >= DEFAULT_HOURS * 3600
}

fn fetch_text(url: &str) -> Result<String, String> {
    let bytes = net::get_bytes(url, filters::MAX_LIST_BYTES)?;
    String::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())
}

/// Downloads what is stale. Returns a new engine when any list changed.
/// A list that fails keeps its cached copy.
fn refresh(now: u64) -> Option<Standard> {
    let catalog = filters::catalog();
    let mut meta = read_meta();
    let mut changed = false;
    let mut failed = false;
    for l in &catalog {
        let fresh =
            list_path(&l.id).exists() && meta.lists.get(&l.id).is_some_and(|m| !stale(m, now));
        if fresh {
            continue;
        }
        match filters::assemble(&l.urls, fetch_text) {
            Ok((text, source)) => {
                let expires_hours = filters::expires_hours(&text).unwrap_or(DEFAULT_HOURS);
                let old = std::fs::read(list_path(&l.id)).ok();
                if old.as_deref() != Some(text.as_bytes()) {
                    if let Err(e) = write_file(&list_path(&l.id), text.as_bytes()) {
                        log!("shield: cannot save {}: {e}", l.id);
                        failed = true;
                        continue;
                    }
                    changed = true;
                }
                log!("shield: {} updated ({} KB)", l.id, text.len() / 1024);
                meta.lists.insert(
                    l.id.clone(),
                    ListMeta {
                        fetched: now,
                        expires_hours,
                        source,
                    },
                );
            }
            Err(e) => {
                log!("shield: {} failed: {e}", l.id);
                failed = true;
            }
        }
    }

    if now.saturating_sub(meta.resources_fetched) >= DEFAULT_HOURS * 3600 {
        match fetch_resources() {
            Ok(new) => {
                meta.resources_fetched = now;
                changed |= new;
            }
            Err(e) => {
                log!("shield: scriptlet bundle failed: {e}");
                failed = true;
            }
        }
    }
    if failed {
        meta.last_failure = now;
    }
    // The engine is rebuilt before the new timestamps are saved, so a crash
    // in between leaves the lists due and they are fetched again.
    let engine = if changed {
        build_from_cache(&catalog).map(with_resources)
    } else {
        None
    };
    let engine_key = read_meta().engine;
    meta.engine = engine_key;
    write_meta(&meta);
    engine
}

/// Fetches the signed bundle. Only a verified copy is ever written to disk.
/// Returns whether it differs from the cached one.
fn fetch_resources() -> Result<bool, String> {
    let body = net::get_bytes(RESOURCES_URL, RESOURCES_MAX)?;
    let sig = net::get_bytes(&format!("{RESOURCES_URL}.minisig"), 4 * 1024)?;
    let sig = String::from_utf8(sig).map_err(|_| "signature is not text")?;
    if !standard::signed(update::PUBLIC_KEY, &body, &sig) {
        return Err("bad signature".into());
    }
    let same = std::fs::read(dir().join("resources.json")).ok().as_deref() == Some(&body[..]);
    // The body goes first and the signature last, and the signature is
    // rewritten even for an unchanged body, so a damaged or missing
    // signature file heals on the next download. A failure in between
    // leaves an unverifiable pair, which is ignored until then.
    if !same {
        write_file(&dir().join("resources.json"), &body)?;
    }
    write_file(&dir().join("resources.json.minisig"), sig.as_bytes())?;
    Ok(!same)
}

fn install(s: Standard) {
    PRIVACY.with(|p| p.borrow_mut().standard = Some(s));
}

/// Loads the cached engine on a worker, then refreshes lists if due.
/// Safe to call often; only one job runs at a time.
pub fn start(app: &mut App) {
    if app.smoke.is_some() || Level::from_id(&app.settings.shield) != Level::Standard {
        return;
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let loaded = PRIVACY.with(|p| p.borrow().standard.is_some());
    app::spawn(
        move || if loaded { None } else { load() },
        |app, s| {
            if let Some(s) = s {
                install(s);
            }
            BUSY.store(false, Ordering::SeqCst);
            update(app);
        },
    );
}

/// Hourly: download whatever expired.
pub fn update(app: &mut App) {
    if app.smoke.is_some() || Level::from_id(&app.settings.shield) != Level::Standard {
        return;
    }
    let now = app::now();
    if !due(now) || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    app::spawn(
        move || refresh(now),
        |app, s| {
            if let Some(s) = s {
                install(s);
                log!("shield: new engine in use");
            }
            BUSY.store(false, Ordering::SeqCst);
            // A start that found this refresh running skipped its load.
            if PRIVACY.with(|p| p.borrow().standard.is_none()) {
                start(app);
            }
        },
    );
}

/// The page script for a navigation to `url`, or `None` when Shield has
/// nothing to add there. Also returns the page's generic-hiding exceptions.
pub fn page_script(url: &str, host: &str) -> Option<(String, Vec<String>)> {
    PRIVACY.with(|p| {
        let p = p.borrow();
        if p.level != Level::Standard || void_core::shield::paused(host, &p.paused) {
            return None;
        }
        let s = p.standard.as_ref()?;
        let c: Cosmetic = s.cosmetic(url);
        if c.hide.is_empty() && c.proc.is_empty() && c.script.is_empty() && !c.generic {
            return None;
        }
        Some((c.render(TEMPLATE, host), c.exc))
    })
}

/// Generic rules for the classes and ids a page on `host` reported. Nothing
/// once Shield has left Standard or the site was paused after the page
/// loaded.
pub fn generic(host: &str, classes: &[String], ids: &[String], exc: &[String]) -> Vec<String> {
    PRIVACY.with(|p| {
        let p = p.borrow();
        if p.level != Level::Standard || void_core::shield::paused(host, &p.paused) {
            return Vec::new();
        }
        p.standard
            .as_ref()
            .map(|s| s.generic(classes, ids, exc))
            .unwrap_or_default()
    })
}
