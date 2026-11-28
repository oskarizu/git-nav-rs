//! git-nav: a fast interactive navigator for local git repositories.
//!
//! The binary walks a configured root directory, gathers status for every
//! git repo it finds (in parallel), then hands the list off to an inline
//! TUI selector. On selection, the chosen repo's path is printed to stdout
//! so a shell wrapper can `cd` into it.
//!
//! The library API is internal to the binary and carries no semver guarantees.

pub mod cli;
pub mod config;
pub mod git;
pub mod model;
pub mod scanner;
pub mod shell;
pub mod ui;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cli::{Command, ParsedArgs};

pub type Result<T> = anyhow::Result<T>;

pub fn run() -> Result<ExitCode> {
    run_with(std::env::args_os())
}

/// Like [`run`], with the arguments (program name first) supplied by the caller.
pub fn run_with(args: impl IntoIterator<Item = OsString>) -> Result<ExitCode> {
    let args: Vec<OsString> = args.into_iter().collect();
    let parsed = cli::parse(&args).map_err(anyhow::Error::msg)?;

    match parsed.command {
        Command::Help => {
            print_help();
            Ok(ExitCode::SUCCESS)
        }
        Command::Version => {
            println!("git-nav {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Command::Init { shell: sh } => {
            print!("{}", shell::init_snippet(&sh)?);
            Ok(ExitCode::SUCCESS)
        }
        Command::InstallShell => {
            let path = shell::install(None)?;
            eprintln!("Installed git-nav shell function to {}.", path.display());
            eprintln!("Reload your shell (e.g. `exec $SHELL -l`) and use `gnav`.");
            Ok(ExitCode::SUCCESS)
        }
        Command::ConfigPath => {
            println!("{}", config::path()?.display());
            Ok(ExitCode::SUCCESS)
        }
        Command::Reset => {
            let cfg = config::prompt_and_save()?;
            eprintln!(
                "Config saved: root={}, max_depth={}",
                cfg.root.display(),
                cfg.max_depth
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Run => run_interactive(parsed),
    }
}

fn run_interactive(parsed: ParsedArgs) -> Result<ExitCode> {
    let mut cfg = config::load_or_init(parsed.root_override.as_deref())?;
    if let Some(r) = parsed.root_override {
        cfg.root = r;
    }
    if let Some(d) = parsed.depth_override {
        cfg.max_depth = d;
    }

    let root = cfg.expanded_root();
    if !root.exists() {
        return Err(anyhow::anyhow!("root does not exist: {}", root.display()));
    }

    let groups = model::build_groups(scanner::find_repos(&root, cfg.max_depth), cfg.git_timeout());
    if model::flatten(&groups).is_empty() {
        eprintln!(
            "No git repos found under {}",
            ui::render::sanitize(&root.display().to_string())
        );
        return Ok(ExitCode::SUCCESS);
    }

    // The model already orders the groups (header name, case-insensitive).
    let infos = git::gather_group_infos(&groups, cfg.git_timeout(), cfg.status_enabled());

    let stdout_is_tty = io::stdout().is_terminal();
    let stderr_is_tty = io::stderr().is_terminal();

    let selection = if stderr_is_tty {
        ui::tui::select(&infos)?
    } else {
        // The fallback only runs when stderr is not a terminal (a pipe or a
        // log), so it never emits colour codes.
        ui::render::print_table(&infos, &mut io::stderr().lock(), false)?;
        prompt_number(&infos)
    };

    let Some(path) = selection else {
        return Ok(ExitCode::SUCCESS);
    };

    if stdout_is_tty {
        eprintln!();
        eprintln!(
            "Selected: {}",
            ui::render::sanitize(&path.to_string_lossy())
        );
        eprintln!();
        eprintln!("cd didn't happen because git-nav was run directly.");
        eprintln!("Install the shell wrapper once with:  git-nav --install-shell");
        eprintln!("Or eval it in your rc file:           eval \"$(git-nav --init zsh)\"");
    } else {
        // Raw on purpose: the shell wrapper `cd`s into exactly this path, so it
        // must not be sanitised. stdout is captured, never shown to the terminal.
        write_selection(&mut io::stdout().lock(), &path)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Write the selected path to `out` as raw bytes plus a newline, so non-UTF-8
/// paths round-trip exactly.
fn write_selection(out: &mut impl Write, path: &Path) -> io::Result<()> {
    out.write_all(path.as_os_str().as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

fn prompt_number(infos: &[git::GroupInfo]) -> Option<PathBuf> {
    eprint!("\nSelect # to cd into (Enter to quit): ");
    io::stderr().flush().ok();
    let mut input = String::new();
    if io::stdin().read_line(&mut input).is_err() {
        return None;
    }
    let choice = input.trim();
    if choice.is_empty() {
        return None;
    }
    let rows = ui::rows::visible_rows(infos, "", &BTreeSet::new());
    match choice.parse::<usize>() {
        Ok(n) if (1..=rows.len()).contains(&n) => Some(rows[n - 1].path(infos).to_path_buf()),
        _ => {
            eprintln!("Invalid selection.");
            None
        }
    }
}

fn print_help() {
    println!(
        "git-nav {} — jump between local git repos",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("USAGE:");
    println!("    git-nav [OPTIONS]");
    println!("    git-nav --init <bash|zsh|fish>");
    println!("    git-nav --install-shell");
    println!();
    println!("OPTIONS:");
    println!("    -r, --root <PATH>     Override configured root");
    println!("    -d, --depth <N>       Levels below the root to search (default 5)");
    println!("        --config-path     Print the config file path and exit");
    println!("        --reset           Re-run the first-time setup prompt");
    println!("        --init <SHELL>    Print shell function for `eval`");
    println!("        --install-shell   Append the shell function to your rc file");
    println!("    -h, --help            Show this help");
    println!("    -V, --version         Show version");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn write_selection_emits_exact_non_utf8_bytes() {
        let path = PathBuf::from(OsStr::from_bytes(b"/tmp/r\xff/repo"));
        let mut out = Vec::new();
        write_selection(&mut out, &path).unwrap();
        assert_eq!(out, b"/tmp/r\xff/repo\n");
    }
}
