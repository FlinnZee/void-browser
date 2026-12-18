use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Interface;

use void_core::address::{self, Engine};
use void_core::clean::Cleaner;
use void_core::history::History;
use void_core::shield::standard::Standard;
use void_core::shield::{Level, Lite};

use crate::log::log;
use crate::page::{self, Life, Tab};
use crate::passwords::Passwords;
use crate::store::{self, SavedTab, Session, Settings};
use crate::{clipboard, info, install, instance, paths, shield, ui, updater, web, window};

pub const WM_FLUSH: u32 = WM_APP + 1;
pub const WM_DRAIN: u32 = WM_APP + 2;
pub const WM_UPDATE: u32 = WM_APP + 3;
pub const WM_PRESSURE: u32 = WM_APP + 4;
pub const WM_TASK: u32 = WM_APP + 5;
pub const WM_LATER: u32 = WM_APP + 6;

pub const TIMER_SESSION: usize = 1;
pub const TIMER_LIFECYCLE: usize = 2;
pub const TIMER_UPDATE: usize = 3;
pub const TIMER_SMOKE: usize = 4;
pub const TIMER_HISTORY: usize = 5;
pub const TIMER_CLIPBOARD: usize = 7;

/// Page-area margins in CSS pixels, reported by the UI view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Insets {
    pub l: f64,
    pub t: f64,
    pub r: f64,
    pub b: f64,
}

impl Insets {
    /// Mirrors the grid in `ui/app.css` so the first frame is right before the
    /// UI has reported anything.
    pub fn for_mode(layout: &str, folded: bool) -> Insets {
        if folded {
            Insets {
                l: 8.0,
                t: 40.0,
                r: 8.0,
                b: 8.0,
            }
        } else if layout == "horizontal" {
            Insets {
                l: 8.0,
                t: 84.0,
                r: 8.0,
                b: 8.0,
            }
        } else {
            Insets {
                l: 256.0,
                t: 40.0,
                r: 8.0,
                b: 8.0,
            }
        }
    }
}

/// Shared with request handlers, which must answer synchronously and so
/// cannot wait for the app borrow.
pub struct Privacy {
    pub level: Level,
    pub lite: Lite,
    /// The Standard engine, once loaded. Until then Standard falls back to
    /// Lite.
    pub standard: Option<Standard>,
    pub paused: Vec<String>,
    pub gpc: bool,
    pub clean: bool,
    pub cleaner: Cleaner,
    pub https_first: bool,
    /// Hosts that failed over https this session and load over http.
    pub http_ok: HashSet<String>,
}

type Job = Box<dyn FnOnce(&mut App)>;
type Done = Box<dyn FnOnce(&mut App) + Send>;

/// Results of background work, waiting for the UI thread.
static DONE: Mutex<Vec<Done>> = Mutex::new(Vec::new());

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<Job>> = RefCell::new(VecDeque::new());
    static LATER: RefCell<VecDeque<Box<dyn FnOnce()>>> = RefCell::new(VecDeque::new());
    static MAIN: Cell<HWND> = Cell::new(HWND::default());
    static FLUSH_POSTED: Cell<bool> = const { Cell::new(false) };
    pub static PRIVACY: RefCell<Privacy> = RefCell::new(Privacy {
        level: Level::Standard,
        lite: Lite::new(),
        standard: None,
        paused: Vec::new(),
        gpc: true,
        clean: true,
        cleaner: Cleaner::new(),
        https_first: true,
        http_ok: HashSet::new(),
    });
}

pub fn main_hwnd() -> HWND {
    MAIN.with(|m| m.get())
}

/// Runs `f` against the app now, or queues it when the app is already
/// borrowed further up the stack (WebView2 can call back while we are inside
/// one of its methods).
pub fn run(f: impl FnOnce(&mut App) + 'static) {
    let mut f = Some(f);
    let ran = APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => {
            if let (Some(app), Some(f)) = (guard.as_mut(), f.take()) {
                f(app);
            }
            true
        }
        Err(_) => false,
    });
    if let (false, Some(f)) = (ran, f) {
        QUEUE.with(|q| q.borrow_mut().push_back(Box::new(f)));
        post(WM_DRAIN);
        return;
    }
    drain();
}

