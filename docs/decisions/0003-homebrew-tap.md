# 0003. Homebrew tap with prebuilt attested binaries and a supervised bump

- Status: Accepted
- Date: 2026-11-29
- Amended: 2026-12-01 (tap clone location described relative to this repo instead of as an absolute local path)
- Supersedes: none (fulfils the deferred Homebrew note in 0001; extends the 0002 runbook)

## Context

Phase 4 adds `brew install` without a Rust toolchain. Release assets are already attested and immutable (0001, 0002). Hard constraints: no long-lived cross-repo credentials, releases supervised from the session, and pull requests opened with `GITHUB_TOKEN` do not trigger CI.

## Decision

- A tap repo `oskarizu/homebrew-tap` (MIT, local clone by default at `../homebrew-tap`, next to the git-nav-rs clone) holds `Formula/git-nav.rb`. Users run `brew install oskarizu/tap/git-nav`.
- The formula installs the prebuilt release tarballs, one per OS and CPU (macOS arm64/Intel, Linux arm64/x86_64), with literal URLs under `https://github.com/oskarizu/git-nav-rs/releases/download/vX.Y.Z/` and a sha256 each. It declares `license any_of: ["MIT", "Apache-2.0"]`, `livecheck` with `strategy :github_latest`, and caveats for the `gnav` wrapper (`eval "$(git-nav --init zsh)"` or `git-nav --install-shell`), the pinned absolute path after a relative PATH entry or another `git-nav` ahead on PATH, and the glibc 2.35 floor on Linux. `brew test` checks `git-nav --version`, a real non-terminal run that selects a repo and prints its path on stdout, and that `--init zsh` contains `gnav()`.
- The formula is bumped from `/release` as a new step 6b inside action list B, so a release still needs exactly two user yeses. `scripts/bump-formula.sh X.Y.Z` (stable versions only) downloads the four tarballs, checks each `.sha256`, runs `gh attestation verify` with `--signer-workflow oskarizu/git-nav-rs/.github/workflows/release.yml`, `--source-ref refs/tags/vX.Y.Z` and `--deny-self-hosted-runners`, then renders the formula from a template. The user's own push of a `bump/git-nav-X.Y.Z` branch opens the pull request, so tap CI runs normally. The pull request is squash-merged with `--match-head-commit`.
- Every formula bump gets a hardener pass on its diff inside `/release`.
- Tap CI runs on pull requests, pushes to `main`, weekly and on demand, with `contents: read`, per-ref concurrency and SHA-pinned actions. Six required checks: `style` (brew style, brew audit, shellcheck), `assets` (exactly four URL/sha pairs under the expected prefix; sha256 and attestation re-verified independently of the bump script, and the whole formula compared byte for byte with the reviewed template rendered by the same code as the bump script), and `install` plus `brew test` on macOS arm64, macOS Intel (`macos-15-intel`), Linux x86_64 and Linux arm64.
- The tap `main` ruleset requires a pull request (0 approvals, squash only), the six checks from GitHub Actions, and blocks deletion and force-push, with no bypass actors (`bypass_actors: []`), matching git-nav-rs `main`, which enforces admins. Break-glass is temporarily disabling the ruleset. It is created by a prompted `gh api` call after the user has seen the payload.
- "Allow GitHub Actions to create and approve pull requests" stays off. No PAT and no GitHub App. A daily read-only `freshness.yml` in the tap fails (and GitHub emails the owner) if the formula version differs from the latest non-prerelease git-nav release.
- Tap bootstrap order: a direct first push of README, LICENSE, SECURITY.md and `.gitignore` to the empty `main`; pull request #1 adds scripts, formula, CI, freshness and Dependabot; the ruleset is created before #1 merges.
- A real local `brew install` from the tap is done at the end of phase 4 and stays installed.

## Alternatives considered

- Build from source (Homebrew's rust as a build dependency): slow, needs a toolchain on every install and upgrade, and ships a binary that is not the attested one.
- A scheduled bump workflow in the tap opening bot pull requests: needs the create/approve pull requests setting (which also lets workflows approve), CI does not run on those pull requests, and part of releasing moves out of the supervised session.
- Pushing from `release.yml` to the tap: needs a long-lived PAT or GitHub App key, against 0002's no-long-lived-secret stance.
- Static musl Linux builds to remove the glibc floor: deferred, since it changes `release.yml` and needs a release.
- Bump and verify helpers written in Rust: would add a toolchain to the tap for about 80 lines of `gh`/`shasum` glue; short bash scripts under shellcheck are used instead.

## Consequences

- Homebrew users get exactly the attested binaries. Homebrew itself only checks the sha256, so the merged formula pull request is the trust gate; the attestation is checked at bump time and again in tap CI.
- Linux needs glibc 2.35 or newer (builds run on ubuntu-22.04); RHEL 9 and Debian 11 users are pointed to `cargo install`.
- Intel macOS support ends with the `macos-15-intel` runner (about 2027-08, and Homebrew drops Intel in or after 2027-09). The Intel entry, its CI job and its required check are then removed in one amendment.
- Every release gets one more pull request inside list B. Forgetting it trips the freshness alarm. A tap CI failure blocks only the tap merge, never crates.io.
- Releases stay immutable, so published formula URLs cannot be swapped behind a sha.
- Shell integration survives `brew upgrade` because `exe_word` compares real paths; a test for Homebrew's relative links is added.
