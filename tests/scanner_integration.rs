//! Integration test that exercises scanner + git module against a real
//! on-disk git repo (created with `git init`), rather than the fake `.git`
//! dirs used in the unit tests.

use std::fs;

use git_nav::scanner::{CheckoutKind, find_repos};

use tempfile::TempDir;

mod common;

#[test]
fn scan_then_group_infos_returns_expected_repo() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let repo = root.join("my-repo");
    fs::create_dir(&repo).unwrap();
    common::init_repo(&repo);
    fs::write(repo.join("README.md"), "hello").unwrap();

    let found = git_nav::scanner::find_repos(root, 4);
    assert_eq!(found.len(), 1);
    assert!(found[0].path.ends_with("my-repo"));

    let groups = git_nav::model::build_groups(found, None);
    let infos =
        git_nav::git::GroupInfo::flatten(git_nav::git::gather_group_infos(&groups, None, true));
    assert_eq!(infos.len(), 1);
    let info = &infos[0];
    assert_eq!(info.name, "my-repo");
    // No commits yet, so sha stays as "-" and dirty picks up the untracked file.
    assert_eq!(info.sha, "-");
    assert_eq!(info.branch, "main");
    assert!(info.dirty >= 1);
    // No remote configured → org falls back to "-".
    assert_eq!(info.org, "-");
}

#[test]
fn nonexistent_root_yields_empty_list() {
    let tmp = TempDir::new().unwrap();
    let ghost = tmp.path().join("does-not-exist");
    let repos = git_nav::scanner::find_repos(&ghost, 4);
    assert!(repos.is_empty());
}

#[test]
fn linked_worktree_in_root_is_classified() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let app = root.join("app");
    fs::create_dir(&app).unwrap();
    common::init_repo(&app);
    common::commit_file(&app, "a.txt", "a");
    common::worktree_add(&app, &root.join("app-feat"), "feat");

    let found = find_repos(&root, 4);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].path, root.join("app"));
    assert_eq!(
        found[0].kind,
        CheckoutKind::Main {
            git_dir: root.join("app/.git")
        }
    );
    assert_eq!(found[1].path, root.join("app-feat"));
    match &found[1].kind {
        CheckoutKind::Linked {
            git_dir,
            common_dir,
        } => {
            assert_eq!(common_dir, &root.join("app/.git").canonicalize().unwrap());
            assert!(git_dir.starts_with(root.join("app/.git/worktrees")));
        }
        other => panic!("expected Linked, got {other:?}"),
    }
}

#[test]
fn worktree_in_hidden_dir_is_not_found() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let app = root.join("app");
    fs::create_dir(&app).unwrap();
    common::init_repo(&app);
    common::commit_file(&app, "a.txt", "a");
    common::worktree_add(&app, &app.join(".worktrees/x"), "x");
    assert!(app.join(".worktrees/x/.git").exists());

    let found = find_repos(&root, 4);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, app);
}
