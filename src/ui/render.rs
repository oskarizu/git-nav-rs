//! Plain-text table + ANSI helpers used as a non-TTY fallback.

use std::borrow::Cow;
use std::io::{self, Write};

use crate::git::RepoInfo;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const CYAN: &str = "\x1b[36m";

/// Replace every control character (C0, DEL and C1) with U+FFFD so
/// repo-derived strings cannot inject escape sequences into the terminal.
/// Borrows when nothing needs replacing.
pub fn sanitize(s: &str) -> Cow<'_, str> {
    if !s.chars().any(char::is_control) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .map(|c| if c.is_control() { '\u{fffd}' } else { c })
            .collect(),
    )
}

pub fn print_table(infos: &[RepoInfo], out: &mut impl Write) -> io::Result<()> {
    let headers = ["#", "REPO", "ORG", "BRANCH", "AUTHOR", "SHA", "STATUS"];
    let rows: Vec<[String; 7]> = infos
        .iter()
        .enumerate()
        .map(|(i, info)| {
            [
                (i + 1).to_string(),
                sanitize(&info.name).into_owned(),
                sanitize(&info.org).into_owned(),
                sanitize(&info.branch).into_owned(),
                sanitize(&info.author).into_owned(),
                sanitize(&info.sha).into_owned(),
                format_status_ansi(info),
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
    writeln!(out, "{BOLD}{}{RESET}", format_row(&header_row))?;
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

pub fn format_status_ansi(info: &RepoInfo) -> String {
    let mut parts: Vec<String> = Vec::new();
    if info.dirty > 0 {
        parts.push(format!("{YELLOW}{} changed{RESET}", info.dirty));
    } else {
        parts.push(format!("{GREEN}clean{RESET}"));
    }
    if info.ahead > 0 {
        parts.push(format!("{CYAN}\u{2191}{}{RESET}", info.ahead));
    }
    if info.behind > 0 {
        parts.push(format!("{RED}\u{2193}{}{RESET}", info.behind));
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
    strip_ansi(s).chars().count()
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
            org: "org".into(),
            author: "x\x1b]0;pwn\x07y".into(),
        };
        let mut buf: Vec<u8> = Vec::new();
        print_table(&[info], &mut buf).unwrap();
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
}
