//! Inline ratatui selector. Arrow keys navigate, type-to-filter narrows
//! the list, Enter picks, Esc/Ctrl-C quits. Rendered as a bottom-anchored
//! inline viewport on stderr, so the shell's scrollback context stays put
//! and stdout stays clean for the caller shell function.

use std::io;
use std::path::PathBuf;

use crossterm::cursor::{Hide, MoveToColumn, MoveUp, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, Clear, ClearType, disable_raw_mode, enable_raw_mode};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState};
use ratatui::{Terminal, TerminalOptions, Viewport};

use crate::git::{GroupInfo, RepoInfo};
use crate::ui::render::sanitize;
use crate::ui::rows::{VisibleRow, matching_count, total_rows, visible_rows};

/// Chrome rows around the table (filter line + table header line + hint).
const CHROME_ROWS: u16 = 4;
/// Never render smaller than this — below it the widget is unusable.
const MIN_HEIGHT: u16 = 6;
/// Never render taller than this even on huge terminals.
const MAX_HEIGHT: u16 = 20;

/// RAII guard that always restores the terminal on drop — including panic
/// unwinds. Skipping raw-mode teardown leaves the shell in a state some
/// terminals (notably Ghostty) read as "a command is still running", which
/// triggers a spurious close-window warning.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> crate::Result<Self> {
        enable_raw_mode()?;
        execute!(io::stderr(), Hide)?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stderr(), Show);
        let _ = disable_raw_mode();
    }
}

/// RAII helper that temporarily points stdout at `/dev/tty`.
///
/// Ratatui's inline viewport calls `crossterm::cursor::position()`, which
/// writes a CPR query (`\x1b[6n`) to stdout and reads the response from
/// stdin. When the shell wrapper runs `$(git-nav …)`, stdout is a pipe
/// (not the tty), so the query vanishes and crossterm times out. We
/// redirect stdout to `/dev/tty` for the picker's lifetime, then restore
/// it so the selected path still lands in the wrapper's pipe.
#[cfg(unix)]
struct StdoutToTty {
    saved: libc::c_int,
}

#[cfg(unix)]
impl StdoutToTty {
    fn install() -> crate::Result<Self> {
        use std::fs::OpenOptions;
        use std::io::Write as _;
        use std::os::unix::io::AsRawFd;

        io::stdout().flush().ok();
        // SAFETY: `dup` has no memory-safety preconditions; it returns a new
        // fd (checked for < 0 below) that this struct then owns.
        let saved = unsafe { libc::dup(libc::STDOUT_FILENO) };
        if saved < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let tty = match OpenOptions::new().write(true).open("/dev/tty") {
            Ok(f) => f,
            Err(e) => {
                // SAFETY: `saved` is a valid fd we own from `dup` above and
                // is not used again after this close.
                unsafe { libc::close(saved) };
                return Err(e.into());
            }
        };
        // SAFETY: `tty` is open for the duration of the call, so its raw fd
        // is valid, and STDOUT_FILENO is a valid target; `dup2` atomically
        // replaces it. `tty` closing afterwards does not affect the copy.
        let rc = unsafe { libc::dup2(tty.as_raw_fd(), libc::STDOUT_FILENO) };
        if rc < 0 {
            let e = io::Error::last_os_error();
            // SAFETY: `saved` is a valid fd we own and is not used again.
            unsafe { libc::close(saved) };
            return Err(e.into());
        }
        Ok(Self { saved })
    }
}

#[cfg(unix)]
impl Drop for StdoutToTty {
    fn drop(&mut self) {
        use std::io::Write as _;
        io::stdout().flush().ok();
        // SAFETY: `self.saved` is the valid fd obtained in `install` and
        // owned solely by this guard; it is closed exactly once, here.
        unsafe {
            libc::dup2(self.saved, libc::STDOUT_FILENO);
            libc::close(self.saved);
        }
    }
}

