//! Plain-text table + ANSI helpers used as a non-TTY fallback.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::{self, Write};

use unicode_width::UnicodeWidthStr;

use crate::git::{GroupInfo, RepoInfo};
use crate::ui::rows::visible_rows;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const CYAN: &str = "\x1b[36m";

/// Bidi controls and invisible format characters that can visually spoof names.
fn is_spoofing(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
            | '\u{061c}'
    )
}

fn is_unsafe(c: char) -> bool {
    c.is_control() || is_spoofing(c)
}

/// Replace every control character (C0, DEL and C1) and every bidi or
/// zero-width format character with U+FFFD so repo-derived strings cannot
/// inject escape sequences or spoof names in the terminal.
/// Borrows when nothing needs replacing.
pub fn sanitize(s: &str) -> Cow<'_, str> {
    if !s.chars().any(is_unsafe) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .map(|c| if is_unsafe(c) { '\u{fffd}' } else { c })
            .collect(),
    )
}

/// Print the fallback table, numbered like the TUI rows. SGR colour codes are
/// emitted only when `color` is set. The REPO column shows the tree label (prefix
/// plus sanitised name); widths use display width, so CJK names stay aligned.
pub fn print_table(groups: &[GroupInfo], out: &mut impl Write, color: bool) -> io::Result<()> {
    let headers = ["#", "REPO", "ORG", "BRANCH", "AUTHOR", "SHA", "STATUS"];
    let rows: Vec<[String; 7]> = visible_rows(groups, "", &BTreeSet::new())
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let info = row.info(groups);
            [
                (i + 1).to_string(),
                format!("{}{}", row.prefix(), sanitize(&row.name(groups))),
                sanitize(&info.org).into_owned(),
                sanitize(&info.branch).into_owned(),
                sanitize(&info.author).into_owned(),
                sanitize(&info.sha).into_owned(),
                format_status(info, color),
            ]
        })
        .collect();

    let mut widths = [0usize; 7];
    for (c, h) in headers.iter().enumerate() {
        widths[c] = vlen(h);
    }
    for row in &rows {
        for c in 0..7 {
            widths[c] = widths[c].max(vlen(&row[c]));
        }
    }

    let format_row = |row: &[String]| -> String {
        row.iter()
            .enumerate()
            .map(|(c, cell)| {
                let pad = widths[c].saturating_sub(vlen(cell));
                format!("{}{}", cell, " ".repeat(pad))
            })
            .collect::<Vec<_>>()
            .join("  ")
    };

    let header_row: Vec<String> = headers.iter().map(ToString::to_string).collect();
    if color {
        writeln!(out, "{BOLD}{}{RESET}", format_row(&header_row))?;
    } else {
        writeln!(out, "{}", format_row(&header_row))?;
    }
    writeln!(
        out,
        "{}",
        widths
            .iter()
            .map(|w| "-".repeat(*w))
            .collect::<Vec<_>>()
            .join("  ")
    )?;
    for row in &rows {
        writeln!(out, "{}", format_row(row))?;
    }
    Ok(())
}

pub fn format_status(info: &RepoInfo, color: bool) -> String {
    let paint = |code: &str, text: String| {
        if color {
            format!("{code}{text}{RESET}")
        } else {
            text
        }
    };
    if !info.status_ok {
        return "-".to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    if info.dirty > 0 {
        parts.push(paint(YELLOW, format!("{} changed", info.dirty)));
    } else {
        parts.push(paint(GREEN, "clean".to_string()));
    }
    if info.ahead > 0 {
        parts.push(paint(CYAN, format!("\u{2191}{}", info.ahead)));
    }
    if info.behind > 0 {
        parts.push(paint(RED, format!("\u{2193}{}", info.behind)));
    }
    parts.join(" ")
}

pub fn strip_ansi(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for nc in chars.by_ref() {
                if nc == 'm' {
                    break;
                }
            }
            continue;
        }
        result.push(c);
    }
    result
}

