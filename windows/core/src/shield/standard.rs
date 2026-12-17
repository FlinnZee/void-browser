//! The Standard level: Brave's adblock-rust engine fed with community lists.
//! Network rules, cosmetic rules (element hiding) and scriptlets.

use std::collections::HashSet;
use std::sync::Once;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::resources::{PermissionMask, Resource};
use adblock::url_parser::ResolvesDomain;
use serde::Serialize;

/// Bit 0 is uBlock Origin's "trusted" scriptlets (spec 6.6 step 7).
pub const TRUSTED: PermissionMask = PermissionMask::from_bits(1);

/// Caps for what the page may ask about in one generic-hiding round.
pub const MAX_TOKENS: usize = 4000;
const MAX_TOKEN_LEN: usize = 128;

/// One PSL for the whole app: the engine asks `psl` instead of carrying its
/// own copy.
struct Psl;

impl ResolvesDomain for Psl {
    fn get_host_domain(&self, host: &str) -> (usize, usize) {
        if host.is_empty() {
            return (0, 0);
        }
        if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
            return (0, host.len());
        }
        match psl::domain_str(host) {
            Some(d) if host.ends_with(d) => (host.len() - d.len(), host.len()),
            _ => (0, host.len()),
        }
    }

    fn is_public_suffix(&self, domain: &str) -> bool {
        match psl::suffix_str(domain) {
            Some(s) => s.len() == domain.len(),
            None => !domain.contains('.'),
        }
    }
}

fn init() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = adblock::url_parser::set_domain_resolver(Box::new(Psl));
    });
}

/// A list's text and whether it may use trusted scriptlets.
pub struct Source {
    pub text: String,
    pub trusted: bool,
}

/// What the request handler needs to type a request for the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Subdocument,
    Stylesheet,
    Image,
    Media,
    Font,
    Script,
    Xhr,
    Fetch,
    Ping,
    WebSocket,
    Other,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Subdocument => "sub_frame",
            Kind::Stylesheet => "stylesheet",
            Kind::Image => "image",
            Kind::Media => "media",
            Kind::Font => "font",
            Kind::Script => "script",
            Kind::Xhr => "xmlhttprequest",
            Kind::Fetch => "fetch",
            Kind::Ping => "ping",
            Kind::WebSocket => "websocket",
            Kind::Other => "other",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Allow,
    Block,
    /// Answer with this resource instead (a `data:` URL from `$redirect`).
    Redirect(String),
}

/// Per-page cosmetic data, sent to the page script as JSON.
#[derive(Debug, Default, Serialize)]
pub struct Cosmetic {
    /// Selectors to hide.
    pub hide: Vec<String>,
    /// JSON-encoded procedural and action filters.
    pub proc: Vec<String>,
    /// Classes and ids generic rules must not hide here.
    pub exc: Vec<String>,
    /// Whether to collect classes and ids for generic hiding.
    pub generic: bool,
    /// Scriptlet code, run in the page's main world at document start.
    #[serde(skip)]
    pub script: String,
}

impl Cosmetic {
    /// Fills the page script template: `__DATA__` becomes this page's data
    /// as a JSON object, `__SCRIPTLETS__` the scriptlet code. Each marker is
    /// replaced once, so text inside the data can never be read as a marker.
    pub fn render(&self, template: &str, host: &str) -> String {
        #[derive(Serialize)]
        struct Data<'a> {
            host: &'a str,
            hide: &'a [String],
            proc: &'a [String],
            generic: bool,
            scriptlets: bool,
        }
        let data = serde_json::to_string(&Data {
            host,
            hide: &self.hide,
            proc: &self.proc,
            generic: self.generic,
            scriptlets: !self.script.is_empty(),
        })
        .unwrap_or_else(|_| "{}".into());
        let (a, rest) = template.split_once("__DATA__").unwrap_or((template, ""));
        let (b, c) = rest.split_once("__SCRIPTLETS__").unwrap_or((rest, ""));
        let mut out = String::with_capacity(template.len() + data.len() + self.script.len());
        out.push_str(a);
        out.push_str(&data);
        out.push_str(b);
        out.push_str(&self.script);
        out.push_str(c);
        out
    }
}

