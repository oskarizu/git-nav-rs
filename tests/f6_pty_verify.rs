//! Real-pty check of fold keys (Left/Right) and Backspace over a mixed tree.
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

const L: &str = "\x1b[D";
const R: &str = "\x1b[C";
const DOWN: &str = "\x1b[B";
const END: &str = "\x1b[F";
const BS: &str = "\x7f";

fn has(raw: &[u8], needle: &str) -> bool {
    String::from_utf8_lossy(raw).contains(needle)
}

#[test]
fn fold_keys_select_expected_paths() {
    let t = TempDir::new().unwrap();
    let root = build_tree(t.path());

    // Left on app folds it; Down skips the hidden children; Enter -> lib.git
    let (o, c, raw) = run(t.path(), &root, &[L, DOWN, "\r"]);
    assert_eq!((name(&o), c), ("lib.git", Some(0)), "{o}");
    assert!(has(&raw, "(+3)"), "no collapsed label");
    assert!(has(&raw, "fold"), "no fold hint in footer");

    // Left, Right: expanded again, selection stays on app
    let (o, c, _) = run(t.path(), &root, &[L, R, "\r"]);
    assert_eq!((name(&o), c), ("app", Some(0)), "{o}");

    // Left, Right, Right: first child (app-det sorts first)
    let (o, c, _) = run(t.path(), &root, &[L, R, R, "\r"]);
    assert_eq!((name(&o), c), ("app-det", Some(0)), "{o}");

    // Right then Down then Left on a child: jumps to the app header
    let (o, c, _) = run(t.path(), &root, &[R, DOWN, L, "\r"]);
    assert_eq!((name(&o), c), ("app", Some(0)), "{o}");

    // Folded app, filter zz shows app-out; Enter -> app-out
    let (o, c, raw) = run(t.path(), &root, &[L, "z", "z", "\r"]);
    assert_eq!((name(&o), c), ("app-out", Some(0)), "{o}");
    assert!(raw.windows(4).any(|w| w == b"\x1b[2m"), "no dimmed header");

    // ... and clearing the filter restores the fold: selection on app header
    let (o, c, _) = run(t.path(), &root, &[L, "z", "z", BS, BS, "\r"]);
    assert_eq!((name(&o), c), ("app", Some(0)), "{o}");

    // Folded app, type det, delete to empty: header "app (+4)" selected
    let (o, c, _) = run(t.path(), &root, &[L, "d", "e", "t", BS, BS, BS, "\r"]);
    assert_eq!((name(&o), c), ("app", Some(0)), "{o}");

    // Backspace keeps the same item when it is still visible
    let (o, c, _) = run(t.path(), &root, &["d", "e", "v", BS, BS, BS, "\r"]);
    assert_eq!((name(&o), c), ("app-det", Some(0)), "{o}");

    // Left/Right on solo are no-ops
    let (o, c, _) = run(t.path(), &root, &[END, L, R, L, "\r"]);
    assert_eq!((name(&o), c), ("solo", Some(0)), "{o}");

    // Left/Right while typing leave the filter alone: "al" still picks app-slash
    let (o, c, _) = run(t.path(), &root, &["a", L, R, "l", "\r"]);
    assert_eq!((name(&o), c), ("app-slash", Some(0)), "{o}");
}

#[test]
fn flat_tree_has_no_fold_hint() {
    let t = TempDir::new().unwrap();
    let root = t.path().join("root");
    for n in ["a", "b"] {
        let d = root.join(n);
        std::fs::create_dir_all(&d).unwrap();
        common::init_repo(&d);
        common::commit_file(&d, "f", "x");
    }
    let solo = root.join("solo");
    std::fs::create_dir_all(&solo).unwrap();
    common::init_repo(&solo);
    common::commit_file(&solo, "f", "x");
    let (o, c, raw) = run(t.path(), &root, &[L, R, "\r"]);
    assert_eq!((name(&o), c), ("a", Some(0)), "{o}");
    assert!(has(&raw, "move"), "footer not drawn");
    assert!(!has(&raw, "fold"), "fold hint on a flat list");
}
