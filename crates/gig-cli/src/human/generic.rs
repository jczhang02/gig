//! Any JSON value as aligned text: objects become `label  value` rows,
//! arrays of objects become tables (or blocks when a table would not fit),
//! nested values become sections drawn as `└` trees. Nulls and empty
//! collections are left out; a `*_minor` money field is left out when its
//! display sibling exists (`price` beside `price_minor`).

use super::{
    cell, gap, heading, is_url, link, pairs, prose, spans_width, status_chip, tree, words, Look,
    TREE,
};
use gig_core::models::OrderStatus;
use gig_tui::text;
use ratatui::text::{Line, Span};
use serde_json::{Map, Value};

const MAX_COL: usize = 40;

pub fn render(data: &Value, look: &Look) -> Vec<Line<'static>> {
    match data {
        Value::Object(map) => object(map, look.width, true, look),
        Value::Array(items) => array(items, look.width, look),
        Value::Null => Vec::new(),
        scalar => vec![Line::from(scalar_spans("", scalar, look))],
    }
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

// The top level gives each nested value a bold heading; deeper ones get a
// `muted` label, so headings stay the page's outline.
fn object(map: &Map<String, Value>, width: usize, top: bool, look: &Look) -> Vec<Line<'static>> {
    let fields: Vec<(&String, &Value)> = map.iter().filter(|(k, v)| shown(map, k, v)).collect();
    let label_w = fields
        .iter()
        .filter(|(_, v)| is_scalar(v))
        .map(|(k, _)| text::width(k))
        .max()
        .unwrap_or(0);
    let room = width.saturating_sub(label_w + 2);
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
            _ => rows.push((words(k), scalar_spans(k, v, look))),
        }
    }
    let mut lines = pairs(rows, look);
    for (k, s) in long {
        lines.push(Line::from(Span::styled(words(k), look.theme.muted())));
        let body = prose(s, width.saturating_sub(TREE), look.theme.text());
        lines.extend(tree(body, look));
    }
    for (k, v) in fields.into_iter().filter(|(_, v)| !is_scalar(v)) {
        let inner = width.saturating_sub(TREE);
        let body = match v {
            Value::Object(o) => object(o, inner, false, look),
            Value::Array(a) => array(a, inner, look),
            _ => unreachable!("scalars handled above"),
        };
        if top {
            heading(&mut lines, &sentence(k), None, look);
        } else {
            lines.push(Line::from(Span::styled(words(k), look.theme.muted())));
        }
        lines.extend(tree(body, look));
    }
    lines
}

fn array(items: &[Value], width: usize, look: &Look) -> Vec<Line<'static>> {
    if items.iter().all(Value::is_object) {
        let rows: Vec<&Map<String, Value>> = items.iter().filter_map(Value::as_object).collect();
        if let Some(lines) = table(&rows, width, look) {
            return lines;
        }
        let mut lines = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                lines.push(Line::default());
            }
            lines.extend(object(row, width, false, look));
        }
        return lines;
    }
    let mut lines = Vec::new();
    for item in items {
        match item {
            Value::Object(o) => lines.extend(object(o, width, false, look)),
            Value::Array(a) => lines.extend(tree(array(a, width.saturating_sub(TREE), look), look)),
            v => lines.push(Line::from(scalar_spans("", v, look))),
        }
    }
    lines
}

/// A table of the rows' scalar fields; `None` when it would be wider than
/// `width`.
fn table(rows: &[&Map<String, Value>], width: usize, look: &Look) -> Option<Vec<Line<'static>>> {
    let mut cols: Vec<&String> = Vec::new();
    for row in rows {
        for (k, v) in row.iter() {
            if is_scalar(v) && shown(row, k, v) && !cols.contains(&k) {
                cols.push(k);
            }
        }
    }
    let cells = |row: &Map<String, Value>, k: &str| -> Vec<Span<'static>> {
        row.get(k)
            .filter(|v| shown(row, k, v))
            .map(|v| scalar_spans(k, v, look))
            .unwrap_or_else(|| vec![Span::styled("\u{b7}", look.theme.dim())])
    };
    let widths: Vec<usize> = cols
        .iter()
        .map(|k| {
            rows.iter()
                .map(|r| spans_width(&cells(r, k)))
                .chain([text::width(&words(k))])
                .max()
                .unwrap_or(0)
                .min(MAX_COL)
        })
        .collect();
    let total = widths.iter().sum::<usize>() + 2 * widths.len().saturating_sub(1);
    if cols.is_empty() || total > width {
        return None;
    }
    let mut header = Vec::new();
    for (k, w) in cols.iter().zip(&widths) {
        header.push(cell(&words(k), w + 2, look.theme.muted()));
    }
    let mut lines = vec![Line::from(header)];
    for row in rows {
        let mut spans = Vec::new();
        for (k, w) in cols.iter().zip(&widths) {
            // The pad stays unstyled, so a chip's fill ends with its label.
            let fitted = gig_tui::views::orders::clip(cells(row, k), *w);
            let pad = w + 2 - spans_width(&fitted);
            spans.extend(fitted);
            spans.push(gap(pad));
        }
        lines.push(Line::from(spans));
    }
    Some(lines)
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

