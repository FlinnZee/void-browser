//! The parts of the Bitwarden client API Void uses: sign-in (with two-step
//! login and new-device verification), token refresh, sync and creating a
//! login item. Transport is supplied by the caller.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::crypto::{self, Kdf, Key};

pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    /// Content type and bytes. The transport sends the type as Content-Type.
    pub body: Option<(&'static str, Vec<u8>)>,
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

pub trait Transport {
    fn send(&self, req: Request) -> Result<Response, String>;
}

/// Windows desktop in Bitwarden's device list.
const DEVICE_TYPE: &str = "6";
const CLIENT_ID: &str = "cli";
const NEW_DEVICE: &str = "new device verification required";

pub struct Device {
    pub id: String,
    pub name: String,
    pub version: String,
}

/// Two-step login methods Void can complete by typing a code.
pub const TWO_FACTOR_AUTHENTICATOR: u32 = 0;
pub const TWO_FACTOR_EMAIL: u32 = 1;
pub const TWO_FACTOR_YUBIKEY: u32 = 3;
const TWO_FACTOR_REMEMBER: u32 = 5;

/// Everything kept between runs. Nothing in here opens the vault without the
/// master password: `user_key` is encrypted with the master key.
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub server: String,
    pub email: String,
    pub salt: String,
    pub kdf: Kdf,
    pub refresh_token: String,
    pub user_key: String,
    /// Sent again with every sync, so it is not kept between runs.
    #[serde(skip)]
    pub private_key: Option<String>,
    pub remember: Option<String>,
    #[serde(default)]
    pub user_id: String,
}

pub struct Session {
    pub account: Account,
    access: String,
    expires: u64,
    user: Key,
    private: Option<Vec<u8>>,
    orgs: HashMap<String, Key>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(p) = self.private.as_mut() {
            crypto::wipe(p);
        }
    }
}

impl Session {
    pub fn user_key_bytes(&self) -> Vec<u8> {
        self.user.to_bytes()
    }
}

/// Sign-in in progress, waiting for a code from the user.
pub struct Pending {
    server: String,
    email: String,
    salt: String,
    kdf: Kdf,
    master: [u8; 32],
    hash: String,
    sso_email_token: Option<String>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        crypto::wipe(&mut self.master);
    }
}

pub enum Step {
    Done(Box<Session>),
    TwoFactor(Vec<u32>),
    NewDevice,
}

pub enum Code {
    TwoFactor { provider: u32, token: String },
    NewDevice(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub username: String,
    pub password: String,
    pub uris: Vec<(String, Option<u64>)>,
    pub reprompt: bool,
    pub org: bool,
}

/// Identity and API base URLs for "bitwarden.com", "bitwarden.eu" or a
/// self-hosted address.
pub fn endpoints(server: &str) -> Result<(String, String), String> {
    let s = server.trim().trim_end_matches('/');
    match s {
        "" | "bitwarden.com" | "https://bitwarden.com" | "https://vault.bitwarden.com" => Ok((
            "https://identity.bitwarden.com".into(),
            "https://api.bitwarden.com".into(),
        )),
        "bitwarden.eu" | "https://bitwarden.eu" | "https://vault.bitwarden.eu" => Ok((
            "https://identity.bitwarden.eu".into(),
            "https://api.bitwarden.eu".into(),
        )),
        _ => {
            let url = url::Url::parse(s).map_err(|_| "The server address is not a valid URL.")?;
            let host = url.host_str().unwrap_or_default();
            let local = crate::address::is_local(host);
            if url.scheme() != "https" && !(url.scheme() == "http" && local) {
                return Err("Self-hosted servers need an https:// address.".into());
            }
            Ok((format!("{s}/identity"), format!("{s}/api")))
        }
    }
}

/// Case-insensitive field lookup: the server has used both PascalCase and
/// camelCase over the years.
fn field<'a>(v: &'a Value, name: &str) -> &'a Value {
    if let Some(x) = v.get(name) {
        return x;
    }
    v.as_object()
        .and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
        .map(|(_, x)| x)
        .unwrap_or(&Value::Null)
}

fn text<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    field(v, name).as_str().filter(|s| !s.is_empty())
}

