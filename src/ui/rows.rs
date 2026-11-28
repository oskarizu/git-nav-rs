//! Shared view-model: the ordered, filtered rows both the TUI and the non-TTY
//! fallback display and number. A row points back into the `GroupInfo` slice
//! and resolves to the [`RepoInfo`] it shows and the path Enter selects.
//!
//! Group order is the model's (header name, case-insensitive); children keep
//! the model's order (branch, then path).
//!
//! Filter semantics (tree-aware): a matching header shows all its children; a
//! non-matching header with matching children is shown as dimmed context
//! together with only those children; a single matches on its own fields.
//!
//! Folding: a group in the `collapsed` set shows only its header (`(+N)`).
//! An active filter ignores the set, so matches are never hidden; the fold
//! applies again once the filter is cleared.

use std::collections::BTreeSet;
use std::path::Path;

use crate::git::{GroupInfo, RepoInfo};
use crate::ui::fuzzy;

/// Tree prefix of a child that has later visible siblings.
pub const TEE: &str = "\u{251c}\u{2500} ";
/// Tree prefix of the last visible child of a group.
pub const ELBOW: &str = "\u{2514}\u{2500} ";

/// What a visible row represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// The header of a group that has worktrees.
    Header { has_children: bool, collapsed: bool },
    /// A linked worktree; `last` when no visible sibling follows.
    Child { last: bool },
    /// A group without worktrees: rendered like a flat repo, no prefix.
    Single,
}

/// One displayed row. `child` is `None` for the group's header (or single)
/// and the index into `GroupInfo::worktrees` for a child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleRow {
    pub group: usize,
    pub child: Option<usize>,
    pub kind: RowKind,
    /// A header shown only as context for matching children (it did not match
    /// the filter itself). Still selectable; Enter goes to its main checkout.
    pub dimmed: bool,
}

impl VisibleRow {
    /// The info this row shows.
    #[must_use]
    pub fn info<'a>(&self, groups: &'a [GroupInfo]) -> &'a RepoInfo {
        let g = &groups[self.group];
        match self.child {
            None => &g.main,
            Some(c) => &g.worktrees[c],
        }
    }

    /// The path Enter selects: the main checkout (or the bare dir) for a
    /// header, the worktree for a child.
    #[must_use]
    pub fn path<'a>(&self, groups: &'a [GroupInfo]) -> &'a Path {
        &self.info(groups).path
    }

    /// Tree prefix of the REPO column: empty except for children.
    #[must_use]
    pub fn prefix(&self) -> &'static str {
        match self.kind {
            RowKind::Child { last: false } => TEE,
            RowKind::Child { last: true } => ELBOW,
            RowKind::Header { .. } | RowKind::Single => "",
        }
    }

    /// Name part of the REPO column, unsanitised: the header name (with a
    /// `(+N)` count when collapsed), or the worktree's display name. That is
    /// its directory name unless that is empty or identical to the header's,
    /// in which case its branch is used.
    #[must_use]
    pub fn name(&self, groups: &[GroupInfo]) -> String {
        let info = self.info(groups);
        match self.kind {
            RowKind::Single => info.name.clone(),
            RowKind::Header {
                has_children,
                collapsed,
            } => {
                if collapsed && has_children {
                    format!("{} (+{})", info.name, groups[self.group].worktrees.len())
                } else {
                    info.name.clone()
                }
            }
            RowKind::Child { .. } => {
                let header = &groups[self.group].main.name;
                if info.name.is_empty() || info.name == *header {
                    info.branch.clone()
                } else {
                    info.name.clone()
                }
            }
        }
    }

    /// Full REPO cell text: [`prefix`](Self::prefix) plus [`name`](Self::name).
    #[must_use]
    pub fn label(&self, groups: &[GroupInfo]) -> String {
        format!("{}{}", self.prefix(), self.name(groups))
    }
}

/// Number of rows with no filter and nothing collapsed.
#[must_use]
pub fn total_rows(groups: &[GroupInfo]) -> usize {
    groups.iter().map(|g| 1 + g.worktrees.len()).sum()
}

