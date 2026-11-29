# Changelog

All notable changes to `git-nav` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Homebrew tap: `brew install oskarizu/tap/git-nav` installs the prebuilt,
  attested release binary (macOS arm64 and Intel, Linux x86_64 and arm64;
  Linux needs glibc 2.35 or newer).

### Changed

- The README lists Homebrew first under Install.

## [0.4.1] - 2026-11-29

### Changed

- The `gnav` function calls `git-nav` by name (`command git-nav`) when the
  first `git-nav` on `PATH` is this binary, so it keeps working after the
  binary moves (for example `brew upgrade`). Otherwise it still bakes the
  quoted absolute path. It keeps the absolute path if a relative or empty
  `PATH` entry (such as `.`) comes before that `git-nav`, so a `git-nav` in
  the current directory can't take over. Re-run `--install-shell`, or
  reload the `--init` line, to pick it up.

### Fixed

- The fish `gnav` wrapper handles a destination path that contains a newline
  (it was split into several `cd` arguments).
- The short SHA is readable on the selected row (it was dark grey on the dark
  grey highlight).

### Security

- The scanner no longer opens device nodes that a repository's `.git` or
  `commondir` points to.
- `SECURITY.md` documents the remaining known limits: grouping can reach a
  repository outside the root, races with a hostile local writer, and no
  timeout on stalled network filesystems.

## [0.4.0] - 2026-11-28

### Added

- Worktree tree view: a repository is one row with its worktrees nested under
  it (`├─`, `└─`) instead of one flat row per checkout. Worktrees come from
  `git worktree list`, so linked worktrees outside the scan root or in hidden
  directories are shown too; deleted (prunable) ones are not. A bare repository
  is a selectable `(bare)` header. A child is labelled by its directory name,
  or by its branch when the directory name repeats the header's.
- The filter understands the tree: a matching header shows all its children; a
  header that only has matching children stays as a dimmed context row.
- `←` / `→` fold and unfold a repository (`name (+N)`) for the session. The
  filter ignores folds so no match is hidden.
- The non-TTY fallback list draws the same tree.

### Changed

- Typing and Backspace in the filter select the first match. Backspacing to an
  empty filter keeps the same item selected (its repository if folded, else the
  first row).
- git-nav asks for the remote once per repository instead of once per
  checkout, concurrently with the per-checkout status and log, so scans run
  fewer git commands.
- The fallback list draws the tree, and its numbering counts every row.
- The footer shows a fold hint, only when some repository has worktrees.

### Fixed

- Repositories in directories with non-UTF-8 names are now selected with their
  exact path.

### Security

- Worktrees reported by git are listed only if they point back to their
  repository, so a forged `worktrees/*/gitdir` cannot make git-nav list or run
  git in an unrelated directory.
- The interactive picker now also neutralises bidi and zero-width characters in
  repo names, branches and authors.

## [0.3.0] - 2026-11-28

### Added

- `status = false` config option skips `git status` (no dirty/ahead/behind
  info) for scanning untrusted trees.
- Each git command now has a deadline (default 5 s, `git_timeout_secs` in
  `config.toml`, `0` disables it). A repo that exceeds it shows `(timeout)`
  as its branch and its git process is killed.
- A scan root that is itself a git repo is now listed (e.g. `gnav -r .`
  inside a repo).

### Changed

- **Breaking:** the `--depth` flag now counts directory levels below the
  root (`--depth 1` means direct children, `0` checks only the root). Add 1
  to the value you used before.
- New config key `max_depth` with the same meaning (default 5, which reaches
  the same repos as the old default of 4). `--reset` and first run write it.
- **Breaking:** git-nav no longer falls back to `/` when `HOME` is unset. It
  exits 1 with a message unless you pass `--root` and set an absolute
  `XDG_CONFIG_HOME`; `--config-path` errors the same way.
- **Breaking:** `--init` now rejects unknown shells with an error (exit 1)
  instead of printing the bash snippet.
- Error messages now include the file they refer to (e.g. config parse errors
  name the config path).
