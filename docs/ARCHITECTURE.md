# Architecture

Void is one Win32 window that hosts two kinds of WebView2 controllers: one for
the interface and one per live tab. Everything runs on the UI thread.

## Layout

```
windows/
  core/   platform-independent logic, tested on any OS
  app/    the Windows exe
  ui/     interface: index.html, app.css, app.js (embedded at build time)
shared/   data files read by both: tracking parameters, redirectors, Lite rules
site/     the project website (GitHub Pages)
tools/    release signing, smoke test, prerelease scan
```

`core` knows nothing about Windows: address parsing, link cleaning, Shield
matching, history ranking and update verification. `app` is the glue to
Win32 and WebView2.

## Window

The main window is frameless. `WM_NCCALCSIZE` returns 0 so the client area
covers the whole window, and `DwmExtendFrameIntoClientArea` with a 1 px top
margin keeps the system shadow and snap layouts. Caption buttons, dragging and
resizing are drawn by the interface and sent to the host as messages
(`win` verb), which answers with `WM_NCLBUTTONDOWN` on the right hit-test
code. That keeps Aero Snap and the system menu working.

Pages live in a child window (`VoidPages`) placed above the interface view and
clipped with a rounded region. The interface view fills the whole window
underneath it, so the tab strip, address field and command bar are one HTML
document.

## One environment

All views share one `CoreWebView2Environment` and one browser process. The
interface is served from a custom `void://ui/` scheme through
`WebResourceRequested`, from files compiled into the exe. The first state
snapshot is inlined into `index.html`, so the interface paints the real tab
list on its first frame without a round trip.

Private tabs use a second profile from the same environment with
`IsInPrivateModeEnabled`, so they share the process but not cookies, cache or
storage.

## Messages

Interface and host talk with JSON web messages. Each message has a `t` verb
from a fixed list; the host checks that the sender is the interface view and
drops anything else. The host pushes `state` to the interface after changes,
coalesced so that a burst of events produces one update.

WebView2 can call back into the host while the host is inside one of its
methods. The app state lives in a thread-local `RefCell`; `app::run` executes
a closure now if the state is free and queues it otherwise, and the queue is
drained from the message loop.

## Animations over native content

A WebView2 controller is a separate HWND, so HTML cannot draw over a page.
For transitions that move the page (layout changes, the command bar, the
settings sheet) the host captures the page with `CapturePreview`, serves the
JPEG as `void://ui/snap/N`, hides the real page and lets the interface
animate the picture. When the animation ends the interface sends `thaw` with
the final page rectangle and the host shows the real page there.

## Tab lifecycle

| State | Meaning |
|---|---|
| cold | restored from the session, no controller yet |
| live | controller created and visible or recently used |
| suspended | `TrySuspend` after the pause timeout, renderer frozen |
| slept | controller closed after the unload timeout, URL kept |

Tabs playing audio are never put to sleep. The number of
live tabs is also capped by installed memory, and a low-memory notification
from Windows (`CreateMemoryResourceNotification`) unloads hidden tabs at once.

## Shield and privacy

Shield runs in `WebResourceRequested` for http and https subresources. It
compares the request host against the Lite rules only when the request is
third-party, using registrable domains from the Public Suffix List. Blocked
requests get an empty 403 response from the host.

Link cleaning and HTTPS-first run in `NavigationStarting`: the navigation is
cancelled and restarted with the rewritten URL. A failed https attempt with a
certificate or connection error falls back to http and remembers the host
until Void closes.

## Updates

Once a day the updater downloads `latest.json` and `latest.json.minisig` from
the newest GitHub release over WinHTTP. The manifest holds a version, a
sequence number, an expiry time, the exe URL and its SHA-256. It must verify
against the Ed25519 public key in `core/src/update.rs`, carry a sequence number
higher than the last accepted one, not be expired, and point to this
repository's release downloads.

The new exe is downloaded to `void.exe.part`, hashed, and renamed to
`void.exe.new`. On the next start Void renames itself to `void.exe.old`, moves
the new file into place, and starts it with `--relaunch <pid>`. The old file is
deleted on the start after that.

## Data

| Path | Contents |
|---|---|
| `%APPDATA%\Void` | settings.json, session.json, history.json |
| `%LOCALAPPDATA%\Void` | WebView2 profile, favicons, logs |
| `%LOCALAPPDATA%\Programs\Void` | the exe, when installed |

Files are written to a temporary name and renamed, so a crash never leaves a
half-written settings file.
