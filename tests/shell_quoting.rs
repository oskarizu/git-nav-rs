//! Black-box checks that the exe path in the generated `gnav` function is
//! quoted: nothing is expanded or executed and the path resolves exactly.
//! fish is not exercised here (covered only by string assertions in unit
//! tests); bash and zsh are skipped if not installed.
#![cfg(unix)]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use git_nav::shell::{init_snippet, init_snippet_for};

fn have(shell: &str) -> bool {
    Command::new(shell).arg("--version").output().is_ok()
}

#[test]
fn adversarial_dir_names_are_not_expanded_or_executed() {
    let marker_dir = tempfile::tempdir().unwrap();
    let marker = marker_dir.path().join("pwned");
    let m = "$MK";
    let names: Vec<String> = vec![
        format!("$(touch {m})"),
        format!("`touch {m}`"),
        format!("a;touch {m};b"),
        "line1\nline2".into(),
        "star*".into(),
        "-rf".into(),
        "''".into(),
        "a'''b".into(),
        "'".into(),
        "$HOME ${HOME} \\ \"q\" !x".into(),
        "it's a $dir".into(),
    ];
    for shell in ["bash", "zsh"] {
        if !have(shell) {
            eprintln!("skipping {shell}: not installed");
            continue;
        }
        for name in &names {
            let t = tempfile::tempdir().unwrap();
            let dest = t.path().join("dest");
            fs::create_dir(&dest).unwrap();
            let dir = t.path().join(name);
            fs::create_dir(&dir).unwrap();
            let exe = dir.join("git-nav");
            fs::write(
                &exe,
                "#!/bin/sh\nif [ \"$1\" = --version ]; then printf 'ran:%s' \"$0\"; else printf '%s' \"$GN_DEST\"; fi\n",
            )
            .unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            let snip = init_snippet_for(shell, &exe).unwrap();

            // Syntax check.
            let n = Command::new(shell)
                .arg("-n")
                .arg("-c")
                .arg(&snip)
                .output()
                .unwrap();
            assert!(n.status.success(), "{shell} -n {name:?}: {n:?}");

            let script = format!("{snip}\ngnav --version\ngnav go\nprintf '|%s' \"$(pwd -P)\"\n");
            let out = Command::new(shell)
                .arg("-c")
                .arg(&script)
                .env("GN_DEST", &dest)
                .env("MK", &marker)
                .output()
                .unwrap();
            let got = String::from_utf8_lossy(&out.stdout).to_string();
            let want = format!(
                "ran:{}|{}",
                exe.display(),
                fs::canonicalize(&dest).unwrap().display()
            );
            assert_eq!(
                got,
                want,
                "{shell} {name:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(!marker.exists(), "{shell} executed code for {name:?}");
        }
    }
}

#[test]
fn destination_with_newline_round_trips() {
    let t = tempfile::tempdir().unwrap();
    let dest = t.path().join("one\ntwo");
    fs::create_dir(&dest).unwrap();
    let exe = t.path().join("git-nav");
    fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$GN_DEST\"\n").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    let failing = t.path().join("fail-nav");
    fs::write(&failing, "#!/bin/sh\nprintf '%s\\n' \"$GN_DEST\"\nexit 3\n").unwrap();
    fs::set_permissions(&failing, fs::Permissions::from_mode(0o755)).unwrap();
    let want = fs::canonicalize(&dest).unwrap();
    for shell in ["bash", "zsh", "fish"] {
        if !have(shell) {
            eprintln!("skipping {shell}: not installed");
            continue;
        }
        let pwd = if shell == "fish" {
            "(pwd -P | string collect)"
        } else {
            "\"$(pwd -P)\""
        };
        let run = |exe: &Path| {
            let script = format!(
                "{}\ngnav go\nprintf '|%s' {pwd}\n",
                init_snippet_for(shell, exe).unwrap()
            );
            let out = Command::new(shell)
                .arg("-c")
                .arg(&script)
                .current_dir(t.path())
                .env("GN_DEST", &dest)
                .output()
                .unwrap();
            (
                String::from_utf8_lossy(&out.stdout).to_string(),
                String::from_utf8_lossy(&out.stderr).to_string(),
            )
        };
        let (got, err) = run(&exe);
        assert_eq!(got, format!("|{}", want.display()), "{shell}: {err}");
        // A failing git-nav must not cd.
        let (got, err) = run(&failing);
        let start = fs::canonicalize(t.path()).unwrap();
        assert_eq!(got, format!("|{}", start.display()), "{shell}: {err}");
    }
}

