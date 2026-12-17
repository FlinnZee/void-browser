//! Filter list text before it reaches the engine: the list catalog, uBlock
//! Origin's `!#if` / `!#include` directives and the sanity checks a download
//! has to pass.

use serde::Deserialize;

/// Lists bigger than this are refused. EasyList is about 2 MB.
pub const MAX_LIST_BYTES: usize = 8 << 20;
/// A real list has thousands of rules; an error page or a captive portal
/// login has none.
const MIN_RULES: usize = 50;
/// Included sublists per list. uBlock filters has about a dozen.
pub const MAX_INCLUDES: usize = 32;

#[derive(Debug, Clone, Deserialize)]
pub struct ListInfo {
    pub id: String,
    pub name: String,
    /// Tried in order; the first is the list's official home.
    pub urls: Vec<String>,
    pub license: String,
    /// Vetted lists may run scriptlets that need trust (6.6 step 7 of the
    /// spec). Everything else gets network and cosmetic rules only.
    #[serde(default)]
    pub trusted: bool,
}

#[derive(Deserialize)]
struct Catalog {
    lists: Vec<ListInfo>,
}

/// The Standard level's lists, from `shared/shield/lists.json`.
pub fn catalog() -> Vec<ListInfo> {
    let c: Catalog = serde_json::from_str(include_str!("../../../../shared/shield/lists.json"))
        .expect("lists.json");
    c.lists
}

/// Tokens that are true in Void for `!#if` blocks. Everything else is
/// false, including `cap_html_filtering` (no response body filtering) and
/// `ext_ubol` (uBlock Origin Lite).
const TRUE_TOKENS: &[&str] = &[
    "env_chromium",
    "env_edge",
    "env_legacy",
    "cap_user_stylesheet",
    "ext_ublock",
    "ext_ubo",
];

const MAX_CONDITION: usize = 256;

fn token(t: &str) -> bool {
    TRUE_TOKENS.contains(&t)
}

/// Evaluates a uBlock `!#if` condition: tokens, `!`, `&&`, `||` and
/// parentheses. Anything it cannot read counts as false.
fn eval(expr: &str) -> bool {
    // Real conditions are a few tokens long. The cap also bounds the
    // parser's recursion, which a line of `!!!!...` would otherwise drive.
    if expr.len() > MAX_CONDITION {
        return false;
    }
    let toks = lex(expr);
    let mut p = Parser { toks: &toks, i: 0 };
    let v = p.or();
    v.filter(|_| p.i == toks.len()).unwrap_or(false)
}

#[derive(Debug, PartialEq)]
enum Tok<'a> {
    Word(&'a str),
    Not,
    And,
    Or,
    Open,
    Close,
}

fn lex(s: &str) -> Vec<Tok<'_>> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' => i += 1,
            b'!' => {
                out.push(Tok::Not);
                i += 1;
            }
            b'(' => {
                out.push(Tok::Open);
                i += 1;
            }
            b')' => {
                out.push(Tok::Close);
                i += 1;
            }
            b'&' if b.get(i + 1) == Some(&b'&') => {
                out.push(Tok::And);
                i += 2;
            }
            b'|' if b.get(i + 1) == Some(&b'|') => {
                out.push(Tok::Or);
                i += 2;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                out.push(Tok::Word(&s[start..i]));
            }
            _ => {
                // Unknown character: make the whole condition unreadable.
                out.push(Tok::Close);
                out.push(Tok::Close);
                i += 1;
            }
        }
    }
    out
}

struct Parser<'a, 'b> {
    toks: &'b [Tok<'a>],
    i: usize,
}

impl Parser<'_, '_> {
    fn or(&mut self) -> Option<bool> {
        let mut v = self.and()?;
        while self.toks.get(self.i) == Some(&Tok::Or) {
            self.i += 1;
            v |= self.and()?;
        }
        Some(v)
    }

    fn and(&mut self) -> Option<bool> {
        let mut v = self.unary()?;
        while self.toks.get(self.i) == Some(&Tok::And) {
            self.i += 1;
            v &= self.unary()?;
        }
        Some(v)
    }

