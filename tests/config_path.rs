//! Black-box checks of `git-nav --config-path`. Env is set on the child only.
#![cfg(unix)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

fn config_path(home: &str, xdg: Option<&OsStr>) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_git-nav"));
    cmd.arg("--config-path")
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME");
    if let Some(x) = xdg {
        cmd.env("XDG_CONFIG_HOME", x);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end()
        .to_string()
}

const DEFAULT: &str = "/fake/home/.config/git-nav/config.toml";

#[test]
fn absolute_xdg_is_used() {
    assert_eq!(
        config_path("/fake/home", Some(OsStr::new("/x/cfg"))),
        "/x/cfg/git-nav/config.toml"
    );
}

#[test]
fn empty_xdg_falls_back_to_home() {
    assert_eq!(config_path("/fake/home", Some(OsStr::new(""))), DEFAULT);
}

#[test]
fn relative_xdg_falls_back_to_home() {
    assert_eq!(
        config_path("/fake/home", Some(OsStr::new("rel/dir"))),
        DEFAULT
    );
}

#[test]
fn unset_xdg_falls_back_to_home() {
    assert_eq!(config_path("/fake/home", None), DEFAULT);
}

#[test]
fn non_utf8_absolute_xdg_is_honoured() {
    let xdg = OsStr::from_bytes(b"/x/\xff");
    let out = Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .arg("--config-path")
        .env("HOME", "/fake/home")
        .env("XDG_CONFIG_HOME", xdg)
        .output()
        .unwrap();
    assert!(out.status.success());
    // `--config-path` prints via `Path::display`, which is lossy (U+FFFD);
    // the point here is that the XDG value is honoured, not ignored.
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim_end(),
        "/x/\u{FFFD}/git-nav/config.toml"
    );
}
