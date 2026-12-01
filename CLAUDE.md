# git-nav

Rust CLI/TUI to browse and jump between git repos.

## Status of this file

Parts of this file describe the target state from ADR 0001, until phase 1 lands. Items marked (planned, task N) do not exist yet.

## Names

- Crate: `git-nav`; binary: `git-nav`; shell function: `gnav`; GitHub repo: `oskarizu/git-nav-rs`.
- Rust 2024, lib (`git_nav`) + thin bin, Unix only.

## Commands

```
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

## Toolchain

- MSRV target is 1.88 (floor set by ratatui 0.30.2), set in 0.2.3.
- The CI `msrv` job (`cargo check --locked --all-targets` on 1.88.0) enforces it.
- CI pins the stable toolchain explicitly (currently 1.97.1, in `.github/workflows/ci.yml`), bumped manually each quarter. Actions are pinned to full commit SHAs.
- When bumping MSRV or the pinned stable, keep `rust-version` in `Cargo.toml`, the README and the CI msrv job in sync.

## Invariants

- stdout carries only the selected path or informational output (the `gnav` wrapper captures it).
- The TUI draws on stderr.
- Terminal state is always restored via RAII guards.
- Every git call goes through `git_cmd()`.
- Repo-derived strings (branch names, authors, paths, subjects) are sanitised before printing to a terminal outside ratatui (`ui::render::sanitize`). Never sanitise the stdout path the wrapper `cd`s into.

## Tests

- Never mutate process env (`set_var`/`remove_var`); inject home/XDG through the pure `*_with`/`*_from`/`rc_file_for` functions.
- Run git in tests through the isolated helper: `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, `-c commit.gpgsign=false`, `init -b main` (`tests/common`).

## Changelog

Keep a Changelog format. Put user-visible changes under `[Unreleased]`.

## Release runbook

Releases run through `/release` (`.claude/skills/release/SKILL.md`, ADR 0002).

- The hardener reviews every release and the user gives two explicit yeses (action list A, then the `crates-io` approval).
- Tag push, then an attested immutable GitHub release, then the `crates-io` environment gate, then the `publish-crate` job via crates.io Trusted Publishing.
- Step 6b bumps the Homebrew formula in a local clone of `oskarizu/homebrew-tap`, by default `../homebrew-tap` next to this repo (ADR 0003), and its PR is part of list B.
- No local tokens exist; local `cargo publish` is not used.
- Verify a download with `gh attestation verify <tarball> --repo oskarizu/git-nav-rs`.

## Decisions

Architecture decisions live in `docs/decisions/` (ADRs). A new architectural decision gets a new numbered record.