fn headers(dev: &Device) -> Vec<(&'static str, String)> {
    vec![
        ("Accept", "application/json".into()),
        ("Device-Type", DEVICE_TYPE.into()),
        ("Bitwarden-Client-Name", CLIENT_ID.into()),
        ("Bitwarden-Client-Version", dev.version.clone()),
    ]
}

fn form(fields: &[(&str, &str)]) -> Vec<u8> {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes()
}

fn parse(res: &Response) -> Value {
    serde_json::from_slice(&res.body).unwrap_or(Value::Null)
}

/// The server's own explanation, when there is one.
fn server_error(v: &Value, status: u16) -> String {
    let model = field(v, "ErrorModel");
    text(model, "Message")
        .or_else(|| text(v, "error_description"))
        .or_else(|| text(v, "message"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("The server answered with status {status}."))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn prelogin(
    t: &dyn Transport,
    dev: &Device,
    identity: &str,
    email: &str,
) -> Result<(Kdf, String), String> {
    let body = serde_json::to_vec(&json!({ "email": email })).unwrap_or_default();
    let send = |path: &str| {
        let h = headers(dev);
        t.send(Request {
            method: "POST",
            url: format!("{identity}{path}"),
            headers: h,
            body: Some(("application/json", body.clone())),
        })
    };
    // Newer servers moved prelogin; older ones and Vaultwarden keep the old path.
    let mut res = send("/accounts/prelogin/password")?;
    if res.status == 404 || res.status == 405 {
        res = send("/accounts/prelogin")?;
    }
    let v = parse(&res);
    if res.status != 200 {
        return Err(server_error(&v, res.status));
    }
    let settings = field(&v, "kdfSettings");
    let num = |a: &str, b: &str| {
        field(settings, a)
            .as_u64()
            .or_else(|| field(&v, b).as_u64())
            .map(|n| n as u32)
    };
    let kdf = match num("kdfType", "kdf").unwrap_or(0) {
        0 => Kdf::Pbkdf2 {
            iterations: num("iterations", "kdfIterations").unwrap_or(600_000),
        },
        1 => Kdf::Argon2id {
            iterations: num("iterations", "kdfIterations").unwrap_or(3),
            memory_mib: num("memory", "kdfMemory").unwrap_or(64),
            parallelism: num("parallelism", "kdfParallelism").unwrap_or(4),
        },
        k => return Err(format!("Unknown key derivation type {k}.")),
    };
    let salt = text(&v, "salt")
        .map(str::to_string)
        .unwrap_or_else(|| crypto::email_salt(email));
    Ok((kdf, salt))
}

/// First step of sign-in. Slow on purpose: the key derivation runs here.
pub fn start(
    t: &dyn Transport,
    dev: &Device,
    server: &str,
    email: &str,
    password: &str,
    remember: Option<&str>,
) -> Result<(Step, Pending), String> {
    let email = email.trim().to_lowercase();
    if email.is_empty() || password.is_empty() {
        return Err("Enter your email and master password.".into());
    }
    let (identity, _) = endpoints(server)?;
    let (kdf, salt) = prelogin(t, dev, &identity, &email)?;
    let master = crypto::master_key(password, &salt, &kdf)?;
    let hash = crypto::master_hash(&master, password);
    let mut pending = Pending {
        server: server.trim().to_string(),
        email,
        salt,
        kdf,
        master,
        hash,
        sso_email_token: None,
    };
    let extra: Vec<(&str, String)> = match remember {
        Some(r) => vec![
            ("twoFactorToken", r.to_string()),
            ("twoFactorProvider", TWO_FACTOR_REMEMBER.to_string()),
            ("twoFactorRemember", "0".into()),
        ],
        None => Vec::new(),
    };
    let step = token(t, dev, &mut pending, &extra, remember)?;
    Ok((step, pending))
}

pub fn finish(
    t: &dyn Transport,
    dev: &Device,
    pending: &mut Pending,
    code: Code,
) -> Result<Step, String> {
    let extra: Vec<(&str, String)> = match code {
        Code::TwoFactor { provider, token } => vec![
            ("twoFactorToken", token.trim().replace(' ', "")),
            ("twoFactorProvider", provider.to_string()),
            ("twoFactorRemember", "1".into()),
        ],
        Code::NewDevice(otp) => vec![("newDeviceOtp", otp.trim().to_string())],
    };
    token(t, dev, pending, &extra, None)
}

fn token(
    t: &dyn Transport,
    dev: &Device,
    p: &mut Pending,
    extra: &[(&str, String)],
    remembered: Option<&str>,
) -> Result<Step, String> {
    let (identity, _) = endpoints(&p.server)?;
    let mut fields: Vec<(&str, &str)> = vec![
        ("grant_type", "password"),
        ("username", &p.email),
        ("password", &p.hash),
        ("scope", "api offline_access"),
        ("client_id", CLIENT_ID),
        ("deviceType", DEVICE_TYPE),
        ("deviceIdentifier", &dev.id),
        ("deviceName", &dev.name),
    ];
    for (k, v) in extra {
        fields.push((k, v));
    }
    let mut h = headers(dev);
    h.push(("Auth-Email", URL_SAFE_NO_PAD.encode(p.email.as_bytes())));
    let res = t.send(Request {
        method: "POST",
        url: format!("{identity}/connect/token"),
        headers: h,
        body: Some((
            "application/x-www-form-urlencoded; charset=utf-8",
            form(&fields),
        )),
    })?;
    let v = parse(&res);
    if res.status == 200 {
        return session_from_token(p, &v, remembered).map(|s| Step::Done(Box::new(s)));
    }
    if res.status == 400 {
        let providers: Vec<u32> = match field(&v, "TwoFactorProviders2").as_object() {
            Some(o) => o.keys().filter_map(|k| k.parse().ok()).collect(),
            None => field(&v, "TwoFactorProviders")
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            x.as_u64()
                                .map(|n| n as u32)
                                .or_else(|| x.as_str()?.parse().ok())
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        if !providers.is_empty() {
            p.sso_email_token = text(&v, "SsoEmail2faSessionToken").map(str::to_string);
            let mut providers = providers;
            providers.sort_unstable();
            return Ok(Step::TwoFactor(providers));
        }
        if server_error(&v, 400).eq_ignore_ascii_case(NEW_DEVICE) {
            return Ok(Step::NewDevice);
        }
    }
    Err(server_error(&v, res.status))
}

fn session_from_token(p: &Pending, v: &Value, remembered: Option<&str>) -> Result<Session, String> {
    let access = text(v, "access_token").ok_or("The server sent no access token.")?;
    let refresh = text(v, "refresh_token").ok_or("The server sent no refresh token.")?;
    let user_key = text(v, "Key").ok_or(
        "This account has no encryption key. Finish setting it up in the Bitwarden web vault.",
    )?;
    let account = Account {
        server: p.server.clone(),
        email: p.email.clone(),
        salt: p.salt.clone(),
        kdf: p.kdf.clone(),
        refresh_token: refresh.to_string(),
        user_key: user_key.to_string(),
        private_key: text(v, "PrivateKey").map(str::to_string),
        remember: text(v, "TwoFactorToken").or(remembered).map(str::to_string),
        user_id: token_subject(access).unwrap_or_default(),
    };
    let (user, private) = open_keys(&account, &p.master)?;
    Ok(Session {
        account,
        access: access.to_string(),
        expires: now() + field(v, "expires_in").as_u64().unwrap_or(3600),
        user,
        private,
        orgs: HashMap::new(),
    })
}

/// A random version 4 UUID, used once per install as the device identifier.
pub fn new_device_id() -> String {
    let mut b = crypto::random(16).unwrap_or_else(|_| vec![0; 16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// The user id is the `sub` claim of the access token.
fn token_subject(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get("sub")?.as_str().map(str::to_string)
}

fn open_keys(account: &Account, master: &[u8; 32]) -> Result<(Key, Option<Vec<u8>>), String> {
    let wrapping = if account.user_key.starts_with("0.") {
        crypto::raw_key(master)
    } else {
        crypto::stretch(master)
    };
    let mut raw = crypto::decrypt(&account.user_key, &wrapping).map_err(|e| {
        if e == "MAC mismatch" || e == "decryption failed" {
            "Wrong master password.".to_string()
        } else {
            e
        }
    })?;
    let user = Key::from_bytes(&raw);
    crypto::wipe(&mut raw);
    let user = user?;
    let private = match &account.private_key {
        Some(enc) => Some(crypto::decrypt(enc, &user)?),
        None => None,
    };
    Ok((user, private))
}

/// Opens a stored account with the master password. Local only; the next
/// sync refreshes the access token.
pub fn unlock(account: &Account, password: &str) -> Result<Session, String> {
    let mut master = crypto::master_key(password, &account.salt, &account.kdf)?;
    let keys = open_keys(account, &master);
    crypto::wipe(&mut master);
    let (user, private) = keys?;
    Ok(Session {
        account: account.clone(),
        access: String::new(),
        expires: 0,
        user,
        private,
        orgs: HashMap::new(),
    })
}

/// Opens a stored account with a user key kept by Windows Hello unlock.
pub fn unlock_with_key(account: &Account, user_key: &[u8]) -> Result<Session, String> {
    let user = Key::from_bytes(user_key)?;
    let private = match &account.private_key {
        Some(enc) => Some(crypto::decrypt(enc, &user)?),
        None => None,
    };
    Ok(Session {
        account: account.clone(),
        access: String::new(),
        expires: 0,
        user,
        private,
        orgs: HashMap::new(),
    })
}

/// Sends the two-step login email again.
pub fn send_email_code(t: &dyn Transport, dev: &Device, p: &Pending) -> Result<(), String> {
    let (_, api) = endpoints(&p.server)?;
    let body = json!({
        "email": p.email,
        "masterPasswordHash": p.hash,
        "deviceIdentifier": dev.id,
        "ssoEmail2FaSessionToken": p.sso_email_token,
    });
    let h = headers(dev);
    let res = t.send(Request {
        method: "POST",
        url: format!("{api}/two-factor/send-email-login"),
        headers: h,
        body: Some((
            "application/json",
            serde_json::to_vec(&body).unwrap_or_default(),
        )),
    })?;
    if res.status == 200 || res.status == 204 {
        Ok(())
    } else {
        Err(server_error(&parse(&res), res.status))
    }
}

fn authorize(t: &dyn Transport, dev: &Device, s: &mut Session) -> Result<String, String> {
    if !s.access.is_empty() && now() + 60 < s.expires {
        return Ok(s.access.clone());
    }
    let (identity, _) = endpoints(&s.account.server)?;
    let fields = [
        ("grant_type", "refresh_token"),
        ("client_id", CLIENT_ID),
        ("refresh_token", s.account.refresh_token.as_str()),
    ];
    let res = t.send(Request {
        method: "POST",
        url: format!("{identity}/connect/token"),
        headers: headers(dev),
        body: Some((
            "application/x-www-form-urlencoded; charset=utf-8",
            form(&fields),
        )),
    })?;
    let v = parse(&res);
    if res.status != 200 {
        if res.status == 400 || res.status == 401 {
            return Err("Bitwarden signed this device out. Sign in again.".into());
        }
        return Err(server_error(&v, res.status));
    }
    s.access = text(&v, "access_token")
        .ok_or("The server sent no access token.")?
        .to_string();
    if s.account.user_id.is_empty() {
        s.account.user_id = token_subject(&s.access).unwrap_or_default();
    }
    s.expires = now() + field(&v, "expires_in").as_u64().unwrap_or(3600);
    if let Some(r) = text(&v, "refresh_token") {
        s.account.refresh_token = r.to_string();
    }
    Ok(s.access.clone())
}

fn api_call(
    t: &dyn Transport,
    dev: &Device,
    s: &mut Session,
    method: &'static str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let token = authorize(t, dev, s)?;
    let (_, api) = endpoints(&s.account.server)?;
    let mut h = headers(dev);
    h.push(("Authorization", format!("Bearer {token}")));
    let body = body.map(|b| {
        (
            "application/json",
            serde_json::to_vec(&b).unwrap_or_default(),
        )
    });
    let res = t.send(Request {
        method,
        url: format!("{api}{path}"),
        headers: h,
        body,
    })?;
    let v = parse(&res);
    if res.status == 401 {
        s.access.clear();
        return Err("Bitwarden signed this device out. Sign in again.".into());
    }
    if !(200..300).contains(&res.status) {
        return Err(server_error(&v, res.status));
    }
    Ok(v)
}

/// Downloads and decrypts every login item the account can see. Items that
/// fail to decrypt are skipped and counted.
pub fn sync(
    t: &dyn Transport,
    dev: &Device,
    s: &mut Session,
) -> Result<(Vec<Item>, usize), String> {
    let v = api_call(t, dev, s, "GET", "/sync?excludeDomains=true", None)?;
    let profile = field(&v, "profile");
    let wrapped = text(profile, "privateKey").or_else(|| {
        let pair = field(field(profile, "accountKeys"), "publicKeyEncryptionKeyPair");
        text(pair, "wrappedPrivateKey")
    });
    if let Some(enc) = wrapped
        && let Ok(der) = crypto::decrypt(enc, &s.user)
    {
        if let Some(old) = s.private.as_mut() {
            crypto::wipe(old);
        }
        s.private = Some(der);
        s.account.private_key = Some(enc.to_string());
    }
    s.orgs.clear();
    if let (Some(private), Some(orgs)) = (&s.private, field(profile, "organizations").as_array()) {
        for o in orgs {
            let (Some(id), Some(enc)) = (text(o, "id"), text(o, "key")) else {
                continue;
            };
            if let Ok(mut raw) = crypto::rsa_decrypt(enc, private) {
                if let Ok(k) = Key::from_bytes(&raw) {
                    s.orgs.insert(id.to_string(), k);
                }
                crypto::wipe(&mut raw);
            }
        }
    }
    let mut items = Vec::new();
    let mut failed = 0;
    for c in field(&v, "ciphers").as_array().into_iter().flatten() {
        if field(c, "type").as_u64() != Some(1) || !field(c, "deletedDate").is_null() {
            continue;
        }
        match decrypt_item(s, c) {
            Ok(item) => items.push(item),
            Err(_) => failed += 1,
        }
    }
    Ok((items, failed))
}

fn decrypt_item(s: &Session, c: &Value) -> Result<Item, String> {
    let org = text(c, "organizationId");
    let base = match org {
        Some(id) => s.orgs.get(id).ok_or("missing organization key")?,
        None => &s.user,
    };
    // Newer items carry their own key, wrapped by the user or organization key.
    let own = match text(c, "key") {
        Some(enc) => {
            let mut raw = crypto::decrypt(enc, base)?;
            let k = Key::from_bytes(&raw);
            crypto::wipe(&mut raw);
            Some(k?)
        }
        None => None,
    };
    let key = own.as_ref().unwrap_or(base);
    let dec = |v: &Value, name: &str| -> Result<String, String> {
        match text(v, name) {
            Some(enc) => crypto::decrypt_str(enc, key),
            None => Ok(String::new()),
        }
    };
    let login = field(c, "login");
    let mut uris = Vec::new();
    for u in field(login, "uris").as_array().into_iter().flatten() {
        let uri = dec(u, "uri")?;
        if uri.is_empty() {
            continue;
        }
        // The checksum catches a URI swapped in from another item.
        if text(u, "uriChecksum").is_some() {
            let want = B64.encode(Sha256::digest(uri.as_bytes()));
            if dec(u, "uriChecksum")? != want {
                continue;
            }
        }
        uris.push((uri, field(u, "match").as_u64()));
    }
    Ok(Item {
        id: text(c, "id").unwrap_or_default().to_string(),
        name: dec(c, "name")?,
        username: dec(login, "username")?,
        password: dec(login, "password")?,
        uris,
        reprompt: field(c, "reprompt").as_u64() == Some(1),
        org: org.is_some(),
    })
}

/// Adds a login item to the personal vault.
pub fn create(
    t: &dyn Transport,
    dev: &Device,
    s: &mut Session,
    name: &str,
    uri: &str,
    username: &str,
    password: &str,
) -> Result<Item, String> {
    let enc = |x: &str| crypto::encrypt(x.as_bytes(), &s.user);
    let checksum = B64.encode(Sha256::digest(uri.as_bytes()));
    let body = json!({
        "type": 1,
        "name": enc(name)?,
        "notes": null,
        "favorite": false,
        "folderId": null,
        "organizationId": null,
        "reprompt": 0,
        "login": {
            "username": if username.is_empty() { Value::Null } else { json!(enc(username)?) },
            "password": enc(password)?,
            "totp": null,
            "uris": [{ "uri": enc(uri)?, "uriChecksum": enc(&checksum)?, "match": null }],
        },
        "encryptedFor": if s.account.user_id.is_empty() { Value::Null } else { json!(s.account.user_id) },
    });
    let v = api_call(t, dev, s, "POST", "/ciphers", Some(body))?;
    Ok(Item {
        id: text(&v, "id").unwrap_or_default().to_string(),
        name: name.to_string(),
        username: username.to_string(),
        password: password.to_string(),
        uris: vec![(uri.to_string(), None)],
        reprompt: false,
        org: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        replies: RefCell<Vec<(u16, Value)>>,
        seen: RefCell<Vec<(String, String)>>,
    }

    impl Transport for Fake {
        fn send(&self, req: Request) -> Result<Response, String> {
            let body = req
                .body
                .map(|b| String::from_utf8_lossy(&b.1).into_owned())
                .unwrap_or_default();
            self.seen.borrow_mut().push((req.url, body));
            let (status, v) = self.replies.borrow_mut().remove(0);
            Ok(Response {
                status,
                body: serde_json::to_vec(&v).unwrap(),
            })
        }
    }

    fn dev() -> Device {
        Device {
            id: "11111111-2222-3333-4444-555555555555".into(),
            name: "Void".into(),
            version: "0.2.0".into(),
        }
    }

    fn prelogin_reply() -> (u16, Value) {
        (200, json!({ "kdf": 0, "kdfIterations": 5000 }))
    }

    #[test]
    fn endpoint_choices() {
        assert_eq!(
            endpoints("bitwarden.com").unwrap().0,
            "https://identity.bitwarden.com"
        );
        assert_eq!(
            endpoints("bitwarden.eu").unwrap().1,
            "https://api.bitwarden.eu"
        );
        assert_eq!(
            endpoints("https://vault.example.com/").unwrap(),
            (
                "https://vault.example.com/identity".into(),
                "https://vault.example.com/api".into()
            )
        );
        assert!(endpoints("http://vault.example.com").is_err());
        assert!(endpoints("http://localhost:8222").is_ok());
        assert!(endpoints("not a url").is_err());
    }

    #[test]
    fn two_factor_then_new_device_then_error() {
        let fake = Fake {
            replies: RefCell::new(vec![
                (404, json!({})),
                prelogin_reply(),
                (
                    400,
                    json!({ "error": "invalid_grant", "TwoFactorProviders2": { "1": { "Email": "a***@x.com" }, "0": null } }),
                ),
                (
                    400,
                    json!({ "error": "invalid_grant", "ErrorModel": { "Message": "new device verification required" } }),
                ),
                (400, json!({ "ErrorModel": { "Message": "Invalid code." } })),
            ]),
            seen: RefCell::new(Vec::new()),
        };
        let (step, mut pending) =
            start(&fake, &dev(), "bitwarden.com", "A@x.com ", "pw", None).unwrap();
        assert!(matches!(step, Step::TwoFactor(ref p) if *p == vec![0, 1]));
        let step = finish(
            &fake,
            &dev(),
            &mut pending,
            Code::TwoFactor {
                provider: 0,
                token: "123 456".into(),
            },
        )
        .unwrap();
        assert!(matches!(step, Step::NewDevice));
        let err = finish(&fake, &dev(), &mut pending, Code::NewDevice("99".into()))
            .err()
            .unwrap();
        assert_eq!(err, "Invalid code.");

        let seen = fake.seen.borrow();
        assert!(
            seen[0].0.ends_with("/identity/accounts/prelogin/password")
                || seen[0].0.ends_with("/accounts/prelogin/password")
        );
        assert!(seen[1].0.ends_with("/accounts/prelogin"));
        let token = &seen[2].1;
        assert!(token.contains("username=a%40x.com"));
        assert!(token.contains("client_id=cli"));
        assert!(!token.contains("password=pw&"));
        assert!(
            seen[3]
                .1
                .contains("twoFactorToken=123456&twoFactorProvider=0&twoFactorRemember=1")
        );
        assert!(seen[4].1.ends_with("newDeviceOtp=99"));
    }

    #[test]
    fn device_ids() {
        let a = new_device_id();
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(a, new_device_id());
    }

    #[test]
    fn full_sign_in_and_sync() {
        // Build what a server would hold for a fresh account.
        let kdf = Kdf::Pbkdf2 { iterations: 5000 };
        let master = crypto::master_key("pw", "a@x.com", &kdf).unwrap();
        let user = Key::generate().unwrap();
        let wrapped = crypto::encrypt(&user.to_bytes(), &crypto::stretch(&master)).unwrap();
        let item_key = Key::generate().unwrap();
        let cipher = json!({
            "id": "c1", "type": 1, "organizationId": null, "reprompt": 0, "deletedDate": null,
            "key": crypto::encrypt(&item_key.to_bytes(), &user).unwrap(),
            "name": crypto::encrypt(b"GitHub", &item_key).unwrap(),
            "login": {
                "username": crypto::encrypt(b"alice", &item_key).unwrap(),
                "password": crypto::encrypt(b"s3cret", &item_key).unwrap(),
                "uris": [
                    { "uri": crypto::encrypt(b"https://github.com/login", &item_key).unwrap(), "match": null,
                      "uriChecksum": crypto::encrypt(B64.encode(Sha256::digest(b"https://github.com/login")).as_bytes(), &item_key).unwrap() },
                    { "uri": crypto::encrypt(b"https://evil.example", &item_key).unwrap(), "match": 1,
                      "uriChecksum": crypto::encrypt(b"wrong", &item_key).unwrap() }
                ]
            }
        });
        let trashed =
            json!({ "id": "c2", "type": 1, "deletedDate": "2026-01-01T00:00:00Z", "name": "x" });
        let access = format!("h.{}.s", URL_SAFE_NO_PAD.encode(br#"{"sub":"u-1"}"#));
        let note = json!({ "id": "c3", "type": 2, "name": "x" });
        let fake = Fake {
            replies: RefCell::new(vec![
                prelogin_reply(),
                (
                    200,
                    json!({ "access_token": access, "refresh_token": "RT", "expires_in": 3600, "Key": wrapped }),
                ),
                (
                    200,
                    json!({ "profile": { "organizations": [] }, "ciphers": [cipher, trashed, note] }),
                ),
                (200, json!({ "id": "c9" })),
            ]),
            seen: RefCell::new(Vec::new()),
        };
        let (step, _) = start(&fake, &dev(), "bitwarden.com", "a@x.com", "pw", None).unwrap();
        let Step::Done(mut session) = step else {
            panic!("expected sign-in")
        };
        assert_eq!(session.account.refresh_token, "RT");
        assert_eq!(session.account.user_id, "u-1");
        let (items, failed) = sync(&fake, &dev(), &mut session).unwrap();
        assert_eq!(failed, 0);
        assert_eq!(
            items,
            vec![Item {
                id: "c1".into(),
                name: "GitHub".into(),
                username: "alice".into(),
                password: "s3cret".into(),
                uris: vec![("https://github.com/login".into(), None)],
                reprompt: false,
                org: false,
            }]
        );
        assert!(
            fake.seen.borrow()[2]
                .0
                .ends_with("/sync?excludeDomains=true")
        );

        let made = create(
            &fake,
            &dev(),
            &mut session,
            "Mail",
            "https://mail.example",
            "",
            "pw2",
        )
        .unwrap();
        assert_eq!(made.id, "c9");
        let body: Value = serde_json::from_str(&fake.seen.borrow()[3].1).unwrap();
        assert_eq!(body["encryptedFor"], "u-1");
        assert!(body["login"]["username"].is_null());
        let uri = crypto::decrypt_str(
            body["login"]["uris"][0]["uri"].as_str().unwrap(),
            &session.user,
        )
        .unwrap();
        assert_eq!(uri, "https://mail.example");

        assert!(
            unlock(&session.account, "wrong")
                .err()
                .unwrap()
                .contains("Wrong master password")
        );
        assert!(unlock(&session.account, "pw").is_ok());
    }
}
