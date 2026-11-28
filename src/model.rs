//! Grouping model: one [`RepoGroup`] per repository (keyed by its canonical
//! common git dir) with its linked worktrees nested.
//!
//! The scanner only sees checkouts under the root. Each group whose
//! `<common_dir>/worktrees/` exists is completed with a single
//! `git worktree list --porcelain -z`, which also reveals worktrees outside
//! the root or in hidden directories, and the main (or bare) checkout when the
//! scan did not find it. Any failure keeps what the scan found.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rayon::prelude::*;

use crate::git;
use crate::scanner::{CheckoutKind, Discovered, parse_gitdir, read_small};

/// Role of a checkout inside its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckoutRole {
    Main,
    Linked,
    /// A bare repository, found only through its worktrees.
    Bare,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub path: PathBuf,
    pub kind: CheckoutRole,
    /// Short branch name when git reported one (`None`: detached, bare, or
    /// not reported).
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoGroup {
    /// Canonical common git dir (canonical path for a plain `Other` checkout).
    pub key: PathBuf,
    pub main: Checkout,
    /// Linked worktrees, sorted by branch name then path.
    pub worktrees: Vec<Checkout>,
    /// True when the header is a linked worktree because the real main or
    /// bare checkout could not be determined (porcelain failed or timed out).
    pub partial: bool,
}

/// Group `discovered` checkouts and complete each group with
/// `git worktree list`. Groups are sorted by the header's name
/// (case-insensitive, then path); worktrees by branch, then path.
pub fn build_groups(discovered: Vec<Discovered>, timeout: Option<Duration>) -> Vec<RepoGroup> {
    let mut repos: BTreeMap<PathBuf, Acc> = BTreeMap::new();
    let mut singles: Vec<RepoGroup> = Vec::new();
    let mut seen_singles: HashSet<PathBuf> = HashSet::new();

    for d in discovered {
        match d.kind {
            CheckoutKind::Main { git_dir } => {
                let key = canonical(&git_dir);
                let acc = repos.entry(key.clone()).or_insert_with(|| Acc::new(key));
                acc.main
                    .get_or_insert_with(|| checkout(d.path, CheckoutRole::Main));
            }
            CheckoutKind::Linked { common_dir, .. } => {
                let key = canonical(&common_dir);
                let acc = repos.entry(key.clone()).or_insert_with(|| Acc::new(key));
                acc.linked.push(checkout(d.path, CheckoutRole::Linked));
            }
            CheckoutKind::Other { .. } => {
                let key = canonical(&d.path);
                if seen_singles.insert(key.clone()) {
                    singles.push(RepoGroup {
                        key,
                        main: checkout(d.path, CheckoutRole::Main),
                        worktrees: Vec::new(),
                        partial: false,
                    });
                }
            }
        }
    }

    let accs: Vec<Acc> = repos.into_values().collect();
    let mut groups: Vec<RepoGroup> = accs.into_par_iter().map(|a| complete(a, timeout)).collect();
    groups.extend(singles);
    for g in &mut groups {
        sort_worktrees(&mut g.worktrees);
    }
    groups.sort_by_cached_key(|g| (display_name(&g.main.path), g.main.path.clone()));
    groups
}

/// Paths for the flat UI: each group's header, then its worktrees. Bare
/// headers are skipped (a bare dir has no status to show).
pub fn flatten(groups: &[RepoGroup]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for g in groups {
        if g.main.kind != CheckoutRole::Bare {
            out.push(g.main.path.clone());
        }
        out.extend(g.worktrees.iter().map(|w| w.path.clone()));
    }
    out
}

struct Acc {
    key: PathBuf,
    main: Option<Checkout>,
    linked: Vec<Checkout>,
}

impl Acc {
    fn new(key: PathBuf) -> Self {
        Acc {
            key,
            main: None,
            linked: Vec::new(),
        }
    }
}