    fn unary(&mut self) -> Option<bool> {
        match self.toks.get(self.i)? {
            Tok::Not => {
                self.i += 1;
                Some(!self.unary()?)
            }
            Tok::Open => {
                self.i += 1;
                let v = self.or()?;
                if self.toks.get(self.i) != Some(&Tok::Close) {
                    return None;
                }
                self.i += 1;
                Some(v)
            }
            Tok::Word(w) => {
                self.i += 1;
                Some(token(w))
            }
            _ => None,
        }
    }
}

/// The result of running the directives over a list.
#[derive(Debug, Default, PartialEq)]
pub struct Processed {
    /// The lines that apply to Void, directives removed.
    pub text: String,
    /// Sublists named by `!#include` in active blocks, in order.
    pub includes: Vec<String>,
}

/// Applies `!#if` / `!#else` / `!#endif` and collects `!#include` names.
/// Unbalanced directives are tolerated the way uBlock does: a stray
/// `!#endif` is ignored and an open block ends with the list.
pub fn preprocess(list: &str) -> Processed {
    let mut out = Processed {
        text: String::with_capacity(list.len()),
        includes: Vec::new(),
    };
    // Each open block: (was the parent active, is this branch active).
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut active = true;
    for line in list.lines() {
        let t = line.trim_end_matches('\r');
        if let Some(rest) = t
            .strip_prefix("!#if")
            .filter(|r| r.starts_with([' ', '\t']))
        {
            let cond = eval(rest.trim());
            stack.push((active, cond));
            active = active && cond;
            continue;
        }
        if t.trim_end() == "!#else" {
            if let Some((parent, cond)) = stack.last_mut() {
                *cond = !*cond;
                active = *parent && *cond;
            }
            continue;
        }
        if t.trim_end() == "!#endif" {
            if let Some((parent, _)) = stack.pop() {
                active = parent;
            }
            continue;
        }
        if !active {
            continue;
        }
        if let Some(name) = t.strip_prefix("!#include ") {
            let name = name.trim();
            if include_ok(name) && out.includes.len() < MAX_INCLUDES {
                out.includes.push(name.to_string());
            }
            continue;
        }
        out.text.push_str(t);
        out.text.push('\n');
    }
    out
}

/// Only plain file names next to the parent list: no paths, no schemes.
pub fn include_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.ends_with(".txt")
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// The URL of an included sublist: the parent's directory plus the name.
pub fn include_url(parent: &str, name: &str) -> Option<String> {
    if !include_ok(name) {
        return None;
    }
    let base = parent.split(['?', '#']).next().unwrap_or(parent);
    let cut = base.rfind('/')?;
    Some(format!("{}{name}", &base[..=cut]))
}

