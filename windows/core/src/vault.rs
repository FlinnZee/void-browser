//! Password import and export formats, and which saved logins belong to a page.

use std::collections::BTreeMap;

use serde_json::Value;
use url::Url;

use crate::domain;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub origin: String,
    pub username: String,
    pub password: String,
    pub note: String,
}

#[derive(Debug, Default)]
pub struct Import {
    pub logins: Vec<Login>,
    pub skipped: usize,
    pub format: &'static str,
}

/// `scheme://host[:port]` for http and https URLs. Everything else (android
/// app links, file paths, garbage) has no origin and cannot be filled.
pub fn origin(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let url = Url::parse(raw)
        .or_else(|_| Url::parse(&format!("https://{raw}")))
        .ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    if !host.contains('.') && host != "localhost" && !host.starts_with('[') {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

/// Reads an export from Chrome, Edge, Brave, Firefox, Bitwarden (CSV or
/// unencrypted JSON) or any CSV with url, username and password columns.
pub fn parse_import(text: &str) -> Result<Import, String> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with('{') {
        return parse_bitwarden_json(text);
    }
    let mut rows = csv_rows(text).into_iter();
    let header: Vec<String> = rows
        .next()
        .ok_or("The file is empty.")?
        .into_iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();
    let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let url = col(&[
        "url",
        "login_uri",
        "uri",
        "website",
        "web site",
        "origin",
        "login url",
    ]);
    let user = col(&[
        "username",
        "login_username",
        "user",
        "login",
        "email",
        "user name",
    ]);
    let pass = col(&["password", "login_password"]);
    let note = col(&["note", "notes", "extra", "comment"]);
    let kind = col(&["type"]);
    let (Some(url), Some(pass)) = (url, pass) else {
        return Err("This file has no url and password columns.".into());
    };
    let format = if header.iter().any(|h| h == "login_uri") {
        "Bitwarden"
    } else if header.iter().any(|h| h == "httprealm") {
        "Firefox"
    } else if header.first().is_some_and(|h| h == "name") {
        "Chrome"
    } else {
        "CSV"
    };

    let mut out = Import {
        format,
        ..Import::default()
    };
    let mut seen = BTreeMap::new();
    for row in rows {
        if row.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let get = |i: Option<usize>| i.and_then(|i| row.get(i)).map(|s| s.as_str()).unwrap_or("");
        if kind.is_some() && !matches!(get(kind), "login" | "1" | "") {
            continue;
        }
        let password = get(Some(pass));
        // Bitwarden puts every URI of an item into one field, comma separated.
        let origins: Vec<String> = get(Some(url)).split(',').filter_map(origin).collect();
        if password.is_empty() || origins.is_empty() {
            out.skipped += 1;
            continue;
        }
        for o in origins {
            let login = Login {
                origin: o,
                username: get(user).trim().to_string(),
                password: password.to_string(),
                note: get(note).to_string(),
            };
            seen.insert((login.origin.clone(), login.username.to_lowercase()), login);
        }
    }
    out.logins = seen.into_values().collect();
    Ok(out)
}

fn parse_bitwarden_json(text: &str) -> Result<Import, String> {
    let v: Value =
        serde_json::from_str(text).map_err(|_| "This JSON file is not a Bitwarden export.")?;
    if v["encrypted"] == true {
        return Err("This is an encrypted Bitwarden export. Export again without a password, or sign in to Bitwarden in Void instead.".into());
    }
    let items = v["items"]
        .as_array()
        .ok_or("This JSON file is not a Bitwarden export.")?;
    let mut out = Import {
        format: "Bitwarden",
        ..Import::default()
    };
    let mut seen = BTreeMap::new();
    for item in items.iter().filter(|i| i["type"] == 1) {
        let login = &item["login"];
        let password = login["password"].as_str().unwrap_or("");
        let origins: Vec<String> = login["uris"]
            .as_array()
            .map(|u| {
                u.iter()
                    .filter_map(|u| u["uri"].as_str())
                    .filter_map(origin)
                    .collect()
            })
            .unwrap_or_default();
        if password.is_empty() || origins.is_empty() {
            out.skipped += 1;
            continue;
        }
        for o in origins {
            let login = Login {
                origin: o,
                username: login["username"].as_str().unwrap_or("").trim().to_string(),
                password: password.to_string(),
                note: item["notes"].as_str().unwrap_or("").to_string(),
            };
            seen.insert((login.origin.clone(), login.username.to_lowercase()), login);
        }
    }
    out.logins = seen.into_values().collect();
    Ok(out)
}

/// Chrome's layout, which Chrome, Edge, Firefox and Bitwarden all import.
pub fn export_csv(logins: &[Login]) -> String {
    let mut out = String::from("name,url,username,password,note\r\n");
    for l in logins {
        let name = Url::parse(&l.origin)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let fields = [name.as_str(), &l.origin, &l.username, &l.password, &l.note];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

fn csv_field(s: &str) -> String {
    // A leading = + - @ would run as a formula when the file is opened in a
    // spreadsheet; quoting does not stop that, a leading apostrophe would
    // change the value, so these are only quoted like any other field.
    if s.contains([',', '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// RFC 4180 rows: quoted fields may hold commas, quotes and line breaks.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Bitwarden's per-URI match rules. `None` is the account default, base domain.
pub fn bitwarden_matches(uri: &str, rule: Option<u64>, page: &str) -> bool {
    let Ok(page_url) = Url::parse(page) else {
        return false;
    };
    let saved = Url::parse(uri.trim()).or_else(|_| Url::parse(&format!("http://{}", uri.trim())));
    match rule {
        None | Some(0) => {
            let (Ok(saved), Some(host)) = (saved, page_url.host_str()) else {
                return false;
            };
            saved.host_str().is_some_and(|h| domain::same_site(h, host))
        }
        Some(1) => saved.is_ok_and(|s| {
            s.host_str() == page_url.host_str()
                && s.port_or_known_default() == page_url.port_or_known_default()
        }),
        Some(2) => page_url.as_str().starts_with(uri.trim()),
        Some(3) => page_url.as_str() == uri.trim(),
        _ => false,
    }
}

/// Credential Manager's limit for the secret part of one credential.
pub const MAX_SECRET: usize = 5 * 512;

/// What goes in the encrypted part of a saved login: the password, then a
/// NUL and the note when there is one. The note is cut to fit.
pub fn pack_secret(password: &str, note: &str) -> Vec<u8> {
    let mut b = password.as_bytes().to_vec();
    if !note.is_empty() {
        b.push(0);
        let room = MAX_SECRET.saturating_sub(b.len());
        let mut cut = note.len().min(room);
        while !note.is_char_boundary(cut) {
            cut -= 1;
        }
        b.extend_from_slice(&note.as_bytes()[..cut]);
    }
    b
}

pub fn unpack_secret(b: &[u8]) -> (String, String) {
    let mut parts = b.splitn(2, |c| *c == 0);
    let password = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    let note = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    (password, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(origin: &str, username: &str, password: &str) -> Login {
        Login {
            origin: origin.into(),
            username: username.into(),
            password: password.into(),
            note: String::new(),
        }
    }

    #[test]
    fn origins() {
        let cases = [
            ("https://github.com/login?x=1", Some("https://github.com")),
            ("http://example.com:8080/a", Some("http://example.com:8080")),
            ("example.com", Some("https://example.com")),
            ("https://Example.COM/", Some("https://example.com")),
            ("http://localhost:3000/", Some("http://localhost:3000")),
            ("android://abc@com.example.app/", None),
            ("ftp://example.com/", None),
            ("", None),
            ("not a url", None),
        ];
        for (input, want) in cases {
            assert_eq!(origin(input).as_deref(), want, "input {input:?}");
        }
    }

    #[test]
    fn chrome_csv() {
        let csv = "\u{feff}name,url,username,password,note\r\n\
            github.com,https://github.com/login,alice,\"p,w\"\"1\",\r\n\
            app,android://x@com.app/,bob,secret,\r\n\
            nopass,https://example.com/,carol,,\r\n\
            multi,https://example.org/,dave,\"line1\nline2\",\"a note\"\r\n";
        let r = parse_import(csv).unwrap();
        assert_eq!(r.format, "Chrome");
        assert_eq!(r.skipped, 2);
        assert_eq!(
            r.logins,
            vec![
                login("https://example.org", "dave", "line1\nline2"),
                login("https://github.com", "alice", "p,w\"1"),
            ]
            .into_iter()
            .map(|mut l| {
                if l.username == "dave" {
                    l.note = "a note".into();
                }
                l
            })
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn firefox_csv() {
        let csv = "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\",\"timeCreated\",\"timeLastUsed\",\"timePasswordChanged\"\n\
            \"https://accounts.example.com\",\"eve\",\"pw\",,\"https://accounts.example.com\",\"{1}\",\"1\",\"1\",\"1\"\n";
        let r = parse_import(csv).unwrap();
        assert_eq!(r.format, "Firefox");
        assert_eq!(
            r.logins,
            vec![login("https://accounts.example.com", "eve", "pw")]
        );
    }

    #[test]
    fn bitwarden_csv() {
        let csv = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
            ,,login,Two sites,,,0,\"https://a.example.com,https://b.example.com/x\",frank,pw,\n\
            ,,note,Secret note,text,,0,,,,\n";
        let r = parse_import(csv).unwrap();
        assert_eq!(r.format, "Bitwarden");
        assert_eq!(r.skipped, 0);
        assert_eq!(
            r.logins,
            vec![
                login("https://a.example.com", "frank", "pw"),
                login("https://b.example.com", "frank", "pw"),
            ]
        );
    }

    #[test]
    fn bitwarden_json() {
        let json = r#"{"encrypted":false,"items":[
            {"type":1,"name":"x","notes":null,"login":{"username":"gina","password":"pw","uris":[{"match":null,"uri":"https://x.example.com/login"}]}},
            {"type":2,"name":"note","notes":"n"},
            {"type":1,"name":"y","login":{"username":"h","password":"","uris":[]}}]}"#;
        let r = parse_import(json).unwrap();
        assert_eq!(r.logins, vec![login("https://x.example.com", "gina", "pw")]);
        assert_eq!(r.skipped, 1);
        assert!(parse_import(r#"{"encrypted":true,"items":[]}"#).is_err());
    }

    #[test]
    fn duplicates_keep_last() {
        let csv = "url,username,password\nhttps://a.com,Ann,one\nhttps://a.com/x,ann,two\n";
        let r = parse_import(csv).unwrap();
        assert_eq!(r.logins, vec![login("https://a.com", "ann", "two")]);
    }

    #[test]
    fn rejects_unknown_csv() {
        assert!(parse_import("a,b,c\n1,2,3\n").is_err());
        assert!(parse_import("").is_err());
    }

    #[test]
    fn export_round_trip() {
        let logins = vec![
            login("https://github.com", "alice", "p,w\"1"),
            login("http://localhost:8080", "", "x\ny"),
        ];
        let csv = export_csv(&logins);
        assert!(csv.starts_with("name,url,username,password,note\r\n"));
        let mut back = parse_import(&csv).unwrap().logins;
        back.sort_by(|a, b| a.origin.cmp(&b.origin));
        let mut want = logins;
        want.sort_by(|a, b| a.origin.cmp(&b.origin));
        assert_eq!(back, want);
    }

    #[test]
    fn bitwarden_rules() {
        let page = "https://login.example.co.uk:443/signin?next=/";
        let exact = "https://login.example.co.uk/signin?next=/";
        let cases = [
            ("https://www.example.co.uk", None, true),
            ("example.co.uk", None, true),
            ("https://other.co.uk", None, false),
            ("https://login.example.co.uk", Some(1), true),
            ("https://www.example.co.uk", Some(1), false),
            ("https://login.example.co.uk:8443", Some(1), false),
            ("https://login.example.co.uk/signin", Some(2), true),
            ("https://login.example.co.uk/other", Some(2), false),
            (exact, Some(3), true),
            ("https://login.example.co.uk/signin", Some(3), false),
            ("^https://.*$", Some(4), false),
            ("https://www.example.co.uk", Some(5), false),
        ];
        for (uri, rule, want) in cases {
            assert_eq!(bitwarden_matches(uri, rule, page), want, "{uri} {rule:?}");
        }
    }

    #[test]
    fn secrets_pack() {
        assert_eq!(
            unpack_secret(&pack_secret("pw", "")),
            ("pw".into(), "".into())
        );
        assert_eq!(
            unpack_secret(&pack_secret("p w", "line\nnote")),
            ("p w".into(), "line\nnote".into())
        );
        let long = "é".repeat(2000);
        let b = pack_secret("pw", &long);
        assert!(b.len() <= MAX_SECRET);
        let (_, note) = unpack_secret(&b);
        assert!(note.chars().all(|c| c == 'é'));
    }
}
