//! The human view of a command's result: what `gig <command>` prints on a
//! terminal instead of the JSON envelope. It reads the same JSON value the
//! envelope carries, so the two can never disagree on facts. Look follows
//! docs/v2/TUI-DESIGN.md (theme slots, status hues, no boxes).

mod ansi;
mod generic;
mod views;

use gig_core::models::OrderStatus;
use gig_tui::icons::Icons;
use gig_tui::text;
use gig_tui::theme::{Theme, OVERDUE_DAYS};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::Value;

/// Everything a view needs besides the data.
pub struct Look {
    pub theme: Theme,
    pub icons: Icons,
    /// Terminal width in cells.
    pub width: usize,
    pub color: bool,
}

impl Look {
    /// Plain text, no icons, 100 cells: what the tests read.
    #[cfg(test)]
    pub fn plain(width: usize) -> Self {
        Self {
            theme: Theme::DARK,
            icons: Icons::new(false),
            width,
            color: false,
        }
    }
}

/// The text printed for a successful command.
pub fn success(command: &str, data: &Value, warnings: &[String], look: &Look) -> String {
    let mut lines = match command {
        "ls" => views::orders(data, look),
        "show" => views::show(data, look),
        "doctor" => views::doctor(data, look),
        "package ls" => views::packages(data, look),
        "draft ls" => views::drafts(data, look),
        _ => generic::render(data, look),
    };
    if data.get("dry_run") == Some(&Value::Bool(true)) {
        // migrate is the one command whose dry run is a flag, not a missing --yes.
        let how = if command == "migrate" {
            "run it without --dry-run"
        } else {
            "add --yes to do it"
        };
        lines.insert(
            0,
            Line::from(Span::styled(
                format!("dry run: nothing changed; {how}"),
                look.theme.title().fg(look.theme.warranty),
            )),
        );
        lines.insert(1, Line::default());
    }
    let warnings: Vec<&String> = warnings
        .iter()
        // doctor shows its own problems and warnings in full.
        .filter(|_| command != "doctor")
        .collect();
    if !warnings.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        for w in warnings {
            lines.push(Line::from(vec![
                Span::styled("warning ", look.theme.text().fg(look.theme.warranty)),
                Span::styled(w.clone(), look.theme.text()),
            ]));
        }
    }
    ansi::to_string(&lines, look.color)
}

/// The text printed on stderr for a failed command.
pub fn failure(command: &str, code: &str, message: &str, look: &Look) -> String {
    let line = Line::from(vec![
        Span::styled(format!("gig {command}: "), look.theme.muted()),
        Span::styled(message.to_string(), look.theme.error()),
        Span::styled(format!("  ({code})"), look.theme.muted()),
    ]);
    ansi::to_string(&[line], look.color)
}

// Shared helpers for views and the generic renderer.

pub(crate) fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub(crate) fn status_of(v: &Value) -> Option<OrderStatus> {
    str_of(v, "status").and_then(|s| OrderStatus::parse(s).ok())
}

/// `2026-11-23T09:22:06Z` -> `2026-11-23`.
pub(crate) fn date(s: &str) -> &str {
    s.get(..10).unwrap_or(s)
}

/// `in_progress` -> `in progress`; any other snake word likewise.
pub(crate) fn words(s: &str) -> String {
    s.replace('_', " ")
}

/// Money in minor units, grouped, no decimals when whole.
pub(crate) fn money(minor: i64) -> String {
    text::money(minor)
}

/// A cell padded or truncated to `cells`, left aligned.
pub(crate) fn cell(s: &str, cells: usize, style: Style) -> Span<'static> {
    Span::styled(text::fit(s, cells), style)
}

/// A cell padded to `cells`, right aligned.
pub(crate) fn cell_right(s: &str, cells: usize, style: Style) -> Span<'static> {
    let s = text::truncate(s, cells);
    let pad = cells.saturating_sub(text::width(&s));
    Span::styled(format!("{}{s}", " ".repeat(pad)), style)
}

/// Status chip text and colour. A paid order past its warranty (next
/// action `archive`) is `muted`, since amber means "in warranty".
pub(crate) fn status_chip(
    status: OrderStatus,
    next_action: Option<&str>,
    look: &Look,
) -> (String, Style) {
    let label = look
        .icons
        .label(look.icons.status(status), gig_tui::views::status_word(status));
    let style = if status == OrderStatus::Paid && next_action == Some("archive") {
        look.theme.muted()
    } else {
        look.theme.status(status)
    };
    (label, style)
}

/// Days in status: `muted`, bold `unpaid` once a delivered order is overdue.
pub(crate) fn days_style(status: OrderStatus, days: i64, look: &Look) -> Style {
    if status == OrderStatus::Delivered && days >= OVERDUE_DAYS {
        look.theme.title().fg(look.theme.unpaid)
    } else if matches!(status, OrderStatus::Archived | OrderStatus::Cancelled) {
        look.theme.text().fg(look.theme.archived)
    } else {
        look.theme.muted()
    }
}

/// A section heading: bold, sentence case, one blank row before it unless
/// it opens the output.
pub(crate) fn heading(lines: &mut Vec<Line<'static>>, title: &str, look: &Look) {
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.push(Line::from(Span::styled(title.to_string(), look.theme.title())));
}

/// `label  value` rows with labels padded to the widest one.
pub(crate) fn pairs(
    lines: &mut Vec<Line<'static>>,
    rows: Vec<(String, Span<'static>)>,
    indent: usize,
    look: &Look,
) {
    let label_w = rows.iter().map(|(l, _)| text::width(l)).max().unwrap_or(0);
    for (label, value) in rows {
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(indent)),
            cell(&label, label_w + 2, look.theme.muted()),
            value,
        ]));
    }
}

/// Prose wrapped at word or CJK boundaries, each line indented.
pub(crate) fn prose(lines: &mut Vec<Line<'static>>, s: &str, indent: usize, look: &Look) {
    let measure = look.width.saturating_sub(indent + 2).clamp(20, 76);
    for para in s.lines() {
        if para.trim().is_empty() {
            lines.push(Line::default());
            continue;
        }
        for row in text::wrap(para, measure) {
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(row, look.theme.text()),
            ]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dry_run_says_so_first() {
        let out = success(
            "package upload",
            &json!({ "dry_run": true, "size": 10 }),
            &[],
            &Look::plain(100),
        );
        assert!(out.starts_with("dry run: nothing changed"), "{out}");
    }

    #[test]
    fn migrate_dry_run_names_its_flag() {
        let out = success("migrate", &json!({ "dry_run": true }), &[], &Look::plain(100));
        assert!(out.starts_with("dry run: nothing changed; run it without --dry-run"), "{out}");
    }

    #[test]
    fn warnings_follow_the_body() {
        let out = success(
            "start",
            &json!({ "slug": "a" }),
            &["git missing".into()],
            &Look::plain(100),
        );
        assert!(out.ends_with("warning git missing\n"), "{out}");
    }

    #[test]
    fn failure_names_command_message_and_code() {
        let out = failure("show", "not_found", "no order x", &Look::plain(100));
        assert_eq!(out, "gig show: no order x  (not_found)\n");
    }
}
