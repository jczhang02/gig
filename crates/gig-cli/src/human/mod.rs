//! The human view of a command's result: what `gig <command>` prints on a
//! terminal instead of the JSON envelope. It reads the same JSON value the
//! envelope carries, so the two can never disagree on facts. Look follows
//! docs/v2/TUI-DESIGN.md sections 2, 3 and 5 as section 16 applies them to
//! printed output: status chips, `●` result lines, `└` trees, `muted` and
//! `dim` inks, Nerd Font icons.

mod ansi;
mod doctor;
mod generic;
mod orders;
mod show;

use gig_core::clock::Zone;
use gig_core::models::OrderStatus;
use gig_tui::icons::Icons;
use gig_tui::text;
use gig_tui::theme::{Theme, OVERDUE_DAYS};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

/// Everything a view needs besides the data.
pub struct Look {
    pub theme: Theme,
    pub icons: Icons,
    /// Terminal width in cells.
    pub width: usize,
    pub color: bool,
    // Dates in this year print as `MM-DD` (TUI-DESIGN section 11).
    pub today: String,
    // Instants print on the user's calendar and clock.
    pub zone: Zone,
}

impl Look {
    /// Plain text, no icons: what the tests read.
    #[cfg(test)]
    pub fn plain(width: usize) -> Self {
        Self {
            theme: Theme::DARK,
            icons: Icons::new(false),
            width,
            color: false,
            today: "2026-12-16".into(),
            zone: Zone::utc(),
        }
    }
}

/// The text printed for a successful command.
pub fn success(command: &str, data: &Value, warnings: &[String], look: &Look) -> String {
    // A command's own `warnings` close the output with the envelope's,
    // each once, instead of printing as a row of the body.
    // doctor lists its own warnings by scope.
    let mut data = data.clone();
    let texts = data
        .get("warnings")
        .and_then(|w| serde_json::from_value::<Vec<String>>(w.clone()).ok())
        .filter(|_| command != "doctor");
    if let (Some(o), Some(_)) = (data.as_object_mut(), &texts) {
        o.remove("warnings");
    }
    let inner = texts.unwrap_or_default();
    let mut all: Vec<String> = warnings.to_vec();
    for w in inner {
        if !all.contains(&w) {
            all.push(w);
        }
    }
    let data = &data;
    let warnings = &all;
    let mut lines = match command {
        "ls" => orders::orders(data, look),
        "show" => show::show(data, look),
        "doctor" => doctor::doctor(data, look),
        "package ls" => show::packages(data, look),
        "artifact ls" if data.as_array().is_some_and(Vec::is_empty) => vec![Line::from(
            Span::styled("no artifacts yet", look.theme.muted()),
        )],
        "draft ls" => orders::drafts(data, look),
        _ => generic::render(data, look),
    };
    if data.get("dry_run") == Some(&Value::Bool(true)) {
        // migrate is the one command whose dry run is a flag, not a missing --yes.
        let how = if command == "migrate" {
            "run it without --dry-run"
        } else {
            "add --yes to do it"
        };
        let mut head = result(
            look.theme.warranty,
            vec![Span::styled(
                format!("dry run: nothing changed; {how}"),
                look.theme.text(),
            )],
            look,
        );
        head.push(Line::default());
        lines.splice(0..0, head);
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
            let words = vec![Span::styled(format!("warning: {w}"), look.theme.text())];
            lines.extend(result(look.theme.warranty, words, look));
        }
    }
    ansi::to_string(&lines, look.color)
}

/// The text printed on stderr for a failed command: one result line.
pub fn failure(command: &str, code: &str, message: &str, look: &Look) -> String {
    let t = &look.theme;
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let lines = result(
        t.unpaid,
        vec![
            Span::styled(format!("gig {command}: "), t.muted()),
            Span::styled(message, t.text()),
            Span::styled(format!("  ({code})"), t.muted()),
        ],
        look,
    );
    ansi::to_string(&lines, look.color)
}

// Shared helpers for the views and the generic renderer.

pub(crate) const DOT: &str = "\u{b7}";
const BULLET: &str = "\u{25cf}";
const BRANCH: &str = "\u{2514}";
// Text starts 3 cells right of `└` (TUI-DESIGN section 4).
pub(crate) const TREE: usize = 3;
// Lines of prose longer than this are hard to follow on a wide terminal.
pub(crate) const MEASURE: usize = 76;

pub(crate) fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub(crate) fn status_of(v: &Value) -> Option<OrderStatus> {
    str_of(v, "status").and_then(|s| OrderStatus::parse(s).ok())
}

/// `in_progress` -> `in progress`; any other snake word likewise.
pub(crate) fn words(s: &str) -> String {
    s.replace('_', " ")
}