fn drain() {
    loop {
        let Some(job) = QUEUE.with(|q| q.borrow_mut().pop_front()) else {
            return;
        };
        let pending = APP.with(|cell| match cell.try_borrow_mut() {
            Ok(mut guard) => {
                if let Some(app) = guard.as_mut() {
                    job(app);
                }
                None
            }
            Err(_) => Some(job),
        });
        if let Some(job) = pending {
            QUEUE.with(|q| q.borrow_mut().push_front(job));
            post(WM_DRAIN);
            return;
        }
    }
}

fn post(msg: u32) {
    let _ = unsafe { PostMessageW(Some(main_hwnd()), msg, WPARAM(0), LPARAM(0)) };
}

/// Runs `f` on the UI thread outside any app borrow, for work that pumps
/// messages itself, such as a file dialog.
pub fn later(f: impl FnOnce() + 'static) {
    LATER.with(|q| q.borrow_mut().push_back(Box::new(f)));
    post(WM_LATER);
}

pub fn run_later() {
    while let Some(f) = LATER.with(|q| q.borrow_mut().pop_front()) {
        f();
    }
}

/// Runs `work` on its own thread and hands the result to `then` back on the
/// UI thread.
pub fn spawn<R: Send + 'static>(
    work: impl FnOnce() -> R + Send + 'static,
    then: impl FnOnce(&mut App, R) + Send + 'static,
) {
    let hwnd = main_hwnd().0 as isize;
    std::thread::spawn(move || {
        let r = work();
        let done: Done = Box::new(move |app: &mut App| then(app, r));
        DONE.lock().unwrap_or_else(|e| e.into_inner()).push(done);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as _)), WM_TASK, WPARAM(0), LPARAM(0));
        }
    });
}

pub fn finish_tasks() {
    let done = std::mem::take(&mut *DONE.lock().unwrap_or_else(|e| e.into_inner()));
    for f in done {
        run(f);
    }
}