pub fn vlen(s: &str) -> usize {
    strip_ansi(s).width()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_removes_ansi_sequences() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m"), "red");
        assert_eq!(strip_ansi("plain"), "plain");
        assert_eq!(
            strip_ansi("\x1b[1;33mbold-yellow\x1b[0mtail"),
            "bold-yellowtail"
        );
    }

    #[test]
    fn vlen_ignores_ansi() {
        assert_eq!(vlen("\x1b[31mabc\x1b[0m"), 3);
    }

    #[test]
    fn sanitize_replaces_controls() {
        let out = sanitize("a\x1b[31mb\nc\u{9b}d\x7f");
        assert_eq!(out, "a\u{fffd}[31mb\u{fffd}c\u{fffd}d\u{fffd}");
        assert!(!out.contains(['\x1b', '\n', '\u{9b}', '\x7f']));
        assert!(matches!(sanitize("plain"), Cow::Borrowed("plain")));
    }

    #[test]
    fn print_table_neutralises_escapes() {
        let info = RepoInfo {
            name: "n\x1b[2Jame".into(),
            path: "/tmp/x".into(),
            branch: "b\x1b[2Jr".into(),
            sha: "abc1234".into(),
            ahead: 1,
            behind: 1,
            dirty: 1,
            status_ok: true,
            org: "org".into(),
            author: "x\x1b]0;pwn\x07y".into(),
        };
        let mut buf: Vec<u8> = Vec::new();
        print_table(&[single(info)], &mut buf, true).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(!text.contains('\x07'));
        assert!(!text.contains("\x1b]0;"));
        assert!(!text.contains("\x1b[2J"));
        let bytes = text.as_bytes();
        let mut escs = 0;
        for (i, _) in bytes.iter().enumerate().filter(|(_, b)| **b == 0x1b) {
            escs += 1;
            let rest = &text[i + 1..];
            let body = rest.strip_prefix('[').expect("ESC not followed by [");
            let end = body.find('m').expect("SGR not terminated");
            assert!(body[..end].chars().all(|c| c.is_ascii_digit() || c == ';'));
        }
        assert!(escs > 0);
    }

    fn single(info: RepoInfo) -> GroupInfo {
        GroupInfo {
            main: info,
            main_role: crate::model::CheckoutRole::Main,
            worktrees: Vec::new(),
        }
    }

    fn info(name: &str) -> RepoInfo {
        RepoInfo {
            name: name.into(),
            path: "/tmp/x".into(),
            branch: "main".into(),
            sha: "abc1234".into(),
            ahead: 1,
            behind: 0,
            dirty: 1,
            status_ok: true,
            org: "org".into(),
            author: "me".into(),
        }
    }

    fn table(infos: &[RepoInfo], color: bool) -> String {
        let mut buf: Vec<u8> = Vec::new();
        print_table(
            &infos.iter().cloned().map(single).collect::<Vec<_>>(),
            &mut buf,
            color,
        )
        .unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn unknown_status_is_a_dash() {
        let mut i = info("alpha");
        i.dirty = 0;
        i.status_ok = false;
        assert_eq!(format_status(&i, false), "-");
        assert_eq!(format_status(&i, true), "-");
    }

    #[test]
    fn no_color_has_no_escapes() {
        assert!(!table(&[info("alpha")], false).contains('\x1b'));
    }

    #[test]
    fn color_has_sgr_codes() {
        assert!(table(&[info("alpha")], true).contains("\x1b["));
    }

    #[test]
    fn wide_names_align_with_ascii() {
        let text = table(&[info("alpha"), info("日本語"), info("🦀🦀")], false);
        let cols: Vec<usize> = text
            .lines()
            .filter(|l| l.contains("org"))
            .map(|l| {
                let at = l.find("org").unwrap();
                l[..at].width()
            })
            .collect();
        assert_eq!(cols.len(), 3);
        assert!(cols.iter().all(|c| *c == cols[0]), "{cols:?}\n{text}");
    }

    #[test]
    fn tree_table_snapshot() {
        let mut bare = info("lib.git");
        bare.branch = "(bare)".into();
        bare.sha = "-".into();
        bare.status_ok = false;
        bare.org = "-".into();
        bare.author = "-".into();
        let mut wt1 = info("wt-one");
        wt1.branch = "feat".into();
        let mut wt2 = info("日本語");
        wt2.branch = "fix".into();
        wt2.dirty = 0;
        wt2.ahead = 0;
        let groups = vec![
            GroupInfo {
                main: info("app"),
                main_role: crate::model::CheckoutRole::Main,
                worktrees: vec![wt1, wt2],
            },
            GroupInfo {
                main: bare,
                main_role: crate::model::CheckoutRole::Bare,
                worktrees: Vec::new(),
            },
            single(info("solo")),
        ];
        let mut buf: Vec<u8> = Vec::new();
        print_table(&groups, &mut buf, false).unwrap();
        let want = [
            "#  REPO       ORG  BRANCH  AUTHOR  SHA      STATUS      ",
            "-  ---------  ---  ------  ------  -------  ------------",
            "1  app        org  main    me      abc1234  1 changed \u{2191}1",
            "2  \u{251c}\u{2500} wt-one  org  feat    me      abc1234  1 changed \u{2191}1",
            "3  \u{2514}\u{2500} \u{65e5}\u{672c}\u{8a9e}  org  fix     me      abc1234  clean       ",
            "4  lib.git    -    (bare)  -       -        -           ",
            "5  solo       org  main    me      abc1234  1 changed \u{2191}1",
            "",
        ]
        .join("\n");
        assert_eq!(String::from_utf8(buf).unwrap(), want);
    }

    #[test]
    fn sanitize_replaces_spoofing_format_chars() {
        let out = sanitize("a\u{202e}b\u{200b}c\u{feff}d\u{061c}e\u{2066}f");
        assert_eq!(out, "a\u{fffd}b\u{fffd}c\u{fffd}d\u{fffd}e\u{fffd}f");
        assert!(matches!(sanitize("café"), Cow::Borrowed("café")));
        assert!(matches!(sanitize("日本語"), Cow::Borrowed("日本語")));
    }
}
