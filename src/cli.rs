//! Manual arg parsing — kept dependency-free so compile times stay small
//! and the binary size doesn't balloon from clap.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::config::expand_tilde;

#[derive(Debug, Default)]
pub struct ParsedArgs {
    pub command: Command,
    pub root_override: Option<PathBuf>,
    pub depth_override: Option<u32>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Command {
    #[default]
    Run,
    Help,
    Version,
    Init {
        shell: String,
    },
    InstallShell,
    ConfigPath,
    Reset,
}

/// Parse `args` (including the program name at index 0). Flags are matched
/// as UTF-8; only the `--root` value may be a non-UTF-8 path.
pub fn parse(args: &[OsString]) -> Result<ParsedArgs, String> {
    let mut out = ParsedArgs::default();
    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_os_str();
        match arg.to_str() {
            Some("-h" | "--help") => {
                out.command = Command::Help;
                return Ok(out);
            }
            Some("-V" | "--version") => {
                out.command = Command::Version;
                return Ok(out);
            }
            Some("--init") => {
                let shell = value(args, i, "--init needs a shell (bash|zsh|fish)")?
                    .to_string_lossy()
                    .into_owned();
                out.command = Command::Init { shell };
                return Ok(out);
            }
            Some("--install-shell") => {
                out.command = Command::InstallShell;
                return Ok(out);
            }
            Some("--config-path") => {
                out.command = Command::ConfigPath;
                return Ok(out);
            }
            Some("--reset") => {
                out.command = Command::Reset;
                return Ok(out);
            }
            Some("-r" | "--root") => {
                let v = value(args, i, "--root needs a value")?;
                out.root_override = Some(match v.to_str() {
                    Some(s) => expand_tilde(s),
                    None => PathBuf::from(v),
                });
                i += 1;
            }
            Some("-d" | "--depth") => {
                let v = value(args, i, "--depth needs a value")?;
                let n: u32 = v
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| format!("--depth expects a number, got {}", v.display()))?;
                out.depth_override = Some(n);
                i += 1;
            }
            _ => return Err(format!("unknown argument: {}", arg.display())),
        }
        i += 1;
    }
    Ok(out)
}

fn value<'a>(args: &'a [OsString], i: usize, msg: &str) -> Result<&'a OsStr, String> {
    args.get(i + 1)
        .map(OsString::as_os_str)
        .ok_or_else(|| msg.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<OsString> {
        std::iter::once("git-nav")
            .chain(v.iter().copied())
            .map(OsString::from)
            .collect()
    }

    #[test]
    fn defaults_to_run() {
        let p = parse(&args(&[])).unwrap();
        assert_eq!(p.command, Command::Run);
        assert!(p.root_override.is_none());
        assert!(p.depth_override.is_none());
    }

    #[test]
    fn help_short_and_long() {
        assert_eq!(parse(&args(&["-h"])).unwrap().command, Command::Help);
        assert_eq!(parse(&args(&["--help"])).unwrap().command, Command::Help);
    }

    #[test]
    fn init_captures_shell() {
        let p = parse(&args(&["--init", "zsh"])).unwrap();
        assert_eq!(
            p.command,
            Command::Init {
                shell: "zsh".into()
            }
        );
    }

    #[test]
    fn root_and_depth_override() {
        let p = parse(&args(&["--root", "/tmp", "--depth", "2"])).unwrap();
        assert_eq!(p.depth_override, Some(2));
        assert_eq!(
            p.root_override.as_deref(),
            Some(std::path::Path::new("/tmp"))
        );
    }

    #[test]
    fn unknown_arg_errors() {
        assert!(parse(&args(&["--bogus"])).is_err());
    }

    #[test]
    fn depth_needs_number() {
        assert!(parse(&args(&["--depth", "abc"])).is_err());
    }

    #[test]
    fn non_utf8_root_is_accepted() {
        use std::os::unix::ffi::OsStringExt;
        let mut a = args(&["--root"]);
        a.push(OsString::from_vec(b"/tmp/\xff".to_vec()));
        let p = parse(&a).unwrap();
        assert_eq!(
            p.root_override.unwrap().as_os_str().as_encoded_bytes(),
            b"/tmp/\xff"
        );
    }

    #[test]
    fn non_utf8_unknown_arg_errors_without_panic() {
        use std::os::unix::ffi::OsStringExt;
        let mut a = args(&[]);
        a.push(OsString::from_vec(b"--b\xffd".to_vec()));
        let e = parse(&a).unwrap_err();
        assert!(e.starts_with("unknown argument: --b"), "{e}");
    }
}
