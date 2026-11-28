//! Scanned repos' own config must not be able to run commands.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;

use std::path::Path;

use common::{commit_file, git, git_output, init_repo};
use git_nav::git::get_repo_info;

#[test]
fn fsmonitor_does_not_run() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    init_repo(&repo);
    let marker = tmp.path().join("marker1");
    git(
        &repo,
        &[
            "config",
            "--local",
            "core.fsmonitor",
            &format!("touch {}", marker.display()),
        ],
    );
    let info = get_repo_info(&repo, None);
    assert_eq!(info.branch, "main");
    assert!(!marker.exists(), "core.fsmonitor was executed");
}

#[test]
fn log_signature_program_does_not_run() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    init_repo(&repo);
    commit_file(&repo, "f", "hi");
    make_head_signed(&repo);
    let marker = tmp.path().join("marker2");
    let script = tmp.path().join("gpg.sh");
    std::fs::write(&script, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&repo, &["config", "--local", "log.showSignature", "true"]);
    git(
        &repo,
        &["config", "--local", "gpg.program", script.to_str().unwrap()],
    );
    let info = get_repo_info(&repo, None);
    assert!(!marker.exists(), "gpg.program was executed");
    assert_eq!(info.author, "Test");
}

#[test]
fn non_git_dir_reports_error() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(get_repo_info(tmp.path(), None).branch, "(error)");
}

/// Rewrite HEAD as a commit carrying a (fake) `gpgsig` header, so that
/// `log.showSignature` really would invoke `gpg.program` if honoured.
fn make_head_signed(repo: &Path) {
    let run = |args: &[&str]| git_output(repo, args);
    let tree = run(&["rev-parse", "HEAD^{tree}"]);
    let body = format!(
        "tree {tree}\nauthor Test <test@example.com> 1 +0000\n\
         committer Test <test@example.com> 1 +0000\n\
         gpgsig -----BEGIN PGP SIGNATURE-----\n \n abc\n -----END PGP SIGNATURE-----\n\nmsg\n"
    );
    let file = repo.join(".git").join("signed-commit.txt");
    std::fs::write(&file, body).unwrap();
    let sha = run(&[
        "hash-object",
        "-t",
        "commit",
        "-w",
        "--literally",
        file.to_str().unwrap(),
    ]);
    run(&["update-ref", "refs/heads/main", &sha]);
}

/// End to end: an inherited `GIT_DIR` must not redirect git away from the
/// scanned repo. Uses the non-TTY numbered-list fallback (stdin "1\n").
#[test]
fn inherited_git_dir_is_ignored_by_binary() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    commit_file(&repo, "f", "hi");
    let home = tmp.path().join("home");
    std::fs::create_dir(&home).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .arg("--root")
        .arg(&root)
        .env("GIT_DIR", "/nonexistent")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"1\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("main"), "stderr: {stderr}");
    assert!(!stderr.contains("(error)"), "stderr: {stderr}");
    assert!(stdout.trim().ends_with("repo"), "stdout: {stdout}");
}