pub(crate) fn day(stamp: &str, look: &Look) -> String {
    let Some(d) = look.zone.day(stamp) else {
        return stamp.to_string();
    };
    if d.get(..4) == look.today.get(..4) {
        return d[5..].to_string();
    }
    d
}

pub(crate) fn days_since(stamp: &str, look: &Look) -> Option<i64> {
    look.zone.days_since(stamp, &look.today)
}

pub(crate) fn gap(cells: usize) -> Span<'static> {
    Span::raw(" ".repeat(cells))
}

pub(crate) fn sep(look: &Look) -> Span<'static> {
    Span::styled(format!(" {DOT} "), look.theme.dim())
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

pub(crate) fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(|s| text::width(&s.content)).sum()
}

pub(crate) fn result(hue: Color, message: Vec<Span<'static>>, look: &Look) -> Vec<Line<'static>> {
    let bullet = vec![
        Span::styled(BULLET, look.theme.text().fg(hue)),
        Span::raw(" "),
    ];
    let hang = spans_width(&bullet);
    let room = look.width.saturating_sub(hang).max(1);
    // Rows break at spaces only; a path, link or package id wider than the
    // row stays whole. Other overlong words (CJK runs) are cut.
    let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    let mut pending = 0;
    for span in &message {
        for (i, word) in span.content.split(' ').enumerate() {
            if i > 0 {
                pending += 1;
            }
            if word.is_empty() {
                continue;
            }
            let pieces: Vec<String> = if text::width(word) > room && !word.is_ascii() {
                cut(word, room)
            } else {
                vec![word.to_string()]
            };
            for piece in pieces {
                let w = text::width(&piece);
                if used > 0 && used + pending + w > room {
                    rows.push(Vec::new());
                    used = 0;
                } else if used > 0 {
                    rows.last_mut()
                        .unwrap()
                        .push(Span::styled(" ".repeat(pending), span.style));
                    used += pending;
                }
                pending = 0;
                rows.last_mut()
                    .unwrap()
                    .push(Span::styled(piece, span.style));
                used += w;
            }
        }
    }
    rows.into_iter()
        .enumerate()
        .map(|(i, row)| {
            let mut spans = if i == 0 {
                bullet.clone()
            } else {
                vec![gap(hang)]
            };
            spans.extend(row);
            Line::from(spans)
        })
        .collect()
}

fn cut(word: &str, room: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for c in word.chars() {
        if text::width(out.last().unwrap()) + text::width(&c.to_string()) > room {
            out.push(String::new());
        }
        out.last_mut().unwrap().push(c);
    }
    out
}

// Under NO_COLOR a fill shows nothing, so brackets mark the chip.
pub(crate) fn chip(word: &str, icon: &str, colours: (Color, Color), look: &Look) -> Span<'static> {
    let label = look.icons.label(icon, word);
    if !look.color {
        return Span::raw(format!("[{label}]"));
    }
    let (fg, fill) = colours;
    Span::styled(format!(" {label} "), Style::new().fg(fg).bg(fill))
}

/// Status chip. A paid order past its warranty (next action `archive`) is
/// `archived` grey, since amber means "in warranty".
pub(crate) fn status_chip(
    status: OrderStatus,
    next_action: Option<&str>,
    short: bool,
    look: &Look,
) -> Span<'static> {
    let word = match (status, short) {
        (OrderStatus::Delivered, true) => "owed",
        (OrderStatus::InProgress, true) => "doing",
        (OrderStatus::Archived | OrderStatus::Cancelled, true) => "closed",
        _ => gig_tui::views::status_word(status),
    };
    let ended = status == OrderStatus::Paid && next_action == Some("archive");
    let colours = look
        .theme
        .chip(if ended { OrderStatus::Archived } else { status });
    chip(word, look.icons.status(status), colours, look)
}

/// Days in status: `muted`, bold `unpaid` once a delivered order is overdue.
pub(crate) fn days_style(status: OrderStatus, days: i64, look: &Look) -> Style {
    if status == OrderStatus::Delivered && days >= OVERDUE_DAYS {
        return look.theme.title().fg(look.theme.unpaid);
    }
    look.theme.muted()
}

/// A section heading: bold, sentence case, one blank row before it unless
/// it opens the output.
pub(crate) fn heading(
    lines: &mut Vec<Line<'static>>,
    title: &str,
    count: Option<usize>,
    look: &Look,
) {
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    let mut spans = vec![Span::styled(title.to_string(), look.theme.title())];
    if let Some(n) = count {
        spans.push(Span::styled(format!("  {n}"), look.theme.muted()));
    }
    lines.push(Line::from(spans));
}

