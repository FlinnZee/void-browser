use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
struct ParamFile {
    params: Vec<String>,
}

#[derive(Deserialize)]
struct DebounceFile {
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
struct Rule {
    host: String,
    path: String,
    params: Vec<String>,
}

pub struct Cleaner {
    exact: Vec<String>,
    prefix: Vec<String>,
    rules: Vec<Rule>,
}

impl Default for Cleaner {
    fn default() -> Self {
        Self::new()
    }
}

impl Cleaner {
    pub fn new() -> Self {
        let params: ParamFile =
            serde_json::from_str(include_str!("../../../shared/privacy/tracking-params.json"))
                .expect("tracking-params.json");
        let debounce: DebounceFile =
            serde_json::from_str(include_str!("../../../shared/privacy/debounce.json"))
                .expect("debounce.json");
        let (prefix, exact): (Vec<_>, Vec<_>) =
            params.params.into_iter().partition(|p| p.ends_with('*'));
        Cleaner {
            exact,
            prefix: prefix
                .into_iter()
                .map(|p| p.trim_end_matches('*').to_string())
                .collect(),
            rules: debounce.rules,
        }
    }

    fn tracked(&self, name: &str) -> bool {
        self.exact.iter().any(|p| p == name)
            || self.prefix.iter().any(|p| name.starts_with(p.as_str()))
    }

    /// Returns the URL without tracking parameters, or `None` when nothing changes.
    pub fn strip(&self, raw: &str) -> Option<String> {
        let mut url = Url::parse(raw).ok()?;
        if !matches!(url.scheme(), "http" | "https") || url.query().is_none() {
            return None;
        }
        let query = url.query().unwrap_or("").to_string();
        let parts: Vec<&str> = query.split('&').collect();
        let kept: Vec<&str> = parts
            .iter()
            .copied()
            .filter(|part| {
                let key = part.split('=').next().unwrap_or("");
                let key: String = url::form_urlencoded::parse(key.as_bytes())
                    .map(|(k, _)| k.into_owned())
                    .next()
                    .unwrap_or_default();
                !self.tracked(&key)
            })
            .collect();
        if kept.len() == parts.len() {
            return None;
        }
        let joined = kept.join("&");
        url.set_query(if joined.is_empty() {
            None
        } else {
            Some(&joined)
        });
        Some(url.into())
    }

    /// Follows known tracking redirectors to their target without loading them.
    pub fn debounce(&self, raw: &str) -> Option<String> {
        let url = Url::parse(raw).ok()?;
        let host = url.host_str()?;
        let rule = self.rules.iter().find(|r| {
            host.eq_ignore_ascii_case(&r.host) && (r.path == "*" || url.path() == r.path)
        })?;
        let target = url
            .query_pairs()
            .find(|(k, _)| rule.params.iter().any(|p| p == k))
            .map(|(_, v)| v.into_owned())?;
        let target = Url::parse(&target).ok()?;
        if !matches!(target.scheme(), "http" | "https") {
            return None;
        }
        Some(target.into())
    }

    /// Debounce, then strip. `None` when the URL is already clean.
    pub fn clean(&self, raw: &str) -> Option<String> {
        let hop = self.debounce(raw);
        let base = hop.as_deref().unwrap_or(raw);
        match self.strip(base) {
            Some(s) => Some(s),
            None => hop,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip() {
        let c = Cleaner::new();
        let cases: &[(&str, Option<&str>)] = &[
            (
                "https://example.com/?utm_source=x",
                Some("https://example.com/"),
            ),
            (
                "https://example.com/a?id=5&utm_medium=y",
                Some("https://example.com/a?id=5"),
            ),
            (
                "https://example.com/?fbclid=abc&q=1",
                Some("https://example.com/?q=1"),
            ),
            (
                "https://example.com/?gclid=1&msclkid=2",
                Some("https://example.com/"),
            ),
            ("https://example.com/?UTM_SOURCE=x", None),
            ("https://example.com/?q=1#utm_source=x", None),
            (
                "https://example.com/?q=1&utm_campaign=z#frag",
                Some("https://example.com/?q=1#frag"),
            ),
            (
                "https://example.com/?q=a+b&igshid=1",
                Some("https://example.com/?q=a+b"),
            ),
            (
                "https://example.com/?flag&utm_source=1&x=%2F",
                Some("https://example.com/?flag&x=%2F"),
            ),
            ("https://example.com/", None),
            ("https://example.com/?q=1", None),
            ("https://example.com/?utmost=1", None),
            (
                "https://example.com/?ga_x=1&gaz=2",
                Some("https://example.com/?gaz=2"),
            ),
            (
                "https://example.com/?mtm_campaign=a",
                Some("https://example.com/"),
            ),
            (
                "http://example.com/?_hsenc=1&p=2",
                Some("http://example.com/?p=2"),
            ),
            ("ftp://example.com/?utm_source=x", None),
            ("void://settings?utm_source=x", None),
            ("not a url", None),
            ("https://login.example.com/oauth?state=abc&code=xyz", None),
            (
                "https://accounts.example.com/cb?code=1&state=2&utm_source=mail",
                Some("https://accounts.example.com/cb?code=1&state=2"),
            ),
            (
                "https://shop.example/?srsltid=AfmBO",
                Some("https://shop.example/"),
            ),
        ];
        for (input, want) in cases {
            assert_eq!(c.strip(input).as_deref(), *want, "{input}");
        }
    }

    #[test]
    fn debounce() {
        let c = Cleaner::new();
        let cases: &[(&str, Option<&str>)] = &[
            (
                "https://www.google.com/url?q=https://example.com/&sa=D",
                Some("https://example.com/"),
            ),
            (
                "https://www.google.com/url?url=https%3A%2F%2Fexample.com%2Fa",
                Some("https://example.com/a"),
            ),
            (
                "https://l.facebook.com/l.php?u=https%3A%2F%2Fexample.org%2F&h=x",
                Some("https://example.org/"),
            ),
            (
                "https://www.youtube.com/redirect?q=https://example.net/&v=1",
                Some("https://example.net/"),
            ),
            (
                "https://out.reddit.com/t3_x?url=https%3A%2F%2Fexample.com%2F",
                Some("https://example.com/"),
            ),
            ("https://www.google.com/url?q=javascript:alert(1)", None),
            ("https://www.google.com/url?q=not-a-url", None),
            ("https://www.google.com/search?q=https://example.com/", None),
            ("https://evil.example/url?q=https://example.com/", None),
            ("https://l.facebook.com/other?u=https://example.com/", None),
        ];
        for (input, want) in cases {
            assert_eq!(c.debounce(input).as_deref(), *want, "{input}");
        }
    }

    #[test]
    fn clean_both() {
        let c = Cleaner::new();
        assert_eq!(
            c.clean("https://www.google.com/url?q=https://example.com/?utm_source=g")
                .as_deref(),
            Some("https://example.com/")
        );
        assert_eq!(c.clean("https://example.com/"), None);
        let once = c.clean("https://example.com/?fbclid=1").unwrap();
        assert_eq!(c.clean(&once), None);
    }
}
