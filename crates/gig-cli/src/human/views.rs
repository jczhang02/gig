//! Views for the commands JC reads most: `ls`, `show`, `doctor`,
//! `package ls`, `draft ls`. Columns and inks follow TUI-DESIGN.md
//! sections 2 to 4 (Orders list widths, status hues, muted labels).

use super::{
    cell, cell_right, date, days_style, generic, heading, money, pairs, prose, status_chip,
    status_of, str_of, words, Look,
};
use gig_core::models::{OrderStatus, ProjectType};
use gig_tui::text;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::Value;

const SLUG: usize = 22;
const STATUS: usize = 13;
const DAYS: usize = 4;
const PRICE: usize = 7;
const GAP: usize = 2;
const MIN_TITLE: usize = 10;
/// Events shown by `show`; older ones are counted, not listed.
const RECENT_EVENTS: usize = 10;

fn gap() -> Span<'static> {
    Span::raw(" ".repeat(GAP))
}

fn price_text(order: &Value) -> Option<String> {
    let minor = order.get("price_minor")?.as_i64()?;
    let currency = str_of(order, "currency").unwrap_or("CNY");
    Some(if currency == "CNY" {
        money(minor)
    } else {
        format!("{} {currency}", money(minor))
    })
}

/// `gig ls`: one row per order, then a count.
pub fn orders(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let rows = data
        .get("orders")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if rows.is_empty() {
        return vec![Line::from(Span::styled(
            "no open orders; gig ls --all lists closed ones too",
            t.muted(),
        ))];
    }
    let glyph = if look.icons.enabled { 2 } else { 0 };
    let fixed = glyph + SLUG + GAP + STATUS + GAP + DAYS + GAP + PRICE + GAP;
    let title_w = look.width.saturating_sub(fixed);
    let show_title = title_w >= MIN_TITLE;
    let mut header = vec![
        Span::raw(" ".repeat(glyph)),
        cell("order", SLUG, t.muted()),
        gap(),
        cell("status", STATUS, t.muted()),
        gap(),
        cell_right("days", DAYS, t.muted()),
        gap(),
        cell_right("price", PRICE, t.muted()),
    ];
    if show_title {
        header.extend([gap(), Span::styled("title", t.muted())]);
    }
    let mut lines = vec![Line::from(header)];
    for o in &rows {
        let status = status_of(o).unwrap_or(OrderStatus::InProgress);
        let (chip, chip_style) = status_chip(status, str_of(o, "next_action"), look);
        let closed = matches!(status, OrderStatus::Archived | OrderStatus::Cancelled);
        let ink = if closed { t.text().fg(t.archived) } else { t.text() };
        let mut spans = Vec::new();
        if glyph > 0 {
            let kind = str_of(o, "project_type")
                .and_then(|p| ProjectType::parse(p).ok())
                .map(|p| look.icons.project_type(p))
                .unwrap_or(" ");
            spans.push(cell(kind, glyph, t.muted()));
        }
        spans.push(cell(str_of(o, "slug").unwrap_or("?"), SLUG, ink));
        spans.push(gap());
        spans.push(cell(&chip, STATUS, chip_style));
        spans.push(gap());
        spans.push(match o.get("days_in_status").and_then(Value::as_i64) {
            Some(d) => cell_right(&format!("{d}d"), DAYS, days_style(status, d, look)),
            None => cell_right("·", DAYS, t.dim()),
        });
        spans.push(gap());
        spans.push(match price_text(o) {
            Some(p) => cell_right(&p, PRICE, ink),
            None => cell_right("·", PRICE, t.dim()),
        });
        if show_title {
            spans.push(gap());
            spans.push(Span::styled(
                text::truncate(str_of(o, "title").unwrap_or(""), title_w),
                ink,
            ));
        }
        lines.push(Line::from(spans));
    }
    let owed: Vec<&Value> = rows
        .iter()
        .filter(|o| o.get("unpaid").and_then(Value::as_bool) == Some(true))
        .collect();
    let mut footer = vec![Span::styled(
        format!("{} orders", rows.len()),
        t.muted(),
    )];
    if !owed.is_empty() {
        footer.push(Span::styled(" · ", t.dim()));
        footer.push(Span::styled(
            format!("{} awaiting client confirmation", owed.len()),
            t.text().fg(t.unpaid),
        ));
    }
    lines.push(Line::default());
    lines.push(Line::from(footer));
    lines
}

