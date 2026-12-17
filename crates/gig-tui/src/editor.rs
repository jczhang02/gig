// The caller suspends the terminal around these (`terminal::suspend_while`):
// the editor needs the whole screen and the keyboard.

use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

// Split on whitespace so values like `code -w` work.
pub fn command() -> Vec<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .map(|v| v.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| vec!["vi".to_string()])
}

pub fn edit_file(path: &Path) -> io::Result<()> {
    let cmd = command();
    let status = Command::new(&cmd[0]).args(&cmd[1..]).arg(path).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(ExitFailure(format!(
            "{} exited with {status}",
            cmd[0]
        ))))
    }
}

// A non-zero exit (`:cq`) means "changed my mind", unlike an editor that
// could not be started, so the two are told apart.
#[derive(Debug)]
struct ExitFailure(String);

impl std::fmt::Display for ExitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ExitFailure {}

pub fn is_exit_failure(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<ExitFailure>())
}

// Trailing whitespace goes: the editor's final newline is not part of the
// field.
pub fn edit_text(initial: &str) -> io::Result<String> {
    let mut file = tempfile::Builder::new()
        .prefix("gig-")
        .suffix(".md")
        .tempfile()?;
    file.write_all(initial.as_bytes())?;
    if !initial.is_empty() && !initial.ends_with('\n') {
        file.write_all(b"\n")?;
    }
    file.flush()?;
    edit_file(file.path())?;
    let text = std::fs::read_to_string(file.path())?;
    Ok(text.trim_end().to_string())
}
