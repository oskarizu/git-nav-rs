//! Persistent config stored at `~/.config/git-nav/config.toml`.
//! First run prompts for the root directory and writes it there.

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

const DEFAULT_DEPTH: u32 = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub root: PathBuf,
    #[serde(default = "default_depth")]
    pub depth: u32,
}

fn default_depth() -> u32 {
    DEFAULT_DEPTH
}

impl Config {
    pub fn expanded_root(&self) -> PathBuf {
        let expanded = match self.root.to_str() {
            Some(s) => expand_tilde(s),
            None => self.root.clone(),
        };
        fs::canonicalize(&expanded).unwrap_or(expanded)
    }
}

pub fn expand_tilde(path: &str) -> PathBuf {
    expand_tilde_with(path, Path::new(&home()))
}

/// Expand a leading `~` or `~/` against `home`. `~user` and anything else
/// is returned unchanged.
pub fn expand_tilde_with(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(path)
}

fn home() -> String {
    env::var("HOME").unwrap_or_else(|_| "/".into())
}

/// XDG-style config path on every platform (`~/.config/git-nav/config.toml`
/// unless `XDG_CONFIG_HOME` is set).
pub fn path() -> PathBuf {
    let xdg = env::var_os("XDG_CONFIG_HOME");
    path_from(xdg.as_deref().map(Path::new), Path::new(&home()))
}

/// Config path from explicit inputs. An empty or relative `XDG_CONFIG_HOME`
/// is ignored (per the XDG spec) and `<home>/.config` is used instead.
pub fn path_from(xdg_config_home: Option<&Path>, home: &Path) -> PathBuf {
    match xdg_config_home {
        Some(xdg) if xdg.is_absolute() => xdg.join("git-nav/config.toml"),
        _ => home.join(".config/git-nav/config.toml"),
    }
}

pub fn load_or_init() -> crate::Result<Config> {
    let path = path();
    if path.exists() {
        let data = fs::read_to_string(&path)
            .with_context(|| format!("cannot read config {}", path.display()))?;
        let cfg: Config = toml::from_str(&data)
            .with_context(|| format!("cannot parse config {}", path.display()))?;
        return Ok(cfg);
    }
    prompt_and_save()
}

pub fn prompt_and_save() -> crate::Result<Config> {
    let default_root = default_initial_root();
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    let root = if interactive {
        let mut stderr = io::stderr();
        writeln!(stderr, "Welcome to git-nav! Let's set up.")?;
        write!(
            stderr,
            "Top-level directory to scan for git repos [{}]: ",
            default_root.display()
        )?;
        stderr.flush().ok();
        let mut buf = String::new();
        io::stdin().read_line(&mut buf)?;
        let raw = buf.trim();
        if raw.is_empty() {
            default_root
        } else {
            expand_tilde(raw)
        }
    } else {
        default_root
    };

    let cfg = Config {
        root,
        depth: DEFAULT_DEPTH,
    };
    save(&cfg)?;
    Ok(cfg)
}

pub fn save(cfg: &Config) -> crate::Result<()> {
    let path = path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create config dir {}", parent.display()))?;
    }
    let text = toml::to_string_pretty(cfg).context("cannot serialize config")?;
    fs::write(&path, text).with_context(|| format!("cannot write config {}", path.display()))?;
    Ok(())
}

fn default_initial_root() -> PathBuf {
    let projects = PathBuf::from(home()).join("projects");
    if projects.exists() {
        projects
    } else {
        PathBuf::from(home())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_tilde_with_cases() {
        let home = Path::new("/tmp/faux-home");
        assert_eq!(
            expand_tilde_with("~", home),
            PathBuf::from("/tmp/faux-home")
        );
        assert_eq!(
            expand_tilde_with("~/projects", home),
            PathBuf::from("/tmp/faux-home/projects")
        );
        assert_eq!(expand_tilde_with("~user/x", home), PathBuf::from("~user/x"));
        assert_eq!(
            expand_tilde_with("/abs/path", home),
            PathBuf::from("/abs/path")
        );
        assert_eq!(expand_tilde_with("", home), PathBuf::from(""));
    }

    #[test]
    fn path_from_cases() {
        let home = Path::new("/h");
        let want_default = PathBuf::from("/h/.config/git-nav/config.toml");
        assert_eq!(path_from(None, home), want_default);
        assert_eq!(
            path_from(Some(Path::new("/x")), home),
            PathBuf::from("/x/git-nav/config.toml")
        );
        // Empty and relative values are ignored per the XDG spec.
        assert_eq!(path_from(Some(Path::new("")), home), want_default);
        assert_eq!(path_from(Some(Path::new("rel")), home), want_default);
    }

    #[test]
    fn config_serialization_roundtrip() {
        let cfg = Config {
            root: PathBuf::from("/tmp/repos"),
            depth: 3,
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&text).unwrap();
        assert_eq!(parsed.root, cfg.root);
        assert_eq!(parsed.depth, cfg.depth);
    }

    #[test]
    fn expanded_root_keeps_non_utf8_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let root = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xff-nonexistent"));
        let cfg = Config {
            root: root.clone(),
            depth: 1,
        };
        assert_eq!(cfg.expanded_root(), root);
    }

    #[test]
    fn depth_defaults_when_missing() {
        let cfg: Config = toml::from_str("root = \"/tmp/x\"\n").unwrap();
        assert_eq!(cfg.depth, DEFAULT_DEPTH);
    }
}