/// `gig show`: title, facts, then one section per non-empty list.
pub fn show(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let empty = Value::Null;
    let o = data.get("order").unwrap_or(&empty);
    let status = status_of(o).unwrap_or(OrderStatus::InProgress);
    let next = str_of(data, "next_action");
    let (chip, chip_style) = status_chip(status, next, look);
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                format!(
                    "#{} {}",
                    o.get("id").and_then(Value::as_i64).unwrap_or(0),
                    str_of(o, "slug").unwrap_or("?")
                ),
                t.title(),
            ),
            gap(),
            Span::styled(chip, chip_style),
        ]),
        Line::from(Span::styled(
            str_of(o, "title").unwrap_or("").to_string(),
            t.text(),
        )),
        Line::default(),
    ];
    let mut facts: Vec<(String, Span<'static>)> = Vec::new();
    let mut fact = |label: &str, value: Option<String>, style: Style| {
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            facts.push((label.to_string(), Span::styled(v, style)));
        }
    };
    fact("next", next.map(str::to_string), t.text());
    fact("type", str_of(o, "project_type").map(words), t.text());
    let price = price_text(o).map(|p| match o.get("cut_ratio").and_then(Value::as_f64) {
        Some(c) => format!("{p}  (cut {c})"),
        None => p,
    });
    fact("price", price, t.text());
    let platform = match (str_of(o, "platform"), str_of(o, "external_id")) {
        (Some(p), Some(id)) => Some(format!("{p} {id}")),
        (Some(p), None) => Some(p.to_string()),
        (None, Some(id)) => Some(format!("client {id}")),
        (None, None) => None,
    };
    fact("platform", platform, t.text());
    for (label, key) in [
        ("created", "created_at"),
        ("started", "started_at"),
        ("delivered", "delivered_at"),
        ("paid", "paid_at"),
        ("received", "received_at"),
        ("warranty until", "warranty_until"),
        ("archived", "archived_at"),
        ("cancelled", "cancelled_at"),
    ] {
        fact(label, str_of(o, key).map(|s| date(s).to_string()), t.muted());
    }
    fact("cancel reason", str_of(o, "cancel_reason").map(str::to_string), t.text());
    fact("project", str_of(o, "dev_path").map(str::to_string), t.text());
    fact("archive", str_of(o, "archive_path").map(str::to_string), t.text());
    fact("materials", str_of(o, "material_path").map(str::to_string), t.text());
    pairs(&mut lines, facts, 0, look);

    if let Some(words) = str_of(o, "client_words") {
        heading(&mut lines, "Client words", look);
        prose(&mut lines, words, 2, look);
    }
    if let Some(notes) = str_of(o, "notes") {
        heading(&mut lines, "Notes", look);
        prose(&mut lines, notes, 2, look);
    }
    let list = |key: &str| {
        data.get(key)
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
    };
    if let Some(pkgs) = list("packages") {
        heading(&mut lines, "Packages", look);
        package_rows(&mut lines, pkgs, 2, look);
    }
    if let Some(arts) = list("artifacts") {
        heading(&mut lines, "Artifacts", look);
        for a in arts {
            let link = str_of(a, "short_url").or(str_of(a, "remote_url"));
            dated(
                &mut lines,
                str_of(a, "uploaded_at"),
                vec![
                    Span::styled(
                        str_of(a, "local_path").unwrap_or("?").to_string(),
                        t.text(),
                    ),
                    gap(),
                    Span::styled(link.unwrap_or("").to_string(), t.link()),
                ],
                look,
            );
        }
    }
    if let Some(changes) = list("requirement_changes") {
        heading(&mut lines, "Requirement changes", look);
        for c in changes {
            let delta = c.get("price_delta_minor").and_then(Value::as_i64).unwrap_or(0);
            let mut spans = vec![Span::styled(
                str_of(c, "description").unwrap_or("").to_string(),
                t.text(),
            )];
            if delta != 0 {
                spans.push(gap());
                spans.push(Span::styled(format!("{:+}", delta / 100), t.muted()));
            }
            dated(&mut lines, str_of(c, "created_at"), spans, look);
        }
    }
    if let Some(prices) = list("price_history") {
        heading(&mut lines, "Price history", look);
        generic_rows(&mut lines, prices, look);
    }
    if let Some(events) = list("events") {
        heading(&mut lines, "Events", look);
        let skip = events.len().saturating_sub(RECENT_EVENTS);
        if skip > 0 {
            lines.push(Line::from(Span::styled(
                format!("  {skip} earlier; gig show --json lists all"),
                t.muted(),
            )));
        }
        for e in &events[skip..] {
            let mut spans = vec![Span::styled(
                words(str_of(e, "kind").unwrap_or("")),
                t.text(),
            )];
            if let Some(d) = str_of(e, "detail") {
                spans.push(gap());
                spans.push(Span::styled(text::flatten(d), t.muted()));
            }
            dated(&mut lines, str_of(e, "at"), spans, look);
        }
    }
    if let Some(sc) = data.get("scorecard").filter(|s| s.is_object()) {
        heading(&mut lines, "Scorecard", look);
        let mut rows = Vec::new();
        for key in [
            "score",
            "decisions",
            "repeat_questions",
            "report_reworks",
            "cleanups",
            "check_rejections",
            "days_to_preview",
        ] {
            if let Some(n) = sc.get(key).and_then(Value::as_i64) {
                rows.push((words(key), Span::styled(n.to_string(), t.text())));
            }
        }
        pairs(&mut lines, rows, 2, look);
        if let Some(note) = str_of(sc, "note") {
            prose(&mut lines, note, 2, look);
        }
    }
    lines
}

