//! End-to-end checks of the CLI surface. The contract under test: stdout
//! carries only the selected path or documented informational output (the
//! `gnav` wrapper captures it); diagnostics go to stderr. Env is set on the
//! child only.
#![cfg(unix)]

mod common;

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

/// Run the binary with an isolated HOME/XDG and the given stdin bytes.
fn run(args: &[&str], stdin: &str) -> Output {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    run_os(&args, stdin, |_| {})
}

/// Like `run`, with raw args and a hook that can prepare the isolated HOME.
fn run_os(args: &[&OsStr], stdin: &str, prepare: impl FnOnce(&Path)) -> Output {
    let home = TempDir::new().unwrap();
    prepare(home.path());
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
fn fallback_has_no_colour_in_a_pipe_with_or_without_no_color() {
    let (_t, root) = root();
    make_repo(&root.join("alpha"));
    let plain = run_root(&root, &[], "1\n");
    assert_eq!(plain.status.code(), Some(0));
    assert!(!stderr(&plain).contains("\x1b["), "{}", stderr(&plain));

    let args: Vec<&OsStr> = vec![OsStr::new("--root"), root.as_os_str()];
    let home = TempDir::new().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .args(&args)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("xdg"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(b"1\n");
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert!(!stderr(&o).contains("\x1b["), "{}", stderr(&o));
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
fn init_rejects_unknown_shells() {
    for shell in ["csh", "zhs", "ZSH"] {
        let o = run(&["--init", shell], "");
        assert_eq!(o.status.code(), Some(1), "{shell}");
        assert!(
            stderr(&o).contains(&format!("unsupported shell: {shell}")),
            "{shell}: {}",
            stderr(&o)
        );
        assert_eq!(stdout(&o), "", "{shell}");
    }
}

#[test]
fn init_rejects_empty_shell_with_exact_message() {
    let o = run(&["--init", ""], "");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        stderr(&o),
        "git-nav: unsupported shell:  (supported: bash, zsh, fish)\n"
    );
    assert_eq!(stdout(&o), "");
}

#[test]
fn init_rejects_non_utf8_shell() {
    let o = run_os(
        &[OsStr::new("--init"), OsStr::from_bytes(b"z\xffh")],
        "",
        |_| {},
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("unsupported shell: z"),
        "{}",
        stderr(&o)
    );
    assert_eq!(stdout(&o), "");
}

#[test]
fn init_without_value_keeps_its_error() {
    let o = run(&["--init"], "");
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("--init needs a shell (bash|zsh|fish)"));
    assert_eq!(stdout(&o), "");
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
fn same_name_repos_in_different_parents_sort_deterministically() {
    let (_t, root) = root();
    for n in ["a/foo", "b/foo", "c/foo", "d/Foo"] {
        make_repo(&root.join(n));
    }
    let want: Vec<String> = ["a/foo", "b/foo", "c/foo", "d/Foo"]
        .iter()
        .map(|n| format!("{}\n", root.join(n).display()))
        .collect();
    for _ in 0..10 {
        for (i, w) in want.iter().enumerate() {
            let o = run_root(&root, &["--depth", "2"], &format!("{}\n", i + 1));
            assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
            assert_eq!(&stdout(&o), w);
        }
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

#[test]
fn corrupt_config_names_path_and_parsing() {
    let (_t, root) = root();
    let o = run_os(&[OsStr::new("--root"), root.as_os_str()], "", |home| {
        let dir = home.join("xdg/git-nav");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), "root = [").unwrap();
    });
    assert_eq!(o.status.code(), Some(1));
    let err = stderr(&o);
    assert!(err.contains("xdg/git-nav/config.toml"), "{err}");
    assert!(err.to_lowercase().contains("parse"), "{err}");
    assert_eq!(stdout(&o), "");
}

#[test]
fn non_utf8_root_does_not_panic() {
    let o = run_os(
        &[OsStr::new("--root"), OsStr::from_bytes(b"/tmp/\xff")],
        "",
        |_| {},
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("root does not exist"), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
}

#[test]
fn non_utf8_unknown_argument_does_not_panic() {
    let o = run_os(&[OsStr::from_bytes(b"--b\xffd")], "", |_| {});
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("unknown argument"), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
}

#[test]
fn depth_must_be_a_number() {
    let o = run(&["--depth", "abc"], "");
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("--depth expects a number, got abc"),
        "{}",
        stderr(&o)
    );
    assert_eq!(stdout(&o), "");
}

#[test]
fn non_utf8_root_directory_with_repo_is_accepted() {
    use std::os::unix::ffi::OsStringExt;

    let t = TempDir::new().unwrap();
    let base = t.path().canonicalize().unwrap();
    let root = base.join(OsStr::from_bytes(b"r\xff"));
    if let Err(e) = fs::create_dir(&root) {
        // macOS APFS rejects non-UTF-8 names (EILSEQ); Linux CI must run this.
        eprintln!("skipping: cannot create non-UTF-8 directory name: {e}");
        return;
    }
    let repo = root.join("repo");
    make_repo(&repo);

    let o = run_os(&[OsStr::new("--root"), root.as_os_str()], "1\n", |_| {});
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!err.contains("root does not exist"), "{err}");
    assert!(!err.contains("panicked"), "{err}");
    assert_eq!(o.status.code(), Some(0), "{err}");

    // TODO(phase 3 R1): RepoInfo.path is still built with to_string_lossy,
    // so the printed path is mangled for non-UTF-8 directories. Once R1
    // makes it a PathBuf, assert the exact bytes instead:
    //   stdout == repo.into_os_string().into_vec() + b"\n"
    let _ = repo.into_os_string().into_vec();
    assert!(
        o.stdout.ends_with(b"/repo\n"),
        "stdout was {:?}",
        String::from_utf8_lossy(&o.stdout)
    );
}
