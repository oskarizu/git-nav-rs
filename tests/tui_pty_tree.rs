//! Real-pty check that the inline picker is sized by rows (headers plus
//! worktrees), not by groups, and draws the tree prefixes.
#![cfg(unix)]

mod common;

use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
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

#[test]
fn picker_is_sized_by_rows_and_draws_tree_prefixes() {
    let t = TempDir::new().unwrap();
    let root = t.path().join("root");
    let main = root.join("proj");
    std::fs::create_dir_all(&main).unwrap();
    common::init_repo(&main);
    common::commit_file(&main, "f", "x");
    for i in 1..=9 {
        common::worktree_add(&main, &root.join(format!("wt-{i:02}")), &format!("b{i:02}"));
    }
    let home = t.path().join("home");
    let cfg_dir = home.join("xdg/git-nav");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("config.toml"),
        format!("root = {:?}\nmax_depth = 3\n", root.to_str().unwrap()),
    )
    .unwrap();

    let (master, slave) = open_pty(40, 100);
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
    let mut writer = std::fs::File::from(master);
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

    let want = "wt-09";
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = false;
    while Instant::now() < deadline {
        if String::from_utf8_lossy(&buf.lock().unwrap()).contains(want) {
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    let _ = child.kill();
    let _ = child.wait();
    assert!(seen, "10th row never drawn (picker too short?):\n{text}");
    assert!(text.contains("\u{251c}\u{2500}"), "{text}");
    assert!(text.contains("\u{2514}\u{2500}"), "{text}");
}
