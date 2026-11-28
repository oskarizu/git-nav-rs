//! Black-box checks of `git-nav --install-shell` against a fake HOME.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output};

const S: &str = "# >>> git-nav shell integration >>>";
const E: &str = "# <<< git-nav shell integration <<<";

fn run(home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .arg("--install-shell")
        .env("HOME", home)
        .env("SHELL", "/bin/bash")
        .output()
        .unwrap()
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn count(h: &str, n: &str) -> usize {
    h.matches(n).count()
}

#[test]
fn missing_rc_created_and_idempotent() {
    let t = tempfile::tempdir().unwrap();
    assert!(run(t.path()).status.success());
    let a = fs::read(t.path().join(".bashrc")).unwrap();
    let s = String::from_utf8(a.clone()).unwrap();
    assert_eq!(count(&s, S), 1);
    assert_eq!(count(&s, E), 1);
    assert!(run(t.path()).status.success());
    assert_eq!(fs::read(t.path().join(".bashrc")).unwrap(), a);
}

#[test]
fn invalid_utf8_aborts_untouched_and_names_file() {
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    let bytes = b"export X=\xff\xfe\n".to_vec();
    fs::write(&rc, &bytes).unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o640)).unwrap();
    let o = run(t.path());
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains(".bashrc"));
    assert_eq!(fs::read(&rc).unwrap(), bytes);
    assert_eq!(mode(&rc), 0o640);
    let names: Vec<_> = fs::read_dir(t.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "stray files: {names:?}");
}

#[test]
fn mode_000_aborts_untouched() {
    // SAFETY: `geteuid` takes no arguments and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, "keep\n").unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o000)).unwrap();
    let o = run(t.path());
    assert_eq!(mode(&rc), 0o000);
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains(".bashrc"));
    assert_eq!(fs::read_to_string(&rc).unwrap(), "keep\n");
    assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1);
}

#[test]
fn mode_0600_preserved_and_backup_exact() {
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, "export A=1").unwrap(); // no trailing newline
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(run(t.path()).status.success());
    assert_eq!(mode(&rc), 0o600);
    assert_eq!(
        fs::read(t.path().join(".bashrc.git-nav.bak")).unwrap(),
        b"export A=1"
    );
    let s = fs::read_to_string(&rc).unwrap();
    assert!(s.starts_with("export A=1\n\n"));
    assert!(!t.path().join(".bashrc.git-nav.tmp").exists());
}

