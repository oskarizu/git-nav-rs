//! F5 verification: tree-aware filtering semantics through the public API.
use git_nav::git::{GroupInfo, RepoInfo};
use git_nav::model::CheckoutRole;
use git_nav::ui::rows::{ELBOW, RowKind, TEE, matching_count, visible_rows};
use std::collections::BTreeSet;

fn ri(name: &str, org: &str, branch: &str, author: &str) -> RepoInfo {
    RepoInfo {
        name: name.into(),
        path: format!("/r/{name}").into(),
        branch: branch.into(),
        sha: "abc1234".into(),
        ahead: 0,
        behind: 0,
        dirty: 0,
        status_ok: true,
        org: org.into(),
        author: author.into(),
    }
}

fn grp(main: RepoInfo, role: CheckoutRole, wts: Vec<RepoInfo>) -> GroupInfo {
    GroupInfo {
        main,
        main_role: role,
        worktrees: wts,
    }
}

fn mixed() -> Vec<GroupInfo> {
    vec![
        grp(
            ri("app", "acme", "main", "ann"),
            CheckoutRole::Main,
            vec![
                ri("app", "acme", "feat/slash", "ann"),
                ri("app-det", "acme", "(detached)", "ann"),
                ri("app-out", "acme", "zz", "ann"),
            ],
        ),
        grp(
            ri("lib.git", "acme", "(bare)", "ann"),
            CheckoutRole::Bare,
            vec![
                ri("lib-dev", "acme", "dev", "ann"),
                ri("lib-rel", "acme", "release", "ann"),
            ],
        ),
        grp(
            ri("solo", "other", "main", "bob"),
            CheckoutRole::Main,
            vec![],
        ),
    ]
}

fn labels(g: &[GroupInfo], f: &str) -> Vec<String> {
    visible_rows(g, f, &BTreeSet::new())
        .iter()
        .map(|r| r.label(g))
        .collect()
}

#[test]
fn rule1_empty_shows_everything_undimmed() {
    let g = mixed();
    let rows = visible_rows(&g, "", &BTreeSet::new());
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().all(|r| !r.dimmed));
    assert_eq!(matching_count(&rows), 8);
}

#[test]
fn rule2_header_match_shows_header_and_all_children() {
    let g = mixed();
    // name
    assert_eq!(labels(&g, "lib").len(), 3);
    // org (shared by app and lib groups, not solo)
    let rows = visible_rows(&g, "acme", &BTreeSet::new());
    assert_eq!(rows.len(), 7);
    assert!(rows.iter().all(|r| !r.dimmed));
    // header branch: "main" is the app header's branch (and solo's)
    let rows = visible_rows(&g, "main", &BTreeSet::new());
    assert!(!rows[0].dimmed);
    assert_eq!(rows.iter().filter(|r| r.group == 0).count(), 4);
    // author
    let rows = visible_rows(&g, "bob", &BTreeSet::new());
    assert_eq!(rows.len(), 1);
}

#[test]
fn rule3_child_match_dims_header_and_elbows_last_shown() {
    let g = mixed();
    let rows = visible_rows(&g, "zz", &BTreeSet::new());
    assert_eq!(rows.len(), 2);
    assert!(rows[0].dimmed);
    assert!(matches!(rows[0].kind, RowKind::Header { .. }));
    assert!(!rows[1].dimmed);
    assert_eq!(rows[1].prefix(), ELBOW);
    assert_eq!(matching_count(&rows), 1);
    let rows = visible_rows(&g, "det", &BTreeSet::new());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].prefix(), ELBOW);
}

#[test]
fn rule3_multiple_children_use_tee_then_elbow() {
    let mut g = mixed();
    g[0].worktrees[0].branch = "hit-a".into();
    g[0].worktrees[2].branch = "hit-b".into();
    let rows = visible_rows(&g, "hit-", &BTreeSet::new());
    assert_eq!(rows.len(), 3);
    assert!(rows[0].dimmed);
    assert_eq!(rows[1].prefix(), TEE);
    assert_eq!(rows[2].prefix(), ELBOW);
}

#[test]
fn rule4_singles_match_as_before() {
    let g = mixed();
    for f in ["solo", "other", "bob"] {
        let rows = visible_rows(&g, f, &BTreeSet::new());
        let singles: Vec<_> = rows.iter().filter(|r| r.kind == RowKind::Single).collect();
        assert_eq!(singles.len(), 1, "{f}");
        assert!(!singles[0].dimmed);
    }
    assert!(visible_rows(&g, "qqq", &BTreeSet::new()).is_empty());
}

