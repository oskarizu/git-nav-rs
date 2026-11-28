//! End-to-end checks of the CLI surface. The contract under test: stdout
//! carries only the selected path or documented informational output (the
//! `gnav` wrapper captures it); diagnostics go to stderr. Env is set on the
//! child only.
#![cfg(unix)]

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

/// Run the binary with an isolated HOME/XDG and the given stdin bytes.
fn run(args: &[&str], stdin: &str) -> Output {
    let home = TempDir::new().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .args(args)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("xdg"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The child may exit without reading stdin (e.g. `--version`, empty root),
    // so a broken pipe here is expected and must not fail the test.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}

/// A canonical tempdir root (macOS tempdirs live behind a symlink).
fn root() -> (TempDir, PathBuf) {
    let t = TempDir::new().unwrap();
    let p = t.path().canonicalize().unwrap();
    (t, p)
}

fn make_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    common::init_repo(dir);
}

fn run_root(root: &Path, extra: &[&str], stdin: &str) -> Output {
    let mut args = vec!["--root", root.to_str().unwrap()];
    args.extend_from_slice(extra);
    run(&args, stdin)
}

fn assert_no_ansi(s: &str) {
    assert!(!s.contains('\x1b'), "unexpected ANSI escape in {s:?}");
}

#[test]
fn version_prints_exact_line() {
    for flag in ["--version", "-V"] {
        let o = run(&[flag], "");
        assert_eq!(o.status.code(), Some(0));
        assert_eq!(
            stdout(&o),
            format!("git-nav {}\n", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(stderr(&o), "");
    }
}

#[test]
fn help_goes_to_stdout_with_main_flags() {
    for flag in ["--help", "-h"] {
        let o = run(&[flag], "");
        assert_eq!(o.status.code(), Some(0));
        let out = stdout(&o);
        for needle in [
            "USAGE:",
            "--root",
            "--depth",
            "--config-path",
            "--reset",
            "--init",
            "--install-shell",
            "--help",
            "--version",
        ] {
            assert!(out.contains(needle), "help lacks {needle}: {out}");
        }
        // Current behaviour: help is printed on stdout, nothing on stderr.
        assert_eq!(stderr(&o), "");
    }
}

#[test]
fn unknown_argument_fails_with_empty_stdout() {
    let o = run(&["--bogus"], "");
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("unknown argument: --bogus"));
    assert_eq!(stdout(&o), "");
}

#[test]
fn init_emits_gnav_function_per_shell() {
    for (shell, needle) in [
        ("zsh", "gnav()"),
        ("bash", "gnav()"),
        ("fish", "function gnav"),
    ] {
        let o = run(&["--init", shell], "");
        assert_eq!(o.status.code(), Some(0), "{shell}");
        assert!(stdout(&o).contains(needle), "{shell}: {}", stdout(&o));
        assert_eq!(stderr(&o), "", "{shell}");
    }
}

#[test]
fn single_repo_selection_prints_exactly_the_path() {
    let (_t, root) = root();
    make_repo(&root.join("alpha"));
    let o = run_root(&root, &[], "1\n");
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        o.stdout,
        format!("{}\n", root.join("alpha").display()).into_bytes()
    );
    assert_no_ansi(&stdout(&o));
    // The table and prompt go to stderr.
    let err = stderr(&o);
    assert!(err.contains("alpha"), "{err}");
    assert!(err.contains("Select # to cd into"), "{err}");
}

#[test]
fn selection_follows_case_insensitive_name_order() {
    let (_t, root) = root();
    // Case-insensitive by name: alpha, Bravo, charlie (byte order would put
    // Bravo first).
    for n in ["charlie", "Bravo", "alpha"] {
        make_repo(&root.join(n));
    }
    for (input, want) in [("1\n", "alpha"), ("2\n", "Bravo"), ("3\n", "charlie")] {
        let o = run_root(&root, &[], input);
        assert_eq!(o.status.code(), Some(0));
        assert_eq!(stdout(&o), format!("{}\n", root.join(want).display()));
    }
}

#[test]
fn invalid_selection_exits_zero_with_message_and_empty_stdout() {
    let (_t, root) = root();
    make_repo(&root.join("alpha"));
    // Current behaviour: exit 0, "Invalid selection." on stderr.
    for input in ["9\n", "0\n", "abc\n", "-1\n"] {
        let o = run_root(&root, &[], input);
        assert_eq!(o.status.code(), Some(0), "{input:?}");
        assert!(stderr(&o).contains("Invalid selection."), "{input:?}");
        assert_eq!(stdout(&o), "", "{input:?}");
    }
}

#[test]
fn empty_line_or_eof_quits_silently_with_empty_stdout() {
    let (_t, root) = root();
    make_repo(&root.join("alpha"));
    for input in ["\n", ""] {
        let o = run_root(&root, &[], input);
        assert_eq!(o.status.code(), Some(0), "{input:?}");
        assert!(!stderr(&o).contains("Invalid selection."), "{input:?}");
        assert_eq!(stdout(&o), "", "{input:?}");
    }
}

#[test]
fn empty_root_reports_no_repos() {
    let (_t, root) = root();
    let o = run_root(&root, &[], "");
    assert_eq!(o.status.code(), Some(0));
    assert!(stderr(&o).contains("No git repos found"));
    assert_eq!(stdout(&o), "");
}

#[test]
fn missing_root_fails() {
    let (_t, root) = root();
    let missing = root.join("does-not-exist");
    let o = run_root(&missing, &[], "");
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("root does not exist"));
    assert_eq!(stdout(&o), "");
}

#[test]
fn depth_override_current_semantics() {
    // TODO(task 2.7): the scanner has an off-by-one. `--depth N` currently
    // reaches repos N+1 levels below the root (depth 0 = direct children
    // only). Update these expectations when 2.7 lands.
    let (_t, root) = root();
    let repo = root.join("group").join("proj");
    make_repo(&repo);

    // Repo is 2 levels below root; depth 0 does not reach it.
    let o = run_root(&root, &["--depth", "0"], "1\n");
    assert_eq!(o.status.code(), Some(0));
    assert!(stderr(&o).contains("No git repos found"));
    assert_eq!(stdout(&o), "");

    // depth 1 is what is needed today.
    let o = run_root(&root, &["--depth", "1"], "1\n");
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stdout(&o), format!("{}\n", repo.display()));
}

#[test]
fn hidden_dirs_skipped_and_nested_repos_not_descended() {
    let (_t, root) = root();
    make_repo(&root.join(".hidden").join("repo"));
    make_repo(&root.join("outer"));
    make_repo(&root.join("outer").join("inner"));

    // Only `outer` is listed, so `1` selects it and `2` is invalid.
    let o = run_root(&root, &[], "1\n");
    assert_eq!(stdout(&o), format!("{}\n", root.join("outer").display()));
    let o = run_root(&root, &[], "2\n");
    assert!(stderr(&o).contains("Invalid selection."));
    assert_eq!(stdout(&o), "");
}
