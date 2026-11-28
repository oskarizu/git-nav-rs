# 0001. Baseline architecture, hardened git invocation and release supply chain

- Status: Accepted
- Implementation: tracked in the phase 1-2 plan; items marked as decisions may land after this record.
- Date: 2026-11-28
- Supersedes: none

## Context

git-nav (crate `git-nav`, repo `git-nav-rs`, shell function `gnav`) predates the project's ADR practice. A security review of main@503c2f9 (NO-GO) showed that repo-local git config can execute programs during a scan, and that the release pipeline relied on mutable action refs with broad write permissions. This record captures the baseline architecture and the decisions taken to fix both.

## Decision

The following is decided; see Implementation above for what has landed.

- Rust 2024, lib + thin bin, Unix only. MSRV 1.88 (the real floor set by ratatui 0.30.2), enforced by a CI job; stable toolchain pinned explicitly in workflows.
- Git data comes from the `git` CLI (porcelain v2), in parallel via rayon, always through a single `git_cmd()` helper: `--no-optional-locks -c core.fsmonitor=false -c core.pager=cat -C <path>`, stdin null, GIT_DIR/GIT_WORK_TREE/GIT_INDEX_FILE/GIT_CEILING_DIRECTORIES/GIT_EXTERNAL_DIFF removed, `--ignore-submodules=all` on status, `--no-show-signature` on log, exit status checked. Residual risk (.gitattributes filter drivers during status) is documented, with a `status = false` opt-out.
- Hand-written arg parsing (no clap). Output contract: stdout carries only the selected path or informational output; the TUI is an inline ratatui viewport on stderr, with stdout temporarily redirected to /dev/tty; terminal restored via RAII guards; repo-derived strings sanitised before printing outside ratatui.
- Errors: anyhow with context; the lib API is internal, with no semver guarantees.
- Tests never mutate process env and run git isolated from global/system config.
- Supply chain: all actions pinned by full SHA with version comments; least-privilege permissions (contents: read by default, write and attestation permissions only on the release job); `--locked` everywhere; build provenance via actions/attest; releases created as drafts, assets attached, then published (immutable releases); tag/version check and tests before build; weekly cargo-audit; Dependabot with cooldowns.
- Distribution: GitHub Release tarballs and manual `cargo publish` with a crate-scoped, expiring token. (Homebrew is recorded separately when phase 4 starts.) (crates.io publishing superseded by [0002](0002-trusted-publishing-and-release-skill.md))

## Alternatives considered

- gix/libgit2 instead of the git CLI: no subprocess or config-driven command execution, but a heavier build and lagging semantics (worktrees, config); the CLI is hardened instead.
- Neutralising filter drivers generically: breaks Git LFS dirty counts and adds a subprocess per repo; rejected in favour of documentation plus an opt-out.
- clap: richer help, but more compile time and binary size for ~7 flags.
- Automated crates.io publish from CI: one less manual step, but a long-lived secret in CI; deferred.

## Consequences

- Every new git call must go through `git_cmd()`, and new output must respect the stdout contract.
- Action and toolchain updates arrive as reviewable Dependabot PRs or deliberate bumps; a broken published release cannot be patched in place, only superseded.
- 0.2.3 raises the declared MSRV to 1.88 in a patch release; this is a metadata correction, since 0.2.2 already needed 1.88.
