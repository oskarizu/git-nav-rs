//! Shell integration: emits and installs a `gnav` wrapper that captures
//! the path git-nav prints on stdout and `cd`s into it.

use anyhow::Context;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MARKER_START: &str = "# >>> git-nav shell integration >>>";
const MARKER_END: &str = "# <<< git-nav shell integration <<<";

/// Shells with a wrapper snippet and an rc file. Matching is exact and
/// case-sensitive (`ZSH` is rejected).
fn validate_shell(shell: &str) -> crate::Result<()> {
    match shell {
        "bash" | "zsh" | "fish" => Ok(()),
        other => Err(anyhow::anyhow!(
            "unsupported shell: {other} (supported: bash, zsh, fish)"
        )),
    }
}

pub fn init_snippet(shell: &str) -> crate::Result<String> {
    let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("git-nav"));
    let word = exe_word(shell == "fish", &exe, env::var_os("PATH").as_deref());
    snippet_with_word(shell, &word)
}

/// Build the wrapper snippet for `shell` with `exe` as the quoted executable.
pub fn init_snippet_for(shell: &str, exe: &Path) -> crate::Result<String> {
    validate_shell(shell)?;
    snippet_with_word(shell, &quote_exe(exe, shell == "fish"))
}

/// The command word the snippet runs: `command git-nav` when the first
/// executable `git-nav` on `path_env` is the same file as `exe` (so the
/// wrapper survives the binary moving, e.g. `brew upgrade`), otherwise the
/// quoted absolute `exe`. `command` bypasses an alias or function of the
/// same name.
///
/// `PATH` is walked in order. The shell searches an empty or relative entry
/// (such as `.`) relative to the current directory at run time, so if one
/// appears before the first absolute directory holding an executable
/// `git-nav`, a `git-nav` in the current directory could take over and the
/// absolute path is kept. Such entries after the hit are harmless. Any
/// canonicalize failure also falls back to the absolute path.
fn exe_word(fish: bool, exe: &Path, path_env: Option<&OsStr>) -> String {
    let absolute = || quote_exe(exe, fish);
    let Some(path_env) = path_env else {
        return absolute();
    };
    let mut first = None;
    for dir in env::split_paths(path_env) {
        if !dir.is_absolute() {
            return absolute();
        }
        let candidate = dir.join("git-nav");
        if is_executable_file(&candidate) {
            first = Some(candidate);
            break;
        }
    }
    let same = first
        .and_then(|hit| Some((fs::canonicalize(hit).ok()?, fs::canonicalize(exe).ok()?)))
        .is_some_and(|(a, b)| a == b);
    if same {
        "command git-nav".to_string()
    } else {
        absolute()
    }
}

#[cfg(unix)]
fn is_executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file())
}