/// One row per item with a `YYYY-MM-DD` date in front, indented 2.
fn dated(lines: &mut Vec<Line<'static>>, at: Option<&str>, spans: Vec<Span<'static>>, look: &Look) {
    let mut row = vec![
        Span::raw("  "),
        Span::styled(at.map(date).unwrap_or("").to_string(), look.theme.muted()),
        gap(),
    ];
    row.extend(spans);
    lines.push(Line::from(row));
}

fn generic_rows(lines: &mut Vec<Line<'static>>, items: &[Value], look: &Look) {
    for row in generic::render(&Value::Array(items.to_vec()), look) {
        let mut spans = vec![Span::raw("  ")];
        spans.extend(row.spans);
        lines.push(Line::from(spans));
    }
}

/// Package status ink: `checked` queued blue, `uploaded`/`sent` amber
/// (TUI-DESIGN.md section 2), anything else plain.
fn package_style(status: &str, look: &Look) -> Style {
    let t = &look.theme;
    match status {
        "checked" => t.text().fg(t.queued),
        "uploaded" | "sent" => t.text().fg(t.warranty),
        "legacy" => t.muted(),
        _ => t.text(),
    }
}

fn package_rows(lines: &mut Vec<Line<'static>>, pkgs: &[Value], indent: usize, look: &Look) {
    let t = &look.theme;
    let id_w = pkgs
        .iter()
        .map(|p| text::width(str_of(p, "package_id").unwrap_or("")))
        .max()
        .unwrap_or(0)
        .min(48);
    for p in pkgs {
        let status = str_of(p, "status").unwrap_or("");
        let mut row = vec![
            Span::raw(" ".repeat(indent)),
            cell(str_of(p, "package_id").unwrap_or("?"), id_w, t.text()),
            gap(),
            cell(str_of(p, "kind").unwrap_or(""), 7, t.muted()),
            gap(),
            cell(status, 8, package_style(status, look)),
        ];
        if let Some(sent) = str_of(p, "sent_at") {
            row.push(gap());
            row.push(Span::styled(
                format!("{} {}", date(sent), str_of(p, "channel").unwrap_or("")),
                t.muted(),
            ));
        }
        lines.push(Line::from(row));
        let link = str_of(p, "short_url").or(str_of(p, "remote_url"));
        if let Some(link) = link {
            let mut row = vec![
                Span::raw(" ".repeat(indent + 2)),
                Span::styled(link.to_string(), t.link()),
            ];
            if let Some(exp) = str_of(p, "expires_at") {
                row.push(Span::styled(format!("  until {}", date(exp)), t.muted()));
            }
            lines.push(Line::from(row));
        }
    }
}

