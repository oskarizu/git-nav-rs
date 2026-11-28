//! Direct tests of `git_nav::run_with`, bypassing the binary.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

fn argv(rest: &[&[u8]]) -> Vec<OsString> {
    std::iter::once(OsString::from("git-nav"))
        .chain(rest.iter().map(|b| OsString::from_vec(b.to_vec())))
        .collect()
}

#[test]
fn unknown_argument_is_an_error() {
    let e = git_nav::run_with(argv(&[b"--bogus"])).unwrap_err();
    assert_eq!(format!("{e:#}"), "unknown argument: --bogus");
}

#[test]
fn non_utf8_unknown_argument_is_an_error_not_a_panic() {
    let e = git_nav::run_with(argv(&[b"--b\xffd"])).unwrap_err();
    assert!(format!("{e:#}").starts_with("unknown argument: --b"));
}

#[test]
fn depth_with_invalid_bytes_is_an_error() {
    let e = git_nav::run_with(argv(&[b"--depth", b"\xff"])).unwrap_err();
    assert!(format!("{e:#}").starts_with("--depth expects a number, got "));
}

#[test]
fn missing_values_are_errors() {
    let e = git_nav::run_with(argv(&[b"--root"])).unwrap_err();
    assert_eq!(format!("{e:#}"), "--root needs a value");
    let e = git_nav::run_with(argv(&[b"--depth"])).unwrap_err();
    assert_eq!(format!("{e:#}"), "--depth needs a value");
}

#[test]
fn version_succeeds() {
    assert!(git_nav::run_with(argv(&[b"--version"])).is_ok());
}
