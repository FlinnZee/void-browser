# Privacy

## What Void sends

Void itself makes two kinds of request on its own, each with a `Void/<version>`
user agent and nothing else:

- The daily update check to `github.com/FlinnZee/void-browser/releases`. Turn
  it off in Settings > Updates.
- With Shield on Standard, downloads of its filter lists from `easylist.to`
  and `ublockorigin.github.io` (or their GitHub mirrors) when they expire,
  usually every few days, and of the signed scriptlet bundle from this
  repository's `shield-data` release. Choosing Lite or Off stops them.

There is no telemetry, crash reporting, Void account or sync. Typing in the
address field sends nothing until you press Enter; there are no search
suggestions.

## Bitwarden

Only if you connect a Bitwarden account, Void talks to the server you chose
(bitwarden.com, bitwarden.eu or your own) to sign in, sync and add items. It
sends your email, a hash derived from your master password (never the password
itself), a two-step login code when asked, a device name (`Void`) with a
random device id, and the items you choose to add, encrypted on your PC first.
Void syncs after you unlock, when you open the passwords panel and the last
sync is more than five minutes old, and when you press Sync. A login goes to
Bitwarden only when Settings > Passwords > Save new passwords to is set to
Bitwarden. Logins saved on this PC are never sent anywhere.

## The engine

Pages are rendered by the Microsoft Edge WebView2 runtime. The runtime may
send diagnostic data to Microsoft according to your Windows diagnostic data
settings. Void does not change those settings and cannot see that data.

## What Void does to your browsing

| Feature | Default | What it does |
|---|---|---|
| Shield Standard | on | Blocks ad and tracking requests with EasyList, EasyPrivacy and the uBlock filters, hides ad elements and runs the lists' scriptlets in the page. To hide generic ad boxes the page reports its CSS class and id names to Void, which answers with matching rules; this never leaves your PC. Never blocks the page you open. Pause per site from the shield icon. |
| Shield Lite | | Only blocks third-party requests to a short built-in list of ad and tracking hosts. Used by Standard until its lists have downloaded. |
| Clean links | on | Removes known tracking parameters (`utm_*`, `fbclid`, `gclid`, `mc_eid` and others in `shared/privacy/tracking-params.json`) and skips known redirect wrappers (`shared/privacy/debounce.json`). |
| HTTPS first | on | Tries https for http links and falls back to http for the session if the site has no working certificate. Local addresses are left alone. |
| Global Privacy Control | on | Sends `Sec-GPC: 1` and sets `navigator.globalPrivacyControl`. Its legal weight depends on where you live. |
| Private tabs | | Separate in-memory profile. Nothing is written to history, and cookies are dropped when the last private tab closes. |

## What stays on your computer

History, the open session, settings and favicons are stored under
`%APPDATA%\Void` and `%LOCALAPPDATA%\Void`. Shield's lists and compiled
engine are a cache in `%LOCALAPPDATA%\Void\shield` that is safe to delete. Settings > System clears history.
`void.exe --uninstall` asks whether to delete this data too, and then
separately whether to delete your saved passwords.

Saved passwords are generic credentials in Windows Credential Manager named
`Void:<site>|<username>`, encrypted by Windows for your account. They also
show up in Control Panel > Credential Manager > Windows Credentials, where you
can remove them. Sites you told Void never to save for are listed in
settings.json.

A connected Bitwarden account keeps its sign-in tokens and encrypted keys in
Credential Manager as `Void:bitwarden`. With Windows Hello unlock on, the
vault key is kept as `Void:bitwarden-key` so Hello can open the vault without
the master password. The decrypted vault is only ever in memory and is
dropped when you lock, sign out or close Void.

An export is a plain CSV file that anyone who can read the file can use. Void
asks for Windows Hello and says so before writing it. Imports are read once
and not kept.

## Limits

Shield Lite is a small list. It catches the most common third-party trackers
but it is not a full content blocker, and it does not hide cosmetic ad
elements. Fingerprinting protection beyond what Edge's engine does by default
is not implemented yet.
