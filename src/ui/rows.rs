//! Shared view-model: the ordered, filtered rows both the TUI and the non-TTY
//! fallback display and number. Selection maps back to `infos[row.info_idx]`.

use crate::git::RepoInfo;
use crate::ui::fuzzy;

/// What a visible row represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Repo,
}

/// One displayed row, pointing back at its entry in the `infos` slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleRow {
    pub info_idx: usize,
    pub kind: RowKind,
}

/// Rows to display for `filter`, in display order. An empty filter keeps every row.
#[must_use]
pub fn visible_rows(infos: &[RepoInfo], filter: &str) -> Vec<VisibleRow> {
    infos
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            filter.is_empty()
                || fuzzy::matches(filter, &r.name)
                || fuzzy::matches(filter, &r.org)
                || fuzzy::matches(filter, &r.branch)
                || fuzzy::matches(filter, &r.author)
        })
        .map(|(info_idx, _)| VisibleRow {
            info_idx,
            kind: RowKind::Repo,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn idxs(rows: &[VisibleRow]) -> Vec<usize> {
        rows.iter().map(|r| r.info_idx).collect()
    }

    #[test]
    fn empty_filter_returns_all() {
        let infos = vec![ri("a", "o", "main", "-"), ri("b", "o", "main", "-")];
        assert_eq!(idxs(&visible_rows(&infos, "")), vec![0, 1]);
    }

    #[test]
    fn empty_filter_keeps_every_row_in_order() {
        let infos = vec![
            ri("c", "o", "main", "-"),
            ri("a", "o", "main", "-"),
            ri("b", "o", "main", "-"),
        ];
        let rows = visible_rows(&infos, "");
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.kind == RowKind::Repo));
        let names: Vec<&str> = rows
            .iter()
            .map(|r| infos[r.info_idx].name.as_str())
            .collect();
        assert_eq!(names, ["c", "a", "b"]);
    }

    #[test]
    fn filter_matches_name_org_or_branch() {
        let infos = vec![
            ri("api-gateway", "acme", "main", "-"),
            ri("billing-svc", "acme", "feat/x", "-"),
            ri("website", "personal", "main", "-"),
        ];
        assert_eq!(idxs(&visible_rows(&infos, "bill")), vec![1]);
        assert_eq!(idxs(&visible_rows(&infos, "person")), vec![2]);
        assert_eq!(idxs(&visible_rows(&infos, "feat")), vec![1]);
    }

    #[test]
    fn filter_matches_author() {
        let infos = vec![
            ri("api-gateway", "acme", "main", "Oscar García"),
            ri("billing-svc", "acme", "feat/x", "Ada Lovelace"),
        ];
        assert_eq!(idxs(&visible_rows(&infos, "oscar")), vec![0]);
        assert_eq!(idxs(&visible_rows(&infos, "ada")), vec![1]);
    }

    #[test]
    fn info_idx_maps_to_original_entry_after_filtering() {
        let infos = vec![
            ri("api-gateway", "acme", "main", "-"),
            ri("billing-svc", "acme", "feat/x", "-"),
            ri("website", "personal", "main", "-"),
        ];
        let rows = visible_rows(&infos, "web");
        assert_eq!(rows.len(), 1);
        assert_eq!(infos[rows[0].info_idx].name, "website");
    }
}
