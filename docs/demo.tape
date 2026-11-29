# VHS tape script for the git-nav README demo.
#
# Regenerate the gif with:
#   vhs docs/demo.tape        # writes docs/demo.gif
#
# Install VHS (once):
#   brew install vhs          # macOS
#   see https://github.com/charmbracelet/vhs for other platforms
#
# The setup block (between `Hide` and `Show`) fabricates a handful of
# fake repos, plus linked worktrees for two of them, under /tmp/gn-demo and
# points git-nav at them via an isolated XDG_CONFIG_HOME, so the recording is
# deterministic and doesn't leak any of your real project names. The visible
# part shows the worktree tree view: fold/unfold a group, filter down to a
# worktree, and jump into it.

Output docs/demo.gif

Set Shell "zsh"
Set FontSize 14
Set Width 1000
Set Height 400
Set Framerate 10
Set Theme "Catppuccin Mocha"

Hide
Set TypingSpeed 0ms
Type `rm -rf /tmp/gn-demo /tmp/gn-cfg && mkdir -p /tmp/gn-demo /tmp/gn-cfg/git-nav`
Enter
Type `g() { git -c init.defaultBranch=main -c commit.gpgsign=false "$@"; }; for r in api-gateway billing-svc billing-worker docs-site git-nav web-portal; do (cd /tmp/gn-demo && mkdir "$r" && cd "$r" && g init -q && git config --local user.email d@e.com && git config --local user.name d && echo x > f && git add f && g commit -q -m init); done`
Enter
Type `(cd /tmp/gn-demo/billing-svc && g worktree add -q -b hotfix/rounding ../billing-svc-hotfix && g worktree add -q -b v2 ../billing-svc-v2 && echo y >> f)`
Enter
Type `(cd /tmp/gn-demo/api-gateway && g worktree add -q -b feat/auth ../api-gateway-auth && echo z > wip && cd ../billing-worker && echo y >> f && git add f && g commit -q -m tweak)`
Enter
Type `printf 'root = "/tmp/gn-demo"\nmax_depth = 3\n' > /tmp/gn-cfg/git-nav/config.toml`
Enter
Type `cd /tmp/gn-demo && export XDG_CONFIG_HOME=/tmp/gn-cfg && PROMPT='%~ %# '`
Enter
Type `eval "$(git-nav --init zsh)"`
Enter
Type "clear"
Enter

Set TypingSpeed 60ms
Show

Sleep 500ms
Type "gnav"
Enter
Sleep 2500ms
Down 2
Sleep 800ms
Left
Sleep 2000ms
Right
Sleep 1500ms
Type "hot"
Sleep 2000ms
Enter
Sleep 1000ms
Type "git branch --show-current"
Enter
Sleep 2500ms