#[test]
fn rule5_children_do_not_match_on_org() {
    let mut g = mixed();
    g[0].main.org = "hdrorg".into();
    g[0].worktrees[0].org = "childonlyorg".into();
    // matches no header field, no child name/branch/author
    assert!(visible_rows(&g, "childonlyorg", &BTreeSet::new()).is_empty());
    // header org match still shows all children
    assert_eq!(visible_rows(&g, "hdrorg", &BTreeSet::new()).len(), 4);
}

#[test]
fn adv_filter_matching_header_and_a_child_shows_all_children_undimmed() {
    let g = mixed();
    // "app" matches header name AND children names app/app-det/app-out
    let rows = visible_rows(&g, "app", &BTreeSet::new());
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| !r.dimmed));
    assert_eq!(rows[3].prefix(), ELBOW);
    assert_eq!(rows[1].prefix(), TEE);
}

#[test]
fn adv_children_in_two_groups_give_two_dimmed_headers() {
    let g = mixed();
    // "e" in children only? use a unique token placed on one child per group
    let mut g = g;
    g[0].worktrees[2].branch = "uniqtok".into();
    g[1].worktrees[1].branch = "uniqtok".into();
    let rows = visible_rows(&g, "uniqtok", &BTreeSet::new());
    assert_eq!(rows.len(), 4);
    let dimmed: Vec<_> = rows.iter().filter(|r| r.dimmed).collect();
    assert_eq!(dimmed.len(), 2);
    assert!(rows[0].dimmed && rows[2].dimmed);
    assert_eq!(matching_count(&rows), 2);
    assert_eq!(rows[1].prefix(), ELBOW);
    assert_eq!(rows[3].prefix(), ELBOW);
}

#[test]
fn adv_bare_filter_matches_only_bare_header() {
    let g = mixed();
    let rows = visible_rows(&g, "(bare)", &BTreeSet::new());
    // header matches via branch "(bare)" -> header + all children, none dimmed
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| !r.dimmed));
    assert_eq!(rows[0].group, 1);
    assert_eq!(rows[0].child, None);
    // children must not match "(bare)" themselves
    let mut g2 = mixed();
    g2[1].main.name = "zzz".into();
    g2[1].main.org = "q".into();
    g2[1].main.author = "q".into();
    // still matched via branch only
    assert_eq!(visible_rows(&g2, "(bare)", &BTreeSet::new()).len(), 3);
    g2[1].main.branch = "x".into();
    assert!(visible_rows(&g2, "(bare)", &BTreeSet::new()).is_empty());
}

#[test]
fn adv_prefix_glyphs_are_not_matchable() {
    let g = mixed();
    for f in [
        "\u{251c}",
        "\u{2500}",
        "\u{2514}",
        "\u{251c}\u{2500}",
        "\u{2514}\u{2500} ",
    ] {
        assert!(
            visible_rows(&g, f, &BTreeSet::new()).is_empty(),
            "{f:?} matched"
        );
    }
    // a filter whose chars would only be satisfiable by crossing the prefix
    // into the label, e.g. "\u{2500} zz"
    assert!(visible_rows(&g, "\u{2500} zz", &BTreeSet::new()).is_empty());
}

#[test]
fn adv_branch_fallback_label_is_matchable_by_branch_only_when_name_differs() {
    let g = mixed();
    // child[0] has name "app" == header, label falls back to branch "feat/slash"
    assert!(labels(&g, "slash").iter().any(|l| l.contains("feat/slash")));
    let rows = visible_rows(&g, "slash", &BTreeSet::new());
    assert_eq!(rows.len(), 2);
    assert!(rows[0].dimmed);
    assert_eq!(rows[1].child, Some(0));
    assert_eq!(rows[1].path(&g), std::path::Path::new("/r/app"));
    // label for a (detached) child
    let rows = visible_rows(&g, "(detached)", &BTreeSet::new());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].child, Some(1));
    // empty-name child with branch label
    let mut g = mixed();
    g[0].worktrees[1].name = String::new();
    g[0].worktrees[1].branch = "feat/anon".into();
    let rows = visible_rows(&g, "anon", &BTreeSet::new());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].child, Some(1));
    assert!(rows[1].label(&g).contains("feat/anon"));
}

#[test]
fn adv_case_insensitive_and_unicode() {
    let g = mixed();
    assert_eq!(visible_rows(&g, "ZZ", &BTreeSet::new()).len(), 2);
    assert_eq!(visible_rows(&g, "LIB", &BTreeSet::new()).len(), 3);
}
