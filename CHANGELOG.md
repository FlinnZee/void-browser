# Changelog

## Unreleased

- Shield Standard, the new default: Brave's adblock-rust engine with EasyList, EasyPrivacy and the uBlock filters. It blocks ads and trackers from any host, including ads a site serves itself, hides leftover ad boxes, and runs uBlock Origin's scriptlets where the lists call for them (YouTube video ads, anti-adblock walls). Lists download in the background and update themselves; Lite covers the gap until they arrive. Existing installs move from Lite to Standard; Lite stays available in Settings.

## 0.2.0 (2026-12-07)

- Google is the default search engine for new installs. Existing settings are kept.
- Passwords: Void offers to save a login after a successful sign-in and fills it from an account picker on the login field. Logins are stored in Windows Credential Manager, and showing, copying or exporting one asks for Windows Hello.
- Passwords panel (`Ctrl+Shift+L`) to search, view, edit, add and delete logins, with import from Chrome, Edge, Brave, Firefox and Bitwarden exports and export to CSV.
- Bitwarden built in: sign in to bitwarden.com, bitwarden.eu or a self-hosted server, with two-step login by authenticator app, email or YubiKey. Bitwarden logins show up in the account picker, new logins can be saved to Bitwarden, and the vault can be unlocked with Windows Hello.
- Copied passwords stay out of clipboard history and are cleared after 30 seconds.
- The engine's own password saving is turned off, so it no longer competes with Void's.
- Uninstalling with "delete my data" also removes the Bitwarden session and asks separately about saved passwords.

## 0.1.0 (2026-12-06)

First public build.

- Frameless window with tabs on the side, on top, or a compact single row. `Ctrl+Shift+S` switches between them with an animated transition.
- Command bar for addresses, search, open tabs and history (`Ctrl+L`, `Ctrl+T`, `Ctrl+K`).
- Tabs restore unloaded, pause after 5 minutes hidden and unload after 30, sooner when Windows reports low memory.
- Shield Lite: blocks third-party requests to known ad and tracking hosts, with a per-site pause.
- Link cleaning, redirect skipping, Global Privacy Control and HTTPS-first.
- Private tabs with a separate, in-memory profile.
- Pin, mute, reorder, reopen closed tabs, picture-in-picture, reading progress.
- Signed daily update check with download in the background and swap on next start.
- `--install` / `--uninstall` for Start menu and default-browser registration.