pub fn select(groups: &[GroupInfo]) -> crate::Result<Option<PathBuf>> {
    // Order matters: the stdout redirect must exist before ratatui's
    // first draw (which queries cursor position), and must outlive the
    // terminal guard so cleanup ANSI sequences also land on the tty.
    #[cfg(unix)]
    let _stdout_redirect = StdoutToTty::install()?;
    let _guard = TerminalGuard::enter()?;

    let (_, term_h) = terminal::size().unwrap_or((80, 24));
    let height = picker_height(term_h, visible_rows(groups, "").len());

    let backend = CrosstermBackend::new(io::stderr());
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Inline(height),
        },
    )?;

    let result = run_loop(&mut terminal, groups);
    drop(terminal);

    // Reclaim the picker's rows so the shell prompt returns to the line
    // where it started — `terminal.clear()` on an inline viewport only
    // wipes the content, it doesn't remove the reserved space. Walking
    // the cursor up to the viewport's top row and clearing from there
    // to the end of the screen collapses the whole picker area, so the
    // next output (a shell prompt) begins exactly where the picker did.
    let _ = execute!(
        io::stderr(),
        MoveToColumn(0),
        MoveUp(height.saturating_sub(1)),
        Clear(ClearType::FromCursorDown),
    );

    result
}

fn picker_height(term_h: u16, row_count: usize) -> u16 {
    let repo_rows = u16::try_from(row_count).unwrap_or(u16::MAX);
    let ideal = repo_rows.saturating_add(CHROME_ROWS + 1);
    let capped = ideal.clamp(MIN_HEIGHT, MAX_HEIGHT);
    let cap_by_term = term_h.saturating_sub(1).max(MIN_HEIGHT);
    capped.min(cap_by_term)
}

/// Interactive picker state, independent of any terminal.
struct App<'a> {
    groups: &'a [GroupInfo],
    filter: String,
    table_state: TableState,
    /// Rows that match `filter`, in display order.
    filtered: Vec<VisibleRow>,
}

/// What the event loop should do after a key press.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    None,
    Quit,
    Select(PathBuf),
}

impl<'a> App<'a> {
    fn new(groups: &'a [GroupInfo]) -> Self {
        let mut table_state = TableState::default();
        table_state.select(Some(0));
        let mut app = Self {
            groups,
            filter: String::new(),
            table_state,
            filtered: Vec::new(),
        };
        app.refilter();
        app
    }

    /// Recompute the filtered list and keep the selection in range.
    fn refilter(&mut self) {
        self.filtered = visible_rows(self.groups, &self.filter);
        clamp_selection(&mut self.table_state, self.filtered.len());
    }
}

/// Apply one key press to the state. Pure: no terminal I/O.
fn handle_key(app: &mut App, key: KeyEvent) -> Action {
    let KeyEvent {
        code, modifiers, ..
    } = key;
    let len = app.filtered.len();

    if let Some(c) = filter_char(code, modifiers) {
        app.filter.push(c);
        app.refilter();
        // Typing moves to the first row that matches itself, never to a
        // dimmed context header, so Enter lands on what was typed for.
        app.table_state
            .select(
                app.filtered
                    .iter()
                    .position(|r| !r.dimmed)
                    .or(if app.filtered.is_empty() {
                        None
                    } else {
                        Some(0)
                    }),
            );
        return Action::None;
    }

    let action = match code {
        KeyCode::Esc => Action::Quit,
        KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => Action::Quit,
        KeyCode::Enter => {
            if let Some(cur) = app.table_state.selected()
                && let Some(row) = app.filtered.get(cur)
            {
                Action::Select(row.path(app.groups).to_path_buf())
            } else {
                Action::None
            }
        }
        KeyCode::Up => {
            move_selection(&mut app.table_state, -1, len);
            Action::None
        }
        KeyCode::Down => {
            move_selection(&mut app.table_state, 1, len);
            Action::None
        }
        KeyCode::PageUp => {
            move_selection(&mut app.table_state, -10, len);
            Action::None
        }
        KeyCode::PageDown => {
            move_selection(&mut app.table_state, 10, len);
            Action::None
        }
        KeyCode::Home => {
            app.table_state
                .select(if len == 0 { None } else { Some(0) });
            Action::None
        }
        KeyCode::End => {
            app.table_state
                .select(if len == 0 { None } else { Some(len - 1) });
            Action::None
        }
        KeyCode::Backspace => {
            app.filter.pop();
            Action::None
        }
        _ => Action::None,
    };
    app.refilter();
    action
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stderr>>,
    groups: &[GroupInfo],
) -> crate::Result<Option<PathBuf>> {
    let mut app = App::new(groups);

    loop {
        terminal.draw(|f| draw(f, &mut app))?;

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        match handle_key(&mut app, key) {
            Action::None => {}
            Action::Quit => return Ok(None),
            Action::Select(path) => return Ok(Some(path)),
        }
    }
}