#[test]
fn symlink_stays_symlink_target_gets_block() {
    let t = tempfile::tempdir().unwrap();
    let real = t.path().join("dot/bashrc");
    fs::create_dir(t.path().join("dot")).unwrap();
    fs::write(&real, "old\n").unwrap();
    symlink(&real, t.path().join(".bashrc")).unwrap();
    assert!(run(t.path()).status.success());
    assert!(
        fs::symlink_metadata(t.path().join(".bashrc"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(count(&fs::read_to_string(&real).unwrap(), S), 1);
    assert_eq!(
        fs::read(t.path().join("dot/bashrc.git-nav.bak")).unwrap(),
        b"old\n"
    );
    assert!(!t.path().join(".bashrc.git-nav.bak").exists());
}

#[test]
fn relative_symlink_works() {
    let t = tempfile::tempdir().unwrap();
    fs::create_dir(t.path().join("dot")).unwrap();
    fs::write(t.path().join("dot/bashrc"), "old\n").unwrap();
    symlink("dot/bashrc", t.path().join(".bashrc")).unwrap();
    assert!(run(t.path()).status.success());
    assert!(
        fs::symlink_metadata(t.path().join(".bashrc"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        count(&fs::read_to_string(t.path().join("dot/bashrc")).unwrap(), S),
        1
    );
}

#[test]
fn dangling_symlink_errors_and_writes_nothing() {
    let t = tempfile::tempdir().unwrap();
    symlink(t.path().join("nowhere"), t.path().join(".bashrc")).unwrap();
    let o = run(t.path());
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains(".bashrc"));
    assert!(!t.path().join("nowhere").exists());
    assert!(
        fs::symlink_metadata(t.path().join(".bashrc"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1);
}

#[test]
fn readonly_dir_leaves_original_and_no_tmp() {
    // SAFETY: `geteuid` takes no arguments and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, "keep\n").unwrap();
    fs::set_permissions(t.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let o = run(t.path());
    let tmp_exists = t.path().join(".bashrc.git-nav.tmp").exists();
    let n = fs::read_dir(t.path()).unwrap().count();
    fs::set_permissions(t.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!o.status.success());
    assert!(!tmp_exists);
    assert_eq!(n, 1);
    assert_eq!(fs::read_to_string(&rc).unwrap(), "keep\n");
}

#[test]
fn leftover_tmp_is_overwritten() {
    let t = tempfile::tempdir().unwrap();
    fs::write(t.path().join(".bashrc"), "keep\n").unwrap();
    fs::write(t.path().join(".bashrc.git-nav.tmp"), "garbage").unwrap();
    assert!(run(t.path()).status.success());
    assert!(!t.path().join(".bashrc.git-nav.tmp").exists());
    assert!(
        fs::read_to_string(t.path().join(".bashrc"))
            .unwrap()
            .starts_with("keep\n")
    );
}

#[test]
fn second_identical_install_keeps_original_backup_and_rc_untouched() {
    use std::os::unix::fs::MetadataExt;
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, "orig\n").unwrap();
    run(t.path());
    let m = fs::metadata(&rc).unwrap();
    run(t.path());
    let bak = fs::read_to_string(t.path().join(".bashrc.git-nav.bak")).unwrap();
    assert_eq!(bak, "orig\n");
    let m2 = fs::metadata(&rc).unwrap();
    assert_eq!(m.ino(), m2.ino());
    assert_eq!(m.mtime_nsec(), m2.mtime_nsec());
}

/// Run install over `input`, assert every non-marker original line survives.
fn adversarial(input: &str) -> String {
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, input).unwrap();
    assert!(run(t.path()).status.success(), "input {input:?}");
    let out = fs::read_to_string(&rc).unwrap();
    for line in input.lines() {
        let l = line.trim();
        if l.is_empty() || l == S || l == E || l.contains("PLACEHOLDER-OLD") {
            continue;
        }
        assert!(
            out.contains(l),
            "lost line {l:?} from {input:?}\n--- out ---\n{out}"
        );
    }
    // idempotent on second run
    assert!(run(t.path()).status.success());
    let again = fs::read_to_string(&rc).unwrap();
    assert_eq!(again, out, "not idempotent for {input:?}");
    out
}

#[test]
fn adv_lone_start() {
    let out = adversarial(&format!("a\n{S}\nb\n"));
    assert!(out.contains("b\n"));
}

#[test]
fn adv_lone_end() {
    adversarial(&format!("a\n{E}\nb\n"));
}

#[test]
fn adv_reversed() {
    adversarial(&format!("a\n{E}\nb\n{S}\nc\n"));
}

#[test]
fn adv_start_end_start() {
    // Last start has no end after it; the earlier complete block must survive intact.
    let input = format!("a\n{S}\nold1\n{E}\nmid\n{S}\ntail\n");
    let out = adversarial(&input);
    assert!(out.contains("old1"), "complete earlier block lost: {out}");
    assert!(out.contains("tail"));
}

#[test]
fn adv_two_complete_blocks() {
    let input = format!("a\n{S}\nOLDONE\n{E}\nmid\n{S}\nOLDTWO\n{E}\nz\n");
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, &input).unwrap();
    assert!(run(t.path()).status.success());
    let out = fs::read_to_string(&rc).unwrap();
    assert!(
        out.contains("OLDONE"),
        "first block text kept (not ours to drop silently): {out}"
    );
    assert!(!out.contains("OLDTWO"));
    assert!(out.contains("mid") && out.contains("\nz"));
}

#[test]
fn adv_markers_inline_in_other_text() {
    let input = format!("echo '{S}' # note\nkeep me\necho '{E}'\nafter\n");
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, &input).unwrap();
    assert!(run(t.path()).status.success());
    let out = fs::read_to_string(&rc).unwrap();
    // Report-only probe: print what happened.
    eprintln!("INLINE OUT:\n{out}");
    assert!(out.contains("after"));
    assert!(out.contains("echo '"), "text before start marker lost");
    assert!(
        out.contains("keep me"),
        "user line between inline markers was spliced away (still in .bak)"
    );
}

#[test]
fn adv_crlf() {
    let input = format!("a\r\n{S}\r\nOLD-BLOCK-BODY\r\n{E}\r\nz\r\n");
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, &input).unwrap();
    assert!(run(t.path()).status.success());
    let out = fs::read_to_string(&rc).unwrap();
    eprintln!("CRLF OUT: {out:?}");
    assert!(out.starts_with('a'));
    assert!(out.contains('z'));
    assert_eq!(count(&out, S), 1);
    assert!(!out.contains("OLD-BLOCK-BODY"));
}

#[test]
fn adv_no_trailing_newline_after_block() {
    let input = format!("a\n{S}\nPLACEHOLDER-OLD\n{E}");
    let out = adversarial(&input);
    assert_eq!(count(&out, S), 1);
}

#[test]
fn changed_block_is_replaced_and_backed_up() {
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    let old = format!("pre\n\n{S}\nOLD-SNIPPET\n{E}\npost\n");
    fs::write(&rc, &old).unwrap();
    assert!(run(t.path()).status.success());
    let out = fs::read_to_string(&rc).unwrap();
    assert!(!out.contains("OLD-SNIPPET"));
    assert_eq!(count(&out, S), 1);
    assert!(out.starts_with("pre\n") && out.contains("post"));
    assert_eq!(
        fs::read_to_string(t.path().join(".bashrc.git-nav.bak")).unwrap(),
        old
    );
    assert!(!t.path().join(".bashrc.git-nav.tmp").exists());
}

#[test]
fn noop_path_still_errors_on_invalid_utf8_with_installed_block() {
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    assert!(run(t.path()).status.success());
    let mut bytes = fs::read(&rc).unwrap();
    bytes.extend_from_slice(b"\xff\xfe\n");
    fs::write(&rc, &bytes).unwrap();
    let o = run(t.path());
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains(".bashrc"));
    assert_eq!(fs::read(&rc).unwrap(), bytes);
}

#[test]
fn noop_path_still_errors_on_unreadable_with_installed_block() {
    // SAFETY: `geteuid` takes no arguments and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    assert!(run(t.path()).status.success());
    let before = fs::read(&rc).unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o000)).unwrap();
    let o = run(t.path());
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains(".bashrc"));
    assert_eq!(fs::read(&rc).unwrap(), before);
}

