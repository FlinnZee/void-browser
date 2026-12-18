# Architecture

Void is one Win32 window that hosts two kinds of WebView2 controllers: one for
the interface and one per live tab. Everything runs on the UI thread except
slow work that would freeze the window: Bitwarden requests and key derivation,
Windows Hello prompts and password imports.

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
matching, history ranking, update verification, password import and export
(`vault`) and the Bitwarden protocol and crypto (`bitwarden`). `app` is the
glue to Win32 and WebView2.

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

Slow work goes through `app::spawn`, which runs a closure on a worker thread
and posts `WM_TASK` so its result is handled on the UI thread. Modal dialogs
(the file pickers for import and export) go through `app::later`, which runs
them from the message loop after the current call has let go of the app
state, so the dialog's own message loop never meets a borrowed state.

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

Shield runs in `WebResourceRequested` for http and https subresources and
answers synchronously. The top-level document is never blocked.

Lite compares the request host against a built-in list only when the request
is third-party, using registrable domains from the Public Suffix List.

Standard uses Brave's adblock-rust engine (`core/src/shield/standard.rs`) with
the lists in `shared/shield/lists.json`. `app/src/shield.rs` downloads them
into `%LOCALAPPDATA%\Void\shield\lists`, applies uBlock's `!#if` and
`!#include` directives (`core/src/shield/filters.rs`), compiles the engine on a
worker and caches it as `engine.bin`, so later starts only deserialize it
(about 6 ms). Until the engine is ready, Standard falls back to Lite. Lists
refresh when their `Expires` header says so; a failed download keeps the old
copy and retries three hours later.

Each request is typed from its WebView2 resource context and checked against
the tab's page URL. Blocked requests get an empty 403; `$redirect` rules get
the replacement resource (a no-op script, a 1x1 gif) with a 200.

Cosmetic rules and scriptlets go into the page through a per-tab script
(`app/src/shield.js`) that is swapped in `NavigationStarting` with
`AddScriptToExecuteOnDocumentCreated`, so it runs before the page's own
scripts. It holds the site's hiding selectors, its procedural rules
(`:has-text()`, `:upward()`, `:remove()` and the rest of uBlock's set) and its
scriptlets. Hiding rules go into one constructed stylesheet, each inserted on
its own so a rule can never carry more than a selector and the hiding
declaration. For generic rules the top frame reports the class and id names it
sees, batched every 150 ms, and Void answers with the matching selectors.

Scriptlets come from a bundle that CI builds from a pinned uBlock Origin
release (`tools/shield-resources.mjs` parses the sources and never runs them)
and signs with the release key. The app only uses a copy whose signature
verifies. Only the vetted lists in the catalog may use scriptlets that uBlock
marks as needing trust.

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

## Passwords

Saved logins are generic credentials in Windows Credential Manager named
`Void:<origin>|<username>`; the secret holds the password and an optional
note. Showing, copying or exporting one goes through Windows Hello
(`UserConsentVerifier`), and a success counts for a minute. Copies to the
clipboard are hidden from clipboard history and cleared after 30 seconds.

`forms.js` is added to every page with `AddScriptToExecuteOnDocumentCreated`.
It runs only in the top frame, captures the built-ins it needs before page
scripts exist, and tags each message with a random key that Void checks. It
asks the host for accounts when a login field gets focus, shows them in a
top-layer picker in a closed shadow root, and asks for a fill only on a real
click. The host takes the origin from WebView2's message source and checks it
again before posting the login back. On submit the script reports the
credentials; the host holds them as a candidate and offers to save once the
next navigation succeeds or the password field disappears, so a failed
sign-in is not offered.

The Bitwarden client in `core/src/bitwarden` signs in with the same password
grant the official clients use, derives the master key with PBKDF2 or
Argon2id, handles two-step login and the remember token, and decrypts the
synced vault into memory. Network calls go through a `Transport` trait, so
the protocol is tested in `core` against canned server responses; the app's
transport is WinHTTP. Tokens and the encrypted keys are stored as
`Void:bitwarden`; the decrypted vault never touches disk.

## Data

| Path | Contents |
|---|---|
| `%APPDATA%\Void` | settings.json, session.json, history.json |
| Credential Manager | `Void:*` saved logins, the Bitwarden session and Hello unlock key |
| `%LOCALAPPDATA%\Void` | WebView2 profile, favicons, logs |
| `%LOCALAPPDATA%\Programs\Void` | the exe, when installed |

Files are written to a temporary name and renamed, so a crash never leaves a
half-written settings file.
