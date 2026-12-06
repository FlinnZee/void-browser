use std::cell::RefCell;
use std::collections::HashMap;

use webview2_com::Microsoft::Web::WebView2::Win32::*;

use crate::{paths, web};

const INDEX: &str = include_str!("../../ui/index.html");
const CSS: &str = include_str!("../../ui/app.css");
const JS: &str = include_str!("../../ui/app.js");

#[derive(Default)]
pub struct Assets {
    /// Initial state, inlined into the document so the first paint needs no
    /// round trip to the host.
    pub state: String,
    pub snap: Option<(u32, Vec<u8>)>,
    pub favs: HashMap<String, Vec<u8>>,
}

thread_local! {
    pub static ASSETS: RefCell<Assets> = RefCell::new(Assets::default());
}

fn index() -> String {
    let state = ASSETS.with(|a| a.borrow().state.clone());
    // `</` cannot appear inside the inline script.
    let state = state.replace("</", "<\\/");
    INDEX.replace("/*STATE*/null", &state)
}

fn favicon(hash: &str) -> Option<Vec<u8>> {
    if !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    if let Some(b) = ASSETS.with(|a| a.borrow().favs.get(hash).cloned()) {
        return Some(b);
    }
    let bytes = std::fs::read(paths::favicons().join(format!("{hash}.png"))).ok()?;
    ASSETS.with(|a| a.borrow_mut().favs.insert(hash.to_string(), bytes.clone()));
    Some(bytes)
}

pub fn serve(env: &ICoreWebView2Environment, args: &ICoreWebView2WebResourceRequestedEventArgs) {
    let Ok(req) = (unsafe { args.Request() }) else {
        return;
    };
    let uri = web::take(|p| unsafe { req.Uri(p) });
    let Some(path) = uri.strip_prefix("void://ui") else {
        web::respond(env, args, 404, "text/plain", b"");
        return;
    };
    let path = path.split(['?', '#']).next().unwrap_or("/");
    match path {
        "" | "/" | "/index.html" => web::respond(
            env,
            args,
            200,
            "text/html; charset=utf-8",
            index().as_bytes(),
        ),
        "/app.css" => web::respond(env, args, 200, "text/css; charset=utf-8", CSS.as_bytes()),
        "/app.js" => web::respond(
            env,
            args,
            200,
            "text/javascript; charset=utf-8",
            JS.as_bytes(),
        ),
        p if p.starts_with("/snap/") => {
            let n: Option<u32> = p[6..].parse().ok();
            let snap = ASSETS.with(|a| {
                a.borrow()
                    .snap
                    .as_ref()
                    .filter(|(id, _)| Some(*id) == n)
                    .map(|(_, b)| b.clone())
            });
            match snap {
                Some(b) => web::respond(env, args, 200, "image/jpeg", &b),
                None => web::respond(env, args, 404, "text/plain", b""),
            }
        }
        p if p.starts_with("/fav/") => match favicon(&p[5..]) {
            Some(b) => web::respond(env, args, 200, "image/png", &b),
            None => web::respond(env, args, 404, "text/plain", b""),
        },
        _ => web::respond(env, args, 404, "text/plain", b""),
    }
}
