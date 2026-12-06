# Security

## Reporting

Please report security problems privately through GitHub's
[security advisory form](https://github.com/FlinnZee/void-browser/security/advisories/new)
instead of a public issue. Include the Void version (Settings > About), the
Windows build and, if you can, steps to reproduce.

I will reply within a week. Fixes ship as a normal release, which installed
copies pick up through the updater.

## Scope

In scope: the Void shell (window, interface, IPC between the interface and the
host, the updater, install and uninstall, Shield and link cleaning) and the
password features (storage, the fill script injected into pages, import and
export, and the Bitwarden client).

Out of scope: bugs in the WebView2 runtime itself. Those go to Microsoft
through the [Microsoft Security Response Center](https://msrc.microsoft.com/).
Void picks up runtime fixes automatically because the runtime updates on its own.

## Update signing

Release manifests are signed with an Ed25519 key in minisign format. The public
key is compiled into the app (`windows/core/src/update.rs`). The app rejects a
manifest that is unsigned, signed by another key, expired, older than the one
it last accepted, or that points outside this repository's release downloads,
and it checks the SHA-256 of the downloaded exe before swapping it in.

## Passwords

What protects saved logins, and what does not:

- **Storage.** Logins are generic credentials in Windows Credential Manager,
  encrypted by Windows (DPAPI) for your account. That protects them from other
  Windows users and from someone who copies the disk without your Windows
  password. It does not protect them from a program already running as you,
  which can read Credential Manager just like Void can. This is the same
  boundary every Windows browser has.
- **Windows Hello** is a check that you are at the keyboard before a password
  is shown, copied or exported. It is not encryption. If Hello is not set up,
  Void says so once and goes ahead without it.
- **Filling.** The fill script runs only in a page's top frame, before the
  page's own scripts. It keeps a random key that page scripts cannot read and
  takes every built-in it relies on at that moment, so a page cannot hook them
  later. The host ignores messages without the key, takes the page origin from
  WebView2 rather than from the page, and checks the tab is still on that
  origin before it sends a login. A saved login matches only its exact origin
  (scheme, host and port); Bitwarden items follow their own URI match rules.
- **The account picker.** Nothing is filled until you click an account. The
  picker is drawn in the top layer, above anything the page draws, inside a
  closed shadow root. A click counts only if it is a real click, the picker
  has been on screen for a moment, and the page has not made it see-through
  or put anything over it.
- **After a fill**, scripts on that page can read the login, as in every
  browser. That is why a login is offered only on the exact site it was saved
  for.
- **Clipboard.** Copied passwords are marked to stay out of clipboard history
  and cloud clipboard, and are cleared after 30 seconds unless something else
  was copied since.
- **Bitwarden.** Your master password is used on your PC to derive keys
  (PBKDF2 or Argon2id, as your account is set up) and is not stored. Encrypted
  fields are checked with HMAC-SHA256 before they are decrypted, and unknown
  encryption types are refused. The `rsa` crate carries RUSTSEC-2023-0071, a
  timing side channel in RSA decryption. Exploiting it needs an attacker who
  can make the victim decrypt many chosen ciphertexts and time each one. Void
  decrypts organization keys locally, once per unlock, so it does not apply.
- **Exports** are plain CSV. Void asks for Hello and warns before writing one.
