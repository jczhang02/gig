//! Any JSON value as aligned text: objects become `label  value` rows,
//! arrays of objects become tables (or blocks when a table would not fit),
//! nested values become indented sections. Nulls and empty collections are
//! left out; a `*_minor` money field is left out when its display sibling
//! exists (`price` beside `price_minor`).

use super::{cell, heading, pairs, prose, status_chip, words, Look};
use gig_core::models::OrderStatus;
use gig_tui::text;
use ratatui::text::{Line, Span};
use serde_json::{Map, Value};

const MAX_COL: usize = 40;

pub fn render(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    match data {
        Value::Object(map) => object(&mut lines, map, 0, look),
        Value::Array(items) => array(&mut lines, items, 0, look),
        Value::Null => {}
        scalar => lines.push(Line::from(scalar_span("", scalar, look))),
    }
    lines
}

fn shown(map: &Map<String, Value>, key: &str, v: &Value) -> bool {
    let empty = match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    let shadowed = key
        .strip_suffix("_minor")
        .is_some_and(|base| map.contains_key(base));
    !empty && !shadowed && key != "dry_run"
}

fn is_scalar(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().all(|x| !x.is_object() && !x.is_array()),
        Value::Object(_) => false,
        _ => true,
    }
}

fn object(lines: &mut Vec<Line<'static>>, map: &Map<String, Value>, indent: usize, look: &Look) {
    let fields: Vec<(&String, &Value)> = map.iter().filter(|(k, v)| shown(map, k, v)).collect();
    let label_w = fields
        .iter()
        .filter(|(_, v)| is_scalar(v))
        .map(|(k, _)| text::width(k))
        .max()
        .unwrap_or(0);
    let room = look.width.saturating_sub(indent + label_w + 2);
    let mut rows = Vec::new();
    let mut long = Vec::new();
    for (k, v) in &fields {
        if !is_scalar(v) {
            continue;
        }
        match v.as_str() {
            // Prose wraps under its label; a long path, URL or hash (no
            // spaces) stays whole on its row so it can be copied.
            Some(s) if s.contains('\n') || (text::width(s) > room && s.contains(' ')) => {
                long.push((*k, s))
            }
            _ => rows.push((words(k), scalar_span(k, v, look))),
        }
    }
    pairs(lines, rows, indent, look);
    for (k, s) in long {
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(indent)),
            Span::styled(words(k), look.theme.muted()),
        ]));
        prose(lines, s, indent + 2, look);
    }
    for (k, v) in fields.into_iter().filter(|(_, v)| !is_scalar(v)) {
        if indent == 0 {
            heading(lines, &sentence(k), look);
        } else {
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(words(k), look.theme.muted()),
            ]));
        }
        match v {
            Value::Object(o) => object(lines, o, indent + 2, look),
            Value::Array(a) => array(lines, a, indent + 2, look),
            _ => unreachable!("scalars handled above"),
        }
    }
}

fn array(lines: &mut Vec<Line<'static>>, items: &[Value], indent: usize, look: &Look) {
    if items.iter().all(Value::is_object) {
        let rows: Vec<&Map<String, Value>> = items.iter().filter_map(Value::as_object).collect();
        if !table(lines, &rows, indent, look) {
            for (i, row) in rows.iter().enumerate() {
                if i > 0 {
                    lines.push(Line::default());
                }
                object(lines, row, indent, look);
            }
        }
        return;
    }
    for item in items {
        match item {
            Value::Object(o) => object(lines, o, indent, look),
            Value::Array(a) => array(lines, a, indent + 2, look),
            v => lines.push(Line::from(vec![
                Span::raw(" ".repeat(indent)),
                scalar_span("", v, look),
            ])),
        }
    }
}

/// A table of the rows' scalar fields; false (and nothing drawn) when it
/// would be wider than the terminal.
fn table(
    lines: &mut Vec<Line<'static>>,
    rows: &[&Map<String, Value>],
    indent: usize,
    look: &Look,
) -> bool {
    let mut cols: Vec<&String> = Vec::new();
    for row in rows {
        for (k, v) in row.iter() {
            if is_scalar(v) && shown(row, k, v) && !cols.contains(&k) {
                cols.push(k);
            }
        }
    }
    let cells = |row: &Map<String, Value>, k: &str| -> String {
        row.get(k)
            .filter(|v| shown(row, k, v))
            .map(|v| scalar_text(k, v))
            .unwrap_or_default()
    };
    let widths: Vec<usize> = cols
        .iter()
        .map(|k| {
            rows.iter()
                .map(|r| text::width(&cells(r, k)))
                .chain([text::width(&words(k))])
                .max()
                .unwrap_or(0)
                .min(MAX_COL)
        })
        .collect();
    let total = indent + widths.iter().sum::<usize>() + 2 * widths.len().saturating_sub(1);
    if cols.is_empty() || total > look.width {
        return false;
    }
    let mut header = vec![Span::raw(" ".repeat(indent))];
    for (k, w) in cols.iter().zip(&widths) {
        header.push(cell(&words(k), w + 2, look.theme.muted()));
    }
    lines.push(Line::from(header));
    for row in rows {
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        for (k, w) in cols.iter().zip(&widths) {
            let span = row
                .get(k.as_str())
                .filter(|v| shown(row, k, v))
                .map(|v| scalar_span(k, v, look))
                .unwrap_or_else(|| Span::styled("·", look.theme.dim()));
            spans.push(Span::styled(text::fit(&span.content, w + 2), span.style));
        }
        lines.push(Line::from(spans));
    }
    true
}