/// The character a key press types into the filter, if any. Ctrl- and
/// Alt-modified chars are commands, not text.
fn filter_char(code: KeyCode, modifiers: KeyModifiers) -> Option<char> {
    match code {
        KeyCode::Char(c) if (modifiers - KeyModifiers::SHIFT).is_empty() => Some(c),
        _ => None,
    }
}

fn clamp_selection(state: &mut TableState, len: usize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let cur = state.selected().unwrap_or(0);
    state.select(Some(cur.min(len - 1)));
}

fn move_selection(state: &mut TableState, delta: i32, len: usize) {
    if len == 0 {
        return;
    }
    let cur = state.selected().unwrap_or(0);
    let next = if delta < 0 {
        cur.saturating_sub(delta.unsigned_abs() as usize)
    } else {
        cur.saturating_add(delta.unsigned_abs() as usize)
    };
    state.select(Some(next.min(len - 1)));
}

fn draw(f: &mut ratatui::Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // filter line
            Constraint::Min(2),    // table (with top separator)
            Constraint::Length(2), // hint (with top separator)
        ])
        .split(f.area());

    let counter = format!(
        "{}/{}",
        matching_count(&app.filtered),
        total_rows(app.groups)
    );
    let filter_line = Paragraph::new(Line::from(vec![
        Span::styled(" filter: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            app.filter.as_str(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "▏",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::SLOW_BLINK),
        ),
        Span::raw("  "),
        Span::styled(counter, Style::default().fg(Color::DarkGray)),
    ]));
    f.render_widget(filter_line, chunks[0]);

    let header = Row::new(vec!["REPO", "ORG", "BRANCH", "AUTHOR", "SHA", "STATUS"]).style(
        Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    );

    let rows: Vec<Row> = app
        .filtered
        .iter()
        .map(|row| build_row(row, app.groups))
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(24),
            Constraint::Percentage(14),
            Constraint::Percentage(20),
            Constraint::Percentage(16),
            Constraint::Length(8),
            Constraint::Percentage(16),
        ],
    )
    .header(header)
    .row_highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    )
    .highlight_symbol("▶ ")
    .block(
        Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_stateful_widget(table, chunks[1], &mut app.table_state);

    let hint = Paragraph::new(Line::from(vec![
        Span::raw(" "),
        Span::styled("↑↓", Style::default().fg(Color::Cyan)),
        Span::raw(" move   "),
        Span::styled("type", Style::default().fg(Color::Cyan)),
        Span::raw(" filter   "),
        Span::styled("enter", Style::default().fg(Color::Cyan)),
        Span::raw(" cd   "),
        Span::styled("esc", Style::default().fg(Color::Cyan)),
        Span::raw(" quit"),
    ]))
    .block(
        Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(hint, chunks[2]);
}

fn build_row(row: &VisibleRow, groups: &[GroupInfo]) -> Row<'static> {
    let info = row.info(groups);
    let repo = Cell::from(sanitize(&row.label(groups)).into_owned());
    let built = Row::new(vec![
        repo,
        Cell::from(sanitize(&info.org).into_owned()).style(Style::default().fg(Color::Blue)),
        Cell::from(sanitize(&info.branch).into_owned()).style(Style::default().fg(Color::Magenta)),
        Cell::from(sanitize(&info.author).into_owned()).style(Style::default().fg(Color::Gray)),
        Cell::from(sanitize(&info.sha).into_owned()).style(Style::default().fg(Color::DarkGray)),
        Cell::from(status_line(info)),
    ]);
    if row.dimmed {
        // Context header: matched only through its children.
        built.style(Style::default().add_modifier(Modifier::DIM))
    } else {
        built
    }
}

