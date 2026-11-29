//! Recursive git-repo discovery. Directory listing is sequential but the
//! recursion into children happens in a rayon parallel iterator, which is
//! the piece that actually mattered for wall-clock time on the old version.
//!
//! Each discovered checkout is classified by reading at most two small files
//! (`.git` and `<gitdir>/commondir`); no git subprocess is spawned.

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rayon::prelude::*;

/// Upper bound on bytes read from a `.git` file or a `commondir` file.
const SMALL_FILE_LIMIT: u64 = 4096;

/// A checkout found by [`find_repos`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovered {
    pub path: PathBuf,
    pub kind: CheckoutKind,
}

/// What kind of checkout a directory with a `.git` entry is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckoutKind {
    /// `.git` is a directory.
    Main { git_dir: PathBuf },
    /// `.git` is a file pointing at a git dir that has a `commondir`
    /// (a linked worktree). `common_dir` is the main repo's git dir.
    Linked {
        git_dir: PathBuf,
        common_dir: PathBuf,
    },
    /// `.git` is a file without a `commondir` (submodule gitfile,
    /// `--separate-git-dir`), or a malformed or unreadable `.git` file.
    ///
    /// Malformed files are not skipped: today any `.git` entry counts as a
    /// repo, so they are kept as `Other` with `git_dir` set to `<path>/.git`.
    Other { git_dir: PathBuf },
}

