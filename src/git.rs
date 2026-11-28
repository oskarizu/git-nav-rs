//! Repo metadata gathered by shelling out to `git`. Every repo's info is
//! collected on its own rayon thread — this is where the "slow first start"
//! win comes from: N sequential `git status` calls become max(N, #cores).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::model::{CheckoutRole, RepoGroup};

#[derive(Debug, Clone)]
pub struct RepoInfo {
    pub name: String,
    pub path: PathBuf,
    pub branch: String,
    pub sha: String,
    pub ahead: u32,
    pub behind: u32,
    pub dirty: u32,
    /// False when `git status` failed or timed out, so `dirty`/`ahead`/
    /// `behind` are unknown and the STATUS cell must not claim "clean".
    pub status_ok: bool,
    pub org: String,
    pub author: String,
}

impl RepoInfo {
    fn placeholder(path: &Path) -> Self {
        RepoInfo {
            name: path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string(),
            path: path.to_path_buf(),
            branch: "-".into(),
            sha: "-".into(),
            ahead: 0,
            behind: 0,
            dirty: 0,
            status_ok: false,
            org: "-".into(),
            author: "-".into(),
        }
    }
}

/// Build a git invocation that is safe to run inside untrusted repos: no
/// fsmonitor hook, no pager, no optional locks, no stdin, and no inherited
/// repo-redirecting environment variables.
fn git_cmd(path: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.args([
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.pager=cat",
        "-C",
    ])
    .arg(path)
    .stdin(Stdio::null());
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_EXTERNAL_DIFF",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

/// Raw `git worktree list --porcelain -z` output for the repo containing
/// `path`, or `None` on a timeout, a spawn failure or a non-zero exit (for
/// example a git older than 2.36 that lacks `-z`).
pub(crate) fn worktree_list(path: &Path, timeout: Option<Duration>) -> Option<Vec<u8>> {
    let mut cmd = git_cmd(path);
    cmd.args(["worktree", "list", "--porcelain", "-z"]);
    match run_with_timeout(cmd, timeout) {
        Run::Done(o) if o.status.success() => Some(o.stdout),
        _ => None,
    }
}

/// Per-checkout infos of one repository group.
#[derive(Debug, Clone)]
pub struct GroupInfo {
    pub main: RepoInfo,
    /// Role of `main`; `Bare` means `main` is a header with no status.
    pub main_role: CheckoutRole,
    pub worktrees: Vec<RepoInfo>,
}

impl GroupInfo {
    /// The infos of the flat UI: the header (unless bare), then the worktrees.
    pub fn flatten(groups: Vec<GroupInfo>) -> Vec<RepoInfo> {
        let mut out = Vec::new();
        for g in groups {
            if g.main_role != CheckoutRole::Bare {
                out.push(g.main);
            }
            out.extend(g.worktrees);
        }
        out
    }
}

/// Group-aware info gathering. Per group, `remote get-url origin` runs once
/// (in the header checkout, which also answers for a bare repository),
/// concurrently with the members' calls, and its org is shared by every
/// member, since worktrees share the repo config. Each checkout's status and
/// log run in parallel, each call with its own timeout, so a hanging worktree
/// does not affect the others.
///
/// A bare header runs no status or log (they need a work tree): its info is
/// branch `(bare)` with status, sha and author `-`.
pub fn gather_group_infos(
    groups: &[RepoGroup],
    timeout: Option<Duration>,
    status: bool,
) -> Vec<GroupInfo> {
    groups
        .par_iter()
        .map(|g| {
            let bare = g.main.kind == CheckoutRole::Bare;
            let members: Vec<&Path> = std::iter::once(g.main.path.as_path())
                .chain(g.worktrees.iter().map(|w| w.path.as_path()))
                .collect();
            // The org read runs on its own thread, concurrently with the
            // members' calls, so a fully hung git costs one timeout per group,
            // not two.
            let (org, mut infos) = thread::scope(|s| {
                let org = s.spawn(|| read_org(&g.main.path, timeout));
                let infos: Vec<RepoInfo> = members
                    .par_iter()
                    .enumerate()
                    .map(|(i, p)| {
                        if i == 0 && bare {
                            let mut info = RepoInfo::placeholder(p);
                            info.branch = "(bare)".into();
                            info
                        } else {
                            checkout_info(p, timeout, status)
                        }
                    })
                    .collect();
                (org.join(), infos)
            });
            let org = match org {
                Ok(OrgRead::Found(o)) => o,
                _ => "-".to_string(),
            };
            for info in &mut infos {
                info.org.clone_from(&org);
            }
            let main = infos.remove(0);
            GroupInfo {
                main,
                main_role: g.main.kind,
                worktrees: infos,
            }
        })
        .collect()
}

/// Status (or head), then log, for one checkout. The org is filled in by the
/// caller from the group's single remote read.
fn checkout_info(path: &Path, timeout: Option<Duration>, status: bool) -> RepoInfo {
    let mut info = RepoInfo::placeholder(path);
    let proceed = if status {
        read_status(path, timeout, &mut info)
    } else {
        read_head(path, timeout, &mut info)
    };
    if proceed {
        read_author(path, timeout, &mut info);
    }
    info
}

/// Outcome of `git remote get-url origin`.
enum OrgRead {
    Found(String),
    Missing,
    TimedOut,
}

fn read_org(path: &Path, timeout: Option<Duration>) -> OrgRead {
    let mut remote = git_cmd(path);
    remote.args(["remote", "get-url", "origin"]);
    match run_with_timeout(remote, timeout) {
        Run::Done(output) if output.status.success() => match String::from_utf8(output.stdout) {
            Ok(stdout) => OrgRead::Found(parse_org(stdout.trim())),
            Err(_) => OrgRead::Missing,
        },
        Run::TimedOut => OrgRead::TimedOut,
        _ => OrgRead::Missing,
    }
}

fn read_author(path: &Path, timeout: Option<Duration>, info: &mut RepoInfo) {
    let mut log = git_cmd(path);
    log.args(["log", "-1", "--no-show-signature", "--format=%an"]);
    if let Run::Done(output) = run_with_timeout(log, timeout)
        && output.status.success()
        && let Ok(stdout) = String::from_utf8(output.stdout)
    {
        let author = stdout.trim();
        if !author.is_empty() {
            info.author = author.to_string();
        }
    }
}

/// How a git subprocess ended.
enum Run {
    Done(Output),
    TimedOut,
    Failed,
}

/// Run `cmd` to completion, giving up after `timeout` (`None` = no limit).
///
/// git stays in our process group, so a terminal Ctrl-C reaches it too. The
/// output pipes are drained on threads so a chatty child cannot deadlock
/// against a full pipe buffer while we poll. Those threads hand their bytes
/// back over a channel, and we wait for them only until the same deadline: a
/// descendant of git that inherited the pipes and outlives it (a hook, a
/// daemonised helper) would otherwise keep them open and defeat the timeout.
/// On expiry we `kill()` and reap the git process itself (no zombie) and
/// report a timeout. Reader threads, and any such lingering descendant, are
/// left to finish on their own; they are not killed.
fn run_with_timeout(mut cmd: Command, timeout: Option<Duration>) -> Run {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let Ok(mut child) = cmd.spawn() else {
        return Run::Failed;
    };
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());

    let deadline = timeout.map(|t| Instant::now() + t);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                reap(&mut child);
                return Run::Failed;
            }
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            reap(&mut child);
            return Run::TimedOut;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let (Some(stdout), Some(stderr)) = (collect(&out, deadline), collect(&err, deadline)) else {
        return Run::TimedOut;
    };
    Run::Done(Output {
        status,
        stdout,
        stderr,
    })
}

