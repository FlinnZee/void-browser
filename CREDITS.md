# Credits

Void is made by **dr.v0id  ·  TK NiRMAL**.

© 2026 TK NiRMAL (dr.v0id). Released under the [MIT License](LICENSE).

## Engine

Pages are rendered by the Microsoft Edge WebView2 runtime, a shared system component installed with Windows 11 and most Windows 10 systems. Void does not ship or modify it. Its license is Microsoft's and is shown in Windows under the runtime's own entry.

## Libraries

Every Rust crate Void links is listed with its license in [DEPENDENCIES.md](DEPENDENCIES.md). The ones doing the heavy lifting:

- [webview2-com](https://github.com/wravery/webview2-rs) and [windows](https://github.com/microsoft/windows-rs) for the WebView2 and Win32 bindings.
- [minisign-verify](https://github.com/jedisct1/rust-minisign-verify) for update signatures.
- [psl](https://github.com/addr-rs/psl) for registrable-domain checks, built from the [Public Suffix List](https://publicsuffix.org/).
- [url](https://github.com/servo/rust-url), [serde](https://serde.rs/), [sha2](https://github.com/RustCrypto/hashes).
- [RustCrypto](https://github.com/RustCrypto) crates (aes, cbc, hmac, hkdf, pbkdf2, argon2, rsa) for the Bitwarden client.
- [adblock-rust](https://github.com/brave/adblock-rust) by Brave for Shield Standard.

Bitwarden is a trademark of Bitwarden, Inc. Void is not affiliated with it. The Bitwarden client in Void is its own code and contains none of Bitwarden's.

## Data

The tracking-parameter, redirect and Lite Shield lists in `shared/` are this project's own, written from public documentation of the parameters and hosts involved. The Public Suffix List is used under MPL-2.0.

Shield Standard downloads [EasyList and EasyPrivacy](https://easylist.to/) and the [uBlock filters](https://github.com/uBlockOrigin/uAssets) on your PC, and uses scriptlets and redirect resources from [uBlock Origin](https://github.com/gorhill/uBlock) by Raymond Hill, published separately in this repository's `shield-data` release. They keep their own licenses (GPL-3.0, or CC BY-SA 3.0 for the EasyList family) and are not part of void.exe.
