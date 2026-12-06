# Dependencies

Direct dependencies of the shipped exe. `Cargo.lock` pins exact versions,
including transitive crates.

| Crate | Used for | License |
|---|---|---|
| webview2-com | WebView2 COM bindings, loader linked statically | MIT |
| windows, windows-core | Win32 APIs | MIT OR Apache-2.0 |
| url | URL parsing | MIT OR Apache-2.0 |
| psl | Registrable domains from the Public Suffix List | MIT OR Apache-2.0 (code), MPL-2.0 (list data) |
| minisign-verify | Update manifest signatures | MIT |
| sha2 | Download hashes and Bitwarden key derivation | MIT OR Apache-2.0 |
| serde, serde_json | Settings, session and manifest files | MIT OR Apache-2.0 |
| windows-future | Waiting on Windows Hello from a worker thread | MIT OR Apache-2.0 |
| aes, cbc | Bitwarden vault encryption (AES-256-CBC) | MIT OR Apache-2.0 |
| hmac, hkdf, sha1 | Bitwarden MACs, key stretching and RSA-OAEP with SHA-1 | MIT OR Apache-2.0 |
| pbkdf2, argon2 | Bitwarden master key derivation | MIT OR Apache-2.0 |
| rsa | Unwrapping Bitwarden organization keys | MIT OR Apache-2.0 |
| base64 | Bitwarden encrypted strings and tokens | MIT OR Apache-2.0 |
| getrandom | Random IVs, the page script key and the device id | MIT OR Apache-2.0 |

Build only:

| Crate | Used for | License |
|---|---|---|
| winresource | Icon and version info in the exe | MIT |

Runtime component not shipped with Void:

| Component | License |
|---|---|
| Microsoft Edge WebView2 Runtime | Microsoft software license, installed and updated by Windows |

Release tooling (`tools/sign.py`) uses the Python `cryptography` package
(Apache-2.0 OR BSD-3-Clause) in CI only.
