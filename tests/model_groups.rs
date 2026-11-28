//! Grouping model against real git repos and worktrees.
#![cfg(unix)]

mod common;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::{commit_file, git, init_repo, worktree_add};
use git_nav::model::{CheckoutRole, RepoGroup, build_groups, flatten};
use git_nav::scanner::find_repos;
use tempfile::TempDir;

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn mkrepo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    init_repo(dir);
    commit_file(dir, "f", "x");
}

fn groups(root: &Path) -> Vec<RepoGroup> {
    build_groups(find_repos(root, 5), None)
}

fn paths(cs: &[git_nav::model::Checkout]) -> Vec<PathBuf> {
    cs.iter().map(|c| canon(&c.path)).collect()
}

#[test]
fn main_with_two_worktrees_in_root() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    worktree_add(&app, &root.join("app-b"), "b");
    worktree_add(&app, &root.join("app-a"), "a");

    let g = groups(&root);
    assert_eq!(g.len(), 1);
    assert_eq!(canon(&g[0].main.path), canon(&app));
    assert_eq!(g[0].main.kind, CheckoutRole::Main);
    assert_eq!(g[0].main.branch.as_deref(), Some("main"));
    assert_eq!(
        paths(&g[0].worktrees),
        vec![canon(&root.join("app-a")), canon(&root.join("app-b"))]
    );
    assert!(
        g[0].worktrees
            .iter()
            .all(|w| w.kind == CheckoutRole::Linked)
    );
    assert_eq!(g[0].key, canon(&app.join(".git")));
    assert_eq!(
        flatten(&g).len(),
        3,
        "main then worktrees, each exactly once"
    );
}

#[test]
fn worktrees_sorted_by_branch_then_path() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    worktree_add(&app, &root.join("zz"), "alpha");
    worktree_add(&app, &root.join("aa"), "beta");
    let g = groups(&root);
    assert_eq!(
        paths(&g[0].worktrees),
        vec![canon(&root.join("zz")), canon(&root.join("aa"))]
    );
}

#[test]
fn worktree_outside_root_is_included() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    fs::create_dir_all(tmp.path().join("outside")).unwrap();
    let out = tmp.path().join("outside/app-x");
    worktree_add(&app, &out, "x");

    let g = groups(&root);
    assert_eq!(g.len(), 1);
    assert_eq!(paths(&g[0].worktrees), vec![canon(&out)]);
}

#[test]
fn hidden_dir_worktree_is_included() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    let w = app.join(".worktrees/w");
    worktree_add(&app, &w, "w");

    let g = groups(&root);
    assert_eq!(g.len(), 1);
    assert_eq!(paths(&g[0].worktrees), vec![canon(&w)]);
}

#[test]
fn prunable_worktree_is_excluded() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    let gone = tmp.path().join("outside-gone");
    worktree_add(&app, &gone, "gone");
    let kept = tmp.path().join("kept");
    worktree_add(&app, &kept, "kept");
    fs::remove_dir_all(&gone).unwrap();

    let g = groups(&root);
    assert_eq!(g.len(), 1);
    assert_eq!(paths(&g[0].worktrees), vec![canon(&kept)]);
}

#[test]
fn bare_repo_found_through_worktrees() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let seed = tmp.path().join("seed");
    mkrepo(&seed);
    fs::create_dir_all(&root).unwrap();
    let bare = root.join("x.git");
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    for (dir, branch) in [("x-2", "two"), ("x-1", "one")] {
        git(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                root.join(dir).to_str().unwrap(),
                "main",
            ],
        );
    }

    let g = groups(&root);
    assert_eq!(g.len(), 1, "{g:?}");
    assert_eq!(g[0].main.kind, CheckoutRole::Bare);
    assert_eq!(canon(&g[0].main.path), canon(&bare));
    assert_eq!(g[0].key, canon(&bare));
    assert_eq!(
        paths(&g[0].worktrees),
        vec![canon(&root.join("x-1")), canon(&root.join("x-2"))]
    );
    assert!(!g[0].partial);
    // The flat UI does not list the bare dir.
    assert_eq!(flatten(&g).len(), 2);
}

#[test]
fn linked_whose_main_is_outside_root_gets_main_header() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = tmp.path().join("elsewhere/app");
    mkrepo(&app);
    fs::create_dir_all(&root).unwrap();
    worktree_add(&app, &root.join("wt"), "wt");

    let g = groups(&root);
    assert_eq!(g.len(), 1);
    assert_eq!(canon(&g[0].main.path), canon(&app));
    assert_eq!(g[0].main.kind, CheckoutRole::Main);
    assert_eq!(paths(&g[0].worktrees), vec![canon(&root.join("wt"))]);
    assert!(!g[0].partial);
}

