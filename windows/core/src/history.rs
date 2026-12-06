use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last: u64,
}

/// Local browsing history kept in memory and saved as one JSON array.
/// Capped so lookups stay well under a frame.
#[derive(Default)]
pub struct History {
    entries: Vec<Entry>,
}

const CAP: usize = 20_000;

fn bare(url: &str) -> &str {
    let s = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    s.strip_prefix("www.").unwrap_or(s)
}

impl History {
    pub fn from_entries(entries: Vec<Entry>) -> Self {
        History { entries }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn visit(&mut self, url: &str, title: &str, now: u64) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        if let Some(e) = self.entries.iter_mut().find(|e| e.url == url) {
            e.visits = e.visits.saturating_add(1);
            e.last = now;
            if !title.is_empty() {
                e.title = title.to_string();
            }
            return;
        }
        if self.entries.len() >= CAP
            && let Some(i) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last)
                .map(|(i, _)| i)
        {
            self.entries.swap_remove(i);
        }
        self.entries.push(Entry {
            url: url.to_string(),
            title: title.to_string(),
            visits: 1,
            last: now,
        });
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.url == url) {
            e.title = title.to_string();
        }
    }

    pub fn remove(&mut self, url: &str) {
        self.entries.retain(|e| e.url != url);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Prefix matches on the URL (without scheme and `www.`) rank first, then
    /// word matches in the title. Ties go to frecency.
    pub fn complete(&self, query: &str, now: u64, limit: usize) -> Vec<&Entry> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let q_bare = bare(&q).to_string();
        let mut scored: Vec<(f64, &Entry)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let url = e.url.to_lowercase();
                let tier = if bare(&url).starts_with(&q_bare) {
                    3.0
                } else if url.contains(&q) {
                    2.0
                } else if e.title.to_lowercase().contains(&q) {
                    1.0
                } else {
                    return None;
                };
                let age_days = now.saturating_sub(e.last) as f64 / 86_400.0;
                let frecency = (e.visits as f64).ln_1p() / (1.0 + age_days / 7.0);
                let short = 1.0 / (1.0 + url.len() as f64 / 200.0);
                Some((tier * 10.0 + frecency + short, e))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.into_iter().take(limit).map(|(_, e)| e).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> History {
        let mut h = History::default();
        h.visit("https://github.com/", "GitHub", 1000);
        h.visit("https://github.com/", "GitHub", 2000);
        h.visit("https://www.rust-lang.org/learn", "Learn Rust", 1500);
        h.visit("https://docs.rs/url", "url - Rust", 1500);
        h.visit("https://example.com/github-tips", "Tips", 1500);
        h.visit("void://settings", "Settings", 1500);
        h
    }

    #[test]
    fn prefix_first() {
        let h = sample();
        let got: Vec<&str> = h
            .complete("git", 3000, 5)
            .iter()
            .map(|e| e.url.as_str())
            .collect();
        assert_eq!(
            got,
            ["https://github.com/", "https://example.com/github-tips"]
        );
    }

    #[test]
    fn skips_www_and_scheme() {
        let h = sample();
        assert_eq!(
            h.complete("rust-lang", 3000, 5)[0].url,
            "https://www.rust-lang.org/learn"
        );
        assert_eq!(
            h.complete("https://docs", 3000, 5)[0].url,
            "https://docs.rs/url"
        );
    }

    #[test]
    fn title_match() {
        let h = sample();
        let got = h.complete("learn", 3000, 5);
        assert_eq!(got[0].url, "https://www.rust-lang.org/learn");
        assert!(h.complete("zzz", 3000, 5).is_empty());
        assert!(h.complete("  ", 3000, 5).is_empty());
    }

    #[test]
    fn visits_merge() {
        let h = sample();
        assert_eq!(h.entries().len(), 4);
        assert_eq!(h.entries()[0].visits, 2);
    }

    #[test]
    fn cap_evicts_oldest() {
        let mut h = History::default();
        for i in 0..CAP as u64 + 1 {
            h.visit(&format!("https://e.com/{i}"), "", i);
        }
        assert_eq!(h.entries().len(), CAP);
        assert!(!h.entries().iter().any(|e| e.url == "https://e.com/0"));
    }
}
