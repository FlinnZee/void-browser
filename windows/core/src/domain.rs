/// The registrable domain ("site") of a host, using the public suffix list.
/// Falls back to the host itself for IPs, single labels and unknown suffixes.
pub fn site(host: &str) -> String {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return host;
    }
    match psl::domain_str(&host) {
        Some(d) => d.to_string(),
        None => host,
    }
}

/// True when `host` is `parent` or a subdomain of it.
pub fn within(host: &str, parent: &str) -> bool {
    let host = host.trim_end_matches('.');
    host.len() >= parent.len()
        && host[host.len() - parent.len()..].eq_ignore_ascii_case(parent)
        && (host.len() == parent.len() || host.as_bytes()[host.len() - parent.len() - 1] == b'.')
}

pub fn same_site(a: &str, b: &str) -> bool {
    site(a) == site(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites() {
        let cases = [
            ("www.example.com", "example.com"),
            ("example.com", "example.com"),
            ("a.b.example.co.uk", "example.co.uk"),
            ("foo.github.io", "foo.github.io"),
            ("WWW.Example.COM.", "example.com"),
            ("127.0.0.1", "127.0.0.1"),
            ("localhost", "localhost"),
            ("[::1]", "[::1]"),
        ];
        for (host, want) in cases {
            assert_eq!(site(host), want, "{host}");
        }
    }

    #[test]
    fn within_parent() {
        assert!(within("ads.example.com", "example.com"));
        assert!(within("example.com", "example.com"));
        assert!(within("A.Example.com", "example.com"));
        assert!(!within("badexample.com", "example.com"));
        assert!(!within("example.com", "ads.example.com"));
    }

    #[test]
    fn sites_match() {
        assert!(same_site("cdn.example.com", "www.example.com"));
        assert!(!same_site("a.github.io", "b.github.io"));
    }
}
