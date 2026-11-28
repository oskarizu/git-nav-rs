//! Persistent config stored at `~/.config/git-nav/config.toml`.
//! First run prompts for the root directory and writes it there.

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};

/// Levels below the root that are searched for repos. 0.2.x counted one level
/// less (default 4), so 5 keeps the same reach.
const DEFAULT_DEPTH: u32 = 5;
const DEFAULT_GIT_TIMEOUT_SECS: u64 = 5;

const NO_HOME: &str = "HOME is not set; set HOME or pass --root and XDG_CONFIG_HOME";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "RawConfig")]
pub struct Config {
    pub root: PathBuf,
    /// Levels below the root that are searched for repos.
    pub max_depth: u32,
    /// Per-git-command deadline in seconds; 0 disables it. Default 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_timeout_secs: Option<u64>,
    /// `false` skips `git status` (no dirty/ahead/behind info), so
    /// `.gitattributes` filter drivers cannot run. Absent means `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<bool>,
}

/// The on-disk shape. `depth` is the deprecated 0.2.x key, which counted one
/// level less than `max_depth`; it is only read, never written.
#[derive(Deserialize)]
struct RawConfig {
    root: PathBuf,
    max_depth: Option<u32>,
    depth: Option<u32>,
    git_timeout_secs: Option<u64>,
    status: Option<bool>,
}

impl From<RawConfig> for Config {
    fn from(raw: RawConfig) -> Self {
        let max_depth = raw
            .max_depth
            .or_else(|| raw.depth.map(|d| d.saturating_add(1)))
            .unwrap_or(DEFAULT_DEPTH);
        Config {
            root: raw.root,
            max_depth,
            git_timeout_secs: raw.git_timeout_secs,
            status: raw.status,
        }
    }
}

impl Config {
    /// The deadline for each git subprocess, or `None` for no deadline.
    pub fn git_timeout(&self) -> Option<Duration> {
        match self.git_timeout_secs.unwrap_or(DEFAULT_GIT_TIMEOUT_SECS) {
            0 => None,
            n => Some(Duration::from_secs(n)),
        }
    }

    /// Whether `git status` runs for each repo. Default true.
    pub fn status_enabled(&self) -> bool {
        self.status.unwrap_or(true)
    }

    pub fn expanded_root(&self) -> PathBuf {
        let expanded = match self.root.to_str() {
            Some(s) => expand_tilde(s),
            None => self.root.clone(),
        };
        fs::canonicalize(&expanded).unwrap_or(expanded)
    }
}

pub fn expand_tilde(path: &str) -> PathBuf {
    match home() {
        Some(h) => expand_tilde_with(path, &h),
        // Without HOME there is nothing to expand against; the path is kept
        // as is and will normally fail the "root does not exist" check.
        None => PathBuf::from(path),
    }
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

/// `$HOME`, or `None` when it is unset or empty.
fn home() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// XDG-style config path on every platform (`~/.config/git-nav/config.toml`
/// unless `XDG_CONFIG_HOME` is set). Errors when neither an absolute
/// `XDG_CONFIG_HOME` nor `HOME` is available.
pub fn path() -> crate::Result<PathBuf> {
    let xdg = env::var_os("XDG_CONFIG_HOME");
    path_with(xdg.as_deref().map(Path::new), home().as_deref())
}

/// The rule behind [`path`]: an absolute `XDG_CONFIG_HOME` wins and needs no
/// HOME; otherwise HOME is required.
pub fn path_with(xdg_config_home: Option<&Path>, home: Option<&Path>) -> crate::Result<PathBuf> {
    match (xdg_config_home, home) {
        (Some(xdg), _) if xdg.is_absolute() => Ok(path_from(Some(xdg), Path::new(""))),
        (_, Some(home)) => Ok(path_from(None, home)),
        _ => Err(anyhow::anyhow!(NO_HOME)),
    }
}

/// Config path from explicit inputs. An empty or relative `XDG_CONFIG_HOME`
/// is ignored (per the XDG spec) and `<home>/.config` is used instead.
pub fn path_from(xdg_config_home: Option<&Path>, home: &Path) -> PathBuf {
    match xdg_config_home {
        Some(xdg) if xdg.is_absolute() => xdg.join("git-nav/config.toml"),
        _ => home.join(".config/git-nav/config.toml"),
    }
}

/// Load the config, creating it on first run. `root_override` is the
/// `--root` value: with no HOME to derive a default root from, it stands in
/// for the first-run prompt (the config is then not written).
pub fn load_or_init(root_override: Option<&Path>) -> crate::Result<Config> {
    let path = path()?;
    if path.exists() {
        let data = fs::read_to_string(&path)
            .with_context(|| format!("cannot read config {}", path.display()))?;
        let cfg: Config = toml::from_str(&data)
            .with_context(|| format!("cannot parse config {}", path.display()))?;
        return Ok(cfg);
    }
    if let (None, Some(root)) = (home(), root_override) {
        return Ok(Config {
            root: root.to_path_buf(),
            max_depth: DEFAULT_DEPTH,
            git_timeout_secs: None,
            status: None,
        });
    }
    prompt_and_save()
}

pub fn prompt_and_save() -> crate::Result<Config> {
    let default_root = default_initial_root()?;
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
        max_depth: DEFAULT_DEPTH,
        git_timeout_secs: None,
        status: None,
    };
    save(&cfg)?;
    Ok(cfg)
}

