//! Repo-derived strings must not reach the terminal raw, but the stdout path
//! for the shell wrapper stays exact.
#![cfg(unix)]

mod common;

use std::io::Write;
use std::process::{Command, Stdio};

use common::{commit_file, init_repo};

#[test]
fn control_chars_in_dir_name_are_neutralised() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let repo = root.join("evil\x1b]0;pwn\x07name");
    if let Err(e) = std::fs::create_dir_all(&repo) {
        eprintln!("skipping: filesystem rejects control chars in names: {e}");
        return;
    }
    init_repo(&repo);
    commit_file(&repo, "f", "x");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .arg("--root")
        .arg(&root)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"1\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(!out.stderr.contains(&0x07), "BEL in stderr");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("\x1b]0;"));
    for (i, _) in out.stderr.iter().enumerate().filter(|(_, b)| **b == 0x1b) {
        // Only the tool's own SGR sequences (ESC [ ... m) are allowed.
        assert_eq!(out.stderr[i + 1], b'[', "stray ESC in stderr");
    }

    use std::os::unix::ffi::OsStrExt;
    let expected = repo.canonicalize().unwrap_or(repo.clone());
    let mut want = expected.as_os_str().as_bytes().to_vec();
    want.push(b'\n');
    let mut alt = repo.as_os_str().as_bytes().to_vec();
    alt.push(b'\n');
    assert!(
        out.stdout == want || out.stdout == alt,
        "stdout: {:?}",
        out.stdout
    );
}
