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
    run_cmd(args, stdin, |home, _| prepare(home))
}

/// The general form: `configure` may adjust the child's env (it starts with
/// an isolated HOME and `XDG_CONFIG_HOME`) and prepare the HOME directory.
fn run_cmd(args: &[&OsStr], stdin: &str, configure: impl FnOnce(&Path, &mut Command)) -> Output {
    let home = TempDir::new().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_git-nav"));
    cmd.args(args)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("xdg"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    configure(home.path(), &mut cmd);
    let mut child = cmd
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
fn main_with_worktrees_numbers_header_then_children() {
    let (_t, root) = root();
    let main = root.join("proj");
    make_repo(&main);
    common::commit_file(&main, "f.txt", "x");
    common::worktree_add(&main, &root.join("wt-one"), "feat-a");
    common::worktree_add(&main, &root.join("wt-two"), "feat-b");

    let o = run_root(&root, &[], "2\n");
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        o.stdout,
        format!("{}\n", root.join("wt-one").display()).into_bytes()
    );
    let err = stderr(&o);
    assert!(err.contains("wt-one") && err.contains("wt-two"), "{err}");

    let o = run_root(&root, &[], "1\n");
    assert_eq!(stdout(&o), format!("{}\n", main.display()));
    let o = run_root(&root, &[], "3\n");
    assert_eq!(stdout(&o), format!("{}\n", root.join("wt-two").display()));
}

#[test]
fn printed_numbers_select_the_row_they_label() {
    let (_t, root) = root();
    let app = root.join("app");
    make_repo(&app);
    common::commit_file(&app, "f.txt", "x");
    common::worktree_add(&app, &root.join("wt-a"), "feat-a");
    common::worktree_add(&app, &root.join("wt-b"), "feat-b");
    let seed = root.join("seed");
    make_repo(&seed);
    common::commit_file(&seed, "f.txt", "x");
    let bare = root.join("lib.git");
    common::git(
        &root,
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    common::git(
        &bare,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "w",
            root.join("lib-w").to_str().unwrap(),
            "main",
        ],
    );
    let solo = root.join("solo");
    make_repo(&solo);
    common::commit_file(&solo, "f.txt", "x");
    // "seed" is a single repo as well; keep it in the expectations.

    let tee = "\u{251c}\u{2500}";
    let elbow = "\u{2514}\u{2500}";
    let want: Vec<(String, PathBuf)> = vec![
        ("app".into(), app),
        (format!("{tee} wt-a"), root.join("wt-a")),
        (format!("{elbow} wt-b"), root.join("wt-b")),
        ("lib.git".into(), bare),
        (format!("{elbow} lib-w"), root.join("lib-w")),
        ("seed".into(), seed),
        ("solo".into(), solo),
    ];

    let o = run_root(&root, &[], "\n");
    let err = stderr(&o);
    let rows: Vec<(usize, String, bool)> = err
        .lines()
        .filter_map(|l| {
            let c = common::table_cells(l)?;
            let has_prefix = l.split_whitespace().nth(1) != Some(c[1]);
            let label = if has_prefix {
                let p = l.split_whitespace().nth(1).unwrap();
                format!("{p} {}", c[1])
            } else {
                c[1].to_string()
            };
            Some((c[0].parse().unwrap(), label, l.contains("(bare)")))
        })
        .collect();
    assert_eq!(rows.len(), want.len(), "{err}");
    for (i, (n, label, bare_shown)) in rows.iter().enumerate() {
        assert_eq!(*n, i + 1, "{err}");
        assert_eq!(*bare_shown, label == "lib.git", "{err}");
        let (want_label, want_path) = &want[i];
        assert_eq!(label, want_label, "{err}");
        let o = run_root(&root, &[], &format!("{n}\n"));
        assert_eq!(
            stdout(&o),
            format!("{}\n", want_path.display()),
            "#{n} {label}"
        );
    }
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
fn depth_counts_levels_below_root() {
    let (_t, root) = root();
    let repo = root.join("group").join("proj");
    make_repo(&repo);
    make_repo(&root.join("a"));

    // Depth 0 checks only the root, which is not a repo.
    let o = run_root(&root, &["--depth", "0"], "1\n");
    assert_eq!(o.status.code(), Some(0));
    assert!(stderr(&o).contains("No git repos found"));
    assert_eq!(stdout(&o), "");

    // Depth 1 finds root/a only.
    let o = run_root(&root, &["--depth", "1"], "1\n");
    assert_eq!(stdout(&o), format!("{}\n", root.join("a").display()));
    let o = run_root(&root, &["--depth", "1"], "2\n");
    assert_eq!(stdout(&o), "");
    assert!(stderr(&o).contains("Invalid selection"));

    // Depth 2 also finds root/group/proj.
    let o = run_root(&root, &["--depth", "2"], "2\n");
    assert_eq!(stdout(&o), format!("{}\n", repo.display()));
}

#[test]
fn default_depth_matches_0_2_3_reach() {
    // 0.2.3 (default 4) reached repos five levels below the root.
    let (_t, dir) = root();
    let five = dir.join("l1/l2/l3/l4/repo");
    make_repo(&five);
    let o = run_root(&dir, &[], "1\n");
    assert_eq!(stdout(&o), format!("{}\n", five.display()));

    let (_t2, dir2) = root();
    make_repo(&dir2.join("l1/l2/l3/l4/l5/repo"));
    let o = run_root(&dir2, &[], "1\n");
    assert!(stderr(&o).contains("No git repos found"));
}

/// Run with an optional pre-existing config.toml in the isolated XDG dir.
fn run_with_config(config: &str, args: &[&OsStr]) -> Output {
    run_cmd(args, "1\n", |home, _| {
        let dir = home.join("xdg/git-nav");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), config).unwrap();
    })
}