/// `gig package ls`.
pub fn packages(data: &Value, look: &Look) -> Vec<Line<'static>> {
    match data.as_array().filter(|a| !a.is_empty()) {
        None => vec![Line::from(Span::styled(
            "no packages yet",
            look.theme.muted(),
        ))],
        Some(pkgs) => {
            let mut lines = Vec::new();
            package_rows(&mut lines, pkgs, 0, look);
            lines
        }
    }
}

/// `gig draft ls`: slug, state, created, material.
pub fn drafts(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let Some(rows) = data.as_array().filter(|a| !a.is_empty()) else {
        return vec![Line::from(Span::styled("no open drafts", t.muted()))];
    };
    let slug_w = rows
        .iter()
        .map(|d| text::width(str_of(d, "slug").unwrap_or("")))
        .max()
        .unwrap_or(0)
        .clamp(5, SLUG);
    let mut lines = vec![Line::from(vec![
        cell("draft", slug_w, t.muted()),
        gap(),
        cell("state", 9, t.muted()),
        gap(),
        cell("created", 10, t.muted()),
        gap(),
        Span::styled("title or reason", t.muted()),
    ])];
    for d in rows {
        let state = str_of(d, "status").unwrap_or("open");
        let open = state == "open";
        let ink = if open { t.text() } else { t.text().fg(t.archived) };
        let detail = str_of(d, "drop_reason")
            .or(str_of(d, "title"))
            .or(str_of(d, "material_path"))
            .unwrap_or("");
        let used = slug_w + GAP + 9 + GAP + 10 + GAP;
        lines.push(Line::from(vec![
            cell(str_of(d, "slug").unwrap_or("?"), slug_w, ink),
            gap(),
            cell(state, 9, if open { t.accent() } else { ink }),
            gap(),
            cell(date(str_of(d, "created_at").unwrap_or("")), 10, t.muted()),
            gap(),
            Span::styled(
                text::truncate(&text::flatten(detail), look.width.saturating_sub(used)),
                ink,
            ),
        ]));
    }
    lines
}