#[test]
fn worktree_path_with_space_and_newline_is_exact() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    let odd = tmp.path().join("out side/w\nx");
    fs::create_dir_all(odd.parent().unwrap()).unwrap();
    worktree_add(&app, &odd, "odd");

    let g = groups(&root);
    assert_eq!(g[0].worktrees.len(), 1);
    assert_eq!(canon(&g[0].worktrees[0].path), canon(&odd));
    assert!(g[0].worktrees[0].path.to_string_lossy().contains("w\nx"));
}

#[test]
fn groups_sorted_case_insensitively_by_header_name() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    for n in ["beta", "Alpha", "gamma"] {
        mkrepo(&root.join(n));
    }
    let names: Vec<String> = groups(&root)
        .iter()
        .map(|g| g.main.path.file_name().unwrap().to_string_lossy().into())
        .collect();
    assert_eq!(names, ["Alpha", "beta", "gamma"]);
}

/// Binary run with a `git` wrapper that logs argv and optionally fails
/// `worktree` calls.
struct Env {
    home: TempDir,
    bin: TempDir,
    root: TempDir,
}

impl Env {
    fn new(fail_worktree: bool) -> Self {
        let e = Env {
            home: TempDir::new().unwrap(),
            bin: TempDir::new().unwrap(),
            root: TempDir::new().unwrap(),
        };
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("git"))
            .find(|p| p.is_file())
            .expect("git on PATH");
        let fail = if fail_worktree {
            "case \"$*\" in *' worktree '*) exit 1;; esac\n"
        } else {
            ""
        };
        let wrapper = e.bin.path().join("git");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n{fail}exec '{}' \"$@\"\n",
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
            format!("root = \"{}\"\n", e.root.path().display()),
        )
        .unwrap();
        e
    }

    fn logged(&self) -> String {
        fs::read_to_string(self.bin.path().join("argv.log")).unwrap_or_default()
    }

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

#[test]
fn repo_without_worktrees_makes_no_worktree_call() {
    let e = Env::new(false);
    mkrepo(&e.root.path().join("solo"));
    let o = e.run();
    assert!(o.status.success());
    let log = e.logged();
    assert!(!log.is_empty(), "wrapper was not used");
    assert!(
        !log.contains("worktree"),
        "unexpected worktree call:\n{log}"
    );
}

#[test]
fn repo_with_worktrees_runs_list_once() {
    let e = Env::new(false);
    let app = e.root.path().join("app");
    mkrepo(&app);
    worktree_add(&app, &e.root.path().join("app-a"), "a");
    worktree_add(&app, &e.root.path().join("app-b"), "b");
    let _ = fs::remove_file(e.bin.path().join("argv.log"));
    assert!(e.run().status.success());
    let n = e
        .logged()
        .lines()
        .filter(|l| l.contains("worktree list --porcelain -z"))
        .count();
    assert_eq!(n, 1);
}

#[test]
fn porcelain_failure_keeps_scan_results() {
    let e = Env::new(true);
    let app = e.root.path().join("app");
    mkrepo(&app);
    worktree_add(&app, &e.root.path().join("app-a"), "a");
    let o = e.run();
    assert!(o.status.success(), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("app-a") && err.contains("app"), "{err}");
}

#[test]
fn porcelain_failure_falls_back_to_linked_header() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = tmp.path().join("elsewhere/app");
    mkrepo(&app);
    fs::create_dir_all(&root).unwrap();
    worktree_add(&app, &root.join("wt"), "wt");
    let found = find_repos(&root, 5);
    let linked = found[0].clone();
    let g = build_groups_without_git(vec![linked]);
    assert_eq!(g.len(), 1);
    assert!(g[0].partial);
    assert_eq!(g[0].main.kind, CheckoutRole::Linked);
    assert_eq!(canon(&g[0].main.path), canon(&root.join("wt")));
}

/// Simulates a failing porcelain by making the group's probe path vanish
/// from under git (the key's `worktrees` dir stays, the probe dir is gone).
fn build_groups_without_git(mut d: Vec<git_nav::scanner::Discovered>) -> Vec<RepoGroup> {
    let probe = d[0].path.clone();
    let moved = probe.with_extension("moved");
    fs::rename(&probe, &moved).unwrap();
    let out = build_groups(std::mem::take(&mut d), None);
    // The stand-in header still names the original discovered path.
    fs::rename(&moved, &probe).unwrap();
    out
}