/// Header or single: matches on name, org, branch or author.
fn matches_header(filter: &str, r: &RepoInfo) -> bool {
    filter.is_empty()
        || fuzzy::matches(filter, &r.name)
        || fuzzy::matches(filter, &r.org)
        || fuzzy::matches(filter, &r.branch)
        || fuzzy::matches(filter, &r.author)
}

/// Child: matches on its own fields only (dir name, branch, author). The org
/// is shared with the header, so an org match is a header match.
fn matches_child(filter: &str, r: &RepoInfo) -> bool {
    filter.is_empty()
        || fuzzy::matches(filter, &r.name)
        || fuzzy::matches(filter, &r.branch)
        || fuzzy::matches(filter, &r.author)
}

/// Rows that match the filter themselves, i.e. every row except dimmed
/// context headers. This is what the match counter shows.
#[must_use]
pub fn matching_count(rows: &[VisibleRow]) -> usize {
    rows.iter().filter(|r| !r.dimmed).count()
}

/// Rows to display for `filter`, in display order. An empty filter keeps every
/// row. A matching header keeps all its children; otherwise only matching
/// children are kept, under a dimmed context header. `last` is relative to the
/// visible children. Groups (by index) in `collapsed` show only their header,
/// but only while `filter` is empty.
#[must_use]
pub fn visible_rows(
    groups: &[GroupInfo],
    filter: &str,
    collapsed: &BTreeSet<usize>,
) -> Vec<VisibleRow> {
    let mut rows = Vec::new();
    for (group, g) in groups.iter().enumerate() {
        let has_children = !g.worktrees.is_empty();
        let is_collapsed = has_children && filter.is_empty() && collapsed.contains(&group);
        let header_matches = matches_header(filter, &g.main);
        let shown: Vec<usize> = (0..g.worktrees.len())
            .filter(|&c| header_matches || matches_child(filter, &g.worktrees[c]))
            .collect();
        if !header_matches && shown.is_empty() {
            continue;
        }
        rows.push(VisibleRow {
            group,
            child: None,
            kind: if has_children {
                RowKind::Header {
                    has_children,
                    collapsed: is_collapsed,
                }
            } else {
                RowKind::Single
            },
            dimmed: !header_matches,
        });
        if is_collapsed {
            continue;
        }
        for (n, &c) in shown.iter().enumerate() {
            rows.push(VisibleRow {
                group,
                child: Some(c),
                kind: RowKind::Child {
                    last: n + 1 == shown.len(),
                },
                dimmed: false,
            });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CheckoutRole;
    use std::path::PathBuf;

    fn ri(name: &str, org: &str, branch: &str, author: &str) -> RepoInfo {
        RepoInfo {
            name: name.into(),
            path: format!("/tmp/{name}").into(),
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

    fn single(info: RepoInfo) -> GroupInfo {
        GroupInfo {
            main: info,
            main_role: CheckoutRole::Main,
            worktrees: Vec::new(),
        }
    }

    fn singles(infos: Vec<RepoInfo>) -> Vec<GroupInfo> {
        infos.into_iter().map(single).collect()
    }

    fn idxs(rows: &[VisibleRow]) -> Vec<usize> {
        rows.iter().map(|r| r.group).collect()
    }

    fn wt(dir: &str, branch: &str) -> RepoInfo {
        let mut i = ri(dir, "o", branch, "-");
        i.path = format!("/wt/{dir}").into();
        i
    }

    fn tree() -> Vec<GroupInfo> {
        vec![
            single(ri("alone", "o", "main", "-")),
            GroupInfo {
                main: ri("api", "o", "main", "-"),
                main_role: CheckoutRole::Main,
                worktrees: vec![wt("api-a", "feat/a"), wt("api", "feat/b")],
            },
        ]
    }

    #[test]
    fn empty_filter_returns_all() {
        let groups = singles(vec![ri("a", "o", "main", "-"), ri("b", "o", "main", "-")]);
        assert_eq!(
            idxs(&visible_rows(&groups, "", &BTreeSet::new())),
            vec![0, 1]
        );
    }

    #[test]
    fn empty_filter_keeps_every_row_in_order() {
        let groups = singles(vec![
            ri("c", "o", "main", "-"),
            ri("a", "o", "main", "-"),
            ri("b", "o", "main", "-"),
        ]);
        let rows = visible_rows(&groups, "", &BTreeSet::new());
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.kind == RowKind::Single));
        let names: Vec<&str> = rows.iter().map(|r| r.info(&groups).name.as_str()).collect();
        assert_eq!(names, ["c", "a", "b"]);
    }

    #[test]
    fn filter_matches_name_org_or_branch() {
        let groups = singles(vec![
            ri("api-gateway", "acme", "main", "-"),
            ri("billing-svc", "acme", "feat/x", "-"),
            ri("website", "personal", "main", "-"),
        ]);
        assert_eq!(
            idxs(&visible_rows(&groups, "bill", &BTreeSet::new())),
            vec![1]
        );
        assert_eq!(
            idxs(&visible_rows(&groups, "person", &BTreeSet::new())),
            vec![2]
        );
        assert_eq!(
            idxs(&visible_rows(&groups, "feat", &BTreeSet::new())),
            vec![1]
        );
    }

    #[test]
    fn filter_matches_author() {
        let groups = singles(vec![
            ri("api-gateway", "acme", "main", "Oscar García"),
            ri("billing-svc", "acme", "feat/x", "Ada Lovelace"),
        ]);
        assert_eq!(
            idxs(&visible_rows(&groups, "oscar", &BTreeSet::new())),
            vec![0]
        );
        assert_eq!(
            idxs(&visible_rows(&groups, "ada", &BTreeSet::new())),
            vec![1]
        );
    }

    #[test]
    fn row_resolves_to_original_entry_after_filtering() {
        let groups = singles(vec![
            ri("api-gateway", "acme", "main", "-"),
            ri("billing-svc", "acme", "feat/x", "-"),
            ri("website", "personal", "main", "-"),
        ]);
        let rows = visible_rows(&groups, "web", &BTreeSet::new());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].info(&groups).name, "website");
    }

    #[test]
    fn group_rows_are_header_then_children() {
        let groups = tree();
        let rows = visible_rows(&groups, "", &BTreeSet::new());
        let kinds: Vec<RowKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                RowKind::Single,
                RowKind::Header {
                    has_children: true,
                    collapsed: false
                },
                RowKind::Child { last: false },
                RowKind::Child { last: true },
            ]
        );
        assert_eq!(rows.len(), total_rows(&groups));
        assert_eq!(rows[3].child, Some(1));
    }

    #[test]
    fn paths_map_header_to_main_and_child_to_worktree() {
        let groups = tree();
        let rows = visible_rows(&groups, "", &BTreeSet::new());
        assert_eq!(rows[1].path(&groups), PathBuf::from("/tmp/api"));
        assert_eq!(rows[2].path(&groups), PathBuf::from("/wt/api-a"));
        assert_eq!(rows[3].path(&groups), PathBuf::from("/wt/api"));
    }

    #[test]
    fn bare_header_maps_to_the_bare_dir() {
        let mut bare = ri("repo.git", "o", "(bare)", "-");
        bare.status_ok = false;
        let groups = vec![GroupInfo {
            main: bare,
            main_role: CheckoutRole::Bare,
            worktrees: vec![wt("main", "main")],
        }];
        let rows = visible_rows(&groups, "", &BTreeSet::new());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path(&groups), PathBuf::from("/tmp/repo.git"));
        assert_eq!(rows[1].path(&groups), PathBuf::from("/wt/main"));
    }

    #[test]
    fn labels_use_dir_name_or_branch_fallback() {
        let groups = tree();
        let rows = visible_rows(&groups, "", &BTreeSet::new());
        assert_eq!(rows[0].label(&groups), "alone");
        assert_eq!(rows[1].label(&groups), "api");
        assert_eq!(rows[2].label(&groups), "\u{251c}\u{2500} api-a");
        // Same directory name as the header: the branch is shown instead.
        assert_eq!(rows[3].label(&groups), "\u{2514}\u{2500} feat/b");
    }

    #[test]
    fn collapsed_header_label_has_count() {
        let groups = tree();
        let row = VisibleRow {
            group: 1,
            child: None,
            kind: RowKind::Header {
                has_children: true,
                collapsed: true,
            },
            dimmed: false,
        };
        assert_eq!(row.label(&groups), "api (+2)");
    }

    #[test]
    fn child_filter_marks_last_among_visible() {
        let groups = tree();
        let rows = visible_rows(&groups, "feat/a", &BTreeSet::new());
        // Dimmed context header, then the one matching child.
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].kind, RowKind::Child { last: true });
        assert_eq!(rows[1].child, Some(0));
    }

    fn two_wt_group() -> Vec<GroupInfo> {
        vec![GroupInfo {
            main: ri("api", "acme", "main", "Ada"),
            main_role: CheckoutRole::Main,
            worktrees: vec![
                wt("api-a", "feat/a"),
                wt("api-b", "feat/b"),
                wt("api-c", "feat/c"),
            ],
        }]
    }

    #[test]
    fn header_match_shows_all_children() {
        let groups = two_wt_group();
        let rows = visible_rows(&groups, "api", &BTreeSet::new());
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| !r.dimmed));
        assert_eq!(matching_count(&rows), 4);
    }

    #[test]
    fn org_match_shows_all_children() {
        // wt() children carry org "o"; the header's org is "acme".
        let groups = two_wt_group();
        let rows = visible_rows(&groups, "acme", &BTreeSet::new());
        assert_eq!(rows.len(), 4);
        assert!(!rows[0].dimmed);
        // The same text does not match children on their own (org is shared).
        let mut g = two_wt_group();
        g[0].main.name = "zzz".into();
        g[0].main.org = "other".into();
        g[0].main.branch = "x".into();
        g[0].main.author = "x".into();
        g[0].worktrees[0].org = "acme".into();
        assert!(visible_rows(&g, "acme", &BTreeSet::new()).is_empty());
    }

    #[test]
    fn child_match_shows_dimmed_header_and_only_matching_children() {
        let groups = two_wt_group();
        let rows = visible_rows(&groups, "feat/b", &BTreeSet::new());
        assert_eq!(rows.len(), 2);
        assert!(rows[0].dimmed);
        assert_eq!(rows[0].child, None);
        assert!(matches!(rows[0].kind, RowKind::Header { .. }));
        assert_eq!(rows[1].child, Some(1));
        assert!(!rows[1].dimmed);
        assert_eq!(matching_count(&rows), 1);
    }

    #[test]
    fn last_goes_on_last_visible_child_with_partial_match() {
        let mut g = two_wt_group();
        g[0].main.name = "zzz".into();
        g[0].main.org = "q".into();
        g[0].main.branch = "q".into();
        g[0].main.author = "q".into();
        g[0].worktrees[0].branch = "hit1".into();
        g[0].worktrees[1].branch = "miss".into();
        g[0].worktrees[2].branch = "hit2".into();
        for w in &mut g[0].worktrees {
            w.name = "w".into();
            w.author = "q".into();
        }
        let rows = visible_rows(&g, "hit", &BTreeSet::new());
        let kinds: Vec<RowKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(kinds[1], RowKind::Child { last: false });
        assert_eq!(kinds[2], RowKind::Child { last: true });
        assert_eq!(rows[2].child, Some(2));
    }

    #[test]
    fn no_match_returns_no_rows() {
        assert!(visible_rows(&tree(), "qqqq", &BTreeSet::new()).is_empty());
    }

    #[test]
    fn single_matches_like_before_and_is_never_dimmed() {
        let rows = visible_rows(&tree(), "alone", &BTreeSet::new());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, RowKind::Single);
        assert!(!rows[0].dimmed);
    }
}