#[test]
fn leading_dash_command_word_resolves_exactly() {
    for shell in ["bash", "zsh"] {
        if !have(shell) {
            continue;
        }
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("-git-nav");
        fs::write(&exe, "#!/bin/sh\nprintf 'ran:%s' \"$0\"\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let snip = init_snippet_for(shell, Path::new("-git-nav")).unwrap();
        let out = Command::new(shell)
            .arg("-c")
            .arg(format!("{snip}\ngnav --version\n"))
            .env("PATH", format!("{}:/usr/bin:/bin", t.path().display()))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("ran:{}", exe.display()),
            "{shell}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn non_utf8_exe_path_does_not_panic() {
    let p = Path::new(OsStr::from_bytes(b"/opt/\xff\xfe/git-nav"));
    for shell in ["bash", "zsh", "fish"] {
        let s = init_snippet_for(shell, p).unwrap();
        assert!(
            s.contains("'/opt/\u{FFFD}\u{FFFD}/git-nav'"),
            "{shell}:\n{s}"
        );
    }
}

#[test]
fn unknown_shell_is_rejected_and_known_shells_work() {
    let p = Path::new("/x/git-nav");
    let e = init_snippet_for("nushell", p).unwrap_err().to_string();
    assert_eq!(e, "unsupported shell: nushell (supported: bash, zsh, fish)");
    assert!(init_snippet("nushell").is_err());
    assert_eq!(
        init_snippet_for("zsh", p).unwrap(),
        init_snippet_for("bash", p).unwrap()
    );
    assert!(init_snippet("bash").unwrap().contains("gnav() {"));
    assert!(init_snippet("bash").unwrap().contains("\"$@\""));
}

#[test]
fn install_replaces_old_unquoted_block_once_with_backup() {
    const S: &str = "# >>> git-nav shell integration >>>";
    const E: &str = "# <<< git-nav shell integration <<<";
    let exe = env!("CARGO_BIN_EXE_git-nav");
    let t = tempfile::tempdir().unwrap();
    let rc = t.path().join(".bashrc");
    let old = format!(
        "export A=1\n\n{S}\ngnav() {{\n  local dest\n  dest=\"$({exe} \"$@\")\" || return\n  [ -n \"$dest\" ] && cd \"$dest\"\n}}\n{E}\n\nexport B=2\n"
    );
    fs::write(&rc, &old).unwrap();
    let o = Command::new(exe)
        .arg("--install-shell")
        .env("HOME", t.path())
        .env("SHELL", "/bin/bash")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    let new = fs::read_to_string(&rc).unwrap();
    assert_eq!(new.matches(S).count(), 1);
    assert_eq!(new.matches(E).count(), 1);
    assert!(new.contains(&format!("'{exe}' \"$@\"")), "{new}");
    assert!(!new.contains(&format!("$({exe} ")), "{new}");
    assert!(new.contains("export A=1") && new.contains("export B=2"));
    assert_eq!(
        fs::read_to_string(t.path().join(".bashrc.git-nav.bak")).unwrap(),
        old
    );
    // Idempotent afterwards.
    let o = Command::new(exe)
        .arg("--install-shell")
        .env("HOME", t.path())
        .env("SHELL", "/bin/bash")
        .output()
        .unwrap();
    assert!(o.status.success());
    assert_eq!(fs::read_to_string(&rc).unwrap(), new);
}