/// `requirement_changes` -> `Requirement changes`.
fn sentence(key: &str) -> String {
    let w = words(key);
    let mut chars = w.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => w,
    }
}

fn scalar_text(key: &str, v: &Value) -> String {
    match v {
        Value::String(s) if key == "status" || key.ends_with("_status") => words(s),
        Value::String(s) if key.ends_with("_at") || key == "today" => timestamp(s),
        Value::String(s) => s.clone(),
        Value::Bool(true) => "yes".into(),
        Value::Bool(false) => "no".into(),
        Value::Number(n) if key == "size" || key.ends_with("_size") => match n.as_u64() {
            Some(b) => crate::progress::human_size(b),
            None => n.to_string(),
        },
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a
            .iter()
            .map(|x| scalar_text(key, x))
            .collect::<Vec<_>>()
            .join(", "),
        Value::Null => String::new(),
        Value::Object(_) => unreachable!("objects are not scalars"),
    }
}

/// `2026-11-23T09:22:06Z` -> `2026-11-23 09:22`; anything else as is.
fn timestamp(s: &str) -> String {
    match (s.get(..10), s.get(11..16)) {
        (Some(d), Some(t)) if s.as_bytes().get(10) == Some(&b'T') => format!("{d} {t}"),
        _ => s.to_string(),
    }
}

fn scalar_span(key: &str, v: &Value, look: &Look) -> Span<'static> {
    let t = &look.theme;
    if key == "status" || key == "order_status" {
        if let Some(status) = v.as_str().and_then(|s| OrderStatus::parse(s).ok()) {
            let (label, style) = status_chip(status, None, look);
            return Span::styled(label, style);
        }
    }
    let s = scalar_text(key, v);
    match v {
        Value::String(raw) if raw.starts_with("https://") || raw.starts_with("http://") => {
            Span::styled(s, t.link())
        }
        Value::String(_) if key.ends_with("_at") => Span::styled(s, t.muted()),
        _ => Span::styled(s, t.text()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::human::ansi;
    use serde_json::json;

    fn plain(v: Value, width: usize) -> String {
        ansi::to_string(&render(&v, &Look::plain(width)), false)
    }

    #[test]
    fn object_rows_align_and_skip_noise() {
        let out = plain(
            json!({ "slug": "a", "order_status": "in_progress", "price": "2500.00",
                    "price_minor": 250000, "note": null, "created_at": "2026-11-23T09:22:06Z" }),
            80,
        );
        assert_eq!(
            out,
            "created at    2026-11-23 09:22\n\
             order status  in progress\n\
             price         2500.00\n\
             slug          a\n"
        );
    }

    #[test]
    fn array_of_objects_is_a_table() {
        let out = plain(
            json!({ "files": [ { "path": "a.pdf", "rows": 3 }, { "path": "bb.csv", "rows": 12 } ] }),
            80,
        );
        assert_eq!(
            out,
            "Files\n\
             \x20 path    rows\n\
             \x20 a.pdf   3\n\
             \x20 bb.csv  12\n"
        );
    }

    #[test]
    fn too_wide_table_becomes_blocks() {
        let long = "x".repeat(30);
        let out = plain(json!([ { "a": long, "b": long }, { "a": "1", "b": "2" } ]), 40);
        assert!(out.contains("\n\n"), "blocks are separated: {out}");
        assert!(out.starts_with("a  xxxx"), "{out}");
    }

    #[test]
    fn long_text_wraps_under_its_label() {
        let out = plain(json!({ "client_words": "word ".repeat(30) }), 40);
        let mut rows = out.lines();
        assert_eq!(rows.next(), Some("client words"));
        assert!(rows.all(|r| r.starts_with("  word") && r.len() <= 40), "{out}");
    }
}
