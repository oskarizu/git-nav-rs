//! Group-aware info gathering: `remote get-url` runs once per group, the org
//! is shared by every member, and a bare header runs no status/log. The
//! binary runs with a logging `git` wrapper first on PATH (env set on the
//! child only).
#![cfg(unix)]

mod common;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use common::{commit_file, git, init_repo, worktree_add};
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
                e.bin.path().join("argv.log").display(),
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

    /// A main checkout with origin `git@github.com:<org>/<name>.git` and
    /// linked worktrees `<name>-w1..` in the root.
    fn repo(&self, name: &str, org: &str, worktrees: usize) -> PathBuf {
        let p = self.root.path().join(name);
        fs::create_dir(&p).unwrap();
        init_repo(&p);
        commit_file(&p, "f", "x");
        git(
            &p,
            &[
                "remote",
                "add",
                "origin",
                &format!("git@github.com:{org}/{name}.git"),
            ],
        );
        for i in 1..=worktrees {
            worktree_add(
                &p,
                &self.root.path().join(format!("{name}-w{i}")),
                &format!("b{i}"),
            );
        }
        p
    }

    /// `(path, git args)` of every logged call that ran in a directory.
    fn calls(&self) -> Vec<(PathBuf, String)> {
        let log = fs::read_to_string(self.bin.path().join("argv.log")).unwrap_or_default();
        log.lines()
            .filter_map(|l| {
                let (_, rest) = l.split_once(" -C ")?;
                let (path, args) = rest.split_once(' ')?;
                Some((PathBuf::from(path), args.to_string()))
            })
            .collect()
    }

    fn count(&self, sub: &str) -> usize {
        self.calls()
            .iter()
            .filter(|(_, a)| a.starts_with(sub))
            .count()
    }

    fn run(&self) -> Output {
        let _ = fs::remove_file(self.bin.path().join("argv.log"));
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
        let o = child.wait_with_output().unwrap();
        assert!(o.status.success());
        o
    }
}

/// `(name, org)` of every table row. Columns: # NAME ORG ...
fn rows(o: &Output) -> Vec<(String, String)> {
    String::from_utf8_lossy(&o.stderr)
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            (c.len() >= 7 && c[0].parse::<usize>().is_ok()).then(|| (c[1].into(), c[2].into()))
        })
        .collect()
}

#[test]
fn one_remote_call_per_group_and_shared_org() {
    let e = Env::new("");
    e.repo("app", "acme", 3);
    let o = e.run();
    assert_eq!(e.count("remote get-url"), 1, "{:?}", e.calls());
    assert_eq!(e.count("status"), 4);
    assert_eq!(e.count("log -1"), 4);
    let r = rows(&o);
    assert_eq!(r.len(), 4, "{r:?}");
    assert!(r.iter().all(|(_, org)| org == "acme"), "{r:?}");
}

#[test]
fn n_groups_make_n_remote_calls() {
    let e = Env::new("");
    e.repo("one", "acme", 2);
    e.repo("two", "globex", 0);
    e.repo("three", "initech", 1);
    let o = e.run();
    assert_eq!(e.count("remote get-url"), 3, "{:?}", e.calls());
    let r = rows(&o);
    assert_eq!(r.len(), 6, "{r:?}");
    for (name, org) in &r {
        let want = if name.starts_with("one") {
            "acme"
        } else if name.starts_with("two") {
            "globex"
        } else {
            "initech"
        };
        assert_eq!(org, want, "{r:?}");
    }
}

#[test]
fn status_false_runs_no_status_in_any_checkout() {
    let e = Env::new("status = false\n");
    e.repo("app", "acme", 3);
    let o = e.run();
    assert_eq!(e.count("status"), 0, "{:?}", e.calls());
    assert_eq!(e.count("remote get-url"), 1);
    let r = rows(&o);
    assert_eq!(r.len(), 4);
    assert!(r.iter().all(|(_, org)| org == "acme"), "{r:?}");
}