#[test]
fn crlf_block_replaced_without_loss_and_idempotent() {
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    fs::write(&rc, format!("a\r\n{S}\r\nold\r\n{E}\r\nz\r\n")).unwrap();
    assert!(run(t.path()).status.success());
    let first = fs::read(&rc).unwrap();
    assert!(run(t.path()).status.success());
    assert_eq!(fs::read(&rc).unwrap(), first);
}

fn rc_with(t: &Path, m: u32) -> std::path::PathBuf {
    let rc = t.join(".bashrc");
    fs::write(&rc, "export SECRET=1\n").unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(m)).unwrap();
    rc
}

#[test]
fn backup_mode_follows_rc_0600_and_0640() {
    for m in [0o600, 0o640] {
        let t = tempfile::tempdir().unwrap();
        let rc = rc_with(t.path(), m);
        assert!(run(t.path()).status.success());
        assert_eq!(mode(&rc), m);
        assert_eq!(mode(&t.path().join(".bashrc.git-nav.bak")), m);
    }
}

#[test]
fn setuid_sticky_bits_not_copied() {
    let t = tempfile::tempdir().unwrap();
    let rc = rc_with(t.path(), 0o600);
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o4600)).unwrap();
    assert!(run(t.path()).status.success());
    let full = fs::metadata(t.path().join(".bashrc.git-nav.bak"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(full & 0o7000, 0);
    assert_eq!(full & 0o777, 0o600);
}

#[test]
fn tmp_symlink_is_not_written_through() {
    let t = tempfile::tempdir().unwrap();
    let rc = rc_with(t.path(), 0o600);
    let victim = t.path().join("victim");
    fs::write(&victim, "victim\n").unwrap();
    fs::set_permissions(&victim, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&victim, t.path().join(".bashrc.git-nav.tmp")).unwrap();
    assert!(run(t.path()).status.success());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "victim\n");
    assert_eq!(mode(&victim), 0o644);
    assert!(fs::read_to_string(&rc).unwrap().contains(S));
}

// A planted .git-nav.bak symlink is replaced, never written through.
#[test]
fn bak_symlink_is_not_written_through() {
    let t = tempfile::tempdir().unwrap();
    rc_with(t.path(), 0o600);
    let victim = t.path().join("victim");
    fs::write(&victim, "victim\n").unwrap();
    fs::set_permissions(&victim, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&victim, t.path().join(".bashrc.git-nav.bak")).unwrap();
    let _ = run(t.path());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "victim\n");
    assert_eq!(mode(&victim), 0o644);
}