- The plain-text fallback list (used when stderr isn't a terminal) no longer
  writes ANSI colour codes into pipes and logs.

### Deprecated

- `depth` in `config.toml` is deprecated in favour of `max_depth`. Existing
  configs keep working unchanged: `depth = N` is read as `max_depth = N + 1`
  unless `max_depth` is also set.

### Fixed

- The STATUS column shows `-` instead of "clean" when `git status` fails or
  times out.
- Ctrl- and Alt-modified keys no longer type into the filter.
- Non-UTF-8 command-line arguments no longer panic.
- Wide characters (CJK/emoji) align correctly in the fallback list.
- An empty or relative `XDG_CONFIG_HOME` is now ignored, per the XDG spec,
  instead of producing a config path relative to the current directory.

### Security

- Bidi and zero-width characters in repo names, branches and authors are
  neutralised in the fallback list.

## [0.2.3] - 2026-11-28

### Security

- Control characters in repo names, branches, authors and paths are no longer
  passed to the terminal in the fallback list and messages.
- Scanned repos' local config can no longer run commands through
  `core.fsmonitor` or log signature verification (`log.showSignature` with
  `gpg.program`).
- `--install-shell` no longer overwrites an unreadable rc file (non-UTF-8 or
  permission errors abort untouched), keeps symlinked rc files as symlinks,
  writes atomically, and saves a `.git-nav.bak` backup of the previous content;
  backup and temporary files keep the rc file's permissions.
- The executable path is now quoted in the generated shell function, so paths
  with spaces or shell metacharacters work and cannot run code.

### Changed

- Changes inside submodules no longer count as dirty
  (`--ignore-submodules=all`).
- Release workflow hardening: actions pinned by commit SHA, least-privilege
  permissions, artifacts verified before build, and build provenance
  attestations for the tarballs (verify with
  `gh attestation verify <tarball> --repo oskarizu/git-nav-rs`).
- CI hardening: SHA-pinned actions, least privilege, an MSRV job and a
  separate audit job.
- The README now recommends `cargo install --locked`.

### Fixed

- The MSRV metadata is corrected to 1.88 (0.2.2 already required it through
  ratatui 0.30).
- Bumped `rustix` to 1.1.6 for RUSTSEC-2026-0486 (unsound xattr functions;
  not reachable from git-nav).

## [0.2.2] - 2026-08-23

### Added

- New `AUTHOR` column in the picker table showing the author of each
  repo's last commit (`git log -1 --format=%an`). Fetched in parallel
  alongside status / branch / remote, so wall-clock is unchanged.
- Fuzzy filter now also matches against the author name — typing your
  own name narrows to repos you touched last.

## [0.2.1] - 2026-08-23

Release-workflow-only patch. The compiled crate is byte-identical to
0.2.0, so `cargo install git-nav` picks up no changes — the point of
this release is to attach prebuilt binaries built with the fixed
pipeline below.

### Fixed

- Release workflow now cross-compiles `x86_64-apple-darwin` from the
  ARM `macos-latest` runner instead of `macos-13`. GitHub's Intel macOS
  pool had multi-hour queues on public repos, which blocked the v0.2.0
  release from finishing for 90+ minutes.

### Changed

- Bumped GitHub Actions past the Node 20 deprecation:
  `actions/checkout` → v7, `actions/upload-artifact` → v7,
  `actions/download-artifact` → v8, `softprops/action-gh-release` → v3.

## [0.2.0] - 2026-08-12

First public release. Full rewrite of an earlier Python prototype.

### Added

- Inline `ratatui` TUI (fzf-style bottom-anchored viewport, sized to fit).
- Fuzzy filter across REPO / ORG / BRANCH — case-insensitive subsequence
  match (`bsv` matches `billing-svc`).
- Parallel repo discovery and per-repo `git status` via rayon (~275ms
  end-to-end for 50 repos on a modern laptop).
- First-run interactive prompt for the root directory; TOML config at
  `$XDG_CONFIG_HOME/git-nav/config.toml`. `--reset`, `--config-path`,
  `--root PATH`, and `--depth N` for overrides.
- Shell wrapper generation: `git-nav --init {bash,zsh,fish}` prints the
  `gnav` function; `git-nav --install-shell` writes it to your rc file
  (idempotent, marker-fenced). Informational flags (`--help`,
  `--version`, `--config-path`, `--init`) pass straight through the
  wrapper without triggering `cd`.
- Non-TTY fallback: plain-text table + numeric selection on stdin.
- CI workflow (rustfmt, clippy, cargo-audit, tests) and tag-triggered
  release workflow (macOS + Linux, x86_64 + aarch64) on GitHub Actions.
- Dependabot config for `cargo` and `github-actions`;
  [`SECURITY.md`](SECURITY.md) with the private advisory flow.
- Dual-licensed MIT OR Apache-2.0. Published to
  [crates.io](https://crates.io/crates/git-nav).

[Unreleased]: https://github.com/oskarizu/git-nav-rs/compare/v0.4.1...HEAD
[0.4.1]: https://github.com/oskarizu/git-nav-rs/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/oskarizu/git-nav-rs/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/oskarizu/git-nav-rs/compare/v0.2.3...v0.3.0
[0.2.3]: https://github.com/oskarizu/git-nav-rs/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/oskarizu/git-nav-rs/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/oskarizu/git-nav-rs/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/oskarizu/git-nav-rs/releases/tag/v0.2.0