/// Splits a `$redirect` answer (`data:<mime>;base64,<body>`) into its type
/// and bytes.
pub fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    use base64::Engine as _;
    let rest = url.strip_prefix("data:")?;
    let (head, body) = rest.split_once(',')?;
    let mime = head.strip_suffix(";base64")?;
    if mime.is_empty() || !mime.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(body)
        .ok()?;
    Some((mime.to_string(), bytes))
}

/// Checks a minisign signature over `body` (the scriptlet bundle).
pub fn signed(key: &str, body: &[u8], sig: &str) -> bool {
    use minisign_verify::{PublicKey, Signature};
    let (Ok(key), Ok(sig)) = (PublicKey::from_base64(key), Signature::decode(sig)) else {
        return false;
    };
    key.verify(body, &sig, false).is_ok()
}

pub struct Standard {
    engine: Engine,
}

impl Standard {
    pub fn build(sources: Vec<Source>) -> Standard {
        init();
        let mut set = FilterSet::new(false);
        for s in sources {
            set.add_filter_list(
                s.text,
                ParseOptions {
                    permissions: if s.trusted {
                        TRUSTED
                    } else {
                        PermissionMask::default()
                    },
                    ..ParseOptions::default()
                },
            );
        }
        Standard {
            engine: Engine::new_with_filter_set(set),
        }
    }

    /// A compiled engine, for the disk cache. Only readable by the same
    /// crate version, so the cache key must include it.
    pub fn serialize(&self) -> Vec<u8> {
        self.engine.serialize()
    }

    pub fn deserialize(bytes: &[u8]) -> Option<Standard> {
        init();
        let mut engine = Engine::default();
        engine.deserialize(bytes).ok()?;
        Some(Standard { engine })
    }

    /// Scriptlet and redirect resources (a JSON array in adblock-rust's
    /// `Resource` format). Returns how many were loaded.
    pub fn use_resources(&mut self, json: &[u8]) -> Result<usize, String> {
        let list: Vec<Resource> = serde_json::from_slice(json).map_err(|e| e.to_string())?;
        let n = list.len();
        self.engine.use_resources(list);
        Ok(n)
    }

    /// `url` is the request, `page` the top-level page URL.
    pub fn check(&self, url: &str, page: &str, kind: Kind, method: &str) -> Verdict {
        let Ok(req) = adblock::request::Request::new(url, page, kind.as_str(), method) else {
            return Verdict::Allow;
        };
        let r = self.engine.check_network_request(&req);
        if !r.should_block() {
            return Verdict::Allow;
        }
        match r.redirect {
            Some(data) => Verdict::Redirect(data),
            None => Verdict::Block,
        }
    }

    /// Hiding rules, procedural rules and scriptlets for a page.
    pub fn cosmetic(&self, url: &str) -> Cosmetic {
        let r = self.engine.url_cosmetic_resources(url);
        let mut hide: Vec<String> = r.hide_selectors.into_iter().collect();
        hide.sort_unstable();
        let mut proc: Vec<String> = r.procedural_actions.into_iter().collect();
        proc.sort_unstable();
        let mut exc: Vec<String> = r.exceptions.into_iter().collect();
        exc.sort_unstable();
        Cosmetic {
            hide,
            proc,
            exc,
            generic: !r.generichide,
            script: r.injected_script,
        }
    }