fn checkout(path: PathBuf, kind: CheckoutRole) -> Checkout {
    Checkout {
        path,
        kind,
        branch: None,
    }
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn display_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn sort_worktrees(w: &mut [Checkout]) {
    w.sort_by(|a, b| a.branch.cmp(&b.branch).then_with(|| a.path.cmp(&b.path)));
}

/// Build the group from the scan alone: the discovered main, or else the
/// first linked worktree as a stand-in header.
fn from_scan(acc: Acc, partial_if_headless: bool) -> RepoGroup {
    let Acc {
        key,
        main,
        mut linked,
    } = acc;
    linked.sort_by(|a, b| a.path.cmp(&b.path));
    let mut seen = HashSet::new();
    linked.retain(|c| seen.insert(canonical(&c.path)));
    if let Some(main) = main {
        linked.retain(|c| canonical(&c.path) != canonical(&main.path));
        RepoGroup {
            key,
            main,
            worktrees: linked,
            partial: false,
        }
    } else {
        let main = linked.remove(0);
        RepoGroup {
            key,
            main,
            worktrees: linked,
            partial: partial_if_headless,
        }
    }
}

fn complete(acc: Acc, timeout: Option<Duration>) -> RepoGroup {
    // Single-member groups with no `worktrees/` dir need no subprocess.
    if !acc.key.join("worktrees").is_dir() {
        return from_scan(acc, true);
    }
    let probe = acc
        .main
        .as_ref()
        .or(acc.linked.first())
        .map(|c| c.path.clone());
    let entries = probe
        .and_then(|p| git::worktree_list(&p, timeout))
        .map(|out| parse_worktree_list(&out))
        .filter(|e| !e.is_empty());
    let Some(entries) = entries else {
        return from_scan(acc, true);
    };

    let head = &entries[0];
    if acc.main.is_none() && !valid_header(&acc.key, head) {
        return from_scan(acc, true);
    }
    let mut group = from_scan(
        Acc {
            key: acc.key.clone(),
            main: acc.main.clone(),
            linked: acc.linked.clone(),
        },
        false,
    );
    let head_canon = canonical(&head.path);
    if acc.main.is_none() {
        // Header comes from the porcelain's first block (main or bare).
        let mut all = vec![group.main.clone()];
        all.append(&mut group.worktrees);
        let kind = if head.bare {
            CheckoutRole::Bare
        } else {
            CheckoutRole::Main
        };
        group.main = Checkout {
            path: head.path.clone(),
            kind,
            branch: head.branch.clone(),
        };
        group.worktrees = all
            .into_iter()
            .filter(|c| canonical(&c.path) != head_canon)
            .collect();
    } else if canonical(&group.main.path) == head_canon {
        group.main.branch.clone_from(&head.branch);
    }

    let mut seen: HashSet<PathBuf> = std::iter::once(canonical(&group.main.path))
        .chain(group.worktrees.iter().map(|c| canonical(&c.path)))
        .collect();
    for e in &entries[1..] {
        let c = canonical(&e.path);
        if let Some(w) = group.worktrees.iter_mut().find(|w| canonical(&w.path) == c) {
            w.branch.clone_from(&e.branch);
        } else if !e.prunable && backlinks(&acc.key, &e.path) && seen.insert(c) {
            group.worktrees.push(Checkout {
                path: e.path.clone(),
                kind: CheckoutRole::Linked,
                branch: e.branch.clone(),
            });
        }
    }
    group
}

/// The porcelain's first block must be this repo's own main or bare checkout.
/// Porcelain data comes from files inside the scanned repo, so it is not
/// trusted blindly.
fn valid_header(key: &Path, head: &Entry) -> bool {
    if head.bare {
        canonical(&head.path) == key
    } else {
        let dot_git = head.path.join(".git");
        dot_git.is_dir() && canonical(&dot_git) == key
    }
}

/// True when `path/.git` is a regular file whose `gitdir:` target is a
/// directory directly under `<key>/worktrees/` (the back-link git itself
/// checks). Stops a hostile repo from making gnav list arbitrary directories
/// via a forged `worktrees/*/gitdir`.
fn backlinks(key: &Path, path: &Path) -> bool {
    let Some(target) = read_small(&path.join(".git")).and_then(|c| parse_gitdir(&c)) else {
        return false;
    };
    let Ok(target) = std::fs::canonicalize(path.join(target)) else {
        return false;
    };
    let Ok(wt_dir) = std::fs::canonicalize(key.join("worktrees")) else {
        return false;
    };
    target.parent() == Some(wt_dir.as_path())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Entry {
    path: PathBuf,
    branch: Option<String>,
    bare: bool,
    prunable: bool,
}

/// Parse `git worktree list --porcelain -z`: NUL-terminated `key value`
/// fields, with an empty field ending each block. Paths are taken as raw
/// bytes.
fn parse_worktree_list(out: &[u8]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut cur: Option<Entry> = None;
    for field in out.split(|&b| b == 0) {
        if field.is_empty() {
            entries.extend(cur.take());
            continue;
        }
        let (key, value) = match field.iter().position(|&b| b == b' ') {
            Some(i) => (&field[..i], &field[i + 1..]),
            None => (field, &field[field.len()..]),
        };
        if key == b"worktree" {
            entries.extend(cur.take());
            cur = Some(Entry {
                path: PathBuf::from(OsStr::from_bytes(value)),
                ..Entry::default()
            });
            continue;
        }
        let Some(e) = cur.as_mut() else { continue };
        match key {
            b"branch" => {
                let v = String::from_utf8_lossy(value);
                e.branch = Some(v.strip_prefix("refs/heads/").unwrap_or(&v).to_string());
            }
            b"bare" => e.bare = true,
            b"prunable" => e.prunable = true,
            _ => {}
        }
    }
    entries.extend(cur);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks_with_raw_paths() {
        let raw = b"worktree /r/a\0HEAD abc\0branch refs/heads/main\0\0\
worktree /r/w 1\nx\0HEAD abc\0detached\0prunable gone\0locked\0\0\
worktree /r/b.git\0bare\0\0";
        let e = parse_worktree_list(raw);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].branch.as_deref(), Some("main"));
        assert_eq!(e[1].path, PathBuf::from("/r/w 1\nx"));
        assert!(e[1].prunable && e[1].branch.is_none());
        assert!(e[2].bare);
    }

    #[test]
    fn parses_non_utf8_path_and_missing_trailing_blank() {
        let e = parse_worktree_list(b"worktree /r/\xff\0bare\0");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].path, PathBuf::from(OsStr::from_bytes(b"/r/\xff")));
    }
}
