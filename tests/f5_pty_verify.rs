//! Real-pty check of the tree-aware filter over a mixed tree (main with
//! worktrees incl. detached, slash and outside-root; bare with two; solo).
#![cfg(unix)]

mod common;

use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;

fn open_pty(rows: u16, cols: u16) -> (OwnedFd, OwnedFd) {
    let (mut m, mut s) = (-1, -1);
    let mut ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: valid out-pointers; the winsize is only read.
    let rc = unsafe {
        libc::openpty(
            &raw mut m,
            &raw mut s,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            (&raw mut ws).cast(),
        )
    };
    assert_eq!(rc, 0, "openpty failed");
    // SAFETY: openpty returned two fresh descriptors that we now own.
    unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) }
}

fn build_tree(t: &Path) -> std::path::PathBuf {
    let root = t.join("root");
    let app = root.join("app");
    std::fs::create_dir_all(&app).unwrap();
    common::init_repo(&app);
    common::commit_file(&app, "f", "x");
    common::worktree_add(&app, &root.join("app-slash"), "feat/slash");
    common::git(
        &app,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            root.join("app-det").to_str().unwrap(),
        ],
    );
    common::worktree_add(&app, &t.join("outside/app-out"), "zz");
    let bare = root.join("lib.git");
    common::git(
        &root,
        &[
            "clone",
            "-q",
            "--bare",
            app.to_str().unwrap(),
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
            "dev",
            root.join("lib-dev").to_str().unwrap(),
        ],
    );
    common::git(
        &bare,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "rel",
            root.join("lib-rel").to_str().unwrap(),
        ],
    );
    let solo = root.join("solo");
    std::fs::create_dir_all(&solo).unwrap();
    common::init_repo(&solo);
    common::commit_file(&solo, "f", "x");
    root
}

/// Returns (stdout, exit code, raw pty bytes).
fn run(t: &Path, root: &Path, keys: &[&str]) -> (String, Option<i32>, Vec<u8>) {
    let home = t.join("home");
    let cfg_dir = home.join("xdg/git-nav");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("config.toml"),
        format!("root = {:?}\nmax_depth = 3\n", root.to_str().unwrap()),
    )
    .unwrap();
    let (master, slave) = open_pty(40, 110);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_git-nav"));
    cmd.args(["--root", root.to_str().unwrap()])
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave))
        .stdout(Stdio::piped());
    // SAFETY: only async-signal-safe libc calls between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            // TIOCSCTTY is c_uint on macOS but c_ulong (the ioctl request type)
            // on Linux, so the conversion is needed on one platform only.
            #[allow(clippy::useless_conversion)]
            libc::ioctl(0, libc::TIOCSCTTY.into(), 0);
            Ok(())
        });
    }
    let mut child = cmd.spawn().unwrap();
    drop(cmd);
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut reader = std::fs::File::from(master.try_clone().unwrap());
    let mut writer = std::fs::File::from(master.try_clone().unwrap());
    let b2 = Arc::clone(&buf);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = reader.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let mut g = b2.lock().unwrap();
            let before = g.len();
            g.extend_from_slice(&chunk[..n]);
            let q = g[before.saturating_sub(3)..]
                .windows(4)
                .filter(|w| *w == b"\x1b[6n")
                .count();
            drop(g);
            for _ in 0..q {
                let _ = writer.write_all(b"\x1b[40;1R");
            }
        }
    });
    let mut tty_in = std::fs::File::from(master);
    let wait_for = |needle: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if String::from_utf8_lossy(&buf.lock().unwrap()).contains(needle) {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        panic!("never saw {needle:?}");
    };
    wait_for("solo");
    for k in keys {
        tty_in.write_all(k.as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(150));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s.code();
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    let raw = buf.lock().unwrap().clone();
    (out, status, raw)
}

fn name(out: &str) -> &str {
    Path::new(out.trim()).file_name().unwrap().to_str().unwrap()
}

#[test]
fn filter_over_mixed_tree_selects_expected_paths() {
    let t = TempDir::new().unwrap();
    let root = build_tree(t.path());
    let up = "\x1b[A";

    let (o, c, _) = run(t.path(), &root, &["s", "l", "a", "s", "h", "\r"]);
    assert_eq!((name(&o), c), ("app-slash", Some(0)), "{o}");

    let (o, c, _) = run(t.path(), &root, &["d", "e", "v", "\r"]);
    assert_eq!((name(&o), c), ("lib-dev", Some(0)), "{o}");

    // dimmed header + child; Enter picks the child
    let (o, c, raw) = run(t.path(), &root, &["z", "z", "\r"]);
    assert_eq!((name(&o), c), ("app-out", Some(0)), "{o}");
    assert!(
        raw.windows(4).any(|w| w == b"\x1b[2m"),
        "no SGR 2 for the dimmed header"
    );

    // Up moves onto the dimmed context header; Enter goes to its main
    let (o, c, _) = run(t.path(), &root, &["z", "z", up, "\r"]);
    assert_eq!((name(&o), c), ("app", Some(0)), "{o}");

    // header match: first row is the header itself
    let (o, c, _) = run(t.path(), &root, &["l", "i", "b", "\r"]);
    assert_eq!(name(&o), "lib.git", "{o}");
    assert_eq!(c, Some(0));

    // no matches: Enter does nothing, Esc exits cleanly with no path
    let (o, c, _) = run(t.path(), &root, &["q", "q", "q", "\r", "\x1b"]);
    assert_eq!((o.as_str(), c), ("", Some(0)));
}
