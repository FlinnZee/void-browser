# Contributing

Bug reports and small focused pull requests are welcome.

## Before you start

- Open an issue first for anything larger than a fix, so we can agree on the
  shape before you spend time on it.
- Void stays small on purpose. Features that add weight to every user (a
  bundled engine, sync, accounts, telemetry) will not be merged.

## Building

See the Build section of the [README](README.md). The `windows/core` crate
has no Windows dependencies, so its tests run on any OS:

```
cd windows
cargo test -p void-core
```

## Pull requests

- `cargo fmt --all` and `cargo clippy --all-targets -- -D warnings` must pass.
- `python3 tools/prerelease-check.py` must pass.
- Keep commits small, with short lowercase subjects in the imperative
  (`fix tab order after drag`).
- Interface changes: describe what you tested, or attach a screenshot.
  Respect `prefers-reduced-motion`.
- Do not bump the version. Releases are cut from `main` by changing
  `version` in `windows/Cargo.toml`.

By contributing you agree that your work is released under the MIT License.