#[test]
fn identical_reinstall_writes_nothing() {
    let t = tempfile::tempdir().unwrap();
    rc_with(t.path(), 0o600);
    assert!(run(t.path()).status.success());
    let bak = t.path().join(".bashrc.git-nav.bak");
    fs::remove_file(&bak).unwrap();
    assert!(run(t.path()).status.success());
    assert!(!bak.exists());
}

fn names(d: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn directory_at_bak_path_aborts_untouched() {
    let t = tempfile::tempdir().unwrap();
    let rc = rc_with(t.path(), 0o600);
    fs::create_dir(t.path().join(".bashrc.git-nav.bak")).unwrap();
    let o = run(t.path());
    assert!(!o.status.success());
    assert_eq!(fs::read_to_string(&rc).unwrap(), "export SECRET=1\n");
    assert_eq!(mode(&rc), 0o600);
    assert_eq!(names(t.path()), [".bashrc", ".bashrc.git-nav.bak"]);
    assert_eq!(
        fs::read_dir(t.path().join(".bashrc.git-nav.bak"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn directory_at_tmp_path_aborts_untouched() {
    let t = tempfile::tempdir().unwrap();
    let rc = rc_with(t.path(), 0o600);
    fs::create_dir(t.path().join(".bashrc.git-nav.tmp")).unwrap();
    let o = run(t.path());
    assert!(!o.status.success());
    assert_eq!(fs::read_to_string(&rc).unwrap(), "export SECRET=1\n");
    assert_eq!(mode(&rc), 0o600);
    assert_eq!(
        fs::read_dir(t.path().join(".bashrc.git-nav.tmp"))
            .unwrap()
            .count(),
        0
    );
    eprintln!("entries: {:?}", names(t.path()));
    assert!(names(t.path()).iter().all(|n| n != "victim"));
}

#[test]
fn dangling_bak_symlink_creates_nothing_at_target() {
    let t = tempfile::tempdir().unwrap();
    rc_with(t.path(), 0o600);
    let ghost = t.path().join("ghost");
    symlink(&ghost, t.path().join(".bashrc.git-nav.bak")).unwrap();
    assert!(run(t.path()).status.success());
    assert!(!ghost.exists());
    assert!(fs::symlink_metadata(&ghost).is_err());
}

#[test]
fn readonly_dir_0500_with_0600_rc_errors_cleanly() {
    // SAFETY: `geteuid` takes no arguments and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let rc = rc_with(t.path(), 0o600);
    fs::set_permissions(t.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let o = run(t.path());
    let n = names(t.path());
    fs::set_permissions(t.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!o.status.success());
    assert_eq!(n, [".bashrc"]);
    assert_eq!(fs::read_to_string(&rc).unwrap(), "export SECRET=1\n");
}

fn run_with_shell(home: &Path, shell: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .arg("--install-shell")
        .env("HOME", home)
        .env("SHELL", shell)
        .output()
        .unwrap()
}

#[test]
fn unsupported_or_miscased_shell_errors_before_any_file_io() {
    for sh in ["/bin/tcsh", "/bin/ZSH"] {
        let t = tempfile::tempdir().unwrap();
        let o = run_with_shell(t.path(), sh);
        assert_eq!(o.status.code(), Some(1), "{sh}");
        let name = sh.rsplit('/').next().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stderr).trim(),
            format!("git-nav: unsupported shell: {name} (supported: bash, zsh, fish)")
        );
        assert!(o.stdout.is_empty(), "{sh}");
        assert_eq!(
            fs::read_dir(t.path()).unwrap().count(),
            0,
            "{sh}: HOME touched"
        );
    }
}

#[test]
fn wrapper_passes_init_error_through_without_cd() {
    let script = format!(
        "eval \"$('{exe}' --init bash)\"\ncd /usr\ngnav --init csh\nr=$?\necho \"ret=$r pwd=$PWD\"\n",
        exe = env!("CARGO_BIN_EXE_git-nav")
    );
    let o = Command::new("bash").arg("-c").arg(script).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "ret=1 pwd=/usr\n");
    assert!(
        String::from_utf8_lossy(&o.stderr)
            .contains("unsupported shell: csh (supported: bash, zsh, fish)")
    );
}
