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
host, the updater, install and uninstall, Shield and link cleaning).

Out of scope: bugs in the WebView2 runtime itself. Those go to Microsoft
through the [Microsoft Security Response Center](https://msrc.microsoft.com/).
Void picks up runtime fixes automatically because the runtime updates on its own.

## Update signing

Release manifests are signed with an Ed25519 key in minisign format. The public
key is compiled into the app (`windows/core/src/update.rs`). The app rejects a
manifest that is unsigned, signed by another key, expired, older than the one
it last accepted, or that points outside this repository's release downloads,
and it checks the SHA-256 of the downloaded exe before swapping it in.
