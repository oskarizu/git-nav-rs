//! F4 verification: tree rows, labels, paths, and fallback numbering.
use git_nav::git::{GroupInfo, RepoInfo};
use git_nav::model::CheckoutRole;
use git_nav::ui::render::print_table;
use git_nav::ui::rows::{ELBOW, RowKind, TEE, visible_rows};
use std::collections::BTreeSet;

fn ri(name: &str, path: &str, branch: &str) -> RepoInfo {
    RepoInfo {
        name: name.into(),
        path: path.into(),
        branch: branch.into(),
        sha: "abc1234".into(),
        ahead: 0,
        behind: 0,
        dirty: 0,
        status_ok: true,
        org: "o".into(),
        author: "a".into(),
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
            ri("app", "/r/app", "main"),
            CheckoutRole::Main,
            vec![
                ri("app", "/other/app", "feat/x"),
                ri("app", "/r/app-det", "(detached)"),
                ri("", "/r/anon", "feat/empty"),
                ri("app-z", "/out/app-z", "zz"),
            ],
        ),
        grp(
            ri("lib.git", "/r/lib.git", "(bare)"),
            CheckoutRole::Bare,
            vec![ri("lib-main", "/r/lib-main", "main")],
        ),
        grp(ri("solo", "/r/solo", "main"), CheckoutRole::Main, vec![]),
    ]
}

#[test]
fn prefixes_labels_and_paths_for_every_row_kind() {
    let g = mixed();
    let rows = visible_rows(&g, "", &BTreeSet::new());
    let got: Vec<(String, String)> = rows
        .iter()
        .map(|r| (r.label(&g), r.path(&g).display().to_string()))
        .collect();
    let want = [
        ("app", "/r/app"),
        // same dir name as header -> branch
        ("\u{251c}\u{2500} feat/x", "/other/app"),
        // detached + same name -> "(detached)" (branch string)
        ("\u{251c}\u{2500} (detached)", "/r/app-det"),
        // empty name -> branch
        ("\u{251c}\u{2500} feat/empty", "/r/anon"),
        ("\u{2514}\u{2500} app-z", "/out/app-z"),
        ("lib.git", "/r/lib.git"),
        ("\u{2514}\u{2500} lib-main", "/r/lib-main"),
        ("solo", "/r/solo"),
    ];
    let want: Vec<(String, String)> = want
        .iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect();
    assert_eq!(got, want);
    assert_eq!(TEE, "\u{251c}\u{2500} ");
    assert_eq!(ELBOW, "\u{2514}\u{2500} ");
    assert_eq!(
        rows[5].kind,
        RowKind::Header {
            has_children: true,
            collapsed: false
        }
    );
    assert_eq!(rows[7].kind, RowKind::Single);
}

#[test]
fn fallback_numbering_matches_row_order_and_shows_prefix() {
    let g = mixed();
    let mut buf = Vec::new();
    print_table(&g, &mut buf, false).unwrap();
    let text = String::from_utf8(buf).unwrap();
    assert!(text.contains("\u{251c}\u{2500} feat/x"), "{text}");
    assert!(text.contains("\u{2514}\u{2500} lib-main"), "{text}");
    let nums: Vec<&str> = text
        .lines()
        .skip(2)
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    let want: Vec<String> = (1..=visible_rows(&g, "", &BTreeSet::new()).len())
        .map(|n| n.to_string())
        .collect();
    assert_eq!(nums, want);
}

#[test]
fn fallback_sanitises_child_labels() {
    let g = vec![grp(
        ri("app", "/r/app", "main"),
        CheckoutRole::Main,
        vec![ri("wt\u{202e}x\x1b[31my", "/r/w", "b")],
    )];
    let mut buf = Vec::new();
    print_table(&g, &mut buf, false).unwrap();
    let t = String::from_utf8(buf).unwrap();
    assert!(!t.contains('\u{202e}') && !t.contains('\x1b'), "{t:?}");
    assert!(t.contains("wt\u{fffd}x\u{fffd}[31my"), "{t:?}");
}

#[test]
fn filter_marks_last_visible_child_with_elbow() {
    let g = mixed();
    let rows = visible_rows(&g, "feat", &BTreeSet::new());
    // Dimmed context header, then feat/x and feat/empty.
    assert_eq!(rows.len(), 3);
    assert!(rows[0].dimmed);
    assert_eq!(rows[1].prefix(), TEE);
    assert_eq!(rows[2].prefix(), ELBOW);
}
