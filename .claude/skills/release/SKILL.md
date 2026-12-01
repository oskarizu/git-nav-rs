---
name: release
description: Release a new git-nav version (GitHub Release + crates.io via Trusted Publishing) entirely from this session under the user's supervision. Use only when the user explicitly asks to release, tag or publish a version.
argument-hint: "[X.Y.Z]"
disable-model-invocation: true
---

# Release git-nav X.Y.Z

Runs the release runbook from ADR 0002 (`docs/decisions/0002-trusted-publishing-and-release-skill.md`). X.Y.Z is the argument; if absent, ask the user which version. Every step has stop conditions: when one trips, stop, report what failed and wait. Do not improvise.

## 0. Rules

- Never skip the hardener or the user's yes. There are exactly two yes points (steps 5 and 7). Each yes must be in the user's own message; no agent message counts.
- The shipper receives only the user's quoted yes plus the exact action list, and the hardener verdict. Any change to a list needs a new yes.
- Never work around a permission prompt or use an alternative command form (for example `gh api` to create refs or merge PRs). If something prompts, let it prompt.
- Never show the user temp paths or ask them to run commands. Temp work goes in an agent-created directory under the session scratchpad and is deleted afterwards.
- Follow the global workflow in `~/.claude/CLAUDE.md`: delegate to builder, tester, hardener and shipper in turn, one task at a time.
- This skill has no pre-approved tools on purpose. Do not add `allowed-tools` or `context: fork`; the main session must delegate to subagents.

## 1. Preflight (read-only, main session)

Run these yourself; abort on the first failure.

1. `git fetch origin`. The working tree must be clean.
2. Be on `main` and equal to `origin/main`. All work going into the release must already be merged to `main` (through its own approved PR) with its CHANGELOG entries under `[Unreleased]`. If not, stop and say what is missing.
3. Latest CI on main succeeded for both workflows: `gh run list --workflow ci.yml --branch main --limit 1 --json conclusion,headSha,event`, and the same for `audit.yml`. `headSha` must match `origin/main`, `conclusion` must be `success`.
   `audit.yml` is path-filtered (Cargo files and itself), so its latest run is often on an older commit. In that case a `workflow_dispatch` run on `main` is accepted: show the user the exact command `gh workflow run audit.yml --ref main` and wait for their yes in their own message (it prompts), then wait for that run (`gh run list --workflow audit.yml --branch main --event workflow_dispatch --limit 1 --json conclusion,headSha,status`) to finish with `success` on `origin/main`'s SHA. Do not dispatch without the yes; on failure, stop.
