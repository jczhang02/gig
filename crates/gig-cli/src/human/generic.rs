//! Any JSON value as aligned text: objects become `label  value` rows,
//! arrays of objects become tables (or blocks when a table would not fit),
//! nested values become sections drawn as `└` trees. Nulls and empty
//! collections are left out; a `*_minor` money field is left out when its
//! display sibling exists (`price` beside `price_minor`).

use super::{
    at_spaces, cell, gap, heading, is_url, link, pairs, prose, spans_width, status_chip, tree,
    words, Look, TREE,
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
    !v.is_array() && !v.is_object()
}

// Blockers, warnings, created files: separate messages or paths, so each
// gets a row of its own instead of one comma-joined row.
fn is_list(v: &Value) -> bool {
    matches!(v, Value::Array(a) if a.iter().all(|x| !x.is_object() && !x.is_array()))
}

fn list(key: &str, items: &[Value], width: usize, look: &Look) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for item in items {
        let body = match item.as_str() {
            Some(s) if !is_url(s) && text::width(s) > width && s.contains(' ') => {
                at_spaces(s, width)
                    .into_iter()
                    .map(|row| Line::from(Span::styled(row, look.theme.text())))
                    .collect()
            }
            _ => vec![Line::from(scalar_spans(key, item, look))],
        };
        lines.extend(tree(body, look));
    }
    lines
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
        if top {
            heading(&mut lines, &sentence(k), None, look);
        } else {
            lines.push(Line::from(Span::styled(words(k), look.theme.muted())));
        }
        match v {
            Value::Array(a) if is_list(v) => lines.extend(list(k, a, inner, look)),
            Value::Object(o) => lines.extend(tree(object(o, inner, false, look), look)),
            Value::Array(a) => lines.extend(tree(array(a, inner, look), look)),
            _ => unreachable!("scalars handled above"),
        }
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
            if !shown(row, k, v) {
                continue;
            }
            // A table has no room for a list or a section: blocks show it.
            if !is_scalar(v) {
                return None;
            }
            if !cols.contains(&k) {
                cols.push(k);
            }
        }
    }
    // Paths and links are printed whole (TUI-DESIGN 16); only prose
    // columns are capped.
    let whole = |k: &str| {
        rows.iter().any(|r| {
            r.get(k)
                .and_then(Value::as_str)
                .is_some_and(|s| is_url(s) || s.contains('/'))
        })
    };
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
                .min(if whole(k) { usize::MAX } else { MAX_COL })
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

fn scalar_text(key: &str, v: &Value, look: &Look) -> String {
    match v {
        Value::String(s) if key == "status" || key.ends_with("_status") => words(s),
        Value::String(s) if key.ends_with("_at") || key == "today" => timestamp(s, look),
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
            .map(|x| scalar_text(key, x, look))
            .collect::<Vec<_>>()
            .join(", "),
        Value::Null => String::new(),
        Value::Object(_) => unreachable!("objects are not scalars"),
    }
}

/// An instant as `YYYY-MM-DD HH:MM` on the user's clock; anything else as is.
fn timestamp(s: &str, look: &Look) -> String {
    look.zone.minute(s).unwrap_or_else(|| s.to_string())
}

fn scalar_spans(key: &str, v: &Value, look: &Look) -> Vec<Span<'static>> {
    let t = &look.theme;
    if key == "status" || key == "order_status" {
        if let Some(status) = v.as_str().and_then(|s| OrderStatus::parse(s).ok()) {
            return vec![status_chip(status, None, false, look)];
        }
    }
    let s = scalar_text(key, v, look);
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

    #[test]
    fn a_list_of_strings_is_a_tree_one_item_per_row() {
        let blocker_a =
            "warranty runs until 2026-12-31; pass --before-warranty-end to archive anyway";
        let blocker_b = "no scorecard; run gig scorecard first";
        let path = format!("/tmp/{}/dev/x/.gig/JOB.md", "d".repeat(70));
        let out = plain(
            json!({ "slug": "warr", "blockers": [blocker_a, blocker_b], "created_files": [path] }),
            80,
        );
        let rows: Vec<&str> = out.lines().collect();
        assert!(rows.contains(&"Blockers"), "{out}");
        assert!(
            rows.iter().any(|r| r.starts_with("└  warranty runs until")),
            "{out}"
        );
        assert!(
            rows.iter().any(|r| r.starts_with("└  no scorecard")),
            "{out}"
        );
        assert!(rows.iter().any(|r| *r == format!("└  {path}")), "{out}");
        // Prose wraps at the width; only a path may pass it.
        for r in &rows {
            assert!(text::width(r) <= 80 || r.contains(&path), "{r:?} in {out}");
        }
    }

    #[test]
    fn a_table_never_cuts_a_path_or_a_link() {
        let path = "/tmp/gcli/s2/second-artifact-with-a-long-name.pdf";
        let url = "https://bucket.example.test/wip/artifacts/20261217T101500Z/second-artifact-with-a-long-name.pdf?sig=abc";
        let data = json!([
            { "id": 1, "local_path": path, "remote_url": url },
            { "id": 2, "local_path": "/tmp/a.pdf", "remote_url": "https://x.test/a" }
        ]);
        for width in [80, 200] {
            let out = plain(data.clone(), width);
            assert!(out.contains(path), "{width}: {out}");
            assert!(out.contains(url), "{width}: {out}");
            assert!(!out.contains('\u{2026}'), "{width}: {out}");
        }
    }
}