fn snippet_with_word(shell: &str, exe: &str) -> crate::Result<String> {
    validate_shell(shell)?;
    Ok(match shell {
        "fish" => format!(
            r#"function gnav
    switch "$argv[1]"
        case -h --help -V --version --config-path --init
            {exe} $argv
            return
    end
    # fish splits substitution output on newlines; rejoin so a path that
    # contains one stays a single word (`string collect` stops the outer
    # substitution splitting it again). `set` keeps the command's status.
    set -l out ({exe} $argv)
    set -l st $status
    if test $st -ne 0
        return $st
    end
    set -l dest (string join -- \n $out | string collect)
    if test -n "$dest"
        cd "$dest"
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
    })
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

    validate_shell(&shell)?;
    let rc = rc_file_from_env(&shell)?;
    let snippet = init_snippet(&shell)?;
    let block = format!("{MARKER_START}\n{snippet}{MARKER_END}");

    install_into(&rc, &block)?;
    Ok(rc)
}

fn with_path(path: &Path, what: &str, e: &io::Error) -> io::Error {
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
            fs::canonicalize(rc).map_err(|e| with_path(rc, "cannot resolve symlink", &e))?
        }
        Ok(_) => rc.to_path_buf(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => rc.to_path_buf(),
        Err(e) => return Err(with_path(rc, "cannot stat", &e)),
    };

    let existing = match fs::read(&target) {
        Ok(bytes) => Some(String::from_utf8(bytes).map_err(|e| {
            with_path(
                &target,
                "cannot read",
                &io::Error::new(io::ErrorKind::InvalidData, e),
            )
        })?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(with_path(&target, "cannot read", &e)),
    };

    let updated = replace_or_append(existing.as_deref().unwrap_or(""), block);
    if existing.as_deref() == Some(updated.as_str()) {
        return Ok(()); // already installed: keep the original backup
    }

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| with_path(parent, "cannot create", &e))?;
    }

    // Backup and temp file get the rc's own permission bits from the start, so
    // a 0600 rc never leaves a more readable copy behind. A brand-new rc gets
    // 0644, matching what shells create for ordinary dotfiles.
    let mode = match fs::metadata(&target) {
        Ok(m) => mode_bits(&m),
        Err(_) => 0o644,
    };

    if let Some(prev) = &existing {
        let bak = sibling(&target, ".git-nav.bak");
        write_with_mode(&bak, prev.as_bytes(), mode)
            .map_err(|e| with_path(&bak, "cannot write backup", &e))?;
    }

    let tmp = sibling(&target, ".git-nav.tmp");
    let result = (|| {
        write_with_mode(&tmp, updated.as_bytes(), mode)?;
        if existing.is_some() {
            fs::set_permissions(&tmp, fs::metadata(&target)?.permissions())?;
        }
        fs::rename(&tmp, &target)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(with_path(&target, "cannot write", &e));
    }
    Ok(())
}

#[cfg(unix)]
fn mode_bits(m: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o777
}

#[cfg(not(unix))]
fn mode_bits(_: &fs::Metadata) -> u32 {
    0o644
}

/// Write `data` to a brand-new file at `path` with `mode`. Any existing entry
/// (a leftover file, or a planted symlink, which is removed rather than
/// followed) is deleted first, and `create_new` (`O_EXCL`) refuses to follow or
/// reuse anything that appears in between.
#[cfg(unix)]
fn write_with_mode(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    f.set_permissions(fs::Permissions::from_mode(mode))?; // undo any umask surprise
    f.write_all(data)
}

#[cfg(not(unix))]
fn write_with_mode(path: &Path, data: &[u8], _mode: u32) -> io::Result<()> {
    fs::write(path, data)
}

fn rc_file_from_env(shell: &str) -> crate::Result<PathBuf> {
    let home = env::var("HOME").context("HOME is not set")?;
    rc_file_for(shell, Path::new(&home))
}