/// Downloads a list through `fetch`, applies its directives and inlines its
/// `!#include` sublists (one level, as uBlock does). The first URL that
/// gives a valid list wins. Returns the text the engine reads and the URL
/// it came from.
pub fn assemble(
    urls: &[String],
    mut fetch: impl FnMut(&str) -> Result<String, String>,
) -> Result<(String, String), String> {
    let mut last = String::from("no URL");
    for url in urls {
        let text = match fetch(url) {
            Ok(t) => t,
            Err(e) => {
                last = format!("{url}: {e}");
                continue;
            }
        };
        if let Err(e) = check(&text) {
            last = format!("{url}: {e:?}");
            continue;
        }
        let main = preprocess(&text);
        // Rules hidden in blocks that are false here do not count.
        if let Err(e) = check(&main.text) {
            last = format!("{url}: {e:?} after directives");
            continue;
        }
        let mut out = main.text;
        let mut ok = true;
        for name in &main.includes {
            let Some(sub_url) = include_url(url, name) else {
                continue;
            };
            // Sublists may carry their own `!#if` blocks, and are checked
            // after them; their own includes are not followed.
            match fetch(&sub_url).and_then(|t| {
                let t = preprocess(&t).text;
                check_include(&t).map_err(|e| format!("{e:?}"))?;
                Ok(t)
            }) {
                Ok(t) => {
                    if out.len() + t.len() > MAX_LIST_BYTES * 2 {
                        last = format!("{url}: too big with includes");
                        ok = false;
                        break;
                    }
                    out.push_str(&t);
                }
                Err(e) => {
                    last = format!("{sub_url}: {e}");
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            return Ok((out, url.clone()));
        }
    }
    Err(last)
}

#[derive(Debug, PartialEq)]
pub enum Bad {
    TooBig,
    NotAList,
    TooFewRules,
}

/// A downloaded list must look like a filter list: not too big, not HTML,
/// and with enough rule lines. Upstream lists are not signed, so this and
/// HTTPS are all there is (spec 6.18.3).
pub fn check(text: &str) -> Result<(), Bad> {
    check_part(text, MIN_RULES)
}

/// Same as [`check`], for a sublist, which may be short.
pub fn check_include(text: &str) -> Result<(), Bad> {
    check_part(text, 1)
}

fn check_part(text: &str, min: usize) -> Result<(), Bad> {
    if text.len() > MAX_LIST_BYTES {
        return Err(Bad::TooBig);
    }
    let head = text.trim_start_matches('\u{feff}').trim_start();
    let lower: String = head
        .chars()
        .take(64)
        .collect::<String>()
        .to_ascii_lowercase();
    if lower.starts_with("<!doctype") || lower.starts_with("<html") || lower.starts_with('{') {
        return Err(Bad::NotAList);
    }
    let rules = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('!') && !l.starts_with('['))
        .take(min)
        .count();
    if rules < min {
        return Err(Bad::TooFewRules);
    }
    Ok(())
}

/// Reads `! Expires: 4 days` / `! Expires: 8 hours` from the list header, in
/// hours, clamped to 1 hour..14 days. `None` when the header has none.
pub fn expires_hours(text: &str) -> Option<u64> {
    for line in text.lines().take(40) {
        let Some(rest) = line.trim().strip_prefix('!') else {
            if line.trim().starts_with('[') || line.trim().is_empty() {
                continue;
            }
            break;
        };
        let Some(v) = rest.trim().strip_prefix("Expires:") else {
            continue;
        };
        let mut it = v.split_whitespace();
        let n: u64 = it.next()?.parse().ok()?;
        let unit = it.next().unwrap_or("days");
        let unit = unit.to_ascii_lowercase();
        let h = if unit.starts_with("min") {
            n.div_ceil(60)
        } else if unit.starts_with('h') {
            n
        } else if unit.starts_with('d') {
            n.saturating_mul(24)
        } else {
            return None;
        };
        return Some(h.clamp(1, 14 * 24));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions() {
        assert!(eval("env_chromium"));
        assert!(!eval("env_firefox"));
        assert!(eval("!env_mobile"));
        assert!(eval("env_chromium && !ext_ubol"));
        assert!(!eval("env_chromium && ext_ubol"));
        assert!(eval("env_firefox || env_chromium"));
        assert!(eval("!(env_firefox || env_safari)"));
        assert!(!eval("cap_html_filtering"));
        assert!(!eval("env_chromium && ("));
        assert!(!eval("env_chromium $"));
        assert!(!eval(""));
        assert!(!eval(&"!".repeat(200_000)));
        assert!(!eval(&format!(
            "{}env_chromium{}",
            "(".repeat(100_000),
            ")".repeat(100_000)
        )));
        assert!(eval(&format!("{}env_chromium", "!!".repeat(60))));
    }

    #[test]
    fn blocks_and_includes() {
        let list = "a\n!#if env_firefox\nb\n!#else\nc\n!#if env_mobile\n!#include m.txt\n!#endif\n!#endif\n!#include g.txt\n!#include ../x.txt\n!#include https://evil/x.txt\nd\n!#endif\ne\n";
        let p = preprocess(list);
        assert_eq!(p.text, "a\nc\nd\ne\n");
        assert_eq!(p.includes, vec!["g.txt"]);
    }

    #[test]
    fn tab_after_if() {
        assert_eq!(preprocess("!#if\tenv_firefox\nx\n!#endif\ny").text, "y\n");
        assert_eq!(preprocess("!#ifx\nz").text, "!#ifx\nz\n");
    }

    #[test]
    fn nested_inactive_else() {
        let list = "!#if env_firefox\n!#if env_chromium\nx\n!#else\ny\n!#endif\n!#endif\nz";
        assert_eq!(preprocess(list).text, "z\n");
    }

    #[test]
    fn include_urls() {
        assert_eq!(
            include_url("https://h/filters/filters.txt", "filters-2024.txt").as_deref(),
            Some("https://h/filters/filters-2024.txt")
        );
        assert_eq!(
            include_url("https://h/f/x.txt?v=a/b", "s.txt").as_deref(),
            Some("https://h/f/s.txt")
        );
        assert_eq!(include_url("https://h/f/x.txt", "a/b.txt"), None);
        assert_eq!(include_url("https://h/f/x.txt", ".hidden.txt"), None);
    }

    #[test]
    fn rules_behind_false_blocks_do_not_count() {
        let hidden = format!(
            "! Title: x\n!#if env_firefox\n{}!#endif\n",
            "||a.example^\n".repeat(60)
        );
        let urls = vec!["https://h/l.txt".to_string()];
        assert!(assemble(&urls, |_| Ok(hidden.clone())).is_err());

        let main = format!(
            "! Title: m\n{}!#include s.txt\n",
            "||m.example^\n".repeat(60)
        );
        let sub = "!#if env_firefox\n||s.example^\n!#endif\n".to_string();
        let got = assemble(&urls, |u| {
            if u.ends_with("s.txt") {
                Ok(sub.clone())
            } else {
                Ok(main.clone())
            }
        });
        assert!(got.is_err());
    }

    #[test]
    fn checks() {
        let ok = "[Adblock Plus 2.0]\n! Title: x\n".to_string() + &"||ads.example^\n".repeat(60);
        assert_eq!(check(&ok), Ok(()));
        assert_eq!(check("<!DOCTYPE html><html>"), Err(Bad::NotAList));
        assert_eq!(check("! Title: x\n||a^\n"), Err(Bad::TooFewRules));
        assert_eq!(check_include("||a^\n"), Ok(()));
        let big = "x".repeat(MAX_LIST_BYTES + 1);
        assert_eq!(check(&big), Err(Bad::TooBig));
    }

    #[test]
    fn expiry() {
        assert_eq!(
            expires_hours("[Adblock Plus 2.0]\n! Expires: 4 days (update frequency)\n"),
            Some(96)
        );
        assert_eq!(expires_hours("! Title: q\n! Expires: 8 hours\n"), Some(8));
        assert_eq!(expires_hours("! Title: q\n||a^\n! Expires: 1 days\n"), None);
        assert_eq!(expires_hours("! Expires: 900 days\n"), Some(336));
        assert_eq!(expires_hours("! Expires: 30 minutes\n"), Some(1));
        assert_eq!(expires_hours("! Expires: 90 min\n"), Some(2));
        assert_eq!(expires_hours("! Expires: 6 hrs\n"), Some(6));
        assert_eq!(expires_hours("! Expires: 3 weeks\n"), None);
        assert_eq!(expires_hours("! Expires: 2\n"), Some(48));
        assert_eq!(
            expires_hours("! Expires: 18446744073709551615 days\n"),
            Some(336)
        );
    }

    #[test]
    fn assembles_with_includes() {
        let rules = "||x.example^\n".repeat(60);
        let main = format!(
            "! Title: m\n{rules}!#include sub.txt\n!#if env_firefox\n!#include ff.txt\n!#endif\n"
        );
        let urls = vec![
            "https://down.example/l/main.txt".to_string(),
            "https://mirror.example/l/main.txt".to_string(),
        ];
        let mut asked = Vec::new();
        let (text, from) = assemble(&urls, |u| {
            asked.push(u.to_string());
            match u {
                "https://down.example/l/main.txt" => Err("offline".into()),
                "https://mirror.example/l/main.txt" => Ok(main.clone()),
                "https://mirror.example/l/sub.txt" => {
                    Ok("!#if !env_mobile\n||sub.example^\n!#endif\n".into())
                }
                _ => Err("404".into()),
            }
        })
        .unwrap();
        assert_eq!(from, "https://mirror.example/l/main.txt");
        assert!(text.ends_with("||sub.example^\n"), "{text}");
        assert!(!asked.iter().any(|u| u.ends_with("ff.txt")));

        let err = assemble(&urls[1..], |u| {
            if u.ends_with("main.txt") {
                Ok(main.clone())
            } else {
                Err("404".into())
            }
        });
        assert!(err.is_err());
    }

    #[test]
    fn catalog_is_sane() {
        let c = catalog();
        assert!(c.len() >= 3);
        for l in &c {
            assert!(!l.urls.is_empty(), "{}", l.id);
            assert!(l.urls.iter().all(|u| u.starts_with("https://")), "{}", l.id);
            assert!(!l.license.is_empty(), "{}", l.id);
        }
    }
}
