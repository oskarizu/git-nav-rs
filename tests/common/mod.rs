//! Shared helpers for integration tests. Git runs isolated from the
//! developer's global/system config; env is set per `Command`, never on the
//! test process.
#![allow(dead_code)]

use std::fs;
use std::path::Path;
use std::process::Command;

/// Run `git` in `dir` with global/system config disabled and signing off.
/// Panics (including stderr) if the command fails.
pub fn git(dir: &Path, args: &[&str]) {
    git_output(dir, args);
}

/// Like [`git`], but returns trimmed stdout.
pub fn git_output(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git failed to spawn");
    assert!(
        out.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `git init -b main` plus a repo-local identity.
pub fn init_repo(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(
        dir,
        &["config", "--local", "user.email", "test@example.com"],
    );
    git(dir, &["config", "--local", "user.name", "Test"]);
}

/// Write `name` with `content` and commit it.
pub fn commit_file(dir: &Path, name: &str, content: &str) {
    fs::write(dir.join(name), content).unwrap();
    git(dir, &["add", name]);
    git(dir, &["commit", "-q", "-m", "add file"]);
}

/// `git worktree add -b <branch> <dest>` from `main`.
pub fn worktree_add(main: &Path, dest: &Path, branch: &str) {
    git(
        main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            branch,
            dest.to_str().unwrap(),
        ],
    );
}

/// Info for one directory through the production path
/// (`gather_group_infos`), as a lone main checkout. The directory need not be
/// a repository.
pub fn info_for(path: &Path) -> git_nav::git::RepoInfo {
    use git_nav::model::{Checkout, CheckoutRole, RepoGroup};
    let group = RepoGroup {
        key: path.to_path_buf(),
        main: Checkout {
            path: path.to_path_buf(),
            kind: CheckoutRole::Main,
            branch: None,
        },
        worktrees: Vec::new(),
        partial: false,
    };
    git_nav::git::gather_group_infos(&[group], None, true)
        .remove(0)
        .main
}

/// Cells of a fallback-table row (`#` first), or `None` for non-row lines.
/// The tree prefix (`├─`/`└─`) is its own whitespace token in the REPO
/// column; it is dropped so the indices match the flat layout:
/// `# NAME ORG BRANCH AUTHOR SHA STATUS...`.
pub fn table_cells(line: &str) -> Option<Vec<&str>> {
    let mut c: Vec<&str> = line.split_whitespace().collect();
    if c.get(1)
        .is_some_and(|t| matches!(*t, "\u{251c}\u{2500}" | "\u{2514}\u{2500}"))
    {
        c.remove(1);
    }
    (c.len() >= 7 && c[0].parse::<usize>().is_ok()).then_some(c)
}
