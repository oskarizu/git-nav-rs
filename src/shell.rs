//! Shell integration: emits and installs a `gnav` wrapper that captures
//! the path git-nav prints on stdout and `cd`s into it.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MARKER_START: &str = "# >>> git-nav shell integration >>>";
const MARKER_END: &str = "# <<< git-nav shell integration <<<";

pub fn init_snippet(shell: &str) -> String {
    let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("git-nav"));
    init_snippet_for(shell, &exe)
}

/// Build the wrapper snippet for `shell` with `exe` as the quoted executable.
pub fn init_snippet_for(shell: &str, exe: &Path) -> String {
    let fish = shell == "fish";
    let exe = quote_exe(exe, fish);
    match shell {
        "fish" => format!(
            r#"function gnav
    switch "$argv[1]"
        case -h --help -V --version --config-path --init
            {exe} $argv
            return
    end
    set -l dest ({exe} $argv)
    if test -n "$dest"
        cd $dest
    end
end
"#
        ),
        // Works for both bash and zsh.
        _ => format!(
            r#"gnav() {{
  # Informational flags print to stdout for human consumption; running
  # them through the capture-and-cd path below would try to `cd` into
  # the help text. Pass them through directly instead.
  case "$1" in
    -h|--help|-V|--version|--config-path|--init)
      {exe} "$@"
      return
      ;;
  esac
  local dest
  dest="$({exe} "$@")" || return
  [ -n "$dest" ] && cd "$dest"
}}
"#
        ),
    }
}

/// Quote `exe` as a single shell word. POSIX: single quotes with `'` written
/// as `'\''`. fish: single quotes with `\` and `'` backslash-escaped.
///
/// A non-UTF-8 path is converted lossily (invalid bytes become U+FFFD) rather
/// than failing; such an install is unusual and the snippet stays valid.
fn quote_exe(exe: &Path, fish: bool) -> String {
    let raw = exe.to_string_lossy();
    let body = if fish {
        raw.replace('\\', "\\\\").replace('\'', "\\'")
    } else {
        raw.replace('\'', "'\\''")
    };
    format!("'{body}'")
}

/// Idempotently append (or refresh) the wrapper function in the user's rc
/// file. Returns the path of the file that was written.
pub fn install(shell_override: Option<&str>) -> crate::Result<PathBuf> {
    let shell = shell_override
        .map(String::from)
        .or_else(|| {
            env::var("SHELL").ok().and_then(|s| {
                Path::new(&s)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(String::from)
            })
        })
        .unwrap_or_else(|| "bash".into());

    let rc = rc_file_for(&shell)?;
    let snippet = init_snippet(&shell);
    let block = format!("{MARKER_START}\n{snippet}{MARKER_END}");

    install_into(&rc, &block)?;
    Ok(rc)
}

fn with_path(path: &Path, what: &str, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{what} {}: {e}", path.display()))
}

fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    target.with_file_name(name)
}

/// Install `block` into `rc` without ever losing existing content.
///
/// Only a missing file counts as empty; any other read error aborts before
/// anything is written. Symlinks are followed so the link itself survives,
/// the previous content is saved to `<rc>.git-nav.bak`, and the new content
/// replaces the file through an atomic rename.
fn install_into(rc: &Path, block: &str) -> io::Result<()> {
    let target = match fs::symlink_metadata(rc) {
        Ok(m) if m.file_type().is_symlink() => {
            fs::canonicalize(rc).map_err(|e| with_path(rc, "cannot resolve symlink", e))?
        }
        Ok(_) => rc.to_path_buf(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => rc.to_path_buf(),
        Err(e) => return Err(with_path(rc, "cannot stat", e)),
    };

    let existing = match fs::read(&target) {
        Ok(bytes) => Some(String::from_utf8(bytes).map_err(|e| {
            with_path(
                &target,
                "cannot read",
                io::Error::new(io::ErrorKind::InvalidData, e),
            )
        })?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(with_path(&target, "cannot read", e)),
    };

    let updated = replace_or_append(existing.as_deref().unwrap_or(""), block);
    if existing.as_deref() == Some(updated.as_str()) {
        return Ok(()); // already installed: keep the original backup
    }

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| with_path(parent, "cannot create", e))?;
    }

    if let Some(prev) = &existing {
        let bak = sibling(&target, ".git-nav.bak");
        fs::write(&bak, prev).map_err(|e| with_path(&bak, "cannot write backup", e))?;
    }

    let tmp = sibling(&target, ".git-nav.tmp");
    let result = (|| {
        fs::write(&tmp, &updated)?;
        if existing.is_some() {
            fs::set_permissions(&tmp, fs::metadata(&target)?.permissions())?;
        }
        fs::rename(&tmp, &target)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(with_path(&target, "cannot write", e));
    }
    Ok(())
}

fn rc_file_for(shell: &str) -> crate::Result<PathBuf> {
    let home = env::var("HOME")?;
    let path = match shell {
        "zsh" => PathBuf::from(&home).join(".zshrc"),
        "bash" => PathBuf::from(&home).join(".bashrc"),
        "fish" => PathBuf::from(&home).join(".config/fish/config.fish"),
        other => return Err(format!("unsupported shell: {other}").into()),
    };
    Ok(path)
}

/// Byte range of the last marker block, matching markers only when they
/// take up a whole line (trailing whitespace and CR ignored).
fn find_block(text: &str) -> Option<(usize, usize)> {
    let mut start = None;
    let mut end_of_block = None;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let content = line.trim_end_matches('\n');
        let trimmed = content.trim_end();
        if trimmed == MARKER_START {
            start = Some(pos);
            end_of_block = None;
        } else if trimmed == MARKER_END && start.is_some() && end_of_block.is_none() {
            end_of_block = Some(pos + content.len());
        }
        pos += line.len();
    }
    start.zip(end_of_block)
}

