//! `status = false` must never run `git status`, and with it the repo's
//! `.gitattributes` filter drivers. The binary runs with a logging `git`
//! wrapper first on PATH (env set on the child only).
#![cfg(unix)]

mod common;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::{commit_file, git, git_output, init_repo};
use tempfile::TempDir;

struct Env {
    home: TempDir,
    bin: TempDir,
    root: TempDir,
}

impl Env {
    fn new(status_line: &str) -> Self {
        let e = Env {
            home: TempDir::new().unwrap(),
            bin: TempDir::new().unwrap(),
            root: TempDir::new().unwrap(),
        };
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("git"))
            .find(|p| p.is_file())
            .expect("git on PATH");
        let wrapper = e.bin.path().join("git");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
                e.log().display(),
                real.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        let dir = e.home.path().join("xdg/git-nav");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("config.toml"),
            format!("root = \"{}\"\n{status_line}", e.root.path().display()),
        )
        .unwrap();
        e
    }

    fn log(&self) -> PathBuf {
        self.bin.path().join("argv.log")
    }

    fn logged(&self) -> String {
        fs::read_to_string(self.log()).unwrap_or_default()
    }

    fn repo(&self) -> PathBuf {
        let p = self.root.path().join("repo");
        fs::create_dir(&p).unwrap();
        init_repo(&p);
        p
    }

    /// Run in the non-tty fallback, selecting repo 1. Returns the output.
    fn run(&self) -> Output {
        let old = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![self.bin.path().to_path_buf()];
        paths.extend(std::env::split_paths(&old));
        let mut child = Command::new(env!("CARGO_BIN_EXE_git-nav"))
            .env("HOME", self.home.path())
            .env("XDG_CONFIG_HOME", self.home.path().join("xdg"))
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"1\n").unwrap();
        child.wait_with_output().unwrap()
    }
}

/// The table row for the repo, split on whitespace.
fn row(o: &Output) -> Vec<String> {
    let err = String::from_utf8_lossy(&o.stderr);
    err.lines()
        .find(|l| l.contains("repo"))
        .unwrap_or_else(|| panic!("no table row in {err}"))
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn stdout_path(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).trim_end().to_string()
}

#[test]
fn status_false_never_runs_git_status() {
    let e = Env::new("status = false\n");
    let repo = e.repo();
    commit_file(&repo, "f", "hi");
    let sha = git_output(&repo, &["rev-parse", "--short=7", "HEAD"]);
    // Dirty on purpose: status = false must not report it.
    fs::write(repo.join("f"), "changed").unwrap();
    let _ = fs::remove_file(e.log());

    let o = e.run();
    assert!(o.status.success());
    let log = e.logged();
    assert!(!log.is_empty(), "wrapper was not used");
    assert!(
        !log.split_whitespace().any(|w| w == "status"),
        "git status ran:\n{log}"
    );
    let cells = row(&o);
    assert!(cells.contains(&"main".to_string()), "{cells:?}");
    assert!(cells.contains(&sha), "{cells:?}");
    assert!(cells.contains(&"Test".to_string()), "{cells:?}");
    assert!(!cells.iter().any(|c| c == "clean" || c == "changed"));
    assert_eq!(
        stdout_path(&o),
        fs::canonicalize(&repo).unwrap().to_str().unwrap()
    );
}

#[test]
fn status_false_status_cell_is_a_dash() {
    let e = Env::new("status = false\n");
    commit_file(&e.repo(), "f", "hi");
    let cells = row(&e.run());
    // Columns: # NAME ORG BRANCH AUTHOR SHA STATUS.
    assert_eq!(cells.last().unwrap(), "-", "{cells:?}");
}

#[test]
fn status_default_still_runs_git_status() {
    let e = Env::new("");
    commit_file(&e.repo(), "f", "hi");
    let _ = fs::remove_file(e.log());
    let o = e.run();
    assert!(e.logged().lines().any(|l| l.contains(" status ")));
    assert!(row(&o).contains(&"clean".to_string()));
}

/// Repo with `* filter=evil` and a modified tracked file, whose clean filter
/// touches a marker.
fn filter_repo(e: &Env) -> PathBuf {
    let repo = e.repo();
    fs::write(repo.join(".gitattributes"), "* filter=evil\n").unwrap();
    commit_file(&repo, "f", "one");
    git(&repo, &["add", ".gitattributes"]);
    git(&repo, &["commit", "-q", "-m", "attrs"]);
    let marker = marker(e);
    git(
        &repo,
        &[
            "config",
            "--local",
            "filter.evil.clean",
            &format!("touch {}; cat", marker.display()),
        ],
    );
    // Same size and mtime-racy rewrite: force status to re-hash the file.
    fs::write(repo.join("f"), "two").unwrap();
    repo
}

fn marker(e: &Env) -> PathBuf {
    e.home.path().join("filter-marker")
}

#[test]
fn filter_driver_runs_with_status_on_residual_risk() {
    let e = Env::new("");
    filter_repo(&e);
    let m = marker(&e);
    let _ = fs::remove_file(&m);
    let o = e.run();
    assert!(o.status.success());
    // Documents the accepted residual risk from SECURITY.md.
    assert!(m.exists(), "expected git status to run the clean filter");
}

#[test]
fn filter_driver_does_not_run_with_status_false() {
    let e = Env::new("status = false\n");
    let repo = filter_repo(&e);
    let m = marker(&e);
    let _ = fs::remove_file(&m);
    let o = e.run();
    assert!(o.status.success());
    assert!(!m.exists(), "clean filter ran with status = false");
    assert!(row(&o).contains(&"main".to_string()));
    assert_eq!(
        stdout_path(&o),
        fs::canonicalize(&repo).unwrap().to_str().unwrap()
    );
}

fn detached_repo(e: &Env) -> (PathBuf, String) {
    let repo = e.repo();
    commit_file(&repo, "f", "hi");
    git(&repo, &["checkout", "-q", "--detach"]);
    let sha = git_output(&repo, &["rev-parse", "--short=7", "HEAD"]);
    (repo, sha)
}

#[test]
fn detached_head_matches_status_on() {
    let off = Env::new("status = false\n");
    let (_, sha) = detached_repo(&off);
    let cells = row(&off.run());
    assert!(cells.contains(&"(detached)".to_string()), "{cells:?}");
    assert!(cells.contains(&sha), "{cells:?}");

    let on = Env::new("");
    let (_, sha) = detached_repo(&on);
    let cells = row(&on.run());
    assert!(cells.contains(&"(detached)".to_string()), "{cells:?}");
    assert!(cells.contains(&sha), "{cells:?}");
}

#[test]
fn unborn_branch_matches_status_on() {
    for (line, expect_status) in [("status = false\n", "-"), ("", "clean")] {
        let e = Env::new(line);
        e.repo();
        let o = e.run();
        assert!(o.status.success());
        let cells = row(&o);
        // Columns: # NAME ORG BRANCH AUTHOR SHA STATUS. No commit: the
        // author and SHA are "-".
        assert_eq!(cells[3], "main", "{cells:?}");
        assert_eq!(cells[4], "-", "{cells:?}");
        assert_eq!(cells[5], "-", "{cells:?}");
        assert_eq!(cells[6], expect_status, "{cells:?}");
    }
}

#[test]
fn not_a_repo_with_status_false_is_an_error_row() {
    let e = Env::new("status = false\n");
    let p: &Path = &e.root.path().join("repo");
    fs::create_dir_all(p.join(".git")).unwrap();
    let cells = row(&e.run());
    assert!(cells.contains(&"(error)".to_string()), "{cells:?}");
}