    /// Generic hiding: selectors for classes and ids seen on the page.
    pub fn generic(&self, classes: &[String], ids: &[String], exc: &[String]) -> Vec<String> {
        let ok = |s: &&String| !s.is_empty() && s.len() <= MAX_TOKEN_LEN;
        // One cap for the whole round, ids first since they are fewer.
        let ids: Vec<&String> = ids.iter().filter(ok).take(MAX_TOKENS).collect();
        let classes = classes.iter().filter(ok).take(MAX_TOKENS - ids.len());
        let exc: HashSet<String> = exc.iter().cloned().collect();
        self.engine.hidden_class_id_selectors(classes, ids, &exc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    const LIST: &str = r#"
||ads.example^
||tracker.example^$third-party
||beacon.example^$method=post
/banner/ad-*.js
@@||ads.example/allowed.js
||cdn.example/noop/*.js$script,redirect=noopjs
example.com##.sponsored
example.com##+js(set-constant, adsEnabled, false)
example.com##.promo:has-text(Buy)
##.ad-slot
##.adsbox
###top-ad
nogeneric.example#@#.ad-slot
@@||quiet.example^$generichide
"#;

    fn engine() -> Standard {
        let mut s = Standard::build(vec![Source {
            text: LIST.into(),
            trusted: true,
        }]);
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let res = format!(
            r#"[{{"name":"noop.js","aliases":["noopjs"],"kind":{{"mime":"application/javascript"}},"content":"{}"}},
               {{"name":"set-constant.js","aliases":[],"kind":{{"mime":"application/javascript"}},"content":"{}","dependencies":["safe.fn"]}},
               {{"name":"safe.fn","kind":{{"mime":"fn/javascript"}},"content":"{}"}}]"#,
            b64("(function(){})();"),
            b64("function setConstant(a,b){safe();window[a]=b}"),
            b64("function safe(){}"),
        );
        assert_eq!(s.use_resources(res.as_bytes()), Ok(3));
        s
    }

    #[test]
    fn network() {
        let s = engine();
        let page = "https://news.example.com/";
        assert_eq!(
            s.check("https://ads.example/x.js", page, Kind::Script, "GET"),
            Verdict::Block
        );
        assert_eq!(
            s.check("https://sub.ads.example/p.gif", page, Kind::Image, "GET"),
            Verdict::Block
        );
        assert_eq!(
            s.check("https://ads.example/allowed.js", page, Kind::Script, "GET"),
            Verdict::Allow
        );
        assert_eq!(
            s.check(
                "https://news.example.com/banner/ad-1.js",
                page,
                Kind::Script,
                "GET"
            ),
            Verdict::Block
        );
        assert_eq!(
            s.check("https://tracker.example/t", page, Kind::Xhr, "GET"),
            Verdict::Block
        );
        assert_eq!(
            s.check(
                "https://tracker.example/t",
                "https://tracker.example/",
                Kind::Xhr,
                "GET"
            ),
            Verdict::Allow
        );
        assert_eq!(
            s.check("https://news.example.com/app.js", page, Kind::Script, "GET"),
            Verdict::Allow
        );
        assert_eq!(
            s.check("https://beacon.example/b", page, Kind::Xhr, "POST"),
            Verdict::Block
        );
        assert_eq!(
            s.check("https://beacon.example/b", page, Kind::Xhr, "GET"),
            Verdict::Allow
        );
        match s.check("https://cdn.example/noop/a.js", page, Kind::Script, "GET") {
            Verdict::Redirect(d) => assert!(d.starts_with("data:application/javascript;base64,")),
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn cosmetics() {
        let s = engine();
        let c = s.cosmetic("https://www.example.com/page");
        assert!(c.hide.contains(&".sponsored".to_string()), "{:?}", c.hide);
        assert!(
            c.script.contains("setConstant(\"adsEnabled\", \"false\")"),
            "{}",
            c.script
        );
        assert!(c.script.contains("function safe()"), "{}", c.script);
        assert_eq!(c.proc.len(), 1);
        assert!(c.proc[0].contains("has-text"), "{:?}", c.proc);
        assert!(c.generic);

        let other = s.cosmetic("https://other.org/");
        assert!(other.hide.is_empty());
        assert!(other.script.is_empty());

        let quiet = s.cosmetic("https://quiet.example/");
        assert!(!quiet.generic);
    }

    #[test]
    fn generic_hiding() {
        let s = engine();
        let classes = vec!["ad-slot".to_string(), "content".to_string()];
        let ids = vec!["top-ad".to_string()];
        let mut got = s.generic(&classes, &ids, &[]);
        got.sort();
        assert_eq!(got, vec!["#top-ad", ".ad-slot"]);

        let c = s.cosmetic("https://nogeneric.example/");
        let got = s.generic(&classes, &[], &c.exc);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn untrusted_lists_cannot_use_trusted_scriptlets() {
        let mut s = Standard::build(vec![Source {
            text: "example.com##+js(trusted-set, x)\nexample.com##+js(plain, y)".into(),
            trusted: false,
        }]);
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let res = format!(
            r#"[{{"name":"trusted-set.js","kind":{{"mime":"application/javascript"}},"content":"{}","permission":1}},
               {{"name":"plain.js","kind":{{"mime":"application/javascript"}},"content":"{}"}}]"#,
            b64("function trustedSet(a){}"),
            b64("function plain(a){}"),
        );
        s.use_resources(res.as_bytes()).unwrap();
        let c = s.cosmetic("https://example.com/");
        assert!(!c.script.contains("trustedSet"), "{}", c.script);
        assert!(c.script.contains("plain(\"y\")"), "{}", c.script);
    }

    #[test]
    fn renders_page_script() {
        let s = engine();
        let c = s.cosmetic("https://www.example.com/");
        let tpl = "const D = __DATA__; if (D.scriptlets) { __SCRIPTLETS__ }";
        let js = c.render(tpl, "www.example.com");
        assert!(
            js.starts_with("const D = {\"host\":\"www.example.com\""),
            "{js}"
        );
        assert!(js.contains("\"scriptlets\":true"));
        assert!(js.contains("setConstant(\"adsEnabled\""));
        assert!(!js.contains("__DATA__") && !js.contains("__SCRIPTLETS__"));

        let tricky = Cosmetic {
            hide: vec!["__SCRIPTLETS__".into()],
            ..Cosmetic::default()
        };
        let js = tricky.render(tpl, "h");
        assert_eq!(
            js,
            "const D = {\"host\":\"h\",\"hide\":[\"__SCRIPTLETS__\"],\"proc\":[],\"generic\":false,\"scriptlets\":false}; if (D.scriptlets) {  }"
        );
    }

    #[test]
    fn data_urls() {
        assert_eq!(
            decode_data_url("data:application/javascript;base64,KCk9Pnt9"),
            Some(("application/javascript".into(), b"()=>{}".to_vec()))
        );
        assert_eq!(decode_data_url("data:text/plain,hi"), None);
        assert_eq!(decode_data_url("https://x/"), None);
        assert_eq!(decode_data_url("data:a b;base64,AA=="), None);
    }

    #[test]
    fn signatures() {
        use crate::update::tests::{BODY, KEY, SIG};
        assert!(signed(KEY, BODY.as_bytes(), SIG));
        assert!(!signed(KEY, b"[]", SIG));
        assert!(!signed(crate::update::PUBLIC_KEY, BODY.as_bytes(), SIG));
        assert!(!signed(KEY, BODY.as_bytes(), "junk"));
    }

    #[test]
    fn round_trip() {
        let s = engine();
        let bytes = s.serialize();
        let back = Standard::deserialize(&bytes).expect("deserialize");
        assert_eq!(
            back.check(
                "https://ads.example/x.js",
                "https://a.org/",
                Kind::Script,
                "GET"
            ),
            Verdict::Block
        );
        assert!(Standard::deserialize(b"garbage").is_none());
    }
}

/// Real lists, for measuring. Run with
/// `SHIELD_LISTS=<dir> cargo test --release -p void-core real_lists -- --ignored --nocapture`
/// where the directory holds `<id>.txt` files (with sublists beside them)
/// and optionally `resources.json`.
#[cfg(test)]
mod real {
    use super::*;
    use crate::shield::filters;
    use std::time::Instant;

    #[test]
    #[ignore]
    fn real_lists() {
        let dir = std::path::PathBuf::from(std::env::var("SHIELD_LISTS").expect("SHIELD_LISTS"));
        let t = Instant::now();
        let mut sources = Vec::new();
        for l in filters::catalog() {
            let urls: Vec<String> = vec![format!("file:///{}.txt", l.id)];
            let (text, _) = filters::assemble(&urls, |u| {
                let name = u.rsplit('/').next().unwrap();
                std::fs::read_to_string(dir.join(name)).map_err(|e| e.to_string())
            })
            .unwrap_or_else(|e| panic!("{}: {e}", l.id));
            sources.push(Source {
                text,
                trusted: l.trusted,
            });
        }
        let read = t.elapsed();
        let t = Instant::now();
        let mut s = Standard::build(sources);
        let build = t.elapsed();
        let bytes = s.serialize();
        let t = Instant::now();
        let mut s2 = Standard::deserialize(&bytes).unwrap();
        let de = t.elapsed();
        eprintln!(
            "read {read:?} build {build:?} serialized {} KB deserialize {de:?}",
            bytes.len() / 1024
        );
        if let Ok(res) = std::fs::read(dir.join("resources.json")) {
            let t = Instant::now();
            eprintln!("resources {:?} in {:?}", s.use_resources(&res), t.elapsed());
            s2.use_resources(&res).unwrap();
        }
        let page = "https://www.example-news.com/article";
        let cases = [
            (
                "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
                page,
                Kind::Script,
            ),
            (
                "https://www.google-analytics.com/analytics.js",
                page,
                Kind::Script,
            ),
            (
                "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
                page,
                Kind::Script,
            ),
            (
                "https://www.youtube.com/pagead/viewthroughconversion/123",
                "https://www.youtube.com/watch?v=x",
                Kind::Image,
            ),
            (
                "https://www.youtube.com/api/stats/ads?ver=2",
                "https://www.youtube.com/watch?v=x",
                Kind::Xhr,
            ),
            (
                "https://www.youtube.com/s/player/abc/base.js",
                "https://www.youtube.com/watch?v=x",
                Kind::Script,
            ),
            ("https://cdn.example-news.com/app.js", page, Kind::Script),
            (
                "https://c.amazon-adsystem.com/aax2/apstag.js",
                page,
                Kind::Script,
            ),
        ];
        for (u, p, k) in cases {
            let t = Instant::now();
            let v = s2.check(u, p, k, "GET");
            eprintln!(
                "{:>8?} {u} -> {}",
                t.elapsed(),
                match v {
                    Verdict::Redirect(_) => "redirect".into(),
                    v => format!("{v:?}"),
                }
            );
        }
        let t = Instant::now();
        let n = 20_000;
        for i in 0..n {
            let _ = s2.check(
                &format!("https://cdn{}.site{}.com/a/b/c{}.js?x=1", i % 7, i % 13, i),
                page,
                Kind::Script,
                "GET",
            );
        }
        eprintln!("avg check {:?}", t.elapsed() / n);
        for url in [
            "https://www.youtube.com/watch?v=x",
            "https://www.cnn.com/",
            "https://example.org/",
        ] {
            let t = Instant::now();
            let c = s2.cosmetic(url);
            eprintln!(
                "{url}: {} hide, {} proc, {} exc, generic {}, script {} KB, in {:?}",
                c.hide.len(),
                c.proc.len(),
                c.exc.len(),
                c.generic,
                c.script.len() / 1024,
                t.elapsed()
            );
        }
        let t = Instant::now();
        let g = s2.generic(
            &[
                "ad-banner".into(),
                "adsbygoogle".into(),
                "content".into(),
                "sidebar-ad".into(),
            ],
            &["ad_box".into(), "main".into()],
            &[],
        );
        eprintln!("generic {g:?} in {:?}", t.elapsed());
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for l in status
                .lines()
                .filter(|l| l.starts_with("VmRSS") || l.starts_with("VmHWM"))
            {
                eprintln!("{l}");
            }
        }
    }
}