fn replace_or_append(existing: &str, block: &str) -> String {
    // Use the last start marker and look for the end only after it, so a
    // lone or out-of-order marker never causes a splice over user text.
    if let Some((start, end)) = find_block(existing) {
        let mut out = String::new();
        out.push_str(existing[..start].trim_end_matches('\n'));
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(block);
        out.push('\n');
        out.push_str(existing[end..].trim_start_matches('\n'));
        return out;
    }
    let mut out = existing.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(block);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_covers_all_shells() {
        assert!(init_snippet("zsh").contains("gnav"));
        assert!(init_snippet("bash").contains("gnav"));
        assert!(init_snippet("fish").contains("function gnav"));
    }

    const WEIRD: &str = "/tmp/it's a $dir/git-nav";
    const WEIRD_BS: &str = "/tmp/it's a \\ $dir/git-nav";

    fn have(shell: &str) -> bool {
        let ok = std::process::Command::new(shell)
            .arg("--version")
            .output()
            .is_ok();
        if !ok {
            eprintln!("skipping {shell} checks: not installed");
        }
        ok
    }

    fn syntax_check(shell: &str, flag: &str, snippet: &str) {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new(shell)
            .arg(flag)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(snippet.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{shell} {flag} failed: {}\n{snippet}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn quote_exe_exact() {
        let p = Path::new(WEIRD);
        assert_eq!(quote_exe(p, false), r"'/tmp/it'\''s a $dir/git-nav'");
        assert_eq!(quote_exe(p, true), r"'/tmp/it\'s a $dir/git-nav'");
        let b = Path::new(WEIRD_BS);
        assert_eq!(quote_exe(b, true), r"'/tmp/it\'s a \\ $dir/git-nav'");
        assert_eq!(quote_exe(b, false), r"'/tmp/it'\''s a \ $dir/git-nav'");
    }

    #[test]
    fn snippet_contains_quoted_exe_and_no_bare_exe() {
        for (shell, fish) in [("bash", false), ("zsh", false), ("fish", true)] {
            let s = init_snippet_for(shell, Path::new(WEIRD));
            let q = quote_exe(Path::new(WEIRD), fish);
            assert!(s.contains(&format!("{q} ")), "{shell}:\n{s}");
            assert!(!s.replace(&q, "").contains("git-nav"), "{shell}:\n{s}");
        }
    }

    #[test]
    fn snippets_pass_syntax_checks() {
        for p in [WEIRD, WEIRD_BS] {
            for (shell, flag) in [("bash", "-n"), ("zsh", "-n"), ("fish", "--no-execute")] {
                if have(shell) {
                    syntax_check(shell, flag, &init_snippet_for(shell, Path::new(p)));
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn snippets_run_the_exact_path() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let tmp = tempfile::tempdir().unwrap();
        // Directory name carries a quote, spaces, `$` and a backslash.
        let dir = tmp.path().join("it's a $HOME \\ dir");
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("git-nav");
        fs::write(&exe, "#!/bin/sh\nprintf 'ran:%s' \"$0\"\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        for shell in ["bash", "zsh", "fish"] {
            if !have(shell) {
                continue;
            }
            let script = format!("{}\ngnav --version\n", init_snippet_for(shell, &exe));
            let out = Command::new(shell).arg("-c").arg(&script).output().unwrap();
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                format!("ran:{}", exe.display()),
                "{shell}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn snippet_passes_informational_flags_through() {
        // Prevents regressions where `gnav --help` would try to `cd`
        // into the help output.
        for shell in ["bash", "zsh", "fish"] {
            let s = init_snippet(shell);
            for flag in ["--help", "--version", "--config-path", "--init"] {
                assert!(
                    s.contains(flag),
                    "{shell} snippet missing passthrough for {flag}:\n{s}"
                );
            }
        }
    }

    #[test]
    fn append_when_missing() {
        let out = replace_or_append("existing content", "BLOCK");
        assert!(out.contains("existing content"));
        assert!(out.trim_end().ends_with("BLOCK"));
    }

    #[test]
    fn append_to_empty_file() {
        let out = replace_or_append("", "BLOCK");
        assert_eq!(out.trim(), "BLOCK");
    }

    #[test]
    fn replace_when_present() {
        let block = format!("{MARKER_START}\nOLD_SNIPPET\n{MARKER_END}");
        let existing = format!("before\n{block}\nafter\n");
        let new = format!("{MARKER_START}\nNEW_SNIPPET\n{MARKER_END}");
        let out = replace_or_append(&existing, &new);
        assert!(out.contains("NEW_SNIPPET"));
        assert!(!out.contains("OLD_SNIPPET"));
        assert!(out.contains("before"));
        assert!(out.contains("after"));
    }

    #[test]
    fn rc_file_maps_correctly() {
        // SAFETY: see config::tests — HOME is only read after we set it.
        unsafe { std::env::set_var("HOME", "/tmp/faux-home") };
        assert!(rc_file_for("zsh").unwrap().ends_with(".zshrc"));
        assert!(rc_file_for("bash").unwrap().ends_with(".bashrc"));
        assert!(
            rc_file_for("fish")
                .unwrap()
                .ends_with(".config/fish/config.fish")
        );
        assert!(rc_file_for("csh").is_err());
    }

    fn block() -> String {
        format!("{MARKER_START}\nSNIP\n{MARKER_END}")
    }

    #[test]
    fn lone_or_reversed_markers_append_without_loss() {
        let text = format!("a\n{MARKER_END}\nb\n{MARKER_START}\nc\n");
        let out = replace_or_append(&text, &block());
        assert!(out.starts_with(text.trim_end()));
        assert_eq!(out.matches("SNIP").count(), 1);
        // A second pass replaces only the fresh block and loses nothing.
        let again = replace_or_append(&out, &block());
        assert_eq!(again, out);
    }

    #[test]
    fn install_creates_missing_rc_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("sub/.zshrc");
        install_into(&rc, &block()).unwrap();
        let first = fs::read(&rc).unwrap();
        assert_eq!(String::from_utf8_lossy(&first).matches("SNIP").count(), 1);
        install_into(&rc, &block()).unwrap();
        assert_eq!(fs::read(&rc).unwrap(), first);
    }

    #[test]
    fn install_writes_backup_of_previous_content() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".bashrc");
        fs::write(&rc, "export A=1\n").unwrap();
        install_into(&rc, &block()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".bashrc.git-nav.bak")).unwrap(),
            "export A=1\n"
        );
        assert!(fs::read_to_string(&rc).unwrap().starts_with("export A=1"));
    }

    #[test]
    fn install_reversed_markers_keeps_text_adds_one_block() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".bashrc");
        let text = format!("x\n{MARKER_END}\ny\n{MARKER_START}\nz\n");
        fs::write(&rc, &text).unwrap();
        install_into(&rc, &block()).unwrap();
        let out = fs::read_to_string(&rc).unwrap();
        assert!(out.starts_with(text.trim_end()));
        assert_eq!(out.matches("SNIP").count(), 1);
    }

    #[test]
    fn install_invalid_utf8_aborts_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".zshrc");
        let bytes = b"export X=\xff\xfe\n".to_vec();
        fs::write(&rc, &bytes).unwrap();
        let err = install_into(&rc, &block()).unwrap_err();
        assert!(err.to_string().contains(".zshrc"));
        assert_eq!(fs::read(&rc).unwrap(), bytes);
        assert!(!dir.path().join(".zshrc.git-nav.bak").exists());
    }

    #[cfg(unix)]
    #[test]
    fn install_unreadable_rc_aborts_untouched() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return; // root ignores file modes
        }
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".zshrc");
        fs::write(&rc, "keep\n").unwrap();
        fs::set_permissions(&rc, fs::Permissions::from_mode(0o000)).unwrap();
        let res = install_into(&rc, &block());
        fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(res.unwrap_err().to_string().contains(".zshrc"));
        assert_eq!(fs::read_to_string(&rc).unwrap(), "keep\n");
        assert_eq!(
            fs::metadata(&rc).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn install_keeps_symlink_and_permissions() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles/zshrc");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "old\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        let link = dir.path().join(".zshrc");
        symlink(&real, &link).unwrap();
        install_into(&link, &block()).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let out = fs::read_to_string(&real).unwrap();
        assert!(out.starts_with("old") && out.contains("SNIP"));
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("dotfiles/zshrc.git-nav.bak")).unwrap(),
            "old\n"
        );
    }

    #[test]
    fn inline_markers_are_not_matched() {
        let text = format!("echo '{MARKER_START}' # n\nkeep me\necho '{MARKER_END}'\nafter\n");
        let out = replace_or_append(&text, &block());
        assert!(out.starts_with(text.trim_end()));
        assert_eq!(out.matches("SNIP").count(), 1);
    }

    #[test]
    fn identical_reinstall_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".bashrc");
        fs::write(&rc, "orig\n").unwrap();
        install_into(&rc, &block()).unwrap();
        install_into(&rc, &block()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".bashrc.git-nav.bak")).unwrap(),
            "orig\n"
        );
    }
}
