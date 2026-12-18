use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;

/// Release signing key. The matching secret lives only in the CI secret store.
pub const PUBLIC_KEY: &str = "RWQEk6x+uyPVAiKhSPi5Czxci7WQZecAgqwfa+a63wDIs5j3sEFxCar+";

pub const MANIFEST_URL: &str =
    "https://github.com/FlinnZee/void-browser/releases/latest/download/latest.json";
const DOWNLOAD_PREFIX: &str = "https://github.com/FlinnZee/void-browser/releases/download/";

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub seq: u64,
    pub expires: u64,
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, PartialEq)]
pub enum Reject {
    Signature,
    Format,
    Expired,
    Replay,
    NotNewer,
    Source,
    /// A staged file does not match the hash in its signed manifest.
    Hash,
}

/// Checks the signature first, then every field. `last_seq` is the highest
/// sequence number seen so far; an older manifest is a replay.
pub fn verify(
    key: &str,
    body: &[u8],
    sig: &str,
    current: &str,
    last_seq: u64,
    now: u64,
) -> Result<Manifest, Reject> {
    let m = signed(key, body, sig)?;
    if m.expires <= now {
        return Err(Reject::Expired);
    }
    if m.seq <= last_seq {
        return Err(Reject::Replay);
    }
    if !newer(&m.version, current) {
        return Err(Reject::NotNewer);
    }
    Ok(m)
}

/// The signature, format and source checks shared by every manifest use.
fn signed(key: &str, body: &[u8], sig: &str) -> Result<Manifest, Reject> {
    let key = PublicKey::from_base64(key).map_err(|_| Reject::Signature)?;
    let sig = Signature::decode(sig).map_err(|_| Reject::Signature)?;
    key.verify(body, &sig, false)
        .map_err(|_| Reject::Signature)?;

    let m: Manifest = serde_json::from_slice(body).map_err(|_| Reject::Format)?;
    if m.sha256.len() != 64 || !m.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Reject::Format);
    }
    if !m.url.starts_with(DOWNLOAD_PREFIX) {
        return Err(Reject::Source);
    }
    Ok(m)
}

/// Checked again at start-up, just before a staged build is swapped in: the
/// manifest saved with it must still carry a valid signature, name a newer
/// version than the running one, and hash to `file_sha256`. Expiry and replay
/// were checked at download time and are not checked again, so a staged
/// update still applies after a long time offline.
pub fn verify_staged(
    key: &str,
    body: &[u8],
    sig: &str,
    current: &str,
    file_sha256: &str,
) -> Result<Manifest, Reject> {
    let m = signed(key, body, sig)?;
    if !newer(&m.version, current) {
        return Err(Reject::NotNewer);
    }
    if !m.sha256.eq_ignore_ascii_case(file_sha256) {
        return Err(Reject::Hash);
    }
    Ok(m)
}

fn parts(v: &str) -> Option<[u64; 3]> {
    let v = v.trim().trim_start_matches('v');
    let core = v.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let mut out = [0u64; 3];
    for slot in &mut out {
        *slot = it.next()?.parse().ok()?;
    }
    if it.next().is_some() {
        return None;
    }
    Some(out)
}

/// Plain x.y.z comparison. Pre-release tags are not used for releases.
pub fn newer(candidate: &str, current: &str) -> bool {
    match (parts(candidate), parts(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const KEY: &str = "RWQBbg4+qS+mzigMlTZpFRCr8UhWQzOUD2CaFSbmpz/6t48Y6t8GmDxU";
    pub(crate) const BODY: &str = r#"{"version":"9.9.9","seq":42,"expires":4102444800,"url":"https://github.com/FlinnZee/void-browser/releases/download/v9.9.9/void.exe","sha256":"0000000000000000000000000000000000000000000000000000000000000000"}
"#;
    pub(crate) const SIG: &str =
        "untrusted comment: signature from void release key CEA62FA93E0E6E01
RUQBbg4+qS+mzkIQF7VRu5mrpnLaa5oRUuFa581LlH+ee4lWlIqLle78nUsh1A8piyUCzEM6xLhZyZAcIeP+RWvYB0I6o047mws=
trusted comment: void 9.9.9
pi5FFVGRXtMJlsPYqHDiBEqlHskrCXu26hU2/uYUx1rtvAnfTxhn3cDeROrLbCyxQo7LrNIiXEiBrgPgULzmAg==
";

    #[test]
    fn versions() {
        let cases = [
            ("0.1.1", "0.1.0", true),
            ("0.2.0", "0.1.9", true),
            ("1.0.0", "0.99.99", true),
            ("v0.1.10", "0.1.9", true),
            ("0.1.0", "0.1.0", false),
            ("0.0.9", "0.1.0", false),
            ("0.1", "0.0.1", false),
            ("x.y.z", "0.1.0", false),
            ("0.1.0.1", "0.1.0", false),
        ];
        for (a, b, want) in cases {
            assert_eq!(newer(a, b), want, "{a} > {b}");
        }
    }

    #[test]
    fn accepts_signed() {
        let m = verify(KEY, BODY.as_bytes(), SIG, "0.1.0", 0, 1_800_000_000).unwrap();
        assert_eq!(m.version, "9.9.9");
        assert_eq!(m.seq, 42);
    }

    #[test]
    fn rejects() {
        let now = 1_800_000_000;
        let body = BODY.as_bytes();
        assert_eq!(
            verify(KEY, body, SIG, "9.9.9", 0, now),
            Err(Reject::NotNewer)
        );
        assert_eq!(
            verify(KEY, body, SIG, "0.1.0", 42, now),
            Err(Reject::Replay)
        );
        assert_eq!(
            verify(KEY, body, SIG, "0.1.0", 0, 4_102_444_800),
            Err(Reject::Expired)
        );
        let tampered = BODY.replace("9.9.9", "9.9.8");
        assert_eq!(
            verify(KEY, tampered.as_bytes(), SIG, "0.1.0", 0, now),
            Err(Reject::Signature)
        );
        assert_eq!(
            verify(KEY, body, "garbage", "0.1.0", 0, now),
            Err(Reject::Signature)
        );
        let other = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        assert_eq!(
            verify_staged(other, body, SIG, "0.1.0", &"0".repeat(64)),
            Err(Reject::Signature)
        );
        assert_eq!(
            verify(other, body, SIG, "0.1.0", 0, now),
            Err(Reject::Signature)
        );
    }

    #[test]
    fn staged() {
        let body = BODY.as_bytes();
        let zeros = "0".repeat(64);
        let m = verify_staged(KEY, body, SIG, "0.1.0", &zeros).unwrap();
        assert_eq!(m.version, "9.9.9");
        assert_eq!(
            verify_staged(KEY, body, SIG, "0.1.0", &"1".repeat(64)),
            Err(Reject::Hash)
        );
        assert_eq!(
            verify_staged(KEY, body, SIG, "9.9.9", &zeros),
            Err(Reject::NotNewer)
        );
        let tampered = BODY.replace("9.9.9", "9.9.8");
        assert_eq!(
            verify_staged(KEY, tampered.as_bytes(), SIG, "0.1.0", &zeros),
            Err(Reject::Signature)
        );
    }
}
