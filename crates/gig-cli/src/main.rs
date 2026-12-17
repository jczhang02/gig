//! `gig`: one JSON document per invocation for agents and pipes, a human
//! view of the same result on a terminal. See docs/v2/SPEC.md and
//! docs/adr/0003-human-output-on-a-terminal.md.

mod cli;
mod human;
mod progress;
mod run;

use clap::Parser;
use serde_json::json;
use std::io::IsTerminal;

fn main() {
    let args = cli::Cli::parse();
    let Some(command) = &args.command else {
        bare(&args.tui);
    };
    if let cli::Command::Completion(c) = command {
        // The one raw-output command: `gig completion zsh > _gig`.
        let mut cmd = <cli::Cli as clap::CommandFactory>::command();
        clap_complete::generate(c.shell, &mut cmd, "gig", &mut std::io::stdout());
        return;
    }
    if let cli::Command::Tui(t) = command {
        dashboard(t, "gig tui");
    }
    let command = args.command_name();
    let look = (!args.json && std::io::stdout().is_terminal()).then(|| look(&args.tui));
    match run::run(args) {
        Ok(output) => match &look {
            Some(look) => emit(
                Stream::Out,
                &human::success(&command, &output.data, &output.warnings, look),
            ),
            None => {
                let doc = json!({
                    "ok": true,
                    "command": command,
                    "data": output.data,
                    "warnings": output.warnings,
                });
                let text = serde_json::to_string_pretty(&doc).expect("json");
                emit(Stream::Out, &format!("{text}\n"));
            }
        },
        Err(e) => {
            match &look {
                Some(look) => emit(
                    Stream::Err,
                    &human::failure(&command, e.code(), &e.to_string(), look),
                ),
                None => {
                    let doc = json!({
                        "ok": false,
                        "command": command,
                        "error": { "code": e.code(), "message": e.to_string() },
                    });
                    let text = serde_json::to_string_pretty(&doc).expect("json");
                    emit(Stream::Out, &format!("{text}\n"));
                }
            }
            std::process::exit(1);
        }
    }
}

enum Stream {
    Out,
    Err,
}

// A reader that stops early (`gig ls --json | head`) closes the pipe. The
// command has already run, so the output that no one reads is dropped
// quietly instead of panicking in print!.
fn emit(stream: Stream, text: &str) {
    use std::io::Write;
    let written = match stream {
        Stream::Out => {
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes()).and_then(|()| out.flush())
        }
        Stream::Err => std::io::stderr().lock().write_all(text.as_bytes()),
    };
    match written {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
            let _ = writeln!(std::io::stderr(), "gig: cannot write the output: {e}");
            std::process::exit(1);
        }
        _ => {}
    }
}

/// The human view's theme, icons, width and date. Status hues and chips
/// follow the dashboard's theme; `--no-icons` (after the command) drops the
/// Nerd Font glyphs; `NO_COLOR` turns colour off. The dashboard paints its
/// own background and printed output does not, so ink that must read on any
/// background comes from the terminal: its default colour for text and
/// links (underlined all the same), its grey for labels and separators. A
/// chip carries its own fill.
fn look(t: &cli::TuiArgs) -> human::Look {
    use ratatui::style::Color;
    let (mut theme, icons) = gig_tui::print_look(&t.opts());
    theme.text = Color::Reset;
    theme.key = Color::Reset;
    // `auto` prints in the dark theme, whose accent fades on a light
    // terminal (TUI-DESIGN section 16).
    theme.accent = Color::Reset;
    theme.muted = Color::DarkGray;
    theme.dim = Color::DarkGray;
    // Some ptys report 0x0 (`script` without a tty); that is no width.
    let width = crossterm::terminal::size()
        .ok()
        .map(|(w, _)| usize::from(w))
        .filter(|w| *w > 0)
        .or_else(|| {
            std::env::var("COLUMNS")
                .ok()?
                .parse()
                .ok()
                .filter(|w| *w > 0)
        })
        .unwrap_or(100);
    let color = std::env::var("NO_COLOR").map_or(true, |v| v.is_empty());
    let zone = gig_core::clock::Zone::local();
    human::Look {
        theme,
        icons,
        width,
        color,
        today: zone.today(),
        zone,
    }
}

/// Bare `gig`: the dashboard in a terminal. Without one (agents, pipes) it
/// fails exactly as before the dashboard existed: clap's missing-subcommand
/// error, exit 2. `--list-themes` works anywhere.
fn bare(t: &cli::TuiArgs) -> ! {
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if !(t.list_themes || terminal) {
        // Exits with clap's missing-subcommand error (help on stderr, exit 2).
        cli::CommandRequired::parse();
    }
    dashboard(t, "gig")
}

/// The second raw-output command: a terminal UI, no JSON envelope. Errors
/// go to stderr after `prefix`, the command as typed (`gig` or `gig tui`).
fn dashboard(t: &cli::TuiArgs, prefix: &str) -> ! {
    let result = if t.list_themes {
        gig_tui::list_themes(&mut std::io::stdout(), &mut std::io::stderr())
    } else {
        gig_tui::run(t.opts())
    };
    if let Err(e) = result {
        eprintln!("{prefix}: {e}");
        std::process::exit(1);
    }
    std::process::exit(0)
}
