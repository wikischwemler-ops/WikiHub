# WikiHub – rules for work in this repository

- Everything in the repository is in English; the window speaks English and German (`src/settings.rs`).
- No personal data, tokens or local user paths, also not in pictures.
- The GitHub token is asked from `gh` when it is needed. It is never stored, shown or logged and goes to api.github.com only.
- A setup without a SHA-256 from GitHub, or with a wrong one, never runs.
- Programs are found by their release, not by a list in the code: `<Name>-Setup-<version>.exe`.
- What closes or removes a program asks first.
- Network, registry and setups never run on the window thread.
- `cargo test` before every commit; changes reach `main` through pull requests, branches `prefix/name`.
- A new version: `Cargo.toml`, `packaging/wikihub.iss`, `docs/release/versions.txt`, then `python tools/make_version_line.py`.