/// `gig doctor`: a verdict line, then problems and warnings by scope.
pub fn doctor(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let list = |key: &str| {
        data.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let problems = list("problems");
    let warnings = list("warnings");
    let fixed = list("fixed");
    let mut lines = Vec::new();
    if problems.is_empty() && warnings.is_empty() {
        lines.push(Line::from(Span::styled("no problems", t.accent())));
    } else {
        let mut verdict = Vec::new();
        if !problems.is_empty() {
            verdict.push(Span::styled(
                format!("{} problems", problems.len()),
                t.title().fg(t.unpaid),
            ));
        }
        if !warnings.is_empty() {
            if !verdict.is_empty() {
                verdict.push(Span::styled(" · ", t.dim()));
            }
            verdict.push(Span::styled(
                format!("{} warnings", warnings.len()),
                t.text().fg(t.warranty),
            ));
        }
        lines.push(Line::from(verdict));
    }
    for (title, items) in [("Problems", &problems), ("Warnings", &warnings), ("Fixed", &fixed)] {
        if items.is_empty() {
            continue;
        }
        heading(&mut lines, title, look);
        let mut last_scope: Option<String> = None;
        for p in items {
            let scope = str_of(p, "scope").unwrap_or("").to_string();
            if last_scope.as_ref() != Some(&scope) {
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(scope.clone(), t.text()),
                ]));
                last_scope = Some(scope);
            }
            let message = match p {
                Value::String(s) => s.clone(),
                _ => str_of(p, "message").unwrap_or("").to_string(),
            };
            // One line, never wrapped: messages carry paths JC copies.
            lines.push(Line::from(vec![
                Span::raw("    "),
                Span::styled(text::flatten(&message), t.muted()),
            ]));
        }
    }
    let rest: serde_json::Map<String, Value> = data
        .as_object()
        .map(|m| {
            m.iter()
                .filter(|(k, _)| !["problems", "warnings", "fixed"].contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    let extra = generic::render(&Value::Object(rest), look);
    if !extra.is_empty() {
        lines.push(Line::default());
        lines.extend(extra);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::human::ansi;
    use serde_json::json;

    fn plain(lines: Vec<Line<'static>>) -> String {
        ansi::to_string(&lines, false)
    }

    fn order(slug: &str, status: &str, days: i64, price: i64) -> Value {
        json!({ "id": 1, "slug": slug, "status": status, "days_in_status": days,
                "price_minor": price, "currency": "CNY", "title": "标题 title",
                "project_type": "tool", "next_action": "pack", "unpaid": status == "delivered" })
    }

    #[test]
    fn ls_columns_and_footer() {
        let data = json!({ "orders": [ order("alpha", "in_progress", 3, 250000),
                                       order("beta", "delivered", 20, 1285000) ] });
        let out = plain(orders(&data, &Look::plain(80)));
        let rows: Vec<&str> = out.lines().collect();
        assert_eq!(
            rows[0],
            "order                   status         days    price  title"
        );
        assert_eq!(
            rows[1],
            "alpha                   in progress      3d    2,500  标题 title"
        );
        assert!(rows[2].starts_with("beta                    delivered       20d   12,850"));
        assert_eq!(rows[4], "2 orders · 1 awaiting client confirmation");
    }

    #[test]
    fn ls_drops_title_when_narrow() {
        let data = json!({ "orders": [ order("alpha", "queued", 0, 100) ] });
        let out = plain(orders(&data, &Look::plain(60)));
        assert!(!out.contains("title"), "{out}");
    }

    #[test]
    fn ls_empty_says_how_to_see_more() {
        let out = plain(orders(&json!({ "orders": [] }), &Look::plain(80)));
        assert!(out.contains("gig ls --all"), "{out}");
    }

    #[test]
    fn show_has_title_facts_and_sections() {
        let data = json!({
            "order": { "id": 41, "slug": "ich", "status": "in_progress", "title": "返修",
                       "price_minor": 250000, "currency": "CNY", "cut_ratio": 0.6,
                       "created_at": "2026-11-23T09:22:06Z", "client_words": "客户原话" },
            "next_action": "preview or pack",
            "packages": [ { "package_id": "ich-v1", "kind": "full", "status": "sent",
                            "sent_at": "2026-11-24T01:00:00Z", "channel": "pan",
                            "remote_url": "https://pan.baidu.com/s/x?pwd=ab12",
                            "expires_at": "2026-12-01T00:00:00Z" } ],
            "events": [], "artifacts": [], "price_history": [], "requirement_changes": [],
            "scorecard": null
        });
        let out = plain(show(&data, &Look::plain(80)));
        assert!(out.starts_with("#41 ich  in progress\n返修\n\n"), "{out}");
        assert!(out.contains("next     preview or pack\n"), "{out}");
        assert!(out.contains("price    2,500  (cut 0.6)\n"), "{out}");
        assert!(out.contains("created  2026-11-23\n"), "{out}");
        assert!(out.contains("\nClient words\n  客户原话\n"), "{out}");
        assert!(out.contains("\nPackages\n  ich-v1  full     sent      2026-11-24 pan\n"), "{out}");
        assert!(out.contains("    https://pan.baidu.com/s/x?pwd=ab12  until 2026-12-01\n"), "{out}");
    }

    #[test]
    fn doctor_clean_and_dirty() {
        let clean = json!({ "problems": [], "warnings": [], "fixed": [] });
        assert_eq!(plain(doctor(&clean, &Look::plain(80))), "no problems\n");
        let dirty = json!({ "problems": [
            { "scope": "#40 sers", "message": "zip missing: /a.zip" },
            { "scope": "#40 sers", "message": "dir missing: /a" } ],
            "warnings": [], "fixed": [] });
        let out = plain(doctor(&dirty, &Look::plain(80)));
        assert_eq!(
            out,
            "2 problems\n\nProblems\n  #40 sers\n    zip missing: /a.zip\n    dir missing: /a\n"
        );
    }

    #[test]
    fn drafts_table() {
        let data = json!([ { "slug": "mono", "status": "dropped", "drop_reason": "不做了",
                             "created_at": "2026-10-24T07:55:00Z" } ]);
        let out = plain(drafts(&data, &Look::plain(80)));
        assert_eq!(out.lines().nth(1), Some("mono   dropped    2026-10-24  不做了"));
    }
}