fn scalar_spans(key: &str, v: &Value, look: &Look) -> Vec<Span<'static>> {
    let t = &look.theme;
    if key == "status" || key == "order_status" {
        if let Some(status) = v.as_str().and_then(|s| OrderStatus::parse(s).ok()) {
            return vec![status_chip(status, None, false, look)];
        }
    }
    let s = scalar_text(key, v);
    match v {
        Value::String(raw) if is_url(raw) => link(raw, look),
        Value::String(_) if key.ends_with("_at") => vec![Span::styled(s, t.muted())],
        _ => vec![Span::styled(s, t.text())],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::human::ansi;
    use crate::human::tests::coloured;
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
             order status  [in progress]\n\
             price         2500.00\n\
             slug          a\n"
        );
    }

    #[test]
    fn a_nested_value_is_a_section_with_a_tree() {
        let out = plain(
            json!({ "key": "k", "order": { "slug": "a", "delivery": { "uploader": "s3:r2" } } }),
            80,
        );
        assert_eq!(
            out,
            "key  k\n\
             \n\
             Order\n\
             └  slug  a\n\
             \x20  delivery\n\
             \x20  └  uploader  s3:r2\n"
        );
    }

    #[test]
    fn array_of_objects_is_a_table_under_its_heading() {
        let out = plain(
            json!({ "files": [ { "path": "a.pdf", "rows": 3 }, { "path": "bb.csv", "rows": 12 } ] }),
            80,
        );
        assert_eq!(
            out,
            "Files\n\
             └  path    rows\n\
             \x20  a.pdf   3\n\
             \x20  bb.csv  12\n"
        );
    }

    #[test]
    fn a_status_column_holds_chips_whose_fill_ends_with_the_label() {
        let look = coloured(80);
        let lines = render(
            &json!([ { "slug": "a", "status": "queued" }, { "slug": "bb", "status": "paid" } ]),
            &look,
        );
        let row = &lines[1];
        let chip = row.spans.iter().find(|s| s.style.bg.is_some()).unwrap();
        assert_eq!(chip.content, " \u{f017} queued ");
        let plain = ansi::to_string(&lines, false);
        assert_eq!(plain.lines().nth(2), Some("bb     \u{f132} paid"));
    }

    #[test]
    fn too_wide_table_becomes_blocks() {
        let long = "x".repeat(30);
        let out = plain(
            json!([ { "a": long, "b": long }, { "a": "1", "b": "2" } ]),
            40,
        );
        assert!(out.contains("\n\n"), "blocks are separated: {out}");
        assert!(out.starts_with("a  xxxx"), "{out}");
    }

    #[test]
    fn long_text_wraps_in_a_tree_under_its_label() {
        let out = plain(json!({ "client_words": "word ".repeat(30) }), 40);
        let mut rows = out.lines();
        assert_eq!(rows.next(), Some("client words"));
        assert!(rows.next().unwrap().starts_with("└  word"), "{out}");
        assert!(
            rows.all(|r| r.starts_with("   word") && r.len() <= 40),
            "{out}"
        );
    }

    #[test]
    fn links_are_whole_and_carry_the_link_icon() {
        let look = coloured(40);
        let url = "https://go.jczhang.cc/4d5e6f70/a/very/long/path";
        let lines = render(&json!({ "short_url": url }), &look);
        let out = ansi::to_string(&lines, false);
        assert_eq!(out, format!("short url  \u{f0c1} {url}\n"));
        let underlined = lines[0].spans.iter().find(|s| s.content == url).unwrap();
        assert_eq!(underlined.style, look.theme.link());
    }
}