/// Marks UI state as stale. One flush per message-loop turn, however many
/// changes happen in it.
pub fn touch() {
    if !FLUSH_POSTED.with(|f| f.replace(true)) {
        post(WM_FLUSH);
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmd {
    Focus,
    NewTab,
    Private,
    Palette,
    History,
    Close,
    Reopen,
    Back,
    Forward,
    Reload,
    HardReload,
    Prev,
    Next,
    Jump(usize),
    Last,
    Duplicate,
    ToggleLayout,
    Fold,
    Settings,
    Pip,
    DevTools,
    Downloads,
    Passwords,
}

/// Default key map (section 7 of the docs). Decided synchronously in the
/// accelerator handler so the page never sees our keys.
pub fn keymap(vk: u32, key_down: bool) -> Option<Cmd> {
    if !key_down {
        return None;
    }
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
    let vk = VIRTUAL_KEY(vk as u16);
    let letter = |c: u8| vk.0 == c as u16;
    use Cmd::*;
    let cmd = match (ctrl, shift, alt) {
        (true, false, false) => match vk {
            _ if letter(b'L') => Focus,
            _ if letter(b'T') => NewTab,
            _ if letter(b'K') => Palette,
            _ if letter(b'H') => History,
            _ if letter(b'W') => Close,
            _ if letter(b'R') => Reload,
            _ if letter(b'B') => Fold,
            _ if letter(b'J') => Downloads,
            VK_F4 => Close,
            VK_F5 => HardReload,
            VK_OEM_4 => Back,
            VK_OEM_6 => Forward,
            VK_OEM_COMMA => Settings,
            VK_PRIOR => Prev,
            VK_NEXT => Next,
            VK_TAB => Next,
            VK_9 => Last,
            k if (VK_1.0..=VK_8.0).contains(&k.0) => Jump((k.0 - VK_1.0) as usize),
            _ => return None,
        },
        (true, true, false) => match vk {
            _ if letter(b'T') => Reopen,
            _ if letter(b'N') => Private,
            _ if letter(b'R') => HardReload,
            _ if letter(b'D') => Duplicate,
            _ if letter(b'S') => ToggleLayout,
            _ if letter(b'P') => Pip,
            _ if letter(b'I') => DevTools,
            _ if letter(b'L') => Passwords,
            VK_TAB => Prev,
            _ => return None,
        },
        (false, false, true) => match vk {
            VK_LEFT => Back,
            VK_RIGHT => Forward,
            _ if letter(b'D') => Focus,
            _ => return None,
        },
        (false, false, false) => match vk {
            VK_F5 => Reload,
            VK_F6 => Focus,
            VK_F12 => DevTools,
            _ => return None,
        },
        _ => return None,
    };
    Some(cmd)
}

pub struct Smoke {
    pub out: std::path::PathBuf,
    pub step: u32,
    pub started: Instant,
    /// Exit code for a failed check, 0 while all pass.
    pub code: i32,
}

pub struct App {
    pub hwnd: HWND,
    pub pages: HWND,
    pub env: Option<ICoreWebView2Environment>,
    pub ui: Option<ui::View>,
    pub ui_ready: bool,
    pub tabs: Vec<Tab>,
    pub active: Option<u32>,
    pub next_id: u32,
    pub closed: Vec<SavedTab>,
    pub settings: Settings,
    history: Option<History>,
    pub history_dirty: bool,
    pub insets: Insets,
    pub frozen: bool,
    pub fullscreen: Option<(WINDOWPLACEMENT, i32)>,
    pub update_ready: Option<String>,
    pub update_note: Option<String>,
    pub smoke: Option<Smoke>,
    pub engine_version: String,
    pub minimized: bool,
    pub pw: Passwords,
}

impl App {
    pub fn privacy_sync(&self) {
        let s = &self.settings;
        PRIVACY.with(|p| {
            let mut p = p.borrow_mut();
            p.level = Level::from_id(&s.shield);
            p.paused = s.paused.clone();
            p.gpc = s.gpc;
            p.clean = s.clean_urls;
            p.https_first = s.https_first;
        });
    }

    pub fn engine(&self) -> Engine {
        Engine::from_id(&self.settings.engine)
    }

    pub fn history(&mut self) -> &mut History {
        self.history
            .get_or_insert_with(|| History::from_entries(store::load_history()))
    }

    pub fn tab(&self, id: u32) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.tab(id))
    }

    pub fn active_wv(&self) -> Option<ICoreWebView2> {
        self.active_tab().and_then(|t| t.wv.clone())
    }

    pub fn scale(&self) -> f64 {
        window::scale(self.hwnd)
    }

    /// Places the page host from the client size and the UI's insets.
    pub fn layout(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        if let Some(ui) = &self.ui {
            ui.bounds(RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            });
        }
        let page = if self.fullscreen.is_some() {
            RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            }
        } else {
            let s = self.scale();
            let i = self.insets;
            RECT {
                left: (i.l * s).round() as i32,
                top: (i.t * s).round() as i32,
                right: w - (i.r * s).round() as i32,
                bottom: h - (i.b * s).round() as i32,
            }
        };
        let radius = if self.fullscreen.is_some() {
            0
        } else {
            (10.0 * self.scale()).round() as i32
        };
        window::place_pages(self.pages, page, radius);
        let size = RECT {
            left: 0,
            top: 0,
            right: page.right - page.left,
            bottom: page.bottom - page.top,
        };
        if let Some(ctl) = self.active_tab().and_then(|t| t.ctl.clone()) {
            unsafe {
                let _ = ctl.SetBounds(size);
            }
        }
        self.sync_pages_visible();
    }

    /// The page host is shown only when there is a live active page and no
    /// overlay or morph is using the page area.
    pub fn sync_pages_visible(&self) {
        let show = !self.frozen && self.active_tab().is_some_and(|t| t.ctl.is_some());
        window::show(self.pages, show);
    }

    pub fn page_size(&self) -> RECT {
        window::client(self.pages)
    }

    pub fn open(&mut self, url: &str, foreground: bool, private: bool) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let mut tab = Tab::new(id, url.to_string(), private);
        tab.title = url.to_string();
        let at = match self
            .active
            .and_then(|a| self.tabs.iter().position(|t| t.id == a))
        {
            Some(i) if !self.tabs[i].pinned => i + 1,
            _ => self.tabs.len(),
        };
        self.tabs.insert(at, tab);
        if foreground {
            self.select(id);
        } else {
            page::wake(self, id);
        }
        self.session_changed();
        id
    }

    pub fn select(&mut self, id: u32) {
        if self.tab(id).is_none() {
            return;
        }
        if self.active == Some(id) {
            page::wake(self, id);
            page::show(self, id);
            touch();
            return;
        }
        if let Some(prev) = self.active.and_then(|p| self.tab_mut(p)) {
            prev.last_active = Instant::now();
            if let Some(ctl) = &prev.ctl {
                unsafe {
                    let _ = ctl.SetIsVisible(false);
                }
            }
        }
        self.active = Some(id);
        if let Some(t) = self.tab_mut(id) {
            t.last_active = Instant::now();
        }
        page::wake(self, id);
        page::show(self, id);
        self.sync_pages_visible();
        self.session_changed();
        touch();
    }

    pub fn close(&mut self, id: u32) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let tab = self.tabs.remove(i);
        self.pw.forget_tab(id);
        if !tab.private && !tab.url.is_empty() {
            self.closed.push(tab.saved());
            if self.closed.len() > 25 {
                self.closed.remove(0);
            }
        }
        page::dispose(tab);
        if self.active == Some(id) {
            self.active = None;
            let next = if self.tabs.is_empty() {
                None
            } else {
                Some(self.tabs[i.min(self.tabs.len() - 1)].id)
            };
            match next {
                Some(n) => self.select(n),
                None => self.sync_pages_visible(),
            }
        }
        if !self.tabs.iter().any(|t| t.private) {
            page::forget_private(self);
        }
        self.session_changed();
        touch();
    }

    pub fn navigate_active(&mut self, url: &str) {
        match self.active {
            Some(id) => page::navigate(self, id, url),
            None => {
                self.open(url, true, false);
            }
        }
    }

    pub fn resolve(&self, input: &str) -> Option<String> {
        address::resolve(input, self.engine())
    }

    /// `void://` addresses are handled by the shell, never loaded in a page.
    pub fn internal(&mut self, url: &str) -> bool {
        if !url.starts_with("void://") {
            return false;
        }
        let what = if url.starts_with("void://passwords") {
            "passwords"
        } else {
            "settings"
        };
        ui::open(self, what);
        true
    }

    pub fn command(&mut self, cmd: Cmd) {
        log!("command {cmd:?}");
        let n = self.tabs.len();
        let idx = self
            .active
            .and_then(|a| self.tabs.iter().position(|t| t.id == a));
        match cmd {
            Cmd::Focus => ui::open(self, if self.active.is_some() { "edit" } else { "new" }),
            Cmd::NewTab => ui::open(self, "new"),
            Cmd::Private => ui::open(self, "private"),
            Cmd::Palette => ui::open(self, "tabs"),
            Cmd::History => ui::open(self, "history"),
            Cmd::Settings => ui::open(self, "settings"),
            Cmd::Passwords => ui::open(self, "passwords"),
            Cmd::Close => {
                if let Some(id) = self.active {
                    self.close(id);
                }
            }
            Cmd::Reopen => {
                if let Some(t) = self.closed.pop() {
                    let id = self.open(&t.url, true, false);
                    if let Some(tab) = self.tab_mut(id) {
                        tab.title = t.title;
                        tab.fav = t.fav;
                    }
                }
            }
            Cmd::Back => page::with_wv(self, |wv| unsafe { wv.GoBack() }),
            Cmd::Forward => page::with_wv(self, |wv| unsafe { wv.GoForward() }),
            Cmd::Reload => page::with_wv(self, |wv| unsafe { wv.Reload() }),
            Cmd::HardReload => page::with_wv(self, |wv| {
                web::cdp(wv, "Page.reload", r#"{"ignoreCache":true}"#);
                Ok(())
            }),
            Cmd::Prev | Cmd::Next if n > 1 => {
                let i = idx.unwrap_or(0);
                let j = if cmd == Cmd::Next {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                let id = self.tabs[j].id;
                self.select(id);
            }
            Cmd::Jump(k) => {
                if let Some(t) = self.tabs.get(k) {
                    let id = t.id;
                    self.select(id);
                }
            }
            Cmd::Last => {
                if let Some(t) = self.tabs.last() {
                    let id = t.id;
                    self.select(id);
                }
            }
            Cmd::Duplicate => {
                if let Some(t) = self.active_tab() {
                    let (url, private) = (t.url.clone(), t.private);
                    if !url.is_empty() {
                        self.open(&url, true, private);
                    }
                }
            }
            Cmd::ToggleLayout => {
                let next = if self.settings.layout == "vertical" {
                    "horizontal"
                } else {
                    "vertical"
                };
                self.settings.layout = next.into();
                self.settings.folded = false;
                self.save_settings();
                ui::morph(self);
            }
            Cmd::Fold => {
                self.settings.folded = !self.settings.folded;
                self.save_settings();
                ui::morph(self);
            }
            Cmd::Pip => page::with_wv(self, |wv| {
                web::cdp(wv, "Runtime.evaluate", page::PIP_EVAL);
                Ok(())
            }),
            Cmd::DevTools => page::with_wv(self, |wv| unsafe { wv.OpenDevToolsWindow() }),
            Cmd::Downloads => page::with_wv(self, |wv| unsafe {
                wv.cast::<ICoreWebView2_9>()?.OpenDefaultDownloadDialog()
            }),
            Cmd::Prev | Cmd::Next => {}
        }
        touch();
    }

    pub fn save_settings(&self) {
        store::write("settings.json", &self.settings);
        self.privacy_sync();
    }

    pub fn session_changed(&self) {
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SESSION, 500, None);
        }
    }

    pub fn save_session(&self) {
        let saved: Vec<(u32, SavedTab)> = self
            .tabs
            .iter()
            .filter(|t| !t.private && !t.url.is_empty())
            .map(|t| (t.id, t.saved()))
            .collect();
        let active = self
            .active
            .and_then(|a| saved.iter().position(|(id, _)| *id == a))
            .unwrap_or(0);
        let session = Session {
            schema: 1,
            active,
            tabs: saved.into_iter().map(|(_, t)| t).collect(),
        };
        store::write("tabs.json", &session);
    }

    pub fn save_history(&mut self) {
        if self.history_dirty {
            if let Some(h) = &self.history {
                store::save_history(h.entries());
            }
            self.history_dirty = false;
        }
    }

    pub fn timer(&mut self, id: usize) {
        match id {
            TIMER_SESSION => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_SESSION);
                }
                self.save_session();
            }
            TIMER_HISTORY => self.save_history(),
            TIMER_LIFECYCLE => page::lifecycle(self, false),
            TIMER_UPDATE => {
                updater::tick(self);
                shield::update(self);
            }
            shield::TIMER_SHIELD => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), shield::TIMER_SHIELD);
                }
                shield::start(self);
            }
            TIMER_SMOKE => ui::smoke_step(self),
            TIMER_CLIPBOARD => clipboard::expire(self.hwnd),
            _ => {}
        }
    }

    pub fn flush(&mut self) {
        FLUSH_POSTED.with(|f| f.set(false));
        ui::push_state(self);
    }

    pub fn on_minimize(&mut self, minimized: bool) {
        if self.minimized == minimized {
            return;
        }
        self.minimized = minimized;
        // Hidden views stop rendering; WebView2 recommends this for minimized apps.
        if let Some(ctl) = self.active_tab().and_then(|t| t.ctl.clone()) {
            unsafe {
                let _ = ctl.SetIsVisible(!minimized);
            }
        }
        if let Some(ui) = &self.ui {
            ui.visible(!minimized);
        }
    }

    pub fn shutdown(&mut self) {
        self.save_session();
        self.save_history();
        self.settings.window = window::placement(self.hwnd);
        self.save_settings();
        for tab in self.tabs.drain(..) {
            page::dispose(tab);
        }
        if let Some(ui) = self.ui.take() {
            ui.close();
        }
    }
}

pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut g| g.as_mut().map(f))
    })
}

struct Args {
    urls: Vec<String>,
    install: bool,
    uninstall: bool,
    relaunch: Option<u32>,
    smoke: Option<std::path::PathBuf>,
}

fn args() -> Args {
    let mut a = Args {
        urls: Vec::new(),
        install: false,
        uninstall: false,
        relaunch: None,
        smoke: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--install" => a.install = true,
            "--uninstall" => a.uninstall = true,
            "--relaunch" => a.relaunch = it.next().and_then(|p| p.parse().ok()),
            "--smoke" => a.smoke = it.next().map(Into::into),
            s if s.starts_with("--") => {}
            s => a.urls.push(s.to_string()),
        }
    }
    a
}

pub fn main() -> i32 {
    let a = args();
    crate::log::init(a.smoke.is_some());
    log!("{} {} starting", info::APP_NAME, info::VERSION);

    if let Some(pid) = a.relaunch {
        instance::wait_for_exit(pid);
    }
    if a.smoke.is_none() && updater::apply_staged() {
        return 0;
    }
    updater::cleanup_old();
    if a.uninstall {
        return install::uninstall();
    }
    if a.install {
        return install::install(true);
    }

    let urls: Vec<String> = a.urls.iter().map(|u| to_url(u)).collect();
    let _guard = match instance::acquire(&urls) {
        Some(g) => g,
        None => return 0,
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok();
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let Some(engine_version) = web::runtime_version() else {
        window::missing_runtime();
        return 1;
    };
    log!("webview2 runtime {engine_version}");

    let mut settings: Settings = store::read("settings.json");
    store::migrate(&mut settings);
    let session: Session = if a.smoke.is_some() {
        Session::default()
    } else {
        store::read("tabs.json")
    };

    let Some((hwnd, pages)) = window::create(settings.window) else {
        return 1;
    };
    MAIN.with(|m| m.set(hwnd));
    log!("native window up");

    let insets = Insets::for_mode(&settings.layout, settings.folded);
    let mut app = App {
        hwnd,
        pages,
        env: None,
        ui: None,
        ui_ready: false,
        tabs: Vec::new(),
        active: None,
        next_id: 1,
        closed: Vec::new(),
        settings,
        history: None,
        history_dirty: false,
        insets,
        frozen: false,
        fullscreen: None,
        update_ready: None,
        update_note: None,
        smoke: a.smoke.map(|out| Smoke {
            out,
            step: 0,
            started: Instant::now(),
            code: 0,
        }),
        engine_version,
        minimized: false,
        pw: Passwords::new(),
    };
    app.privacy_sync();

    for saved in session.tabs {
        let id = app.next_id;
        app.next_id += 1;
        let mut tab = Tab::new(id, saved.url, false);
        tab.title = saved.title;
        tab.fav = saved.fav;
        tab.pinned = saved.pinned;
        tab.life = Life::Cold;
        app.tabs.push(tab);
    }
    if !app.tabs.is_empty() {
        let i = session.active.min(app.tabs.len() - 1);
        app.active = Some(app.tabs[i].id);
    }
    let smoke = app.smoke.is_some();
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    let mut first = urls;
    if smoke {
        first = vec!["https://example.com/".into()];
    }
    let started = web::create_environment(move |res| {
        run(move |app| match res {
            Ok(env) => {
                log!("environment ready");
                app.env = Some(env);
                ui::create(app);
                for (i, url) in first.iter().enumerate() {
                    app.open(url, i == first.len() - 1, false);
                }
                if let Some(id) = app.active
                    && app.tab(id).is_some_and(|t| t.ctl.is_none())
                {
                    page::wake(app, id);
                }
            }
            Err(e) => {
                log!("environment failed: {e}");
                window::fatal(&format!("The WebView2 runtime could not start.\n\n{e}"));
            }
        })
    });
    if let Err(e) = started {
        log!("environment call failed: {e}");
        window::fatal(&format!("The WebView2 runtime could not start.\n\n{e}"));
        return 1;
    }

    unsafe {
        SetTimer(Some(hwnd), TIMER_LIFECYCLE, 30_000, None);
        SetTimer(Some(hwnd), TIMER_HISTORY, 60_000, None);
        SetTimer(Some(hwnd), TIMER_UPDATE, 60_000, None);
        // The Shield engine loads once the window is up (spec 3.3).
        SetTimer(Some(hwnd), shield::TIMER_SHIELD, 1_500, None);
    }
    page::watch_memory(hwnd);

    let code = window::message_loop();
    APP.with(|cell| {
        if let Some(mut app) = cell.borrow_mut().take() {
            app.shutdown();
        }
    });
    log!("exit {code}");
    code
}

/// Command-line arguments can be file paths (from the shell's "Open with").
fn to_url(arg: &str) -> String {
    let p = std::path::Path::new(arg);
    if p.is_absolute()
        && p.exists()
        && let Ok(u) = url::Url::from_file_path(p)
    {
        // Percent-encodes `#`, `%`, spaces and the like, which a plain
        // `file:///` prefix would leave to be read as URL syntax.
        return u.into();
    }
    address::resolve(arg, Engine::default()).unwrap_or_default()
}

pub fn installed() -> bool {
    paths::is_installed_copy()
}
