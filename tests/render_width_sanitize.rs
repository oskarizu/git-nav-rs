//! Task 2.6 verification: sanitize ranges and table alignment.
use std::borrow::Cow;

use git_nav::git::{GroupInfo, RepoInfo};
use git_nav::model::CheckoutRole;
use git_nav::ui::render::{print_table, sanitize, strip_ansi, vlen};
use unicode_width::UnicodeWidthStr;

fn info(name: &str) -> RepoInfo {
    RepoInfo {
        name: name.into(),
        path: "/tmp/x".into(),
        branch: "main".into(),
        sha: "abc1234".into(),
        ahead: 0,
        behind: 0,
        dirty: 0,
        status_ok: true,
        org: "ORGX".into(),
        author: "me".into(),
    }
}

fn table(names: &[&str]) -> String {
    let infos: Vec<GroupInfo> = names
        .iter()
        .map(|n| GroupInfo {
            main: info(n),
            main_role: CheckoutRole::Main,
            worktrees: Vec::new(),
        })
        .collect();
    let mut buf = Vec::new();
    print_table(&infos, &mut buf, false).unwrap();
    String::from_utf8(buf).unwrap()
}

fn org_cols(text: &str) -> Vec<usize> {
    text.lines()
        .filter(|l| l.contains("ORGX"))
        .map(|l| l[..l.find("ORGX").unwrap()].width())
        .collect()
}

fn assert_aligned(names: &[&str]) {
    let t = table(names);
    let cols = org_cols(&t);
    assert_eq!(cols.len(), names.len(), "{t}");
    assert!(cols.iter().all(|c| *c == cols[0]), "{cols:?}\n{t}");
}

#[test]
fn ranges_replaced_at_endpoints() {
    let ranges: &[(u32, u32)] = &[
        (0x200b, 0x200f),
        (0x202a, 0x202e),
        (0x2060, 0x2064),
        (0x2066, 0x2069),
        (0xfeff, 0xfeff),
        (0x061c, 0x061c),
    ];
    for &(lo, hi) in ranges {
        for cp in lo..=hi {
            let c = char::from_u32(cp).unwrap();
            assert_eq!(sanitize(&format!("a{c}b")), "a\u{fffd}b", "U+{cp:04X}");
        }
    }
}

#[test]
fn neighbours_of_ranges_untouched() {
    // 200A hair space, 2010 hyphen, 2029 para sep, 202F NNBSP, 205F MMSP,
    // 2065 unassigned, 206A..206F deprecated (not listed), 061B, 061D, FEFE, FF00
    for cp in [
        0x200au32, 0x2010, 0x2029, 0x202f, 0x205f, 0x2065, 0x206a, 0x206f, 0x061b, 0x061d, 0xfefe,
        0xff00,
    ] {
        let c = char::from_u32(cp).unwrap();
        if c.is_control() {
            continue;
        }
        let s = format!("a{c}b");
        assert!(
            matches!(sanitize(&s), Cow::Borrowed(_)),
            "U+{cp:04X} was replaced"
        );
    }
}

#[test]
fn legitimate_text_is_borrowed() {
    for s in [
        "café",
        "e\u{301}",
        "日本語",
        "مرحبا",
        "שלום",
        "🦀",
        "👨‍👩‍👧",
        "plain",
    ] {
        // ZWJ (U+200D) is in the listed range, so the ZWJ family is expected to change.
        let r = sanitize(s);
        if s.contains('\u{200d}') {
            assert!(matches!(r, Cow::Owned(_)));
        } else {
            assert!(matches!(r, Cow::Borrowed(_)), "{s}");
        }
    }
}

#[test]
fn align_cjk_emoji_combining() {
    assert_aligned(&["alpha", "日本語", "🦀🦀", "cafe\u{301}", "e\u{301}e\u{301}"]);
}

#[test]
fn align_zwj_sequence_measured_after_sanitise() {
    // ZWJ is replaced by U+FFFD, so the printed string is three emoji + 2 FFFD.
    assert_aligned(&["alpha", "👨\u{200d}👩\u{200d}👧"]);
}

#[test]
fn align_name_that_becomes_fffd() {
    assert_aligned(&["alpha", "\u{202e}\u{200b}\u{feff}", "a\u{202e}b"]);
}

#[test]
fn vlen_is_display_width_and_ignores_ansi() {
    assert_eq!(vlen("日本"), 4);
    assert_eq!(vlen("e\u{301}"), 1);
    assert_eq!(vlen("\x1b[31mab\x1b[0m"), 2);
    assert_eq!(strip_ansi("\x1b[31mab\x1b[0m"), "ab");
}

#[test]
fn colourless_table_has_no_escape() {
    assert!(!table(&["a"]).contains('\x1b'));
}
