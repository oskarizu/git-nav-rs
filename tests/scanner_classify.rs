//! Classification of discovered checkouts with real git, plus safety checks
//! against hostile `.git` / `commondir` entries (FIFOs, endless devices).

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use git_nav::scanner::{CheckoutKind, Discovered, find_repos};
use tempfile::TempDir;

mod common;

fn mkfifo(p: &Path) {
    let st = Command::new("mkfifo").arg(p).status().unwrap();
    assert!(st.success());
}

/// Run `find_repos` on a worker thread; panic if it does not finish in 10 s.
fn scan_with_timeout(root: &Path, depth: u32) -> Vec<Discovered> {
    let (tx, rx) = mpsc::channel();
    let root = root.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(find_repos(&root, depth));
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("find_repos hung (blocking open on a hostile entry?)")
}

fn main_repo(root: &Path, name: &str) -> PathBuf {
    let p = root.join(name);
    fs::create_dir(&p).unwrap();
    common::init_repo(&p);
    common::commit_file(&p, "a.txt", "a");
    p
}

fn kind_for<'a>(found: &'a [Discovered], path: &Path) -> &'a CheckoutKind {
    &found
        .iter()
        .find(|d| d.path == path)
        .unwrap_or_else(|| panic!("{} not discovered: {found:?}", path.display()))
        .kind
}

#[test]
fn worktree_outside_root_is_not_discovered() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("root");
    fs::create_dir(&root).unwrap();
    let app = main_repo(&root, "app");
    common::worktree_add(&app, &base.join("elsewhere"), "out");
    let found = find_repos(&root, 4);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, app);
}

#[test]
fn worktree_with_relative_gitdir_rewritten() {
    // Rewrite the gitfile to a relative target, the way
    // `worktree.useRelativePaths` does, and check it resolves against the
    // checkout dir (not the scan root or the cwd).
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let app = main_repo(&root, "app");
    let wt = root.join("nested-parent").join("wt");
    fs::create_dir(root.join("nested-parent")).unwrap();
    common::worktree_add(&app, &wt, "wt");
    let name = fs::read_to_string(wt.join(".git")).unwrap();
    let leaf = name.trim().rsplit('/').next().unwrap().to_string();
    fs::write(
        wt.join(".git"),
        format!("gitdir: ../../app/.git/worktrees/{leaf}\n"),
    )
    .unwrap();
    let found = find_repos(&root, 4);
    match kind_for(&found, &wt) {
        CheckoutKind::Linked {
            git_dir,
            common_dir,
        } => {
            assert_eq!(git_dir, &app.join(".git/worktrees").join(&leaf));
            assert_eq!(common_dir, &app.join(".git"));
        }
        k => panic!("expected Linked, got {k:?}"),
    }
}

#[test]
fn worktree_with_absolute_gitdir() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let app = main_repo(&root, "app");
    let wt = root.join("wt");
    common::worktree_add(&app, &wt, "wt");
    let gitfile = fs::read_to_string(wt.join(".git")).unwrap();
    assert!(gitfile.trim().starts_with("gitdir: /"), "{gitfile}");
    assert!(matches!(
        kind_for(&find_repos(&root, 4), &wt),
        CheckoutKind::Linked { .. }
    ));
}

#[test]
fn submodule_is_other() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let src = root.join("srcrepo");
    fs::create_dir(&src).unwrap();
    common::init_repo(&src);
    common::commit_file(&src, "s.txt", "s");
    let sup = main_repo(&root, "super");
    let url = format!("file://{}", src.display());
    common::git(
        &sup,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &url,
            "sub",
        ],
    );
    assert!(sup.join("sub/.git").is_file());
    // `super` is a repo, so it is not descended into; scan the submodule dir directly.
    let found = find_repos(&sup.join("sub"), 0);
    assert_eq!(found.len(), 1);
    assert!(
        matches!(found[0].kind, CheckoutKind::Other { .. }),
        "{:?}",
        found[0].kind
    );
}

#[test]
fn separate_git_dir_is_other() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let r = root.join("sep");
    fs::create_dir(&r).unwrap();
    common::git(
        &r,
        &[
            "init",
            "-q",
            "-b",
            "main",
            "--separate-git-dir",
            "../sep.gitdir",
        ],
    );
    assert!(r.join(".git").is_file());
    let found = find_repos(&root, 4);
    assert_eq!(found.len(), 1);
    match &found[0].kind {
        CheckoutKind::Other { git_dir } => {
            assert_eq!(git_dir, &root.join("sep.gitdir").canonicalize().unwrap());
        }
        k => panic!("{k:?}"),
    }
}

#[test]
fn bare_repo_dir_is_not_discovered() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir(root.join("b.git")).unwrap();
    common::git(&root.join("b.git"), &["init", "-q", "--bare"]);
    assert!(find_repos(&root, 4).is_empty());
}

#[test]
fn fifo_named_commondir_does_not_hang() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let evil = root.join("evil");
    let gd = root.join("gd");
    fs::create_dir(&evil).unwrap();
    fs::create_dir(&gd).unwrap();
    mkfifo(&gd.join("commondir"));
    fs::write(evil.join(".git"), format!("gitdir: {}\n", gd.display())).unwrap();
    let found = scan_with_timeout(&root, 4);
    assert_eq!(found.len(), 1);
    assert!(matches!(found[0].kind, CheckoutKind::Other { .. }));
}

