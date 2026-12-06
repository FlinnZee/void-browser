//! Bitwarden's key derivation and "EncString" formats, as documented in the
//! Bitwarden security whitepaper.
//!
//! Type 0: AES-256-CBC, `0.iv|data` (old accounts, master key only).
//! Type 2: AES-256-CBC with HMAC-SHA256 over iv||data, `2.iv|data|mac`.
//! Type 3/4: RSA-2048 OAEP with SHA-256 / SHA-1, used for organization keys.

use aes::Aes256;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use hmac::{Hmac, Mac};
use rsa::pkcs8::DecodePrivateKey;
use rsa::{Oaep, RsaPrivateKey};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Kdf {
    Pbkdf2 {
        iterations: u32,
    },
    Argon2id {
        iterations: u32,
        memory_mib: u32,
        parallelism: u32,
    },
}

/// A symmetric key: AES key plus, for everything newer than type 0, a MAC key.
#[derive(Clone)]
pub struct Key {
    enc: [u8; 32],
    mac: Option<[u8; 32]>,
}

impl Drop for Key {
    fn drop(&mut self) {
        wipe(&mut self.enc);
        if let Some(m) = self.mac.as_mut() {
            wipe(m);
        }
    }
}

/// Bytes from the system's secure random source.
pub fn random(n: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

pub fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // Volatile so the compiler keeps the write to memory that is about to be freed.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

impl Key {
    pub fn from_bytes(b: &[u8]) -> Result<Key, String> {
        match b.len() {
            64 => Ok(Key {
                enc: b[..32].try_into().unwrap_or_default(),
                mac: Some(b[32..].try_into().unwrap_or_default()),
            }),
            32 => Ok(Key {
                enc: b.try_into().unwrap_or_default(),
                mac: None,
            }),
            n => Err(format!("unsupported key length {n}")),
        }
    }

    pub fn generate() -> Result<Key, String> {
        let mut b = [0u8; 64];
        getrandom::getrandom(&mut b).map_err(|e| e.to_string())?;
        let k = Key::from_bytes(&b);
        wipe(&mut b);
        k
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = self.enc.to_vec();
        if let Some(m) = &self.mac {
            v.extend_from_slice(m);
        }
        v
    }
}

/// The salt Bitwarden derives from an email address.
pub fn email_salt(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn master_key(password: &str, salt: &str, kdf: &Kdf) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    match *kdf {
        Kdf::Pbkdf2 { iterations } => {
            if iterations < 5000 {
                return Err("The account's KDF settings are too weak.".into());
            }
            pbkdf2::pbkdf2_hmac::<Sha256>(
                password.as_bytes(),
                salt.as_bytes(),
                iterations,
                &mut out,
            );
        }
        Kdf::Argon2id {
            iterations,
            memory_mib,
            parallelism,
        } => {
            if iterations < 2 || memory_mib < 16 || parallelism < 1 {
                return Err("The account's KDF settings are too weak.".into());
            }
            let salt = Sha256::digest(salt.as_bytes());
            let params = argon2::Params::new(memory_mib * 1024, iterations, parallelism, Some(32))
                .map_err(|e| e.to_string())?;
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
                .hash_password_into(password.as_bytes(), &salt, &mut out)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

/// What the server stores and checks; never the password or the key.
pub fn master_hash(master_key: &[u8; 32], password: &str) -> String {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(master_key, password.as_bytes(), 1, &mut out);
    B64.encode(out)
}

/// HKDF-expands the 32-byte master key into an encryption and a MAC key.
pub fn stretch(master_key: &[u8; 32]) -> Key {
    let hk = hkdf::Hkdf::<Sha256>::from_prk(master_key).expect("32 bytes is a valid PRK");
    let mut enc = [0u8; 32];
    let mut mac = [0u8; 32];
    let _ = hk.expand(b"enc", &mut enc);
    let _ = hk.expand(b"mac", &mut mac);
    Key {
        enc,
        mac: Some(mac),
    }
}

pub fn raw_key(master_key: &[u8; 32]) -> Key {
    Key {
        enc: *master_key,
        mac: None,
    }
}

fn b64(s: &str) -> Result<Vec<u8>, String> {
    B64.decode(s.trim())
        .map_err(|_| "bad base64 in encrypted value".to_string())
}

/// Decrypts a symmetric EncString (type 0 or 2).
pub fn decrypt(enc: &str, key: &Key) -> Result<Vec<u8>, String> {
    let (kind, rest) = enc.split_once('.').ok_or("not an encrypted value")?;
    let parts: Vec<&str> = rest.split('|').collect();
    let (iv, data, mac) = match (kind, parts.as_slice(), &key.mac) {
        ("2", [iv, data, mac], Some(_)) => (b64(iv)?, b64(data)?, Some(b64(mac)?)),
        ("0", [iv, data], None) => (b64(iv)?, b64(data)?, None),
        ("7", ..) => return Err(
            "This Bitwarden account uses a newer encryption format that Void does not support yet."
                .into(),
        ),
        _ => return Err(format!("unsupported encryption type {kind}")),
    };
    if let (Some(mac), Some(mac_key)) = (mac, &key.mac) {
        let mut h = HmacSha256::new_from_slice(mac_key).map_err(|e| e.to_string())?;
        h.update(&iv);
        h.update(&data);
        h.verify_slice(&mac)
            .map_err(|_| "MAC mismatch".to_string())?;
    }
    let iv: [u8; 16] = iv.try_into().map_err(|_| "bad IV length")?;
    cbc::Decryptor::<Aes256>::new(&key.enc.into(), &iv.into())
        .decrypt_padded_vec_mut::<Pkcs7>(&data)
        .map_err(|_| "decryption failed".to_string())
}

pub fn decrypt_str(enc: &str, key: &Key) -> Result<String, String> {
    String::from_utf8(decrypt(enc, key)?).map_err(|_| "decrypted value is not text".to_string())
}

/// Encrypts as type 2.
pub fn encrypt(plain: &[u8], key: &Key) -> Result<String, String> {
    let mac_key = key.mac.as_ref().ok_or("key has no MAC part")?;
    let mut iv = [0u8; 16];
    getrandom::getrandom(&mut iv).map_err(|e| e.to_string())?;
    let data = cbc::Encryptor::<Aes256>::new(&key.enc.into(), &iv.into())
        .encrypt_padded_vec_mut::<Pkcs7>(plain);
    let mut h = HmacSha256::new_from_slice(mac_key).map_err(|e| e.to_string())?;
    h.update(&iv);
    h.update(&data);
    let mac = h.finalize().into_bytes();
    Ok(format!(
        "2.{}|{}|{}",
        B64.encode(iv),
        B64.encode(data),
        B64.encode(mac)
    ))
}

/// Decrypts an organization key (type 3 or 4) with the user's PKCS#8 private key.
pub fn rsa_decrypt(enc: &str, private_der: &[u8]) -> Result<Vec<u8>, String> {
    let (kind, rest) = enc.split_once('.').ok_or("not an encrypted value")?;
    let data = b64(rest.split('|').next().unwrap_or_default())?;
    let key = RsaPrivateKey::from_pkcs8_der(private_der).map_err(|_| "bad private key")?;
    let out = match kind {
        "3" | "5" => key.decrypt(Oaep::new::<Sha256>(), &data),
        "4" | "6" => key.decrypt(Oaep::new::<sha1::Sha1>(), &data),
        _ => return Err(format!("unsupported key wrapping type {kind}")),
    };
    out.map_err(|_| "could not unwrap organization key".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Vectors from the Bitwarden SDK's own tests.
    #[test]
    fn pbkdf2_hash() {
        let kdf = Kdf::Pbkdf2 {
            iterations: 100_000,
        };
        for salt in [
            "test@bitwarden.com",
            "TEST@bitwarden.com",
            " test@bitwarden.com",
        ] {
            let mk = master_key("asdfasdf", &email_salt(salt), &kdf).unwrap();
            assert_eq!(
                master_hash(&mk, "asdfasdf"),
                "wmyadRMyBZOH7P/a/ucTCbSghKgdzDpPqUnu/DAVtSw="
            );
        }
    }

    #[test]
    fn argon2_hash() {
        let kdf = Kdf::Argon2id {
            iterations: 4,
            memory_mib: 32,
            parallelism: 2,
        };
        let mk = master_key("asdfasdf", "test_salt", &kdf).unwrap();
        assert_eq!(
            master_hash(&mk, "asdfasdf"),
            "PR6UjYmjmppTYcdyTiNbAhPJuQQOmynKbdEl1oyi/iQ="
        );
    }

    #[test]
    fn legacy_user_key() {
        let kdf = Kdf::Pbkdf2 {
            iterations: 600_000,
        };
        let mk = master_key("asdfasdfasdf", "legacy@bitwarden.com", &kdf).unwrap();
        let enc = "0.8UClLa8IPE1iZT7chy5wzQ==|6PVfHnVk5S3XqEtQemnM5yb4JodxmPkkWzmDRdfyHtjORmvxqlLX40tBJZ+CKxQWmS8tpEB5w39rbgHg/gqs0haGdZG4cPbywsgGzxZ7uNI=";
        let user = decrypt(enc, &raw_key(&mk)).unwrap();
        assert_eq!(&user[..4], &[12, 95, 151, 203]);
        assert_eq!(&user[32..36], &[186, 215, 234, 137]);
    }

    #[test]
    fn round_trip_and_tamper() {
        let key = Key::generate().unwrap();
        let enc = encrypt(b"hunter2", &key).unwrap();
        assert!(enc.starts_with("2."));
        assert_eq!(decrypt_str(&enc, &key).unwrap(), "hunter2");

        let other = Key::generate().unwrap();
        assert!(decrypt(&enc, &other).is_err());

        let mut parts: Vec<String> = enc.split('|').map(String::from).collect();
        let mut data = B64.decode(&parts[1]).unwrap();
        data[0] ^= 1;
        parts[1] = B64.encode(data);
        assert!(decrypt(&parts.join("|"), &key).is_err());
    }

    #[test]
    fn rejects_unknown_types() {
        let key = Key::generate().unwrap();
        assert!(
            decrypt("7.AAAA", &key)
                .unwrap_err()
                .contains("newer encryption")
        );
        assert!(decrypt("9.x|y|z", &key).is_err());
        assert!(decrypt("nonsense", &key).is_err());
    }
}
