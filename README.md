<p align="center"><img src="site/assets/icon-256.png" width="96" alt=""></p>

<h1 align="center">Void</h1>

<p align="center">A small, fast, quiet web browser for Windows.</p>

<p align="center">
  <a href="https://github.com/FlinnZee/void-browser/releases/latest/download/void.exe"><b>Download void.exe</b></a>
  &nbsp;·&nbsp;
  <a href="https://flinnzee.github.io/void-browser/">Website</a>
  &nbsp;·&nbsp;
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center"><img src="site/assets/shots/vertical.webp" width="860" alt="Void with tabs on the side"></p>

Void is one window, one address field and your tabs. No start page, no
toolbar of things you never click, no account, no sync, no telemetry.

It uses the Microsoft Edge WebView2 runtime that already ships with Windows,
so the download is a single small exe instead of a second copy of Chromium.
The shell around it is native Rust and a tiny HTML/CSS interface.

## What it does

- **Tabs on the side or on top.** Pin, drag to reorder, reopen closed tabs, fold the sidebar away (`Ctrl+B`), switch layouts (`Ctrl+Shift+S`).
- **Tabs that sleep.** Restored tabs stay unloaded until you open them. Hidden tabs are paused after 5 minutes and unloaded after 30, and right away when Windows reports low memory. Tabs playing audio are left alone.
- **Command bar.** `Ctrl+T`, `Ctrl+L` and `Ctrl+K` open one bar for addresses, searches, open tabs and history. Nothing is sent anywhere until you press Enter.
- **Shield.** Blocks requests to known ad and tracking hosts when they come from another site. First-party content is never blocked. One click pauses it for a site.
- **Clean links.** Strips `utm_*`, `fbclid`, `gclid` and similar parameters and skips known redirect wrappers.
- **HTTPS first.** Plain http links are tried over https first, with a fallback for sites that have no working certificate.
- **Global Privacy Control** header and property, on by default.
- **Private tabs** (`Ctrl+Shift+N`) with their own cookie jar that is gone when the last private tab closes.
- **Passwords.** Void offers to save a login after you sign in and fills it from a small picker on the login field, only after you click. Logins are kept in Windows Credential Manager, encrypted for your Windows account, and showing, copying or exporting one asks for Windows Hello. Import from Chrome, Edge, Brave, Firefox or Bitwarden exports, export as CSV (`Ctrl+Shift+L`).
- **Bitwarden built in.** Sign in to bitwarden.com, bitwarden.eu or your own server from the passwords panel, with no extension or separate app. Your vault is decrypted on your PC, kept in memory only while it is unlocked, and can be unlocked again with Windows Hello.
- **Reading progress** in the tab row, picture-in-picture (`Ctrl+Shift+P`), dark and light themes.
- **Updates** are checked once a day against signed release manifests and applied on the next launch. Void never restarts itself.

## Install

Download `void.exe` from the [latest release](https://github.com/FlinnZee/void-browser/releases/latest) and run it.
It works as a portable app. To add it to the Start menu and the list of browsers in Windows Settings, use **Settings > System > Install** or run:

```
void.exe --install
```

`void.exe --uninstall` (or Apps & features) removes it again.

Requirements: Windows 10 or 11, x64, and the WebView2 runtime (preinstalled on Windows 11 and on most Windows 10 systems; Void offers the download if it is missing).

The exe is not code-signed yet, so SmartScreen may show a warning the first time. Every release lists SHA-256 hashes in `SHA256SUMS`.

## Keyboard

| Action | Keys |
|---|---|
| Address / new tab / find a tab | `Ctrl+L` / `Ctrl+T` / `Ctrl+K` |
| Close / reopen tab | `Ctrl+W` / `Ctrl+Shift+T` |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab`, `Ctrl+PgDn` / `Ctrl+PgUp` |
| Jump to tab | `Ctrl+1` ... `Ctrl+8`, `Ctrl+9` for the last |
| Back / forward | `Alt+Left` / `Alt+Right` |
| Reload / hard reload | `Ctrl+R` / `Ctrl+Shift+R` |
| History | `Ctrl+H` |
| Downloads | `Ctrl+J` |
| Private tab | `Ctrl+Shift+N` |
| Passwords | `Ctrl+Shift+L` |
| Duplicate tab | `Ctrl+Shift+D` |
| Fold sidebar / tabs on top | `Ctrl+B` / `Ctrl+Shift+S` |
| Picture-in-picture | `Ctrl+Shift+P` |
| Find in page | `Ctrl+F` |
| Settings | `Ctrl+,` |
| DevTools | `F12` |

## Build

You need Rust (stable, MSVC toolchain) on Windows.

```
cd windows
cargo build --release
```

The result is `windows/target/release/void.exe`. The UI in `windows/ui` is plain HTML, CSS and JavaScript embedded into the exe at build time, so there is no Node step.

The platform-independent parts (address parsing, link cleaning, Shield matching, update verification, history ranking, password import and export, the Bitwarden client and its crypto) live in `windows/core` and their tests run anywhere:

```
cd windows
cargo test -p void-core
```

`VOID_LOG=1` writes a log to `%LOCALAPPDATA%\Void\logs`. `VOID_DEV=1` enables DevTools on the interface itself.

## How releases work

Bumping `version` in `windows/Cargo.toml` on `main` is the whole release process. The release workflow builds the exe, runs a smoke test on a Windows runner, writes `latest.json` with the version, download URL and SHA-256, signs it with an Ed25519 key (minisign format) and publishes a GitHub release. The app checks that manifest once a day, verifies the signature and the hash, refuses downgrades, replays and expired manifests, downloads the new exe next to the current one and swaps it in on the next start.

## Known issues

- Only the Lite Shield level exists so far. A full filter-list engine is planned, see [ROADMAP.md](ROADMAP.md).
- Extensions, bookmarks and split view are not in this version.
- Logins saved by the engine's own password saving in 0.1.0 are not carried over. Sign in once more and let Void save them.
- Bitwarden: two-step login with an authenticator app, email or YubiKey works. Duo, security keys (FIDO2) and SSO do not yet, and neither do vaults that use Bitwarden's newest encryption format. Void can add new items to your Bitwarden vault but does not edit existing ones. Passkeys are not supported.
- WebView2 is Edge's engine. One open page costs about what it costs in Edge; the savings come from tabs that are paused or unloaded.
- The WebView2 runtime may send diagnostic data to Microsoft according to your Windows settings. Void itself sends nothing besides the daily update check, which can be turned off.

## Credits

Made by **dr.v0id · TK NiRMAL**. Third-party code and data are listed in [CREDITS.md](CREDITS.md) and [DEPENDENCIES.md](DEPENDENCIES.md).

Released under the [MIT License](LICENSE).

Bitwarden is a trademark of Bitwarden, Inc. Void is not affiliated with it.
