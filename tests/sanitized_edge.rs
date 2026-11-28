//! Edge cases for terminal sanitisation: C1 controls, OSC 8 in the author,
//! and table alignment with a hostile row.
#![cfg(unix)]

mod common;

use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};

use common::{commit_file, git, init_repo};

fn run(root: &std::path::Path, home: &std::path::Path) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .arg("--root")
        .arg(root)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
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

fn assert_only_sgr(stderr: &[u8]) {
    assert!(!stderr.contains(&0x07), "BEL in stderr");
    let s = String::from_utf8_lossy(stderr);
    assert!(!s.contains("\x1b]"), "OSC in stderr: {s:?}");
    assert!(!s.contains('\u{9b}'), "C1 CSI in stderr");
    for (i, _) in stderr.iter().enumerate().filter(|(_, b)| **b == 0x1b) {
        assert_eq!(stderr[i + 1], b'[', "stray ESC");
    }
}

#[test]
fn c1_in_name_and_osc8_in_author() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let evil = root.join("c1\u{9b}31mdir");
    let clean = root.join("clean");
    for d in [&evil, &clean] {
        std::fs::create_dir_all(d).unwrap();
        init_repo(d);
    }
    git(
        &evil,
        &["config", "--local", "user.name", "a\x1b]8;;http://x\x07b"],
    );
    commit_file(&evil, "f", "x");
    commit_file(&clean, "f", "x");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    let out = run(&root, &home);
    assert!(out.status.success());
    assert_only_sgr(&out.stderr);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("c1\u{fffd}31mdir"), "{err:?}");

    // Alignment: the STATUS/SHA column starts at the same char offset on
    // every data row, which only holds if widths use the sanitised text.
    let strip = |l: &str| {
        let mut o = String::new();
        let mut it = l.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                for d in it.by_ref() {
                    if d == 'm' {
                        break;
                    }
                }
            } else {
                o.push(c);
            }
        }
        o
    };
    let lines: Vec<String> = err.lines().map(strip).collect();
    let rows: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("clean") || l.contains("c1"))
        .collect();
    assert_eq!(rows.len(), 2, "{lines:?}");
    let hdr = lines.iter().find(|l| l.contains("BRANCH")).unwrap();
    let branch_col = hdr.find("BRANCH").unwrap();
    for r in &rows {
        // Branch text "main" must start at the header's BRANCH column.
        let chars: Vec<char> = r.chars().collect();
        let hchars: Vec<char> = hdr.chars().collect();
        let hc = hchars.iter().collect::<String>()[..branch_col]
            .chars()
            .count();
        assert_eq!(
            chars[hc..hc + 4].iter().collect::<String>(),
            "main",
            "{r:?}"
        );
    }

    // stdout is the exact first-listed path (sorted order unknown): one of the two.
    let a = [evil.as_os_str().as_bytes(), b"\n"].concat();
    let b = [clean.as_os_str().as_bytes(), b"\n"].concat();
    let ca = [evil.canonicalize().unwrap().as_os_str().as_bytes(), b"\n"].concat();
    let cb = [clean.canonicalize().unwrap().as_os_str().as_bytes(), b"\n"].concat();
    assert!(
        [a, b, ca, cb].contains(&out.stdout),
        "stdout: {:?}",
        out.stdout
    );
}