#[test]
fn fifo_as_dot_git_does_not_hang() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir(root.join("evil")).unwrap();
    mkfifo(&root.join("evil/.git"));
    let found = scan_with_timeout(&root, 4);
    assert_eq!(found.len(), 1);
    assert!(matches!(found[0].kind, CheckoutKind::Other { .. }));
}

#[test]
fn fifo_as_dot_git_at_root_does_not_hang() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    mkfifo(&root.join(".git"));
    let found = scan_with_timeout(&root, 4);
    assert_eq!(found.len(), 1);
}

#[test]
fn endless_device_commondir_and_dot_git_are_bounded() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for dev in ["/dev/zero", "/dev/random"] {
        let name = dev.trim_start_matches("/dev/");
        let gd = root.join(format!("gd-{name}"));
        fs::create_dir(&gd).unwrap();
        symlink(dev, gd.join("commondir")).unwrap();
        let d = root.join(format!("cd-{name}"));
        fs::create_dir(&d).unwrap();
        fs::write(d.join(".git"), format!("gitdir: {}\n", gd.display())).unwrap();
        let d2 = root.join(format!("dg-{name}"));
        fs::create_dir(&d2).unwrap();
        symlink(dev, d2.join(".git")).unwrap();
    }
    let found = scan_with_timeout(&root, 4);
    assert_eq!(found.len(), 4);
    for d in &found {
        assert!(matches!(
            d.kind,
            CheckoutKind::Other { .. } | CheckoutKind::Linked { .. }
        ));
    }
}

#[test]
fn gitdir_pointing_at_root_or_dev_is_fine() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for (i, target) in ["/", "/dev", "/proc", "/usr", "/etc", "//", "/.."]
        .iter()
        .enumerate()
    {
        let d = root.join(format!("r{i}"));
        fs::create_dir(&d).unwrap();
        fs::write(d.join(".git"), format!("gitdir: {target}\n")).unwrap();
    }
    let found = scan_with_timeout(&root, 4);
    assert_eq!(found.len(), 7);
    assert!(
        found
            .iter()
            .all(|d| matches!(d.kind, CheckoutKind::Other { .. }))
    );
}

#[test]
fn commondir_larger_than_limit_is_not_fully_read() {
    // 1 MiB of 'a' as commondir: classified without error; a path that long
    // cannot exist, so Linked with an unresolved common_dir is acceptable,
    // but the value must be bounded by the 4 KiB read limit.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let gd = root.join("gd");
    fs::create_dir(&gd).unwrap();
    fs::write(gd.join("commondir"), "a".repeat(1 << 20)).unwrap();
    let d = root.join("c");
    fs::create_dir(&d).unwrap();
    fs::write(d.join(".git"), format!("gitdir: {}\n", gd.display())).unwrap();
    let found = scan_with_timeout(&root, 4);
    let c = found.iter().find(|x| x.path == d).unwrap();
    if let CheckoutKind::Linked { common_dir, .. } = &c.kind {
        assert!(common_dir.as_os_str().len() <= gd.as_os_str().len() + 1 + 4096);
    }
}

#[test]
fn gitfile_longer_than_limit_ignores_gitdir_past_4k() {
    // A valid `gitdir:` line placed after 4 KiB of padding must not be seen.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let app = main_repo(&root, "app");
    let wt = root.join("wt");
    common::worktree_add(&app, &wt, "wt");
    let real = fs::read_to_string(wt.join(".git")).unwrap();
    let padded = format!("{}\n{}", "#".repeat(5000), real);
    fs::write(wt.join(".git"), padded).unwrap();
    assert!(matches!(
        kind_for(&find_repos(&root, 4), &wt),
        CheckoutKind::Other { .. }
    ));
}

#[test]
fn relative_gitdir_resolves_against_checkout_not_root() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    // `../wt-gd` is valid relative to root/g/w, not relative to the scan root
    // or to the process cwd.
    fs::create_dir_all(root.join("g/wt-gd")).unwrap();
    fs::write(root.join("g/wt-gd/commondir"), "../../common\n").unwrap();
    fs::create_dir_all(root.join("common")).unwrap();
    fs::create_dir_all(root.join("g/w")).unwrap();
    fs::write(root.join("g/w/.git"), "gitdir: ../wt-gd\n").unwrap();
    let found = find_repos(&root, 4);
    match kind_for(&found, &root.join("g/w")) {
        CheckoutKind::Linked {
            git_dir,
            common_dir,
        } => {
            assert_eq!(git_dir, &root.join("g/wt-gd"));
            assert_eq!(common_dir, &root.join("common"));
        }
        k => panic!("expected Linked, got {k:?}"),
    }
}

#[test]
fn symlinked_dot_git_and_commondir_still_classify() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let app = main_repo(&root, "app");
    let wt = root.join("wt");
    common::worktree_add(&app, &wt, "wt");
    // Move the real gitfile elsewhere and symlink `.git` to it.
    let real = root.join("real-gitfile");
    fs::rename(wt.join(".git"), &real).unwrap();
    symlink(&real, wt.join(".git")).unwrap();
    // Also symlink commondir inside the worktree's git dir.
    let gd = fs::read_to_string(&real).unwrap();
    let gd = PathBuf::from(gd.trim().strip_prefix("gitdir: ").unwrap());
    let cd = fs::read_to_string(gd.join("commondir")).unwrap();
    fs::remove_file(gd.join("commondir")).unwrap();
    fs::write(root.join("cd-real"), cd).unwrap();
    symlink(root.join("cd-real"), gd.join("commondir")).unwrap();
    assert!(matches!(
        kind_for(&scan_with_timeout(&root, 4), &wt),
        CheckoutKind::Linked { .. }
    ));
}
