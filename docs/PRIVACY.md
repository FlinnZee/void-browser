# Privacy

## What Void sends

Void itself makes one kind of request: the daily update check to
`github.com/FlinnZee/void-browser/releases`. It sends a `Void/<version>`
user agent and nothing else. Turn it off in Settings > Updates.

There is no telemetry, crash reporting, account or sync. Typing in the address
field sends nothing until you press Enter; there are no search suggestions.

## The engine

Pages are rendered by the Microsoft Edge WebView2 runtime. The runtime may
send diagnostic data to Microsoft according to your Windows diagnostic data
settings. Void does not change those settings and cannot see that data.

## What Void does to your browsing

| Feature | Default | What it does |
|---|---|---|
| Shield Lite | on | Blocks third-party requests to a short list of ad and tracking hosts. Never blocks the site you are on. Pause per site from the shield icon. |
| Clean links | on | Removes known tracking parameters (`utm_*`, `fbclid`, `gclid`, `mc_eid` and others in `shared/privacy/tracking-params.json`) and skips known redirect wrappers (`shared/privacy/debounce.json`). |
| HTTPS first | on | Tries https for http links and falls back to http for the session if the site has no working certificate. Local addresses are left alone. |
| Global Privacy Control | on | Sends `Sec-GPC: 1` and sets `navigator.globalPrivacyControl`. Its legal weight depends on where you live. |
| Private tabs | | Separate in-memory profile. Nothing is written to history, and cookies are dropped when the last private tab closes. |

## What stays on your computer

History, the open session, settings and favicons are stored under
`%APPDATA%\Void` and `%LOCALAPPDATA%\Void`. Settings > System clears history.
`void.exe --uninstall` asks whether to delete this data too.

## Limits

Shield Lite is a small list. It catches the most common third-party trackers
but it is not a full content blocker, and it does not hide cosmetic ad
elements. Fingerprinting protection beyond what Edge's engine does by default
is not implemented yet.
