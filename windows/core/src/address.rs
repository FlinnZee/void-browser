use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Engine {
    #[default]
    DuckDuckGo,
    Brave,
    Startpage,
    Google,
    Bing,
}

impl Engine {
    pub const ALL: [Engine; 5] = [
        Engine::DuckDuckGo,
        Engine::Brave,
        Engine::Startpage,
        Engine::Google,
        Engine::Bing,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Engine::DuckDuckGo => "duckduckgo",
            Engine::Brave => "brave",
            Engine::Startpage => "startpage",
            Engine::Google => "google",
            Engine::Bing => "bing",
        }
    }

    pub fn from_id(id: &str) -> Engine {
        Engine::ALL
            .into_iter()
            .find(|e| e.id() == id)
            .unwrap_or_default()
    }

    fn base(self) -> &'static str {
        match self {
            Engine::DuckDuckGo => "https://duckduckgo.com/?q=",
            Engine::Brave => "https://search.brave.com/search?q=",
            Engine::Startpage => "https://www.startpage.com/do/search?q=",
            Engine::Google => "https://www.google.com/search?q=",
            Engine::Bing => "https://www.bing.com/search?q=",
        }
    }

    pub fn search_url(self, query: &str) -> String {
        let mut out = String::from(self.base());
        out.extend(url::form_urlencoded::byte_serialize(query.as_bytes()));
        out
    }
}

/// Schemes that are taken as typed. `javascript:` is left out on purpose so a
/// pasted snippet never runs in the current page.
const SCHEMES: &[&str] = &[
    "http",
    "https",
    "file",
    "void",
    "about",
    "data",
    "view-source",
    "ftp",
    "mailto",
    "edge",
];

/// Turns what the user typed into a URL to load. Returns `None` for empty input.
pub fn resolve(input: &str, engine: Engine) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(query) = text.strip_prefix('?') {
        return Some(engine.search_url(query.trim()));
    }
    if let Some(url) = as_url(text) {
        return Some(url);
    }
    Some(engine.search_url(text))
}

fn as_url(text: &str) -> Option<String> {
    if let Some((scheme, rest)) = text.split_once(':') {
        let scheme = scheme.to_ascii_lowercase();
        if SCHEMES.contains(&scheme.as_str()) && !rest.is_empty() {
            if scheme == "http" || scheme == "https" {
                return Url::parse(text).ok().map(String::from);
            }
            if !text.contains(char::is_whitespace) || scheme == "data" {
                return Some(text.to_string());
            }
        }
    }
    if text.contains(char::is_whitespace) {
        return None;
    }

    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let authority = &text[..end];
    if authority.contains('@') {
        return None;
    }
    let (host, port) = split_port(authority)?;
    if !host_like(host) {
        return None;
    }
    if port.is_some_and(|p| p.parse::<u16>().is_err()) {
        return None;
    }

    let scheme = if is_local(host) { "http" } else { "https" };
    Url::parse(&format!("{scheme}://{text}"))
        .ok()
        .map(String::from)
}

fn split_port(s: &str) -> Option<(&str, Option<&str>)> {
    if s.starts_with('[') {
        let close = s.find(']')?;
        let host = &s[..=close];
        let rest = &s[close + 1..];
        return match rest.strip_prefix(':') {
            Some(p) => Some((host, Some(p))),
            None if rest.is_empty() => Some((host, None)),
            None => None,
        };
    }
    match s.split_once(':') {
        Some((h, p)) => Some((h, Some(p))),
        None => Some((s, None)),
    }
}

fn host_like(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.eq_ignore_ascii_case("localhost") || ipv4(host) || ipv6(host) {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let valid = labels.iter().all(|l| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_alphanumeric() || c == '-')
    });
    let tld = labels[labels.len() - 1];
    let tld_ok = (tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic))
        || tld.to_ascii_lowercase().starts_with("xn--");
    valid && tld_ok
}

fn ipv4(host: &str) -> bool {
    host.parse::<std::net::Ipv4Addr>().is_ok()
}

fn ipv6(host: &str) -> bool {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .is_some_and(|h| h.parse::<std::net::Ipv6Addr>().is_ok())
}