#[test]
fn legacy_depth_key_keeps_0_2_3_reach() {
    let (_t, dir) = root();
    let five = dir.join("l1/l2/l3/l4/repo");
    make_repo(&five);
    let cfg = format!("root = \"{}\"\ndepth = 4\n", dir.display());
    let o = run_with_config(&cfg, &[]);
    assert_eq!(
        stdout(&o),
        format!("{}\n", five.display()),
        "{}",
        stderr(&o)
    );

    let (_t2, dir2) = root();
    make_repo(&dir2.join("l1/l2/l3/l4/l5/repo"));
    let cfg = format!("root = \"{}\"\ndepth = 4\n", dir2.display());
    assert!(stderr(&run_with_config(&cfg, &[])).contains("No git repos found"));
}

#[test]
fn max_depth_key_counts_levels_and_wins_over_depth() {
    let (_t, dir) = root();
    let repo = dir.join("group/proj");
    make_repo(&repo);
    let cfg = format!("root = \"{}\"\nmax_depth = 2\n", dir.display());
    let o = run_with_config(&cfg, &[]);
    assert_eq!(stdout(&o), format!("{}\n", repo.display()));
    // Both keys: max_depth wins (depth = 0 alone would map to 1 and miss it).
    let cfg = format!("root = \"{}\"\ndepth = 0\nmax_depth = 2\n", dir.display());
    let o = run_with_config(&cfg, &[]);
    assert_eq!(stdout(&o), format!("{}\n", repo.display()));
    let cfg = format!("root = \"{}\"\nmax_depth = 1\n", dir.display());
    assert!(stderr(&run_with_config(&cfg, &[])).contains("No git repos found"));
}

#[test]
fn reset_writes_max_depth_not_depth() {
    let xdg = TempDir::new().unwrap();
    let o = run_cmd(&[OsStr::new("--reset")], "", |_, c| {
        c.env("XDG_CONFIG_HOME", xdg.path());
    });
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let text = fs::read_to_string(xdg.path().join("git-nav/config.toml")).unwrap();
    assert!(text.contains("max_depth = 5"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("depth")), "{text}");
}

#[test]
fn root_that_is_a_repo_is_listed() {
    let (_t, root) = root();
    make_repo(&root);
    make_repo(&root.join("inner"));
    for extra in [&[][..], &["--depth", "0"][..]] {
        let o = run_root(&root, extra, "1\n");
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(stdout(&o), format!("{}\n", root.display()));
    }
}

#[test]
fn no_home_is_an_error() {
    let (_t, root) = root();
    let msg = "HOME is not set; set HOME or pass --root and XDG_CONFIG_HOME";
    let no_home = |_: &Path, c: &mut Command| {
        c.env_remove("HOME").env_remove("XDG_CONFIG_HOME");
    };
    for args in [
        vec![],
        vec![OsStr::new("--config-path")],
        vec![OsStr::new("--reset")],
        vec![OsStr::new("--root"), root.as_os_str()],
    ] {
        let o = run_cmd(&args, "", no_home);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(stderr(&o).contains(msg), "{args:?}: {}", stderr(&o));
        assert_eq!(stdout(&o), "");
    }
    // An empty HOME counts as unset.
    let o = run_cmd(&[], "", |_, c| {
        c.env("HOME", "").env_remove("XDG_CONFIG_HOME");
    });
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains(msg));
}