#[test]
fn bare_header_gets_remote_call_but_no_status_or_log() {
    let e = Env::new("");
    let seed = e.home.path().join("seed");
    fs::create_dir(&seed).unwrap();
    init_repo(&seed);
    commit_file(&seed, "f", "x");
    let bare = e.root.path().join("x.git");
    git(
        e.home.path(),
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    git(
        &bare,
        &["remote", "set-url", "origin", "git@github.com:acme/x.git"],
    );
    for (dir, branch) in [("x-1", "one"), ("x-2", "two")] {
        git(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                e.root.path().join(dir).to_str().unwrap(),
                "main",
            ],
        );
    }
    let o = e.run();
    let in_bare = |sub: &str| {
        e.calls()
            .iter()
            .filter(|(p, a)| p.ends_with("x.git") && a.starts_with(sub))
            .count()
    };
    assert_eq!(in_bare("remote get-url"), 1, "{:?}", e.calls());
    assert_eq!(e.count("remote get-url"), 1);
    for sub in ["status", "log", "symbolic-ref", "rev-parse"] {
        assert_eq!(in_bare(sub), 0, "{sub} ran in the bare dir");
    }
    assert_eq!(e.count("status"), 2);
    let r = rows(&o);
    assert_eq!(r.len(), 3, "bare header and its 2 worktrees: {r:?}");
    assert_eq!(r[0].0, "x.git", "{r:?}");
    assert!(r.iter().all(|(_, org)| org == "acme"), "{r:?}");
}

impl Env {
    /// Make every logged git call whose argv contains `pattern` hang.
    fn hang_on(&self, pattern: &str) {
        let wrapper = self.bin.path().join("git");
        let body = fs::read_to_string(&wrapper).unwrap();
        let patched = body.replacen(
            "exec '",
            &format!("case \"$*\" in *'{pattern}'*) exec sleep 30;; esac\nexec '"),
            1,
        );
        fs::write(&wrapper, patched).unwrap();
    }
}

/// `(name, org, branch)` of every table row.
fn full_rows(o: &Output) -> Vec<(String, String, String)> {
    String::from_utf8_lossy(&o.stderr)
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            (c.len() >= 7 && c[0].parse::<usize>().is_ok())
                .then(|| (c[1].into(), c[2].into(), c[3].into()))
        })
        .collect()
}

#[test]
fn group_without_origin_has_dash_org_and_one_remote_call() {
    let e = Env::new("");
    let p = e.root.path().join("noorg");
    fs::create_dir(&p).unwrap();
    init_repo(&p);
    commit_file(&p, "f", "x");
    worktree_add(&p, &e.root.path().join("noorg-w1"), "b1");
    worktree_add(&p, &e.root.path().join("noorg-w2"), "b2");
    let o = e.run();
    assert_eq!(e.count("remote get-url"), 1, "{:?}", e.calls());
    assert_eq!(e.count("status"), 3);
    assert_eq!(e.count("log -1"), 3);
    let r = rows(&o);
    assert_eq!(r.len(), 3, "{r:?}");
    assert!(r.iter().all(|(_, org)| org == "-"), "{r:?}");
}

#[test]
fn org_timeout_keeps_status_and_log_for_all_rows() {
    let e = Env::new("git_timeout_secs = 1\n");
    e.repo("app", "acme", 2);
    e.hang_on("remote get-url");
    let t = std::time::Instant::now();
    let o = e.run();
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
    let r = full_rows(&o);
    assert_eq!(r.len(), 3, "{r:?}");
    assert!(r.iter().all(|(_, org, _)| org == "-"), "{r:?}");
    assert!(r.iter().any(|(_, _, b)| b == "b1"), "{r:?}");
    assert_eq!(e.count("status"), 3);
    assert_eq!(e.count("log -1"), 3);
}

#[test]
fn hanging_worktree_status_does_not_affect_others() {
    let e = Env::new("git_timeout_secs = 1\n");
    e.repo("app", "acme", 2);
    e.hang_on("app-w1 status");
    let t = std::time::Instant::now();
    let o = e.run();
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
    let r = full_rows(&o);
    assert_eq!(r.len(), 3, "{r:?}");
    assert!(r.iter().all(|(_, org, _)| org == "acme"), "{r:?}");
    let text = String::from_utf8_lossy(&o.stderr).to_string();
    for name in ["app ", "app-w2"] {
        let line = text.lines().find(|l| l.contains(name)).unwrap();
        assert!(line.contains("clean"), "{line}");
    }
}
