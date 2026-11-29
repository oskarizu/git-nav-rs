# Security Policy

## Supported Versions

Only the latest release is supported with security updates. If a
vulnerability affects an older version, the recommended action is to
upgrade to the latest `git-nav` release.

## Reporting a Vulnerability

Please **do not open a public issue** for security-related bugs.

Instead, report them privately via GitHub's built-in
[private security advisory flow](https://github.com/oskarizu/git-nav-rs/security/advisories/new).
That keeps the details visible only to the maintainer while a fix is
being prepared.

This is a side project maintained in spare time, so please treat any
response times as best-effort rather than a hard SLA:

- I'll aim to **acknowledge** the report within a couple of weeks.
- If accepted, a patched release will follow as time allows — no
  guaranteed timeline, but critical issues (arbitrary code execution,
  credential exposure) will jump the queue.
- I'll keep you updated as the investigation progresses.

If you'd prefer email, you can also reach the maintainer at
`oscar@oskarizu.net` — but the GitHub advisory flow is preferred because
it keeps the paper trail in one place and lets us request a CVE.

## Threat model

`gnav` runs `git` in every repository under the configured root, so treat
the root as trusted.

Since 0.2.3 every `git` call is hardened: `--no-optional-locks`,
`core.fsmonitor=false`, `core.pager=cat`, no signature verification on log,
submodules ignored, and inherited `GIT_DIR`-style environment variables
removed. Terminal output derived from repo data (names, branches, authors,
paths) is sanitised.

`git worktree list --porcelain -z` runs once per repository that has
worktrees. Linked worktrees it reports (including ones outside the root or in
hidden directories) are listed only when they point back to their repository:
`<path>/.git` must be a file whose `gitdir:` resolves to a directory directly
under the repository's `worktrees/`. Prunable entries are skipped. A hostile
repo cannot make `gnav` list or run `git` in an unrelated directory by forging
`worktrees/*/gitdir`.

Residual risk: `.gitattributes` filter drivers (`filter.<name>.clean` or
`process`) defined in a repo's local config can still run during
`git status`, as with any tool that runs `git status` (shell prompts, IDEs).
Git's `safe.directory` ownership check blocks repos owned by other users.

Mitigation: avoid putting untrusted extracted repos under the root. If you
must scan untrusted trees, set `status = false` in `config.toml`: `git status`
is then never run, so filter drivers cannot be triggered. The trade-off is no
dirty or ahead/behind info (STATUS shows `-`). Branch and short sha are read
with `git symbolic-ref` and `git rev-parse`, which do not touch the index or
worktree; the author (`git log -1`) and org (`git remote get-url`) calls
do not run filter drivers either.

### Homebrew

The Homebrew formula (`oskarizu/homebrew-tap`) pins the exact URLs and
sha256 values of the attested release tarballs. Each bump is verified with
`gh attestation verify` (signer workflow, source ref, no self-hosted
runners) before it is proposed, and the tap's CI verifies it again. Homebrew
itself only checks the sha256, so the reviewed and merged formula is the
trust gate. To check a release download yourself, run
`gh attestation verify <tarball> --repo oskarizu/git-nav-rs`.

### Other known limits

- **Grouping can reach outside the root.** A checkout under the root names
  its repository through `.git` (a `gitdir:` file) and that git dir's
  `commondir`. `gnav` groups by the repository these point to, so a checkout
  under the root can make a real repository *outside* the root appear in the
  list. `gnav` then runs its hardened, read-only `git` calls there. The target
  has to be an actual git repository you can read; device nodes and FIFOs are
  never opened (since 0.4.1).
- **Races with a hostile local writer.** The scanner checks a file is regular
  both before opening it and on the open handle, and reads at most 4 KiB with
  `O_NONBLOCK`. Someone who can write under the root *while* a scan runs can
  still swap files between `gnav`'s checks and `git`'s own reads. Don't scan
  trees that other local users can write to.
- **No timeout on stalled filesystems.** Every `git` call has a timeout
  (`git_timeout_secs`, default 5 s). The filesystem calls that find and
  classify checkouts (directory walk, `stat`, reading `.git` and `commondir`)
  have none. A hung network mount (NFS, SMB, sshfs) under the root can stall
  the scan. Keep such mounts out of the root, or lower `max_depth`.
- **The `gnav` wrapper trusts `PATH`.** Since 0.4.1, when the first
  `git-nav` on `PATH` is the binary that generated the wrapper, the wrapper
  calls `command git-nav`, and the shell looks it up on `PATH` every time
  `gnav` runs. Anything that later puts another `git-nav` earlier on `PATH`
  (an old install, a project `bin/` added by direnv, a virtualenv) runs
  instead. That is the same trust `gnav` already places in `PATH` for `git`.
  If a relative or empty `PATH` entry (such as `.`) comes before `git-nav`,
  the wrapper keeps the absolute path, so a `git-nav` in the current
  directory can't take over; relative `PATH` entries are unsafe in general.
  To pin the absolute path anyway, generate the wrapper with `git-nav` off
  `PATH`, for example
  `eval "$(PATH=/usr/bin:/bin ~/.cargo/bin/git-nav --init zsh)"` (adjust
  the path and shell); re-run it after the binary moves.
