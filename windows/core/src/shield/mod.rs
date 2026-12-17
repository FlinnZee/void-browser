use std::collections::HashSet;

use serde::Deserialize;

use crate::domain;

pub mod filters;
pub mod standard;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    Off,
    Lite,
    #[default]
    Standard,
}

impl Level {
    pub fn id(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Lite => "lite",
            Level::Standard => "standard",
        }
    }

    pub fn from_id(id: &str) -> Level {
        match id {
            "off" => Level::Off,
            "lite" => Level::Lite,
            _ => Level::Standard,
        }
    }
}

#[derive(Deserialize)]
struct RuleFile {
    domains: Vec<String>,
}

/// The built-in table. Lookup walks the request host's labels from the full
/// host up to the registrable domain, so cost is O(labels) and nothing is
/// allocated beyond the lowercase copy.
pub struct Lite {
    hosts: HashSet<String>,
}

impl Default for Lite {
    fn default() -> Self {
        Self::new()
    }
}

impl Lite {
    pub fn new() -> Self {
        let file: RuleFile = serde_json::from_str(include_str!(
            "../../../../shared/shield/fallback-rules.json"
        ))
        .expect("fallback-rules.json");
        Lite {
            hosts: file
                .domains
                .into_iter()
                .map(|d| d.to_ascii_lowercase())
                .collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.hosts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    fn listed(&self, host: &str) -> bool {
        let mut rest = host;
        loop {
            if self.hosts.contains(rest) {
                return true;
            }
            match rest.find('.') {
                Some(i) => rest = &rest[i + 1..],
                None => return false,
            }
        }
    }

    /// Should a subresource from `host` be blocked on a page whose top-level host
    /// is `top`? First-party requests are never blocked.
    pub fn blocks(&self, host: &str, top: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if !top.is_empty() && domain::same_site(&host, top) {
            return false;
        }
        self.listed(&host)
    }
}

/// Is `host` covered by one of the paused sites (host or any subdomain)?
pub fn paused(host: &str, sites: &[String]) -> bool {
    sites.iter().any(|s| domain::within(host, s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn third_party_only() {
        let l = Lite::new();
        let cases = [
            ("www.googletagmanager.com", "news.example.com", true),
            ("googletagmanager.com", "example.com", true),
            ("stats.g.doubleclick.net", "example.com", true),
            ("securepubads.g.doubleclick.net", "", true),
            ("cdn.example.com", "www.example.com", false),
            ("www.google-analytics.com", "analytics.google.com", true),
            ("doubleclick.net", "www.doubleclick.net", false),
            ("notdoubleclick.net", "example.com", false),
            ("connect.facebook.net", "example.com", true),
            ("static.xx.fbcdn.net", "example.com", false),
            ("www.facebook.com", "example.com", false),
            ("STATIC.HOTJAR.COM", "example.com", true),
            ("example.com", "example.com", false),
        ];
        for (host, top, want) in cases {
            assert_eq!(l.blocks(host, top), want, "{host} on {top}");
        }
        assert!(l.len() > 50);
    }

    #[test]
    fn pause() {
        let sites = vec!["example.com".to_string()];
        assert!(paused("example.com", &sites));
        assert!(paused("www.example.com", &sites));
        assert!(!paused("example.org", &sites));
        assert!(!paused("badexample.com", &sites));
    }
}
