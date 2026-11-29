# git-nav

[![CI](https://github.com/oskarizu/git-nav-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/oskarizu/git-nav-rs/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/oskarizu/git-nav-rs?label=release&color=blue)](https://github.com/oskarizu/git-nav-rs/releases)
[![crates.io](https://img.shields.io/crates/v/git-nav.svg)](https://crates.io/crates/git-nav)
[![Downloads](https://img.shields.io/crates/d/git-nav.svg)](https://crates.io/crates/git-nav)
[![docs.rs](https://img.shields.io/docsrs/git-nav)](https://docs.rs/git-nav)
[![License](https://img.shields.io/crates/l/git-nav.svg)](#license)

A fast, keyboard-driven navigator for your local git repositories.

`git-nav` walks a configured root, gathers status for every git repo it
finds (in parallel), and shows an inline TUI where you can filter, pick
a repo with the arrow keys, and `cd` into it. The picker sits at the
bottom of your terminal (like fzf) — no fullscreen takeover.

![git-nav demo](docs/demo.gif)

<sub>Regenerate the demo with `vhs docs/demo.tape` — see [docs/demo.tape](docs/demo.tape).</sub>

## Install

With Homebrew (macOS and Linux, prebuilt binary):

```sh
brew install oskarizu/tap/git-nav
```

On Linux the binary needs glibc 2.35 or newer (Ubuntu 22.04+, Debian 12+,
Fedora 36+). On older systems such as RHEL 9 or Debian 11, use
`cargo install --locked git-nav` instead.

Building from source requires Rust ≥ 1.88. From crates.io:

```sh
cargo install --locked git-nav
```

Or straight from the git repository:

```sh
cargo install --locked --git https://github.com/oskarizu/git-nav-rs
```

Or from a local checkout:

```sh
cargo install --locked --path .
```

Then wire up the shell function so `cd` actually happens — pick one:

**Option A — automatic**, appends the wrapper to your rc file (idempotent,
re-run any time to refresh the wrapper):

```sh
git-nav --install-shell
exec $SHELL -l
gnav
```

**Option B — manual `eval`**, add this line to your `~/.zshrc`,
`~/.bashrc`, or `~/.config/fish/config.fish`:

```sh
eval "$(git-nav --init zsh)"    # or bash / fish
```

Both produce the same wrapper for the same `PATH`. A writes it to disk once,
B re-evaluates it fresh on every shell start (sub-millisecond either way).

The wrapper calls `git-nav` by name when the first `git-nav` on your `PATH`
is the running binary (so it survives `brew upgrade` moving the binary).
Both options above keep working after `brew upgrade` for that reason.
Otherwise it bakes the absolute path of the binary that generated it;
re-run `--install-shell` if you move that binary.

Calling it by name means `PATH` is looked up each time you run `gnav`, so
it trusts `PATH` the same way `git` itself does. See
[SECURITY.md](SECURITY.md#other-known-limits) for the details and how to
pin the absolute path instead.

## Why the shell wrapper?

A child process can't change its parent shell's directory. `git-nav`
prints the chosen repo path to stdout; the `gnav` wrapper captures it
and runs `cd`. If you invoke the binary directly (no wrapper), it prints
a hint pointing you at `--install-shell` rather than silently doing
nothing.

## Configuration

On first run, `git-nav` prompts for the top-level directory to scan
and stores your answer at `~/.config/git-nav/config.toml`
(`$XDG_CONFIG_HOME/git-nav/config.toml` if set):

```toml
root = "/Users/you/projects"
max_depth = 5
# git_timeout_secs = 5
# status = false
```

- `max_depth` is how many directory levels below `root` are searched for repos:
  `1` finds `root/a`, `2` finds `root/group/proj`, `0` checks only `root`
  itself. If `root` is itself a repo, it is listed. Default 5.
- `depth` (0.2.x) is deprecated but still read: a config with `depth = N` and
  no `max_depth` behaves as `max_depth = N + 1`, so it reaches the same repos
  as before. If both are present, `max_depth` wins. Nothing writes `depth`.
- `git_timeout_secs` (optional, default 5) is the deadline for each git
  command per repo. A repo that exceeds it shows `(timeout)` as its branch.
  `0` disables the deadline.
- `status` (optional, default `true`) set to `false` skips `git status`, so
  `.gitattributes` filter drivers in a scanned repo's config cannot run. Use it
  when scanning untrusted trees. The trade-off: no dirty or ahead/behind info
  (STATUS shows `-`). Branch (`(detached)` for a detached HEAD) and short sha
  still come from `git symbolic-ref` and `git rev-parse`, which touch neither
  the index nor the worktree. Config only, there is no flag.

- `git-nav --reset` re-runs the prompt.
- `git-nav --config-path` prints the file location.
- `git-nav --root PATH` and `--depth N` override the file per-invocation.
- `HOME` must be set, unless you pass `--root` and set an absolute
  `XDG_CONFIG_HOME`.

## Keys (TUI)

| Key                | Action                                     |
| ------------------ | ------------------------------------------ |
| `↑` / `↓`          | move selection                             |
| `PgUp` / `PgDn`    | jump 10 rows                               |
| `Home` / `End`     | jump to first / last                       |
| `←` / `→`          | fold / unfold a worktree group             |
| any printable char | narrow the fuzzy filter                    |
| `Backspace`        | shrink the filter                          |
| `Enter`            | pick and `cd`                              |
| `Esc` / `Ctrl-C`   | quit without picking                       |

The filter is a case-insensitive subsequence match across REPO, ORG,
BRANCH, and AUTHOR — typing `bsv` matches `billing-svc`, typing your
own name narrows to repos you touched last.

## Worktrees

A repository with worktrees is one row with its worktrees nested under it:

```
REPO            BRANCH   STATUS
billing-svc     main     clean
├─ hotfix       hotfix   1 changed
└─ release-2    release  clean
```

Repositories without worktrees stay plain rows. Enter on the header goes to
the main checkout, Enter on a child goes to that worktree.

- **Where worktrees come from:** `git worktree list`, so worktrees outside the
  scan root and in hidden directories are shown. Deleted (prunable) worktrees
  are not. A worktree is only listed if it points back to its repository (see
  [SECURITY.md](SECURITY.md)). This needs git 2.36 or newer.
- **Bare repositories:** shown as a header with `(bare)` as its branch. It is
  selectable; Enter goes to the bare directory.
- **Child labels:** a child is labelled by its directory name. When that name
  repeats the header's name, it is labelled by its branch instead.
- **Filter:** a header that matches shows all its children. A header that does
  not match but has matching children stays as a dimmed context row above only
  those children. The counter counts matches, not context rows.
- **Selection while typing:** typing and Backspace select the first match.
  When Backspace empties the filter, the selection stays on the same item (or
  on its repository if that is folded), or on the first row if there is none.
- **Folding:** groups start expanded. `←` on an expanded header folds it to
  `name (+N)`; on a child it jumps to the header (press `←` again to fold).
  `→` unfolds a folded header, or on an expanded header moves to its first
  child. Folds last for the session only and are ignored while a filter is
  active, so no match is hidden; they apply again when the filter is cleared.
  The footer shows the fold hint only when some repository has worktrees.

## Performance

Repo discovery and per-repo `git status` are parallel (rayon). On my
laptop, 50 repos with ~100 git subprocesses land in ~275ms end-to-end.

## Platform support

macOS and Linux. Windows is not supported: git-nav uses `/dev/tty` and
POSIX/fish shell snippets.

## Non-TTY fallback

If stderr isn't a TTY (piped, in a script, etc.) `git-nav` falls back
to printing a plain table (worktrees drawn as the same tree, every row
numbered) and reading a number on stdin — the original Python-era behavior.

## Development

```sh
cargo build --release          # builds to target/release/git-nav
cargo test                     # unit + integration tests
```

The code lives in small modules under `src/`:

- `cli` — arg parser
- `config` — TOML config load / save / first-run prompt
- `scanner` — parallel filesystem walk
- `git` — `RepoInfo` + git subprocess calls (also parallel)
- `ui::tui` — ratatui inline selector (bottom-anchored, sized to fit)
- `ui::render` — plain-text table (non-TTY fallback)
- `ui::fuzzy` — subsequence matcher
- `shell` — `--init` snippets + `--install-shell`

## License

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