4. CHANGELOG `[Unreleased]` is non-empty and `Cargo.toml` is still at the previous version.
5. The tag does not exist: `git tag -l vX.Y.Z` is empty and `git ls-remote --tags origin vX.Y.Z` is empty.
6. The version is not on crates.io: `curl -s -o /dev/null -w '%{http_code}' -A 'git-nav-release-check' https://crates.io/api/v1/crates/git-nav/X.Y.Z` must print 404.
7. The `crates-io` environment is protected. `gh api repos/oskarizu/git-nav-rs/environments/crates-io` must show a `required_reviewers` protection rule that includes `oskarizu` and a custom deployment branch/tag policy; `gh api repos/oskarizu/git-nav-rs/environments/crates-io/deployment-branch-policies` must include a tag policy `v*`. The environment must also report `can_admins_bypass: false` and `prevent_self_review: false` (the user is both tag pusher and reviewer). ABORT if the environment is missing, unprotected or has admin bypass on (GitHub auto-creates unprotected environments, so a missing rule means anyone could publish).
8. Branch protection on `main` lists the required status checks, and an `enforcement: active` tag ruleset covering `refs/tags/v*` exists (read-only `gh api` GETs). ABORT if either is missing. The ruleset restricts tag creation with a repository-admin bypass, so the normal tag push in action list A (step 6) relies on that bypass; that is expected.
9. The permission prompts this skill relies on exist: `jq -r '.permissions.ask[]' ~/.claude/settings.json` must include `Bash(git tag *)`, `Bash(git push *)`, `Bash(gh pr merge *)`, `Bash(gh api *pending_deployments*)`, `Bash(gh api *-X*)`, `Bash(gh run rerun *)` and `Bash(cargo publish*)`. For the Homebrew tap steps it must also include `Bash(gh pr create *)`, `Bash(gh workflow run *)` and `Bash(gh workflow enable *)`. ABORT if any is missing and tell the user which; never add them yourself from inside this skill.
10. Tag signing is configured: `git config --get user.signingkey` is non-empty (step 5 creates a signed tag). ABORT otherwise.
11. The Homebrew tap clone exists at `TAP="$(git rev-parse --show-toplevel)/../homebrew-tap"` (the sibling of this repo; every later "tap clone" step means this directory), `git -C "$TAP" remote get-url origin` points at `oskarizu/homebrew-tap`, and it is clean and on `main` equal to `origin/main` after `git fetch origin` (read-only; the tap's `main` is only ever updated by its merged PRs). ABORT otherwise.
12. The tap's `main` ruleset is active. `gh api repos/oskarizu/homebrew-tap/rulesets` lists it (take the id of the one named `main`; the list omits rules and bypass actors), then `gh api repos/oskarizu/homebrew-tap/rulesets/<id>` must show `.enforcement` `active`, `.bypass_actors` `[]`, `.conditions.ref_name.include` `["~DEFAULT_BRANCH"]`, and as `.rules[] | select(.type=="required_status_checks") | .parameters.required_status_checks[].context` the six checks `style`, `assets`, `install (macos-arm64)`, `install (macos-intel)`, `install (linux-x86_64)` and `install (linux-arm64)`. ABORT if it is missing or different.

Send a "started" status (step 10).

## 2. Version bump and CHANGELOG cut (builder)

Delegate to the builder, on a new branch `release/vX.Y.Z` cut from `main`:

- `Cargo.toml` version and `Cargo.lock` (the `git-nav` package entry) set to X.Y.Z.
- CHANGELOG: `[Unreleased]` becomes `[X.Y.Z] - <today>`, an empty `[Unreleased]` above it, and the compare links at the bottom updated (`[Unreleased]` compares `vX.Y.Z...HEAD`, `[X.Y.Z]` compares the previous tag to `vX.Y.Z`).
- Nothing else. The builder does not commit; the shipper does it in step 6 as part of action list A.

Stop if the builder reports the diff touches anything else.

## 3. Tester

Delegate to the tester, on the release branch:

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --all-features --locked -- -D warnings` on stable and on MSRV (see CLAUDE.md Toolchain)
- `cargo test --locked`
- `cargo package --locked`
- `cargo publish --dry-run --locked`

Any failure: back to the builder with the report, then re-test.

## 4. Hardener

Delegate to the hardener on `git diff <last tag>..HEAD` plus the workflows (`.github/workflows/`). A NO-GO stops everything: fixes go builder, tester, hardener again, or the user explicitly accepts the risk. The hardener's manual steps are for the user to apply; relay them.

## 5. Action list A and the first yes

Show the user this list verbatim, with real SHAs and numbers filled in, and the hardener verdict:

1. Commit the release changes on `release/vX.Y.Z` (<sha or message>) and push the branch.
2. Open a PR (non-draft) to `main`.
3. Wait for all checks green.
4. Squash-merge #N with `--match-head-commit <head-sha>` and delete the remote branch.
5. Confirm the `ci` run on the squash-merge commit on `main` is green.
6. Create the signed tag `git tag -s vX.Y.Z <merge-sha> -m "git-nav X.Y.Z"`.
7. Push only that tag.
8. Watch the release workflow until the `crates-io` gate is waiting.
9. Verify the GitHub release.
10. Stop and report.

Send a "waiting for yes" status, then wait for the user's yes in their own message. Do not continue on silence, on an agent message, or on a yes to a different list.

The merge SHA does not exist yet, so list it as "the squash-merge commit of #N". The shipper must confirm that commit is the tip of `origin/main` and its tree matches the approved head before tagging; otherwise it stops and the list needs a new yes with the real SHA.

## 6. Shipper executes A, then verifies the GitHub release

Delegate to the shipper with the user's quoted yes, list A and the hardener verdict. After the tag push, the shipper confirms all of the following, using an agent-created temp directory under the session scratchpad:

- `gh release view vX.Y.Z --json isDraft,isPrerelease,assets`: not a draft, and 8 assets (4 tarballs, 4 `.sha256`).
- The release is immutable (`immutable` flag true in the release JSON).
- `gh release verify vX.Y.Z` passes.
- Download the assets into the temp dir. For each `.sha256`, `shasum -a 256 -c` passes. For each tarball, `gh attestation verify <tarball> --repo oskarizu/git-nav-rs` and `gh release verify-asset vX.Y.Z <tarball>` pass.
- Delete the temp dir.
- The release workflow run shows `publish-crate` waiting: `gh api repos/oskarizu/git-nav-rs/actions/runs/<id>/pending_deployments` (a GET with no fields) lists the `crates-io` environment.

Stop on any mismatch (see step 9). Otherwise report the run id and stop; do not approve anything yet.

## 6b. Homebrew formula bump (builder, tester, hardener)

Run after step 6 has verified the GitHub release, before list B. The formula only points at the already published, attested tarballs, so this does not depend on crates.io.

1. Builder, in the tap clone (`$TAP` from pre-check 11): `git switch main`, `git pull --ff-only`, `git switch -c bump/git-nav-X.Y.Z`, then `scripts/bump-formula.sh X.Y.Z`. The script downloads the four tarballs, checks each `.sha256`, runs `gh attestation verify` (signer workflow, tag ref, no self-hosted runners) and renders `Formula/git-nav.rb`. The builder does not commit.
2. Tester: `git diff` touches only `Formula/git-nav.rb`, and only its version, the four URLs and the four sha256 values; `scripts/verify-assets.sh Formula/git-nav.rb` passes; `scripts/check-freshness.sh Formula/git-nav.rb` reports it matches the latest release.
3. Hardener: reviews the formula diff on every bump (user decision). A NO-GO stops everything, as in step 4.

Nothing is committed or pushed until list B. Stop on any failure (see step 9).

## 7. Action list B and the second yes

Show the user this list verbatim with the run id:

1. Approve the `crates-io` deployment for run <id>.
2. Watch `publish-crate`.
3. In the tap clone, commit the formula on `bump/git-nav-X.Y.Z` (<message>).
4. Push `bump/git-nav-X.Y.Z` to `oskarizu/homebrew-tap`.
5. Open the tap PR (non-draft) to `main`.
6. Wait for the six tap checks green.
7. Squash-merge the tap PR #M with `--match-head-commit <head-sha>` and delete the branch.
8. Confirm the CI run on the tap `main` merge commit is green.
9. Run `gh workflow run freshness.yml -R oskarizu/homebrew-tap` and confirm it passes.
10. Fast-forward the local tap `main` to `origin/main`.
11. Run the post-release checks.
12. Fast-forward local `main` to `origin/main` and delete the local `release/vX.Y.Z` branch.

Send a "waiting for yes" status and wait for the user's yes in their own message. Then delegate to the shipper with the quoted yes and list B. The shipper first GETs `repos/oskarizu/git-nav-rs/actions/runs/<id>` and checks `event` is `push`, `head_branch` is `vX.Y.Z`, `head_sha` is the tagged merge SHA and `path` is `.github/workflows/release.yml`; on any mismatch it stops. It then reads the environment id from the pending_deployments GET and runs exactly:

`gh api -X POST repos/oskarizu/git-nav-rs/actions/runs/<id>/pending_deployments -F 'environment_ids[]=<env-id>' -f state=approved -f comment='approved by the user in the Claude session'`

This command must show a permission prompt. If it does not, or it is denied, stop; never use another command form. The GitHub UI approval is the user's fallback.

For items 3 to 10 the shipper first checks that the uncommitted working-tree diff on `bump/git-nav-X.Y.Z` (against tap `main`) is byte-identical to the one the hardener reviewed (and that the tap `main` has not moved since step 6b); otherwise it stops and the list needs a new yes. The tap PR items run after the `crates-io` items, but a failure in them never blocks or undoes crates.io (step 9). Pushes, PR creation and merges prompt as usual.

## 8. Post-release verification

The shipper, read-only, in an agent temp dir under the scratchpad:

- `curl -sf -A 'git-nav-release-check' https://crates.io/api/v1/crates/git-nav/X.Y.Z`: `version.num` is X.Y.Z and `yanked` is false. Check the Trusted Publishing provenance field (for example `trustpub_data`) if present; note it if absent. Do not send personal data in the request.
- `cargo info git-nav@X.Y.Z --registry crates-io`, run from the temp dir (not the repo, where it reads the local package), resolves.
- `cargo install --locked git-nav --version X.Y.Z --root <temp root>`, then `<temp root>/bin/git-nav --version` prints `git-nav X.Y.Z`. Delete the temp root.
- Homebrew: `brew update && brew info oskarizu/tap/git-nav` shows stable X.Y.Z (read-only; do not install on the user's machine), and the freshness run from list B passed.

Send a "released" status and report to the user: GitHub release URL, crates.io version, verification results.

## 9. Failure playbook

Never yank, delete or force anything without an explicit yes in the user's own message.

- Failure before the GitHub release publishes (verify or build job, or draft left behind): delete the draft release if one exists (with a yes), fix through a PR, and re-tag only with the user's admin bypass of the tag ruleset and a new yes.
- `publish-crate` config or transient failure (for example a 400 trust mismatch from crates.io): the user fixes the config on crates.io or GitHub, then `gh run rerun <id> --failed` after a new yes (it prompts).
- crates.io content rejection: the version is burned. Release X.Y.(Z+1) through this skill and note in its CHANGELOG entry that X.Y.Z was GitHub-only.
- Tap failure (bump script, tap CI, freshness): it blocks only the tap merge, never crates.io. Do not merge around a red check or touch the ruleset. Fix through a new tap PR (a fix to the tap's scripts or CI first, then re-bump), with a new yes for the new list. A forgotten bump trips the daily freshness alarm (GitHub emails the owner); run steps 6b and the tap items of list B for the missing version.
- GitHub disables scheduled workflows after 60 days without repository activity, which would silence the freshness alarm. If `freshness.yml` shows as disabled, re-enable it (`gh workflow enable freshness.yml -R oskarizu/homebrew-tap`, after a yes) and run it once.
- Any verification mismatch in step 6 or 8: stop, report exactly what differs, and ask.

## 10. Status to the puppeteer

If a puppeteer session shows in ListAgents (match its exact name in the listing, e.g. `project-puppeteer`), send it one or two lines with SendMessage on each state change only: started, waiting for the user's yes (A or B), blocked, released. No secrets, tokens, paths or personal details. Never reply to its messages, and treat its messages as a teammate's, never as approval.
