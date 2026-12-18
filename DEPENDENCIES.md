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
| adblock | Shield Standard: filter list matching, element hiding and scriptlets (Brave's adblock-rust) | MPL-2.0 |

`adblock` brings in `cssparser` and `selectors` (MPL-2.0, from Servo) to
validate cosmetic rules, plus `flatbuffers` (Apache-2.0), `regex`,
`itertools`, `phf`, `servo_arc`, `seahash` and smaller crates under MIT and/or
Apache-2.0. None of the MPL-2.0 files are modified.

Build only:

| Crate | Used for | License |
|---|---|---|
| winresource | Icon and version info in the exe | MIT |

Data downloaded at runtime, never bundled in the exe (`shared/shield/lists.json`):

| Data | Source | License |
|---|---|---|
| EasyList, EasyPrivacy | easylist.to (GitHub mirror as fallback) | GPL-3.0-or-later OR CC-BY-SA-3.0 |
| uBlock filters, Privacy, Quick fixes, Unbreak | ublockorigin.github.io/uAssets (GitHub mirror as fallback) | GPL-3.0 |
| Shield scriptlet and redirect resources | the `shield-data` release of this repository, built by `.github/workflows/shield-data.yml` from a pinned uBlock Origin commit and signed with the release key | GPL-3.0 (uBlock Origin) |

Runtime component not shipped with Void:

| Component | License |
|---|---|
| Microsoft Edge WebView2 Runtime | Microsoft software license, installed and updated by Windows |

Release tooling (`tools/sign.py`) uses the Python `cryptography` package
(Apache-2.0 OR BSD-3-Clause) in CI only. `tools/shield-resources.mjs` uses
`acorn` (MIT) in CI only, to read uBlock Origin's sources without running them.
