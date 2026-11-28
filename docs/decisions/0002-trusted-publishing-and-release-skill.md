# 0002. crates.io Trusted Publishing and a session-driven release skill

- Status: Accepted
- Date: 2026-11-28
- Supersedes: 0001 (in part: the "manual cargo publish with a crate-scoped, expiring token" distribution decision and the deferred "automated crates.io publish" alternative)

## Context

Releasing 0.2.3 needed the user to type a crates.io token into their own terminal, and to follow a scratchpad clone for the dry run. The user wants releases driven entirely from the Claude session, under their supervision, with no local tokens and no terminal typing. ADR 0001 deferred CI publishing to avoid a long-lived CI secret; crates.io Trusted Publishing (OIDC, short-lived per-run tokens) removes that objection.

## Decision

- release.yml gains a `publish-crate` job, `needs: release`, in GitHub environment `crates-io` (required reviewer: the owner; self-review allowed; admin bypass off; tag rule `v*`), permissions `contents: read` + `id-token: write` only. It exchanges OIDC for a token via rust-lang/crates-io-auth-action (SHA-pinned) and runs `cargo publish --locked --no-verify`.
- crates.io trusts oskarizu/git-nav-rs, workflow `release.yml`, environment `crates-io`; the crate is switched to Trusted Publishing only, and the manual token is revoked.
- Packaging is checked on every PR (`cargo package --locked`) and in the release `verify` job (`cargo publish --dry-run --locked`), so the privileged job builds nothing.
- A project skill `.claude/skills/release/SKILL.md` (`/release`, manual invocation only, no pre-approved tools) runs the runbook: preflight, builder bump, tester, hardener, action list A (user yes), shipper to tag push, GitHub release verification, action list B (user yes), shipper approves the environment via the API behind a permission prompt, post-release verification, puppeteer status.

## Alternatives considered

- Token in the macOS Keychain read by a script: still a long-lived, rotated token; publishes from a local tree; readable by any process running as the user.
- CARGO_REGISTRY_TOKEN Actions secret: long-lived CI secret exposed to workflow changes; can't combine with Trusted Publishing only.
- Dedicated release agent: duplicates the shipper, and subagents can't delegate to builder/tester/hardener.
- Keeping the GitHub release as a draft until crates.io succeeds: adds another write job; superseding is already the accepted recovery.
- Approving the environment only in the GitHub UI: no stronger against a stolen gh token, and breaks "everything from the session"; it stays as a fallback.

## Consequences

- No crates.io credential exists outside a single CI job run; local `cargo publish` is no longer possible (by design).
- crates.io publish happens only after an immutable GitHub release. A config failure is fixed by rerunning the failed job; a content rejection burns the version and is superseded by a patch release.
- Release safety depends on the `crates-io` environment staying protected; the skill's preflight checks it every time.
- The environment gate is a deliberate pause, not an independent second factor against a stolen gh token.