/// Read the whole of `pipe` on a thread; the bytes arrive on the channel.
fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

/// Wait for a reader's bytes until `deadline`; `None` on expiry.
fn collect(rx: &mpsc::Receiver<Vec<u8>>, deadline: Option<Instant>) -> Option<Vec<u8>> {
    match deadline {
        Some(d) => rx
            .recv_timeout(d.saturating_duration_since(Instant::now()))
            .ok(),
        None => rx.recv().ok(),
    }
}

/// Kill the git process and reap it so it does not linger as a zombie.
fn reap(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Branch, sha and dirty/ahead/behind from `git status`. False when the
/// command timed out and the remaining calls should be skipped.
fn read_status(path: &Path, timeout: Option<Duration>, info: &mut RepoInfo) -> bool {
    match run_with_timeout(
        {
            let mut c = git_cmd(path);
            c.args([
                "status",
                "--porcelain=v2",
                "--branch",
                "--ignore-submodules=all",
            ]);
            c
        },
        timeout,
    ) {
        Run::Done(output) if output.status.success() => {
            if let Ok(stdout) = String::from_utf8(output.stdout) {
                parse_status(&stdout, info);
                info.status_ok = true;
            }
        }
        Run::TimedOut => {
            // A repo that hangs on status will hang on the rest too.
            info.branch = "(timeout)".into();
            return false;
        }
        _ => info.branch = "(error)".into(),
    }
    true
}

/// Branch and sha without `git status`, for `status = false`. Only
/// `symbolic-ref` and `rev-parse` run: both read `HEAD` and the ref store and
/// never touch the index or the worktree, so no `.gitattributes` filter
/// driver, hook or fsmonitor can be triggered. `symbolic-ref` (unlike
/// `rev-parse --abbrev-ref HEAD`) also works on an unborn branch. Its exit
/// code 1 means a detached HEAD, shown as `(detached)` like `git status` does.
/// STATUS stays unknown (`status_ok` false). False on timeout.
fn read_head(path: &Path, timeout: Option<Duration>, info: &mut RepoInfo) -> bool {
    let mut branch = git_cmd(path);
    branch.args(["symbolic-ref", "-q", "--short", "HEAD"]);
    match run_with_timeout(branch, timeout) {
        Run::Done(output) if output.status.success() => {
            if let Ok(stdout) = String::from_utf8(output.stdout) {
                info.branch = stdout.trim_end_matches('\n').to_string();
            }
        }
        Run::Done(output) if output.status.code() == Some(1) => info.branch = "(detached)".into(),
        Run::TimedOut => {
            info.branch = "(timeout)".into();
            return false;
        }
        _ => {
            info.branch = "(error)".into();
            return true;
        }
    }

    let mut sha = git_cmd(path);
    sha.args(["rev-parse", "--verify", "-q", "HEAD"]);
    match run_with_timeout(sha, timeout) {
        Run::Done(output) if output.status.success() => {
            if let Ok(stdout) = String::from_utf8(output.stdout) {
                info.sha = stdout.trim().chars().take(7).collect();
            }
        }
        Run::TimedOut => return false,
        // Unborn branch: no commit yet, the sha stays "-".
        _ => {}
    }
    true
}

pub(crate) fn parse_status(stdout: &str, info: &mut RepoInfo) {
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            if rest != "(initial)" {
                info.sha = rest.chars().take(7).collect();
            }
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            info.branch = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for p in rest.split_whitespace() {
                if let Some(n) = p.strip_prefix('+') {
                    info.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = p.strip_prefix('-') {
                    info.behind = n.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with(['1', '2', 'u', '?']) {
            info.dirty += 1;
        }
    }
}

/// Extract the org/owner segment from a git remote URL. Handles ssh
/// (`git@host:org/repo.git`) and URL (`https://host/org/repo.git`) forms.
pub fn parse_org(url: &str) -> String {
    if url.is_empty() {
        return "-".into();
    }
    let mut u = url.trim_end_matches('/').to_string();
    if let Some(stripped) = u.strip_suffix(".git") {
        u = stripped.to_string();
    }

    let path_part: String = if let Some(scheme_idx) = u.find("://") {
        let after = &u[scheme_idx + 3..];
        match after.find('/') {
            Some(i) => after[i + 1..].to_string(),
            None => after.to_string(),
        }
    } else if let Some(colon_idx) = u.find(':') {
        u[colon_idx + 1..].to_string()
    } else {
        u.clone()
    };

    let parts: Vec<&str> = path_part.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        parts[parts.len() - 2].to_string()
    } else {
        "-".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_org_ssh_form() {
        assert_eq!(parse_org("git@github.com:acme/foo.git"), "acme");
    }

    #[test]
    fn parse_org_https_form() {
        assert_eq!(parse_org("https://github.com/acme/foo.git"), "acme");
    }

    #[test]
    fn parse_org_ssh_url_form() {
        assert_eq!(parse_org("ssh://git@github.com/acme/foo"), "acme");
    }

    #[test]
    fn parse_org_trailing_slash() {
        assert_eq!(parse_org("https://gitlab.com/acme/foo/"), "acme");
    }

    #[test]
    fn parse_org_missing_returns_dash() {
        assert_eq!(parse_org(""), "-");
        assert_eq!(parse_org("nonsense"), "-");
    }

    #[test]
    fn parse_status_full_output() {
        let s = "# branch.oid 1234567890abcdef\n\
                 # branch.head main\n\
                 # branch.ab +2 -1\n\
                 1 .M N... 100644 100644 100644 abc def foo\n\
                 ? untracked\n";
        let mut info = RepoInfo::placeholder(std::path::Path::new("/tmp/x"));
        parse_status(s, &mut info);
        assert_eq!(info.branch, "main");
        assert_eq!(info.sha, "1234567");
        assert_eq!(info.ahead, 2);
        assert_eq!(info.behind, 1);
        assert_eq!(info.dirty, 2);
    }

    #[test]
    fn parse_status_initial_commit() {
        let s = "# branch.oid (initial)\n# branch.head main\n";
        let mut info = RepoInfo::placeholder(std::path::Path::new("/tmp/x"));
        parse_status(s, &mut info);
        assert_eq!(info.sha, "-");
        assert_eq!(info.branch, "main");
    }

    #[test]
    fn git_cmd_is_hardened() {
        let p = Path::new("/some/repo");
        let cmd = git_cmd(p);
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.pager=cat",
                "-C",
                "/some/repo"
            ]
        );
        let envs: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_CEILING_DIRECTORIES",
            "GIT_EXTERNAL_DIFF",
        ] {
            assert_eq!(
                envs.get(std::ffi::OsStr::new(var)),
                Some(&None),
                "{var} must be removed"
            );
        }
    }

    fn run_git(path: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .current_dir(path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git invoke");
        assert!(
            out.status.success(),
            "git {args:?} failed in {path:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn get_repo_info_populates_author() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        run_git(path, &["init", "-q", "-b", "main"]);
        run_git(path, &["config", "user.email", "test@example.com"]);
        run_git(path, &["config", "user.name", "Test Author"]);
        std::fs::write(path.join("f"), "hi").unwrap();
        run_git(path, &["add", "."]);
        run_git(path, &["commit", "-q", "-m", "init"]);

        let group = RepoGroup {
            key: path.to_path_buf(),
            main: crate::model::Checkout {
                path: path.to_path_buf(),
                kind: CheckoutRole::Main,
                branch: None,
            },
            worktrees: Vec::new(),
            partial: false,
        };
        let info = gather_group_infos(&[group], None, true).remove(0).main;
        assert_eq!(info.author, "Test Author");
    }
}