pub fn save(cfg: &Config) -> crate::Result<()> {
    let path = path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create config dir {}", parent.display()))?;
    }
    let text = toml::to_string_pretty(cfg).context("cannot serialize config")?;
    fs::write(&path, text).with_context(|| format!("cannot write config {}", path.display()))?;
    Ok(())
}

fn default_initial_root() -> crate::Result<PathBuf> {
    let home = home().ok_or_else(|| anyhow::anyhow!(NO_HOME))?;
    let projects = home.join("projects");
    Ok(if projects.exists() { projects } else { home })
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
            max_depth: 3,
            git_timeout_secs: Some(2),
            status: None,
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&text).unwrap();
        assert_eq!(parsed.root, cfg.root);
        assert_eq!(parsed.max_depth, cfg.max_depth);
        assert_eq!(parsed.git_timeout_secs, Some(2));
    }

    #[test]
    fn git_timeout_cases() {
        let cfg = |t| Config {
            root: PathBuf::from("/x"),
            max_depth: 1,
            git_timeout_secs: t,
            status: None,
        };
        assert_eq!(cfg(None).git_timeout(), Some(Duration::from_secs(5)));
        assert_eq!(cfg(Some(2)).git_timeout(), Some(Duration::from_secs(2)));
        assert_eq!(cfg(Some(0)).git_timeout(), None);
    }

    #[test]
    fn unset_timeout_is_not_serialized() {
        let cfg: Config = toml::from_str("root = \"/x\"\n").unwrap();
        assert!(!toml::to_string_pretty(&cfg).unwrap().contains("timeout"));
    }

    #[test]
    fn path_with_needs_home_or_absolute_xdg() {
        let xdg = Path::new("/x");
        let home = Path::new("/h");
        assert_eq!(
            path_with(Some(xdg), None).unwrap(),
            PathBuf::from("/x/git-nav/config.toml")
        );
        assert_eq!(
            path_with(None, Some(home)).unwrap(),
            PathBuf::from("/h/.config/git-nav/config.toml")
        );
        for xdg in [None, Some(Path::new("")), Some(Path::new("rel"))] {
            let e = path_with(xdg, None).unwrap_err();
            assert_eq!(
                e.to_string(),
                "HOME is not set; set HOME or pass --root and XDG_CONFIG_HOME"
            );
        }
    }

    #[test]
    fn expanded_root_keeps_non_utf8_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let root = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xff-nonexistent"));
        let cfg = Config {
            root: root.clone(),
            max_depth: 1,
            git_timeout_secs: None,
            status: None,
        };
        assert_eq!(cfg.expanded_root(), root);
    }

    #[test]
    fn status_defaults_to_enabled_and_is_not_written() {
        let cfg: Config = toml::from_str("root = \"/x\"\n").unwrap();
        assert_eq!(cfg.status, None);
        assert!(cfg.status_enabled());
        assert!(!toml::to_string_pretty(&cfg).unwrap().contains("status"));
        let off: Config = toml::from_str("root = \"/x\"\nstatus = false\n").unwrap();
        assert!(!off.status_enabled());
        assert!(
            toml::to_string_pretty(&off)
                .unwrap()
                .contains("status = false")
        );
    }

    #[test]
    fn depth_defaults_when_missing() {
        let cfg: Config = toml::from_str("root = \"/tmp/x\"\n").unwrap();
        assert_eq!(cfg.max_depth, DEFAULT_DEPTH);
    }

    #[test]
    fn legacy_depth_maps_to_one_more_level() {
        let cfg: Config = toml::from_str("root = \"/x\"\ndepth = 4\n").unwrap();
        assert_eq!(cfg.max_depth, 5);
    }

    #[test]
    fn max_depth_wins_over_legacy_depth() {
        let cfg: Config = toml::from_str("root = \"/x\"\ndepth = 4\nmax_depth = 2\n").unwrap();
        assert_eq!(cfg.max_depth, 2);
    }

    #[test]
    fn saved_config_uses_max_depth_only() {
        let cfg: Config = toml::from_str("root = \"/x\"\ndepth = 4\n").unwrap();
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("max_depth = 5"), "{text}");
        assert!(!text.lines().any(|l| l.starts_with("depth")), "{text}");
    }
}