/// Whether `path`, following symlinks, is a regular file. Never opens it.
fn is_regular_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// Read up to [`SMALL_FILE_LIMIT`] bytes of the regular file at `path`.
///
/// Three layers, so a hostile repo cannot make us touch a device or hang:
/// 1. `metadata` (follows symlinks, as symlinked gitfiles are legitimate)
///    rejects non-regular files before any `open`, since opening some
///    devices has side effects (e.g. DTR on a serial line).
/// 2. `O_NONBLOCK` keeps a FIFO swapped in after the check from blocking,
///    and `O_NOCTTY` stops a tty from becoming our controlling terminal.
/// 3. The open handle is checked again to be a regular file, which covers
///    the race between the check and the open.
pub(crate) fn read_small(path: &Path) -> Option<Vec<u8>> {
    if !is_regular_file(path) {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(SMALL_FILE_LIMIT).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Canonicalize `p` when it exists, otherwise return it unchanged.
fn canonical_or(p: PathBuf) -> PathBuf {
    std::fs::canonicalize(&p).unwrap_or(p)
}

/// Extract the target of the first `gitdir:` line, if non-empty.
pub(crate) fn parse_gitdir(content: &[u8]) -> Option<PathBuf> {
    content.split(|&b| b == b'\n').find_map(|line| {
        let rest = line.strip_prefix(b"gitdir:")?;
        let rest = rest.trim_ascii();
        (!rest.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(rest)))
    })
}

/// Classify the checkout at `path`, whose `.git` entry exists.
fn classify(path: &Path) -> CheckoutKind {
    let dot_git = path.join(".git");
    if dot_git.is_dir() {
        return CheckoutKind::Main { git_dir: dot_git };
    }
    let Some(target) = read_small(&dot_git).and_then(|c| parse_gitdir(&c)) else {
        return CheckoutKind::Other { git_dir: dot_git };
    };
    // A relative target is relative to the checkout directory.
    let git_dir = canonical_or(path.join(target));
    let Some(common) = read_small(&git_dir.join("commondir")) else {
        return CheckoutKind::Other { git_dir };
    };
    let common = common.trim_ascii();
    if common.is_empty() {
        return CheckoutKind::Other { git_dir };
    }
    let common_dir = canonical_or(git_dir.join(OsStr::from_bytes(common)));
    CheckoutKind::Linked {
        git_dir,
        common_dir,
    }
}

fn discover(path: PathBuf) -> Discovered {
    let kind = classify(&path);
    Discovered { path, kind }
}

/// Find git checkouts under `root`. `max_depth` is how many directory levels
/// below `root` are searched: 1 finds `root/a`, 2 finds `root/a/b`, and 0
/// checks only `root` itself. If `root` is itself a repo it is the only
/// result (a repo's contents are never scanned). Results are sorted by path.
pub fn find_repos(root: &Path, max_depth: u32) -> Vec<Discovered> {
    if root.join(".git").exists() {
        return vec![discover(root.to_path_buf())];
    }
    let out = Mutex::new(Vec::new());
    walk(root, 1, max_depth, &out);
    let mut v = out.into_inner().unwrap_or_default();
    v.sort_by(|a, b| a.path.cmp(&b.path));
    v
}

/// List the children of `path`, which sit `depth` levels below the root.
fn walk(path: &Path, depth: u32, max_depth: u32, out: &Mutex<Vec<Discovered>>) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };

    let children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?.to_string();
            if name.starts_with('.') {
                return None;
            }
            let meta = std::fs::symlink_metadata(&path).ok()?;
            if !meta.file_type().is_dir() {
                return None;
            }
            Some(path)
        })
        .collect();

    children.into_par_iter().for_each(|entry| {
        if entry.join(".git").exists() {
            if let Ok(mut guard) = out.lock() {
                guard.push(discover(entry));
            }
            return;
        }
        walk(&entry, depth + 1, max_depth, out);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn paths(root: &Path, depth: u32) -> Vec<PathBuf> {
        find_repos(root, depth)
            .into_iter()
            .map(|d| d.path)
            .collect()
    }

    fn kind_of(dir: &Path) -> CheckoutKind {
        classify(dir)
    }

    fn gitfile(dir: &Path, content: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(".git"), content).unwrap();
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    #[test]
    fn is_regular_file_rejects_non_regular_without_opening() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let file = root.join("f");
        fs::write(&file, "x").unwrap();
        let fifo = root.join("fifo");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let link = root.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let dev_link = root.join("dev");
        std::os::unix::fs::symlink("/dev/null", &dev_link).unwrap();

        assert!(is_regular_file(&file));
        assert!(is_regular_file(&link));
        assert!(!is_regular_file(Path::new("/dev/null")));
        assert!(!is_regular_file(&dev_link));
        assert!(!is_regular_file(&fifo));
        assert!(!is_regular_file(root));
        assert!(!is_regular_file(&root.join("missing")));
        assert_eq!(read_small(&dev_link), None);
        assert_eq!(read_small(&fifo), None);
        assert_eq!(read_small(&link), Some(b"x".to_vec()));
    }

    #[test]
    fn dot_git_symlinked_to_dev_null_is_other() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("evil");
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("/dev/null", dir.join(".git")).unwrap();
        assert!(matches!(kind_of(&dir), CheckoutKind::Other { .. }));
    }

    #[test]
    fn finds_repos_at_various_depths() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        // Direct child repo
        fs::create_dir_all(root.join("a/.git")).unwrap();
        // Nested repo
        fs::create_dir_all(root.join("b/c/.git")).unwrap();
        // Non-repo directory
        fs::create_dir_all(root.join("plain")).unwrap();
        // .git can be a file (for worktrees) — should still count
        fs::create_dir_all(root.join("d")).unwrap();
        touch(&root.join("d/.git"));

        let repos = paths(root, 4);
        let names: Vec<String> = repos
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();

        assert!(names.contains(&"a".to_string()));
        assert!(names.contains(&"c".to_string()));
        assert!(names.contains(&"d".to_string()));
        assert!(!names.contains(&"plain".to_string()));
    }

    #[test]
    fn respects_max_depth() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("l1/l2/l3/deep/.git")).unwrap();
        for d in 0..4 {
            assert!(
                find_repos(root, d).is_empty(),
                "depth {d} should not reach l1/l2/l3/deep"
            );
        }
        assert_eq!(find_repos(root, 4).len(), 1);
    }

    #[test]
    fn depth_counts_levels_below_root() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("a/.git")).unwrap();
        fs::create_dir_all(root.join("group/proj/.git")).unwrap();
        assert!(find_repos(root, 0).is_empty());
        assert_eq!(paths(root, 1), vec![root.join("a")]);
        assert_eq!(find_repos(root, 2).len(), 2);
    }

    #[test]
    fn root_that_is_a_repo_is_listed_alone() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("inner/.git")).unwrap();
        assert_eq!(paths(root, 0), vec![root.to_path_buf()]);
        assert_eq!(paths(root, 4), vec![root.to_path_buf()]);
    }

    #[test]
    fn skips_hidden_directories() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".hidden/.git")).unwrap();
        fs::create_dir_all(root.join("visible/.git")).unwrap();
        let repos = find_repos(root, 4);
        assert_eq!(repos.len(), 1);
    }

    #[test]
    fn does_not_descend_into_a_repo() {
        // If a nested "child" repo exists inside another repo, we should stop
        // at the outer one — a repo's contents are not further scanned.
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("outer/.git")).unwrap();
        fs::create_dir_all(root.join("outer/inner/.git")).unwrap();
        let repos = paths(root, 4);
        assert_eq!(repos.len(), 1);
        assert!(repos[0].ends_with("outer"));
    }

    #[test]
    fn git_dir_is_main() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("a/.git")).unwrap();
        assert_eq!(
            kind_of(&tmp.path().join("a")),
            CheckoutKind::Main {
                git_dir: tmp.path().join("a/.git")
            }
        );
    }

    #[test]
    fn gitfile_without_commondir_is_other() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("super/.git/modules/sub")).unwrap();
        gitfile(&root.join("super/sub"), "gitdir: ../.git/modules/sub\n");
        assert_eq!(
            kind_of(&root.join("super/sub")),
            CheckoutKind::Other {
                git_dir: root.join("super/.git/modules/sub")
            }
        );
    }

    #[test]
    fn relative_and_absolute_gitdir_resolve() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let main_git = root.join("main/.git");
        let wt_git = main_git.join("worktrees/w");
        fs::create_dir_all(&wt_git).unwrap();
        fs::write(wt_git.join("commondir"), "../..\n").unwrap();

        gitfile(&root.join("rel"), "gitdir: ../main/.git/worktrees/w\n");
        gitfile(
            &root.join("abs"),
            &format!("gitdir: {}\n", wt_git.display()),
        );
        for name in ["rel", "abs"] {
            assert_eq!(
                kind_of(&root.join(name)),
                CheckoutKind::Linked {
                    git_dir: wt_git.clone(),
                    common_dir: main_git.clone()
                },
                "{name}"
            );
        }
    }

    #[test]
    fn malformed_gitfiles_are_other_and_do_not_panic() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let cases: [&[u8]; 5] = [
            b"garbage \x00\xff\xfe",
            b"",
            b"gitdir:",
            b"gitdir:   \n",
            b"not a gitdir line\n",
        ];
        for (i, content) in cases.iter().enumerate() {
            let d = root.join(format!("m{i}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join(".git"), content).unwrap();
            assert_eq!(
                kind_of(&d),
                CheckoutKind::Other {
                    git_dir: d.join(".git")
                },
                "case {i}"
            );
        }
        assert_eq!(find_repos(root, 1).len(), cases.len());
    }

    #[test]
    fn gitdir_pointing_nowhere_is_other() {
        let tmp = TempDir::new().unwrap();
        gitfile(&tmp.path().join("x"), "gitdir: /nonexistent/zzz\n");
        assert!(matches!(
            kind_of(&tmp.path().join("x")),
            CheckoutKind::Other { .. }
        ));
    }

    #[test]
    fn oversized_gitfile_is_bounded() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let wt_git = root.join("main/.git/worktrees/w");
        fs::create_dir_all(&wt_git).unwrap();
        fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        // The gitdir line sits past the 4 KiB read limit, so it is not seen.
        let content = format!("{}\ngitdir: {}\n", "x".repeat(5000), wt_git.display());
        gitfile(&root.join("big"), &content);
        assert!(matches!(
            kind_of(&root.join("big")),
            CheckoutKind::Other { .. }
        ));
    }
}