pub(crate) fn tree(body: Vec<Line<'static>>, look: &Look) -> Vec<Line<'static>> {
    body.into_iter()
        .enumerate()
        .map(|(i, line)| {
            let mut spans = if i == 0 {
                vec![Span::styled(BRANCH, look.theme.dim()), gap(TREE - 1)]
            } else {
                vec![gap(TREE)]
            };
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

/// `label  value` rows with `muted` labels padded to the widest one.
pub(crate) fn pairs(rows: Vec<(String, Vec<Span<'static>>)>, look: &Look) -> Vec<Line<'static>> {
    let label_w = rows.iter().map(|(l, _)| text::width(l)).max().unwrap_or(0);
    rows.into_iter()
        .map(|(label, value)| {
            let mut spans = vec![cell(&label, label_w + 2, look.theme.muted())];
            spans.extend(value);
            Line::from(spans)
        })
        .collect()
}

/// Prose wrapped at word or CJK boundaries, blank lines kept.
pub(crate) fn prose(s: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let measure = width.clamp(20, MEASURE);
    let mut lines = Vec::new();
    for para in s.lines() {
        if para.trim().is_empty() {
            lines.push(Line::default());
            continue;
        }
        for row in text::wrap(para, measure) {
            lines.push(Line::from(Span::styled(row, style)));
        }
    }
    lines
}

// Rows break at spaces only: a path or link wider than its row stays whole
// on a row of its own, so it can still be copied.
pub(crate) fn at_spaces(s: &str, width: usize) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for word in s.split(' ').filter(|w| !w.is_empty()) {
        match rows.last_mut() {
            Some(row) if text::width(row) + 1 + text::width(word) <= width => {
                row.push(' ');
                row.push_str(word);
            }
            _ => rows.push(word.to_string()),
        }
    }
    rows
}

pub(crate) fn wrapped(spans: &[Span<'static>], width: usize, hang: usize) -> Vec<Line<'static>> {
    let measure = width.clamp(20, MEASURE + hang);
    gig_tui::views::detail::wrap_spans(spans, measure, hang)
}

// Printed whole, scheme and all, so the terminal can open it and JC can
// copy it.
pub(crate) fn link(url: &str, look: &Look) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let icon = look.icons.link();
    if !icon.is_empty() {
        spans.push(Span::styled(icon, look.theme.accent()));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(url.to_string(), look.theme.link()));
    spans
}

pub(crate) fn is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// Money in minor units, grouped, no decimals when whole.
pub(crate) fn money(minor: i64) -> String {
    text::money(minor)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn assert_fits(out: &str, width: usize) {
        for row in out.lines() {
            assert!(
                text::width(row) <= width,
                "{} cells > {width}: {row:?}\n{out}",
                text::width(row)
            );
        }
    }

    pub(crate) fn coloured(width: usize) -> Look {
        Look {
            color: true,
            icons: Icons::new(true),
            ..Look::plain(width)
        }
    }

    #[test]
    fn a_long_result_line_wraps_under_its_text() {
        let w =
            "platform payout not recorded; archive keeps it in gig ls until gig paid --received";
        let out = success("archive", &json!({}), &[w.to_string()], &Look::plain(40));
        assert_fits(&out, 40);
        let rows: Vec<&str> = out.lines().collect();
        assert!(rows.len() >= 3, "{out}");
        assert!(rows[0].starts_with("● warning: platform"), "{out}");
        assert!(
            rows[1..]
                .iter()
                .all(|r| r.starts_with("  ") && !r.starts_with("   ")),
            "{out}"
        );
    }

    #[test]
    fn a_path_in_a_result_line_is_never_cut() {
        let p = "/very/long/path/that/does/not/fit/in/the/row/at/all.txt";
        let out = success(
            "x",
            &json!({}),
            &[format!("saved {p} ok")],
            &Look::plain(30),
        );
        assert!(out.lines().any(|r| r.trim() == p), "{out}");
    }

    #[test]
    fn dry_run_says_so_first() {
        let out = success(
            "package upload",
            &json!({ "dry_run": true, "size": 10 }),
            &[],
            &Look::plain(100),
        );
        assert!(
            out.starts_with("● dry run: nothing changed; add --yes to do it\n\n"),
            "{out}"
        );
    }

    #[test]
    fn migrate_dry_run_names_its_flag() {
        let out = success(
            "migrate",
            &json!({ "dry_run": true }),
            &[],
            &Look::plain(100),
        );
        assert!(
            out.starts_with("● dry run: nothing changed; run it without --dry-run"),
            "{out}"
        );
    }

    #[test]
    fn warnings_follow_the_body_as_result_lines() {
        let out = success(
            "start",
            &json!({ "slug": "a" }),
            &["git missing".into()],
            &Look::plain(100),
        );
        assert_eq!(out, "slug  a\n\n● warning: git missing\n");
    }

    #[test]
    fn failure_is_one_result_line_with_command_message_and_code() {
        let out = failure("show", "not_found", "no order x", &Look::plain(100));
        assert_eq!(out, "● gig show: no order x  (not_found)\n");
        // The bullet is the refusal colour; the message reads in `text`.
        let look = coloured(100);
        let out = failure("show", "not_found", "no order x", &look);
        let Color::Rgb(r, g, b) = look.theme.unpaid else {
            panic!()
        };
        assert!(
            out.starts_with(&format!("\x1b[38;2;{r};{g};{b}m●\x1b[0m ")),
            "{out:?}"
        );
    }

    #[test]
    fn chips_carry_their_fill_and_bracket_without_colour() {
        let look = coloured(100);
        let span = status_chip(OrderStatus::Delivered, None, false, &look);
        assert_eq!(span.content, " \u{f06a} delivered ");
        assert_eq!((span.style.fg, span.style.bg), {
            let (fg, fill) = look.theme.chip(OrderStatus::Delivered);
            (Some(fg), Some(fill))
        });
        let plain = Look::plain(100);
        assert_eq!(
            status_chip(OrderStatus::InProgress, None, false, &plain).content,
            "[in progress]"
        );
        assert_eq!(
            status_chip(OrderStatus::InProgress, None, true, &plain).content,
            "[doing]"
        );
        // A paid order past its warranty keeps its word in grey.
        let ended = status_chip(OrderStatus::Paid, Some("archive"), false, &look);
        assert_eq!(ended.content, " \u{f132} paid ");
        assert_eq!(
            ended.style.bg,
            Some(look.theme.chip(OrderStatus::Archived).1)
        );
    }

    #[test]
    fn warnings_in_the_data_close_the_output_once_each() {
        let look = Look::plain(80);
        let w = "cut ratio not given: recorded the default 0.6";
        let data = serde_json::json!({ "slug": "y2", "warnings": [w, "payout still awaited"] });
        let out = success("new", &data, &[w.to_string()], &look);
        assert_eq!(out.matches("cut ratio not given").count(), 1, "{out}");
        assert!(!out.lines().any(|l| l.starts_with("warnings")), "{out}");
        assert!(
            out.ends_with(&format!(
                "● warning: {w}\n● warning: payout still awaited\n"
            )),
            "{out}"
        );
    }

    #[test]
    fn empty_lists_say_so() {
        let look = Look::plain(80);
        let out = success("artifact ls", &serde_json::json!([]), &[], &look);
        assert_eq!(out, "no artifacts yet\n");
        let all = serde_json::json!({ "orders": [], "today": "2026-12-16", "all": true });
        assert_eq!(success("ls", &all, &[], &look), "no orders yet\n");
        let open = serde_json::json!({ "orders": [], "today": "2026-12-16", "all": false });
        assert!(success("ls", &open, &[], &look).contains("gig ls --all"));
    }

    #[test]
    fn an_error_is_one_line_with_its_code_last() {
        let msg = "toml parse error: unknown field `colour`\nin `tui`\n";
        let out = failure("ls", "config", msg, &Look::plain(80));
        assert_eq!(out.lines().count(), 1, "{out:?}");
        assert!(out.trim_end().ends_with("(config)"), "{out:?}");
        assert!(out.contains("unknown field `colour` in `tui`"), "{out:?}");
    }

    #[test]
    fn dates_drop_the_year_of_today_only() {
        let look = Look::plain(80);
        assert_eq!(day("2026-11-23T09:22:06Z", &look), "11-23");
        assert_eq!(day("2025-11-23", &look), "2025-11-23");
        assert_eq!(day("soon", &look), "soon");
        assert_eq!(days_since("2026-12-01T23:00:00Z", &look), Some(15));
        let east = Look {
            zone: Zone::fixed_hours(9),
            ..Look::plain(80)
        };
        assert_eq!(day("2026-11-23T20:00:00Z", &east), "11-24");
        assert_eq!(days_since("2026-12-01T23:00:00Z", &east), Some(14));
    }

    #[test]
    fn spaces_break_rows_and_paths_stay_whole() {
        let rows = at_spaces("zip missing: /a/very/long/path/to/a.zip  x", 16);
        assert_eq!(rows, ["zip missing:", "/a/very/long/path/to/a.zip", "x"]);
    }

    #[test]
    fn trees_hang_under_the_text() {
        let look = Look::plain(80);
        let body = vec![Line::raw("a"), Line::raw("b")];
        assert_eq!(ansi::to_string(&tree(body, &look), false), "└  a\n   b\n");
    }
}