/// Hosts that never get HTTPS-first: loopback, `.local`, `.lan`, `.internal`,
/// and private IPv4 ranges.
pub fn is_local(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    if [".local", ".lan", ".internal", ".home.arpa"]
        .iter()
        .any(|s| host.ends_with(s))
    {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return ip.is_private() || ip.is_loopback() || ip.is_link_local();
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'))
        && let Ok(ip) = inner.parse::<std::net::Ipv6Addr>()
    {
        return ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00;
    }
    false
}

/// The https:// form of a plain http:// URL, for HTTPS-first. Local hosts and
/// explicit ports are left alone because they rarely serve TLS on the same port.
pub fn https_upgrade(raw: &str) -> Option<String> {
    if !raw.starts_with("http://") {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    let host = url.host_str()?.to_string();
    if url.port().is_some() || is_local(&host) || host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    url.set_scheme("https").ok()?;
    Some(url.into())
}

/// Splits a URL for display: (dim prefix, bright registrable domain, dim rest).
pub fn display_parts(raw: &str) -> (String, String, String) {
    let Ok(url) = Url::parse(raw) else {
        return (String::new(), raw.to_string(), String::new());
    };
    let Some(host) = url.host_str() else {
        return (String::new(), raw.to_string(), String::new());
    };
    let site = crate::domain::site(host);
    let sub = host.strip_suffix(site.as_str()).unwrap_or("");
    let mut rest = url.path().to_string();
    if rest == "/" {
        rest.clear();
    }
    if let Some(q) = url.query() {
        rest.push('?');
        rest.push_str(q);
    }
    let lead = if url.scheme() == "https" {
        sub.to_string()
    } else {
        format!("{}://{}", url.scheme(), sub)
    };
    (lead, site, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        resolve(s, Engine::DuckDuckGo).unwrap()
    }

    fn search(s: &str) -> String {
        Engine::DuckDuckGo.search_url(s)
    }

    #[test]
    fn urls() {
        let cases = [
            ("example.com", "https://example.com/"),
            ("Example.COM", "https://example.com/"),
            ("example.com/", "https://example.com/"),
            ("example.com/a/b?c=d#e", "https://example.com/a/b?c=d#e"),
            ("www.example.co.uk", "https://www.example.co.uk/"),
            (
                "sub.domain.example.org/path",
                "https://sub.domain.example.org/path",
            ),
            ("http://example.com", "http://example.com/"),
            ("https://example.com", "https://example.com/"),
            ("HTTPS://Example.com/X", "https://example.com/X"),
            ("localhost", "http://localhost/"),
            ("localhost:3000", "http://localhost:3000/"),
            ("localhost:8080/api", "http://localhost:8080/api"),
            ("127.0.0.1", "http://127.0.0.1/"),
            ("127.0.0.1:5173", "http://127.0.0.1:5173/"),
            ("192.168.1.1", "http://192.168.1.1/"),
            ("10.0.0.5/admin", "http://10.0.0.5/admin"),
            ("8.8.8.8", "https://8.8.8.8/"),
            ("[::1]", "http://[::1]/"),
            ("[::1]:8000", "http://[::1]:8000/"),
            ("printer.local", "http://printer.local/"),
            ("nas.lan:5000", "http://nas.lan:5000/"),
            ("example.com:8443", "https://example.com:8443/"),
            ("xn--bcher-kva.example", "https://xn--bcher-kva.example/"),
            ("bücher.de", "https://xn--bcher-kva.de/"),
            ("example.com.", "https://example.com./"),
            ("node.js", "https://node.js/"),
            ("go.dev", "https://go.dev/"),
            ("void://settings", "void://settings"),
            ("about:blank", "about:blank"),
            ("file:///C:/Users/me/a.html", "file:///C:/Users/me/a.html"),
            (
                "view-source:https://example.com",
                "view-source:https://example.com",
            ),
            ("mailto:me@example.com", "mailto:me@example.com"),
            ("  example.com  ", "https://example.com/"),
        ];
        for (input, want) in cases {
            assert_eq!(r(input), want, "input {input:?}");
        }
    }

    #[test]
    fn searches() {
        let cases = [
            "hello",
            "hello world",
            "rust borrow checker",
            "what is example.com",
            "example.com is down",
            "1+1",
            "3.14",
            "c++",
            "localhost is",
            "foo.b",
            "foo.123",
            "-bad-.com",
            "javascript:alert(1)",
            "javascript:void 0",
            "example:com",
            "http:",
            "localhost:abc",
            "example.com:99999",
            "e.g",
            "me@example.com",
        ];
        for input in cases {
            assert_eq!(r(input), search(input), "input {input:?}");
        }
    }

    #[test]
    fn forced_search() {
        assert_eq!(r("?example.com"), search("example.com"));
        assert_eq!(r("? two words"), search("two words"));
    }

    #[test]
    fn empty() {
        assert_eq!(resolve("", Engine::DuckDuckGo), None);
        assert_eq!(resolve("   ", Engine::DuckDuckGo), None);
    }

    #[test]
    fn engines() {
        assert_eq!(
            Engine::Brave.search_url("a b&c"),
            "https://search.brave.com/search?q=a+b%26c"
        );
        assert_eq!(Engine::from_id("google"), Engine::Google);
        assert_eq!(Engine::from_id("nope"), Engine::DuckDuckGo);
    }

    #[test]
    fn local_hosts() {
        for h in [
            "localhost",
            "a.localhost",
            "printer.local",
            "10.1.2.3",
            "172.16.0.1",
            "[::1]",
            "[fd00::1]",
        ] {
            assert!(is_local(h), "{h}");
        }
        for h in [
            "example.com",
            "8.8.8.8",
            "[2001:db8::1]",
            "local.example.com",
        ] {
            assert!(!is_local(h), "{h}");
        }
    }

    #[test]
    fn display() {
        assert_eq!(
            display_parts("https://www.example.co.uk/a?b=1"),
            ("www.".into(), "example.co.uk".into(), "/a?b=1".into())
        );
        assert_eq!(
            display_parts("http://login.example.com/"),
            ("http://login.".into(), "example.com".into(), "".into())
        );
    }

    #[test]
    fn upgrades() {
        let cases = [
            ("http://example.com/", Some("https://example.com/")),
            (
                "http://example.com/a?b=c#d",
                Some("https://example.com/a?b=c#d"),
            ),
            ("https://example.com/", None),
            ("http://example.com:8080/", None),
            ("http://localhost/", None),
            ("http://192.168.1.1/", None),
            ("http://8.8.8.8/", None),
            ("http://printer.local/", None),
            ("ftp://example.com/", None),
        ];
        for (input, want) in cases {
            assert_eq!(https_upgrade(input).as_deref(), want, "input {input:?}");
        }
    }
}