fn status_line(info: &RepoInfo) -> Line<'static> {
    if !info.status_ok {
        return Line::from("-");
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    if info.dirty > 0 {
        spans.push(Span::styled(
            format!("{} changed", info.dirty),
            Style::default().fg(Color::Yellow),
        ));
    } else {
        spans.push(Span::styled("clean", Style::default().fg(Color::Green)));
    }
    if info.ahead > 0 {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!("↑{}", info.ahead),
            Style::default().fg(Color::Cyan),
        ));
    }
    if info.behind > 0 {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!("↓{}", info.behind),
            Style::default().fg(Color::Red),
        ));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CheckoutRole;
    use ratatui::backend::TestBackend;
    use unicode_width::UnicodeWidthStr;

    const EXPECTED_80X12: &[&str] = &[
        " filter: ▏  3/3",
        "────────────────────────────────────────────────────────────────────────────────",
        "  REPO              ORG         BRANCH       AUTHOR        SHA      STATUS",
        "▶ api-gateway       acme        main         Ada           abc1234  2 changed ↑1",
        "  billing-svc       acme        feat/x       Bob           abc1234  clean ↓3",
        "  broken            -           (error)      -             -        -",
        "",
        "",
        "",
        "",
        "────────────────────────────────────────────────────────────────────────────────",
        " ↑↓ move   type filter   enter cd   esc quit",
    ];
    const EXPECTED_120X20: &[&str] = &[
        " filter: ▏  3/3",
        "────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
        "  REPO                         ORG               BRANCH                 AUTHOR              SHA      STATUS",
        "▶ api-gateway                  acme              main                   Ada                 abc1234  2 changed ↑1",
        "  billing-svc                  acme              feat/x                 Bob                 abc1234  clean ↓3",
        "  broken                       -                 (error)                -                   -        -",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        "────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
        " ↑↓ move   type filter   enter cd   esc quit",
    ];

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

    /// Group index of each filtered row.
    fn shown(app: &App) -> Vec<usize> {
        app.filtered.iter().map(|r| r.group).collect()
    }

    #[test]
    fn clamp_selection_handles_empty() {
        let mut s = TableState::default();
        s.select(Some(5));
        clamp_selection(&mut s, 0);
        assert_eq!(s.selected(), None);
    }

    #[test]
    fn clamp_selection_caps_at_last() {
        let mut s = TableState::default();
        s.select(Some(10));
        clamp_selection(&mut s, 3);
        assert_eq!(s.selected(), Some(2));
    }

    #[test]
    fn move_selection_clamps_edges() {
        let mut s = TableState::default();
        s.select(Some(0));
        move_selection(&mut s, -1, 5);
        assert_eq!(s.selected(), Some(0));
        move_selection(&mut s, 100, 5);
        assert_eq!(s.selected(), Some(4));
    }

    #[test]
    fn picker_height_scales_with_repo_count() {
        // small: chrome + 1 extra + repos, but clamped to MIN
        assert_eq!(picker_height(50, 1), MIN_HEIGHT);
        // medium: fits without clamping
        assert_eq!(picker_height(50, 10), 10 + CHROME_ROWS + 1);
        // large: clamped at MAX
        assert_eq!(picker_height(50, 100), MAX_HEIGHT);
    }

    #[test]
    fn picker_height_does_not_wrap_on_huge_counts() {
        assert_eq!(picker_height(50, 70_000), MAX_HEIGHT);
        assert_eq!(picker_height(50, usize::MAX), MAX_HEIGHT);
    }

    #[test]
    fn filter_char_ignores_ctrl_and_alt() {
        let none = KeyModifiers::NONE;
        assert_eq!(filter_char(KeyCode::Char('u'), none), Some('u'));
        assert_eq!(
            filter_char(KeyCode::Char('U'), KeyModifiers::SHIFT),
            Some('U')
        );
        assert_eq!(filter_char(KeyCode::Char('u'), KeyModifiers::CONTROL), None);
        assert_eq!(filter_char(KeyCode::Char('x'), KeyModifiers::ALT), None);
        assert_eq!(
            filter_char(KeyCode::Char('x'), KeyModifiers::ALT | KeyModifiers::SHIFT),
            None
        );
        assert_eq!(filter_char(KeyCode::Enter, none), None);
    }

    #[test]
    fn picker_height_respects_short_terminal() {
        // Terminal too short to fit our ideal — cap to term_h - 1.
        let h = picker_height(8, 20);
        assert_eq!(h, 7);
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            assert_eq!(handle_key(app, key(KeyCode::Char(c))), Action::None);
        }
    }

    fn sample() -> Vec<GroupInfo> {
        singles(vec![
            ri("api-gateway", "acme", "main", "Ada"),
            ri("billing-svc", "acme", "feat/x", "Bob"),
            ri("website", "personal", "main", "Cy"),
        ])
    }

    fn sel(app: &App) -> Option<usize> {
        app.table_state.selected()
    }

    #[test]
    fn up_down_move_and_clamp() {
        let infos = sample();
        let mut app = App::new(&infos);
        handle_key(&mut app, key(KeyCode::Up));
        assert_eq!(sel(&app), Some(0));
        handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(sel(&app), Some(1));
        handle_key(&mut app, key(KeyCode::Down));
        handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(sel(&app), Some(2));
        handle_key(&mut app, key(KeyCode::Up));
        assert_eq!(sel(&app), Some(1));
    }

    #[test]
    fn page_keys_jump_ten_and_clamp() {
        let infos = singles(
            (0..25)
                .map(|i| ri(&format!("r{i:02}"), "o", "main", "-"))
                .collect(),
        );
        let mut app = App::new(&infos);
        handle_key(&mut app, key(KeyCode::PageDown));
        assert_eq!(sel(&app), Some(10));
        handle_key(&mut app, key(KeyCode::PageDown));
        handle_key(&mut app, key(KeyCode::PageDown));
        assert_eq!(sel(&app), Some(24));
        handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(sel(&app), Some(14));
        handle_key(&mut app, key(KeyCode::PageUp));
        handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(sel(&app), Some(0));
    }

    #[test]
    fn home_and_end_jump() {
        let infos = sample();
        let mut app = App::new(&infos);
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(sel(&app), Some(2));
        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(sel(&app), Some(0));
    }

    #[test]
    fn home_and_end_on_empty_list_select_nothing() {
        let infos = sample();
        let mut app = App::new(&infos);
        type_str(&mut app, "zzzz");
        assert!(app.filtered.is_empty());
        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(sel(&app), None);
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(sel(&app), None);
    }

    #[test]
    fn enter_returns_first_row_path() {
        let infos = sample();
        let mut app = App::new(&infos);
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(PathBuf::from("/tmp/api-gateway"))
        );
    }

    #[test]
    fn enter_on_second_filtered_row_returns_its_path() {
        let infos = sample();
        let mut app = App::new(&infos);
        type_str(&mut app, "a"); // matches api-gateway, acme (billing), personal...
        // Narrow to the two "main"-ish/acme rows deterministically.
        let expected = shown(&app);
        assert!(expected.len() >= 2);
        handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(sel(&app), Some(1));
        let want = infos[expected[1]].main.path.clone();
        assert_ne!(want, infos[0].main.path);
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(want)
        );
    }

    #[test]
    fn enter_after_filter_skips_non_matching_rows() {
        let infos = sample();
        let mut app = App::new(&infos);
        type_str(&mut app, "web");
        assert_eq!(shown(&app), vec![2]);
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(PathBuf::from("/tmp/website"))
        );
    }

    #[test]
    fn enter_with_empty_filtered_list_is_none() {
        let infos = sample();
        let mut app = App::new(&infos);
        type_str(&mut app, "zzzz");
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
    }

    #[test]
    fn esc_and_ctrl_c_quit() {
        let infos = sample();
        let mut app = App::new(&infos);
        assert_eq!(handle_key(&mut app, key(KeyCode::Esc)), Action::Quit);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut app, ctrl_c), Action::Quit);
    }

    #[test]
    fn ctrl_u_does_not_change_filter() {
        let infos = sample();
        let mut app = App::new(&infos);
        type_str(&mut app, "ab");
        let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut app, ctrl_u), Action::None);
        assert_eq!(app.filter, "ab");
    }

    #[test]
    fn typing_narrows_and_keeps_selection_in_range() {
        let infos = sample();
        let mut app = App::new(&infos);
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(sel(&app), Some(2));
        type_str(&mut app, "bill");
        assert_eq!(shown(&app), vec![1]);
        assert_eq!(sel(&app), Some(0));
    }

    #[test]
    fn backspace_widens_filter() {
        let infos = sample();
        let mut app = App::new(&infos);
        type_str(&mut app, "bill");
        assert_eq!(app.filtered.len(), 1);
        for _ in 0..4 {
            handle_key(&mut app, key(KeyCode::Backspace));
        }
        assert_eq!(app.filter, "");
        assert_eq!(shown(&app), vec![0, 1, 2]);
        // Backspace on an empty filter is a no-op.
        handle_key(&mut app, key(KeyCode::Backspace));
        assert_eq!(app.filtered.len(), 3);
    }

    #[test]
    fn typing_to_empty_then_backspace_restores_selection() {
        let infos = sample();
        let mut app = App::new(&infos);
        type_str(&mut app, "zzzz");
        assert_eq!(sel(&app), None);
        for _ in 0..4 {
            handle_key(&mut app, key(KeyCode::Backspace));
        }
        assert_eq!(sel(&app), Some(0));
    }

    fn render(app: &mut App, w: u16, h: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buf = terminal.backend().buffer();
        (0..h)
            .map(|y| {
                let mut line = String::new();
                let mut skip = 0;
                for x in 0..w {
                    // A wide glyph's trailing cell holds a filler space.
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    let symbol = buf[(x, y)].symbol();
                    skip = symbol.width().saturating_sub(1);
                    line.push_str(symbol);
                }
                line.trim_end().to_string()
            })
            .collect()
    }

    fn fixed() -> Vec<GroupInfo> {
        let mut a = ri("api-gateway", "acme", "main", "Ada");
        a.dirty = 2;
        a.ahead = 1;
        let mut b = ri("billing-svc", "acme", "feat/x", "Bob");
        b.behind = 3;
        let mut c = ri("broken", "-", "(error)", "-");
        c.sha = "-".into();
        c.status_ok = false;
        singles(vec![a, b, c])
    }

    #[test]
    fn render_80x12() {
        let infos = fixed();
        let mut app = App::new(&infos);
        let got = render(&mut app, 80, 12).join("\n");
        let want = EXPECTED_80X12.join("\n");
        assert_eq!(got, want, "actual:\n{got}");
    }

    #[test]
    fn render_120x20() {
        let infos = fixed();
        let mut app = App::new(&infos);
        let got = render(&mut app, 120, 20).join("\n");
        let want = EXPECTED_120X20.join("\n");
        assert_eq!(got, want, "actual:\n{got}");
    }

    fn wt(dir: &str, branch: &str) -> RepoInfo {
        let mut i = ri(dir, "acme", branch, "Ada");
        i.path = format!("/wt/{dir}").into();
        i
    }

    fn group(main: RepoInfo, role: CheckoutRole, worktrees: Vec<RepoInfo>) -> GroupInfo {
        GroupInfo {
            main,
            main_role: role,
            worktrees,
        }
    }

    fn with_two_worktrees() -> Vec<GroupInfo> {
        vec![group(
            ri("api", "acme", "main", "Ada"),
            CheckoutRole::Main,
            vec![wt("api-feat", "feat/x"), wt("api-fix", "fix/y")],
        )]
    }

    fn bare_group() -> Vec<GroupInfo> {
        let mut bare = ri("repo.git", "acme", "(bare)", "-");
        bare.sha = "-".into();
        bare.status_ok = false;
        vec![group(
            bare,
            CheckoutRole::Bare,
            vec![wt("main", "main"), wt("hotfix", "hotfix/1")],
        )]
    }

    fn mixed() -> Vec<GroupInfo> {
        let mut v = vec![single(ri("alpha", "acme", "main", "Bob"))];
        v.extend(with_two_worktrees());
        v.push(single(ri("zeta", "acme", "dev", "Cy")));
        v
    }

    fn cjk() -> Vec<GroupInfo> {
        vec![group(
            ri("api", "acme", "main", "Ada"),
            CheckoutRole::Main,
            vec![wt("日本語ツリー", "feat/x"), wt("plain", "fix/y")],
        )]
    }

    fn snap(groups: &[GroupInfo], w: u16, h: u16) -> String {
        let mut app = App::new(groups);
        render(&mut app, w, h).join("\n")
    }

    #[test]
    fn render_group_with_two_worktrees() {
        let got = snap(&with_two_worktrees(), 80, 9);
        let want = [
            " filter: ▏  3/3",
            "────────────────────────────────────────────────────────────────────────────────",
            "  REPO              ORG         BRANCH       AUTHOR        SHA      STATUS",
            "▶ api               acme        main         Ada           abc1234  clean",
            "  ├─ api-feat       acme        feat/x       Ada           abc1234  clean",
            "  └─ api-fix        acme        fix/y        Ada           abc1234  clean",
            "",
            "────────────────────────────────────────────────────────────────────────────────",
            " ↑↓ move   type filter   enter cd   esc quit",
        ]
        .join("\n");
        assert_eq!(got, want, "actual:\n{got}");
    }

    #[test]
    fn render_bare_header_group() {
        let got = snap(&bare_group(), 80, 9);
        let want = [
            " filter: ▏  3/3",
            "────────────────────────────────────────────────────────────────────────────────",
            "  REPO              ORG         BRANCH       AUTHOR        SHA      STATUS",
            "▶ repo.git          acme        (bare)       -             -        -",
            "  ├─ main           acme        main         Ada           abc1234  clean",
            "  └─ hotfix         acme        hotfix/1     Ada           abc1234  clean",
            "",
            "────────────────────────────────────────────────────────────────────────────────",
            " ↑↓ move   type filter   enter cd   esc quit",
        ]
        .join("\n");
        assert_eq!(got, want, "actual:\n{got}");
    }

    #[test]
    fn render_mixed_80() {
        let got = snap(&mixed(), 80, 10);
        let want = [
            " filter: ▏  5/5",
            "────────────────────────────────────────────────────────────────────────────────",
            "  REPO              ORG         BRANCH       AUTHOR        SHA      STATUS",
            "▶ alpha             acme        main         Bob           abc1234  clean",
            "  api               acme        main         Ada           abc1234  clean",
            "  ├─ api-feat       acme        feat/x       Ada           abc1234  clean",
            "  └─ api-fix        acme        fix/y        Ada           abc1234  clean",
            "  zeta              acme        dev          Cy            abc1234  clean",
            "────────────────────────────────────────────────────────────────────────────────",
            " ↑↓ move   type filter   enter cd   esc quit",
        ]
        .join("\n");
        assert_eq!(got, want, "actual:\n{got}");
    }

    #[test]
    fn render_mixed_120() {
        let got = snap(&mixed(), 120, 10);
        let want = [
            " filter: ▏  5/5",
            "────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
            "  REPO                         ORG               BRANCH                 AUTHOR              SHA      STATUS",
            "▶ alpha                        acme              main                   Bob                 abc1234  clean",
            "  api                          acme              main                   Ada                 abc1234  clean",
            "  ├─ api-feat                  acme              feat/x                 Ada                 abc1234  clean",
            "  └─ api-fix                   acme              fix/y                  Ada                 abc1234  clean",
            "  zeta                         acme              dev                    Cy                  abc1234  clean",
            "────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
            " ↑↓ move   type filter   enter cd   esc quit",
        ]
        .join("\n");
        assert_eq!(got, want, "actual:\n{got}");
    }

    #[test]
    fn render_cjk_worktree_aligns() {
        let got = snap(&cjk(), 80, 9);
        let want = [
            " filter: ▏  3/3",
            "────────────────────────────────────────────────────────────────────────────────",
            "  REPO              ORG         BRANCH       AUTHOR        SHA      STATUS",
            "▶ api               acme        main         Ada           abc1234  clean",
            "  ├─ 日本語ツリー   acme        feat/x       Ada           abc1234  clean",
            "  └─ plain          acme        fix/y        Ada           abc1234  clean",
            "",
            "────────────────────────────────────────────────────────────────────────────────",
            " ↑↓ move   type filter   enter cd   esc quit",
        ]
        .join("\n");
        assert_eq!(got, want, "actual:\n{got}");
    }

    #[test]
    fn enter_on_child_returns_worktree_path() {
        let groups = with_two_worktrees();
        let mut app = App::new(&groups);
        handle_key(&mut app, key(KeyCode::Down));
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(PathBuf::from("/wt/api-feat"))
        );
        handle_key(&mut app, key(KeyCode::Up));
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(PathBuf::from("/tmp/api"))
        );
    }

    #[test]
    fn enter_on_bare_header_returns_bare_dir() {
        let groups = bare_group();
        let mut app = App::new(&groups);
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(PathBuf::from("/tmp/repo.git"))
        );
    }

    #[test]
    fn render_sanitizes_repo_derived_cells() {
        let infos = singles(vec![ri(
            "ev\u{202e}il\u{200b}x",
            "o\u{202e}rg",
            "br\u{200b}anch",
            "au\u{202e}thor",
        )]);
        let mut app = App::new(&infos);
        let out = render(&mut app, 120, 8).join("\n");
        assert!(out.contains("ev\u{fffd}il\u{fffd}x"), "{out}");
        assert!(out.contains("o\u{fffd}rg"), "{out}");
        assert!(out.contains("br\u{fffd}anch"), "{out}");
        assert!(out.contains("au\u{fffd}thor"), "{out}");
        assert!(!out.contains('\u{202e}') && !out.contains('\u{200b}'));
    }

    fn filter_tree() -> Vec<GroupInfo> {
        vec![
            group(
                ri("api", "acme", "main", "Ada"),
                CheckoutRole::Main,
                vec![wt("api-feat", "feat/x"), wt("api-fix", "zzuniq")],
            ),
            single(ri("other", "acme", "dev", "Cy")),
        ]
    }

    #[test]
    fn typing_child_branch_then_enter_selects_that_child() {
        let groups = filter_tree();
        let mut app = App::new(&groups);
        type_str(&mut app, "zzuniq");
        assert_eq!(app.filtered.len(), 2);
        assert!(app.filtered[0].dimmed);
        assert_eq!(sel(&app), Some(1));
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(PathBuf::from("/wt/api-fix"))
        );
    }

    #[test]
    fn dimmed_header_is_selectable_and_enter_goes_to_main() {
        let groups = filter_tree();
        let mut app = App::new(&groups);
        type_str(&mut app, "zzuniq");
        handle_key(&mut app, key(KeyCode::Up));
        assert_eq!(sel(&app), Some(0));
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Select(PathBuf::from("/tmp/api"))
        );
    }

    #[test]
    fn counter_excludes_context_headers() {
        let groups = filter_tree();
        let mut app = App::new(&groups);
        let top = |app: &mut App| render(app, 80, 9)[0].clone();
        assert_eq!(top(&mut app), " filter: ▏  4/4");
        type_str(&mut app, "zzuniq");
        // Dimmed header + 1 matching child shown; counter says 1.
        assert_eq!(top(&mut app), " filter: zzuniq▏  1/4");
    }

    #[test]
    fn render_dimmed_context_header_has_dim_modifier() {
        let groups = filter_tree();
        let mut app = App::new(&groups);
        type_str(&mut app, "zzuniq");
        let mut terminal = Terminal::new(TestBackend::new(80, 9)).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        // Row 3 is the dimmed header "api", row 4 the matching child.
        let header_line: String = (0..80).map(|x| buf[(x, 3)].symbol()).collect();
        assert!(header_line.contains("api"), "{header_line}");
        let dim_at = |x: u16, y: u16| buf[(x, y)].modifier.contains(Modifier::DIM);
        // REPO cell (past the highlight symbol) and the ORG cell.
        assert!(dim_at(2, 3));
        assert!(dim_at(20, 3));
        assert!(!dim_at(4, 4));
        assert!(!dim_at(20, 4));
    }
}