fn rc_file_for(shell: &str, home: &Path) -> crate::Result<PathBuf> {
    let path = match shell {
        "zsh" => home.join(".zshrc"),
        "bash" => home.join(".bashrc"),
        "fish" => home.join(".config/fish/config.fish"),
        other => {
            validate_shell(other)?;
            unreachable!("validate_shell accepts only the shells above")
        }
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
        assert!(init_snippet("zsh").unwrap().contains("gnav"));
        assert!(init_snippet("bash").unwrap().contains("gnav"));
        assert!(init_snippet("fish").unwrap().contains("function gnav"));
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
            let s = init_snippet_for(shell, Path::new(WEIRD)).unwrap();
            let q = quote_exe(Path::new(WEIRD), fish);
            assert!(s.contains(&format!("{q} ")), "{shell}:\n{s}");
            assert!(!s.replace(&q, "").contains("git-nav"), "{shell}:\n{s}");
        }
    }

    #[cfg(unix)]
    fn make_exe(dir: &Path, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(dir).unwrap();
        let exe = dir.join("git-nav");
        fs::write(&exe, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(mode)).unwrap();
        exe
    }

    #[cfg(unix)]
    #[test]
    fn exe_word_is_bare_for_same_file_via_symlink() {
        let t = tempfile::tempdir().unwrap();
        let real = make_exe(&t.path().join("Cellar/1.0/bin"), 0o755);
        let bin = t.path().join("bin");
        fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(&real, bin.join("git-nav")).unwrap();
        let path = env::join_paths([&bin]).unwrap();
        for fish in [false, true] {
            assert_eq!(exe_word(fish, &real, Some(&path)), "command git-nav");
        }
    }

    #[cfg(unix)]
    #[test]
    fn exe_word_is_bare_for_relative_symlink_into_cellar() {
        // Homebrew layout: bin/git-nav -> ../Cellar/git-nav/0.4.1/bin/git-nav
        let t = tempfile::tempdir().unwrap();
        let real = make_exe(&t.path().join("Cellar/git-nav/0.4.1/bin"), 0o755);
        let bin = t.path().join("bin");
        fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink("../Cellar/git-nav/0.4.1/bin/git-nav", bin.join("git-nav"))
            .unwrap();
        let path = env::join_paths([&bin]).unwrap();
        for fish in [false, true] {
            assert_eq!(exe_word(fish, &real, Some(&path)), "command git-nav");
            // current_exe may also be the link itself (macOS).
            assert_eq!(
                exe_word(fish, &bin.join("git-nav"), Some(&path)),
                "command git-nav"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn exe_word_is_absolute_when_another_file_wins() {
        let t = tempfile::tempdir().unwrap();
        let real = make_exe(&t.path().join("a"), 0o755);
        make_exe(&t.path().join("b"), 0o755);
        // The first hit is a different file, even though `a` is also on PATH.
        let path = env::join_paths([t.path().join("b"), t.path().join("a")]).unwrap();
        assert_eq!(exe_word(false, &real, Some(&path)), quote_exe(&real, false));
    }

    #[cfg(unix)]
    #[test]
    fn exe_word_is_absolute_when_not_on_path() {
        let t = tempfile::tempdir().unwrap();
        let real = make_exe(&t.path().join("a"), 0o755);
        let empty = t.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let path = env::join_paths([&empty]).unwrap();
        let want = quote_exe(&real, true);
        assert_eq!(exe_word(true, &real, Some(&path)), want);
        assert_eq!(exe_word(true, &real, None), want);
        // Only relative and empty entries.
        let path = env::join_paths(["", "a", "."]).unwrap();
        assert_eq!(exe_word(true, &real, Some(&path)), want);
        // Canonicalize failure (exe no longer exists).
        let gone = t.path().join("gone/git-nav");
        let path = env::join_paths([t.path().join("a")]).unwrap();
        assert_eq!(exe_word(false, &gone, Some(&path)), quote_exe(&gone, false));
    }

    #[cfg(unix)]
    #[test]
    fn exe_word_relative_entry_before_hit_keeps_absolute() {
        let t = tempfile::tempdir().unwrap();
        let real = make_exe(&t.path().join("a"), 0o755);
        let dir = t.path().join("a");
        let want = quote_exe(&real, false);
        for lead in ["", ".", "rel"] {
            let path = env::join_paths([Path::new(lead), dir.as_path()]).unwrap();
            assert_eq!(exe_word(false, &real, Some(&path)), want, "lead {lead:?}");
        }
        // After the hit, a relative or empty entry does not matter.
        let path = env::join_paths([dir.as_path(), Path::new(".")]).unwrap();
        assert_eq!(exe_word(false, &real, Some(&path)), "command git-nav");
        let path = env::join_paths([dir.as_path(), Path::new("")]).unwrap();
        assert_eq!(exe_word(false, &real, Some(&path)), "command git-nav");
    }

    #[cfg(unix)]
    #[test]
    fn exe_word_skips_non_executable_hit() {
        let t = tempfile::tempdir().unwrap();
        make_exe(&t.path().join("a"), 0o644);
        let real = make_exe(&t.path().join("b"), 0o755);
        let path = env::join_paths([t.path().join("a"), t.path().join("b")]).unwrap();
        assert_eq!(exe_word(false, &real, Some(&path)), "command git-nav");
    }

    #[test]
    fn bare_word_snippets_use_command_builtin() {
        for shell in ["bash", "zsh", "fish"] {
            let s = snippet_with_word(shell, "command git-nav").unwrap();
            assert!(s.contains("command git-nav "), "{shell}:\n{s}");
            if have(shell) {
                let flag = if shell == "fish" {
                    "--no-execute"
                } else {
                    "-n"
                };
                syntax_check(shell, flag, &s);
            }
        }
    }

    #[test]
    fn snippets_pass_syntax_checks() {
        for p in [WEIRD, WEIRD_BS] {
            for (shell, flag) in [("bash", "-n"), ("zsh", "-n"), ("fish", "--no-execute")] {
                if have(shell) {
                    syntax_check(shell, flag, &init_snippet_for(shell, Path::new(p)).unwrap());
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
            let script = format!(
                "{}\ngnav --version\n",
                init_snippet_for(shell, &exe).unwrap()
            );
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
            let s = init_snippet(shell).unwrap();
            for flag in ["--help", "--version", "--config-path", "--init"] {
                assert!(
                    s.contains(flag),
                    "{shell} snippet missing passthrough for {flag}:\n{s}"
                );
            }
        }
    }

    #[test]
    fn unknown_or_miscased_shell_is_rejected() {
        for sh in ["csh", "zhs", "ZSH", "", "nushell"] {
            let e = init_snippet_for(sh, Path::new("/x"))
                .unwrap_err()
                .to_string();
            assert_eq!(
                e,
                format!("unsupported shell: {sh} (supported: bash, zsh, fish)")
            );
            assert!(init_snippet(sh).is_err());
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
        let home = Path::new("/h");
        assert_eq!(rc_file_for("zsh", home).unwrap(), Path::new("/h/.zshrc"));
        assert_eq!(rc_file_for("bash", home).unwrap(), Path::new("/h/.bashrc"));
        assert_eq!(
            rc_file_for("fish", home).unwrap(),
            Path::new("/h/.config/fish/config.fish")
        );
        assert!(rc_file_for("csh", home).is_err());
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
        // SAFETY: `geteuid` takes no arguments and cannot fail.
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

    #[cfg(unix)]
    fn mode_of(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn set_mode(p: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn install_backup_keeps_private_mode() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".bashrc");
        fs::write(&rc, "export SECRET=1\n").unwrap();
        set_mode(&rc, 0o600);
        install_into(&rc, &block()).unwrap();
        assert_eq!(mode_of(&rc), 0o600);
        assert_eq!(mode_of(&dir.path().join(".bashrc.git-nav.bak")), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn install_tightens_preexisting_backup() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".bashrc");
        let bak = dir.path().join(".bashrc.git-nav.bak");
        fs::write(&rc, "export SECRET=1\n").unwrap();
        set_mode(&rc, 0o600);
        fs::write(&bak, "stale\n").unwrap();
        set_mode(&bak, 0o644);
        install_into(&rc, &block()).unwrap();
        assert_eq!(mode_of(&bak), 0o600);
        assert_eq!(fs::read_to_string(&bak).unwrap(), "export SECRET=1\n");
    }

    #[cfg(unix)]
    #[test]
    fn install_replaces_preexisting_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".bashrc");
        let tmp = dir.path().join(".bashrc.git-nav.tmp");
        fs::write(&rc, "export SECRET=1\n").unwrap();
        set_mode(&rc, 0o600);
        fs::write(&tmp, "leftover\n").unwrap();
        set_mode(&tmp, 0o644);
        install_into(&rc, &block()).unwrap();
        assert!(!tmp.exists());
        assert_eq!(mode_of(&rc), 0o600);
        assert!(fs::read_to_string(&rc).unwrap().contains("SNIP"));
    }

    #[cfg(unix)]
    #[test]
    fn install_new_rc_is_0644() {
        // 0644 matches ordinary dotfiles; the process umask may only tighten it.
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(".zshrc");
        install_into(&rc, &block()).unwrap();
        let mode = mode_of(&rc);
        assert!(mode == 0o644 || mode == 0o600, "mode {mode:o}");
        assert_eq!(mode & 0o133, 0);
    }
}
