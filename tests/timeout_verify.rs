//! Task 2.7 verification (tester): timeout robustness, first-run config
//! behaviour and scan-root rules, driven through the real binary with a
//! fake `git` first on PATH. Env is set on the child only.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

struct Env {
    home: TempDir,
    bin: TempDir,
    root: TempDir,
}

impl Env {
    fn new(fake_git: Option<&str>) -> Self {
        let e = Env {
            home: TempDir::new().unwrap(),
            bin: TempDir::new().unwrap(),
            root: TempDir::new().unwrap(),
        };
        if let Some(script) = fake_git {
            let g = e.bin.path().join("git");
            fs::write(&g, script).unwrap();
            fs::set_permissions(&g, fs::Permissions::from_mode(0o755)).unwrap();
        }
        e
    }

    fn repo(&self, rel: &str) -> PathBuf {
        let p = self.root.path().join(rel);
        fs::create_dir_all(p.join(".git")).unwrap();
        p
    }

    fn config(&self, text: &str) {
        let dir = self.home.path().join("xdg/git-nav");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), text).unwrap();
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let old = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![self.bin.path().to_path_buf()];
        paths.extend(std::env::split_paths(&old));
        let mut c = Command::new(env!("CARGO_BIN_EXE_git-nav"));
        c.args(args)
            .env("HOME", self.home.path())
            .env("XDG_CONFIG_HOME", self.home.path().join("xdg"))
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run(&self, args: &[&str]) -> (Output, Duration) {
        let t = Instant::now();
        let o = self.cmd(args).output().unwrap();
        (o, t.elapsed())
    }
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Poll `f` every 20 ms until it returns `Some` or `deadline` passes.
fn poll<T>(deadline: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + deadline;
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only probes for existence.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn large_git_output_does_not_deadlock_and_is_fully_read() {
    // 1 MiB+ of porcelain v2 untracked entries ("? xxxxxxx\n", 10 bytes each,
    // 120_000 lines = 1.2 MB) written immediately, then exit.
    let script = "#!/bin/sh\ncase \"$*\" in\n*status*) \
        awk 'BEGIN{print \"# branch.head main\"; for(i=0;i<120000;i++) print \"? xxxxxxx\"}';;\n\
        *) echo hi;; esac\n";
    let e = Env::new(Some(script));
    e.repo("alpha");
    e.config(&format!(
        "root = \"{}\"\ngit_timeout_secs = 20\n",
        e.root.path().display()
    ));
    let (o, took) = e.run(&[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(took < Duration::from_secs(15), "took {took:?}");
    let s = err(&o);
    assert!(s.contains("120000 changed"), "output truncated? {s}");
    assert!(s.contains("main"), "{s}");
}

#[test]
fn many_hung_repos_time_out_in_parallel_waves() {
    // 20 repos, 1 s timeout. Bounded by ceil(20 / rayon threads) waves (rayon
    // defaults to the core count), plus slack for CI load.
    let e = Env::new(Some("#!/bin/sh\nexec sleep 30\n"));
    for i in 0..20 {
        e.repo(&format!("r{i:02}"));
    }
    e.config(&format!(
        "root = \"{}\"\ngit_timeout_secs = 1\n",
        e.root.path().display()
    ));
    let (o, took) = e.run(&[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(err(&o).matches("(timeout)").count(), 20, "{}", err(&o));
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let limit = Duration::from_secs(20_u64.div_ceil(cores as u64) + 8);
    assert!(took < limit, "took {took:?}, limit {limit:?}");
}

#[test]
fn zero_timeout_means_no_deadline() {
    // A git that takes 2 s must complete under git_timeout_secs = 0.
    let e = Env::new(Some(
        "#!/bin/sh\ncase \"$*\" in *status*) sleep 2; echo '# branch.head main';; *) echo x;; esac\n",
    ));
    e.repo("alpha");
    e.config(&format!(
        "root = \"{}\"\ngit_timeout_secs = 0\n",
        e.root.path().display()
    ));
    let (o, _) = e.run(&[]);
    assert!(!err(&o).contains("(timeout)"), "{}", err(&o));
    assert!(err(&o).contains("clean"), "{}", err(&o));
}

#[test]
fn status_timeout_skips_log_and_org_read_runs_concurrently() {
    let calls = TempDir::new().unwrap();
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {}/calls\nexec sleep 30\n",
        calls.path().display()
    );
    let e = Env::new(Some(&script));
    e.repo("alpha");
    e.config(&format!(
        "root = \"{}\"\ngit_timeout_secs = 2\n",
        e.root.path().display()
    ));
    let (o, took) = e.run(&[]);
    assert!(err(&o).contains("(timeout)"));
    // The group-level org read (one remote call) is independent of status, so
    // at most two calls run: remote and status. Under heavy load the timeout
    // can fire before the fake git has logged anything, so fewer is fine. No
    // log call may follow the status timeout.
    let log = match fs::read_to_string(calls.path().join("calls")) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => panic!("reading calls log: {e}"),
    };
    assert!(log.lines().count() <= 2, "calls after timeout: {log}");
    assert!(
        !log.lines().any(|l| l.contains(" log ")),
        "log ran after the status timeout: {log}"
    );
    // Concurrent org read: one 2 s timeout plus slack, not two in sequence (>= 4 s).
    assert!(took < Duration::from_millis(3500), "took {took:?}");
}

#[test]
fn first_run_with_root_and_home_still_writes_config() {
    // 0.2.3 behaviour: the config is written on first run even with --root.
    let e = Env::new(None);
    e.repo("alpha");
    let root = e.root.path().to_str().unwrap().to_string();
    let (o, _) = e.run(&["--root", &root]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let cfg = e.home.path().join("xdg/git-nav/config.toml");
    let text = fs::read_to_string(&cfg).expect("config written on first run");
    assert!(text.contains("depth = 5"), "{text}");
    assert!(!text.contains("git_timeout_secs"), "{text}");
}

#[test]
fn no_home_with_root_and_abs_xdg_does_not_write_config() {
    let e = Env::new(None);
    e.repo("alpha");
    let root = e.root.path().to_str().unwrap().to_string();
    let mut c = e.cmd(&["--root", &root]);
    c.env_remove("HOME");
    let o = c.output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(!e.home.path().join("xdg/git-nav/config.toml").exists());
}

#[test]
fn zero_depth_in_repo_root_lists_root_alone_and_hidden_skipped() {
    let e = Env::new(None);
    fs::create_dir_all(e.root.path().join(".git")).unwrap();
    fs::create_dir_all(e.root.path().join("inner/.git")).unwrap();
    let root = e.root.path().to_str().unwrap().to_string();
    let (o, _) = e.run(&["--root", &root, "--depth", "0"]);
    let s = err(&o);
    assert!(!s.contains("inner"), "{s}");
    assert!(s.contains("1  "), "{s}");
    // hidden directory repos are not found
    let e2 = Env::new(None);
    e2.repo(".hidden/x");
    e2.repo("vis");
    let root2 = e2.root.path().to_str().unwrap().to_string();
    let (o2, _) = e2.run(&["--root", &root2]);
    assert!(
        err(&o2).contains("vis") && !err(&o2).contains(" x "),
        "{}",
        err(&o2)
    );
}

/// FINDING (open): once git exits, the reader threads are joined with no
/// deadline. A background process that inherited git's stdout/stderr
/// (daemonised helper, hook) keeps the pipes open, so the timeout is not
/// enforced and each of the 3 calls blocks until that process exits.
#[test]
fn grandchild_holding_pipe_does_not_defeat_timeout() {
    let e = Env::new(Some(
        "#!/bin/sh\nsleep 8 &\necho '# branch.head main'\nexit 0\n",
    ));
    e.repo("alpha");
    e.config(&format!(
        "root = \"{}\"\ngit_timeout_secs = 1\n",
        e.root.path().display()
    ));
    let (_, took) = e.run(&[]);
    assert!(
        took < Duration::from_secs(7),
        "took {took:?} (pipe holder sleeps 8 s)"
    );
}

/// FINDING (open): git runs in its own process group, so a terminal Ctrl-C
/// (SIGINT to the foreground group) kills gnav but not a hung git.
#[test]
fn sigint_to_gnav_group_does_not_leave_git_running() {
    use std::os::unix::process::CommandExt;
    let pids = TempDir::new().unwrap();
    let e = Env::new(Some(&format!(
        "#!/bin/sh\necho $$ > {}/git.pid\nsleep 30\n",
        pids.path().display()
    )));
    e.repo("alpha");
    e.config(&format!("root = \"{}\"\n", e.root.path().display()));
    let mut c = e.cmd(&[]);
    c.process_group(0);
    let mut child = c.spawn().unwrap();
    // Wait (bounded) until the fake git has really started and written its
    // pid, instead of guessing with a fixed sleep: under load gnav may not
    // even have spawned git yet, and the pid file may be empty mid-write.
    let pid: i32 = poll(Duration::from_secs(30), || {
        fs::read_to_string(pids.path().join("git.pid"))
            .ok()?
            .trim()
            .parse()
            .ok()
    })
    .expect("fake git never wrote its pid");
    let group = i32::try_from(child.id()).unwrap();
    // SAFETY: signalling the group we created.
    unsafe { libc::kill(-group, libc::SIGINT) };
    let _ = child.wait();
    // Generous deadline for the git process to be gone.
    let still = poll(Duration::from_secs(10), || (!alive(pid)).then_some(())).is_none();
    if still {
        // SAFETY: clean up the stray test process.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!still, "git pid {pid} survived Ctrl-C of gnav");
}