#[test]
fn no_home_works_with_root_and_absolute_xdg() {
    let (_t, root) = root();
    make_repo(&root.join("alpha"));
    let xdg = TempDir::new().unwrap();
    let args = [OsStr::new("--root"), root.as_os_str()];
    let o = run_cmd(&args, "1\n", |_, c| {
        c.env_remove("HOME").env("XDG_CONFIG_HOME", xdg.path());
    });
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(stdout(&o), format!("{}\n", root.join("alpha").display()));

    let o = run_cmd(&[OsStr::new("--config-path")], "", |_, c| {
        c.env_remove("HOME").env("XDG_CONFIG_HOME", xdg.path());
    });
    assert_eq!(
        stdout(&o),
        format!("{}/git-nav/config.toml\n", xdg.path().display())
    );
}

/// Put an executable `git` script first on the child's PATH.
fn with_fake_git(bin: &Path, script: &str, c: &mut Command) {
    use std::os::unix::fs::PermissionsExt;
    let git = bin.join("git");
    fs::write(&git, script).unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let old = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin.to_path_buf()];
    paths.extend(std::env::split_paths(&old));
    c.env("PATH", std::env::join_paths(paths).unwrap());
}

fn pid_gone(pidfile: &Path) -> bool {
    let pid: i32 = fs::read_to_string(pidfile).unwrap().trim().parse().unwrap();
    for _ in 0..500 {
        // SAFETY: signal 0 only checks that the process exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

/// A fake git that records its own pid, then blocks for 30 s. It `exec`s
/// `sleep`, so the pid is the process the timeout kills and nothing outlives
/// it. A lingering background `sleep` could hold pipe fds that std's
/// non-atomic pipe creation on macOS leaks into concurrently spawned
/// children, making an unrelated test's `wait_with_output` block for 30 s.
fn hanging_git(pids: &Path) -> String {
    format!(
        "#!/bin/sh\necho $$ > {0}/git.pid\nexec sleep 30\n",
        pids.display()
    )
}

fn timeout_run(config: Option<&str>) -> (Output, std::time::Duration, TempDir) {
    let (_t, root) = root();
    make_repo(&root.join("alpha"));
    let bin = TempDir::new().unwrap();
    let pids = TempDir::new().unwrap();
    let script = hanging_git(pids.path());
    let start = std::time::Instant::now();
    let args = [OsStr::new("--root"), root.as_os_str()];
    let o = run_cmd(&args, "1\n", |home, c| {
        with_fake_git(bin.path(), &script, c);
        if let Some(cfg) = config {
            let dir = home.join("xdg/git-nav");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("config.toml"), cfg).unwrap();
        }
    });
    (o, start.elapsed(), pids)
}

#[test]
fn hanging_git_times_out_after_default_5s() {
    let (o, took, pids) = timeout_run(None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains("(timeout)"), "{}", stderr(&o));
    assert!(took.as_secs() < 15, "took {took:?}");
    assert!(took.as_secs() >= 4, "timed out too early: {took:?}");
    assert!(pid_gone(&pids.path().join("git.pid")));
}

#[test]
fn git_timeout_secs_is_configurable() {
    let (o, took, pids) = timeout_run(Some("root = \"/nonexistent\"\ngit_timeout_secs = 1\n"));
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains("(timeout)"));
    assert!(took.as_secs() < 10, "took {took:?}");
    assert!(pid_gone(&pids.path().join("git.pid")));
    // A timed-out repo has unknown status, not "clean".
    assert!(!stderr(&o).contains("clean"), "{}", stderr(&o));
}

#[test]
fn failed_git_status_shows_dash_not_clean() {
    let (_t, root) = root();
    make_repo(&root.join("alpha"));
    let bin = TempDir::new().unwrap();
    let args = [OsStr::new("--root"), root.as_os_str()];
    let o = run_cmd(&args, "1\n", |_, c| {
        with_fake_git(bin.path(), "#!/bin/sh\nexit 128\n", c);
    });
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("(error)"), "{err}");
    assert!(!err.contains("clean"), "{err}");
    let row = err.lines().find(|l| l.contains("alpha")).unwrap();
    assert_eq!(row.split_whitespace().last(), Some("-"), "{row}");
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

    let mut want = repo.into_os_string().into_vec();
    want.push(b'\n');
    assert_eq!(o.stdout, want);
}
