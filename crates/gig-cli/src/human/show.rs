use super::{
    day, gap, heading, link, money, pairs, prose, sep, status_chip, status_of, str_of, tree, words,
    wrapped, Look, DOT, TREE,
};
use gig_core::delivery::is_folder_uploader;
use gig_core::models::{Channel, OrderStatus};
use gig_tui::data::money::take_home;
use gig_tui::text::{self, spans_width};
use gig_tui::views::detail::pack;
use ratatui::text::{Line, Span};
use serde_json::Value;

// Older events are counted, not listed: `--json` has them all.
const RECENT_EVENTS: usize = 10;

fn list<'a>(data: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    data.get(key)
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
}

/// `gig show`: title, meta line, then one section per kind of record; the
/// empty ones are named together last.
pub fn show(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let empty = Value::Null;
    let o = data.get("order").unwrap_or(&empty);
    let width = look.width;
    let inner = width.saturating_sub(TREE);
    let next = str_of(data, "next_action");
    let mut lines = wrapped(
        &[Span::styled(
            str_of(o, "title").unwrap_or("").to_string(),
            t.title(),
        )],
        width,
        0,
    );
    lines.extend(meta(o, next, look));
    let mut missing: Vec<String> = Vec::new();

    heading(&mut lines, "Next", None, look);
    let closed = status_of(o).is_some_and(|s| !s.is_active());
    let mut value = vec![Span::styled(
        if closed {
            "none".to_string()
        } else {
            next.map(|n| next_words(n, look)).unwrap_or_default()
        },
        t.text(),
    )];
    if data.get("awaiting_payout") == Some(&Value::Bool(true)) {
        value.push(sep(look));
        value.push(Span::styled("awaiting payout", t.text()));
    }
    lines.extend(tree(vec![Line::from(value)], look));

    let dates: Vec<(String, Vec<Span<'static>>)> = [
        ("created", "created_at"),
        ("started", "started_at"),
        ("delivered", "delivered_at"),
        ("paid", "paid_at"),
        ("received", "received_at"),
        ("archived", "archived_at"),
        ("cancelled", "cancelled_at"),
    ]
    .into_iter()
    .filter_map(|(label, key)| {
        let d = str_of(o, key)?;
        Some((
            label.to_string(),
            vec![Span::styled(day(d, look), t.text())],
        ))
    })
    .collect();
    if !dates.is_empty() {
        heading(&mut lines, "Dates", None, look);
        lines.extend(tree(pairs(dates, look), look));
    }

    // Paths print whole, so they can be copied.
    let paths: Vec<(String, Vec<Span<'static>>)> = [
        ("project", "dev_path"),
        ("archive", "archive_path"),
        ("materials", "material_path"),
    ]
    .into_iter()
    .filter_map(|(label, key)| {
        let p = str_of(o, key)?;
        Some((
            label.to_string(),
            vec![Span::styled(p.to_string(), t.text())],
        ))
    })
    .collect();
    if !paths.is_empty() {
        heading(&mut lines, "Paths", None, look);
        lines.extend(tree(pairs(paths, look), look));
    }

    if let Some(w) = str_of(o, "client_words") {
        heading(&mut lines, "Client words", None, look);
        lines.extend(tree(prose(w, inner, t.text()), look));
    }

    match list(data, "packages") {
        None => missing.push("no packages".into()),
        Some(pkgs) => {
            heading(&mut lines, "Client packages", Some(pkgs.len()), look);
            lines.extend(tree(package_rows(pkgs, inner, look), look));
        }
    }

    match list(data, "artifacts") {
        None => missing.push("no artifacts".into()),
        Some(arts) => {
            heading(&mut lines, "Delivery artifacts", Some(arts.len()), look);
            lines.extend(tree(artifact_rows(arts, inner, look), look));
        }
    }

    match list(data, "requirement_changes") {
        None => missing.push("no requirement changes".into()),
        Some(changes) => {
            heading(&mut lines, "Requirement changes", Some(changes.len()), look);
            let mut body = Vec::new();
            for c in changes {
                let mut spans = Vec::new();
                let delta = c
                    .get("price_delta_minor")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if delta != 0 {
                    let sign = if delta > 0 { "+" } else { "" };
                    spans.push(Span::styled(format!("{sign}{}  ", money(delta)), t.text()));
                }
                spans.push(Span::styled(
                    str_of(c, "description").unwrap_or("").to_string(),
                    t.text(),
                ));
                body.extend(dated(str_of(c, "created_at"), spans, inner, look));
            }
            lines.extend(tree(body, look));
        }
    }

    if let Some(prices) = list(data, "price_history") {
        heading(&mut lines, "Price history", Some(prices.len()), look);
        let mut body = Vec::new();
        for p in prices {
            let amount = |k: &str| p.get(k).and_then(Value::as_i64).map(money);
            let change = match (amount("old_minor"), amount("new_minor")) {
                (Some(old), Some(new)) => format!("{old} to {new}"),
                (None, Some(new)) => format!("set to {new}"),
                (Some(old), None) => format!("{old} cleared"),
                (None, None) => "cleared".to_string(),
            };
            let mut spans = vec![Span::styled(change, t.text())];
            if let Some(r) = str_of(p, "reason") {
                spans.push(Span::styled(format!("  {r}"), t.muted()));
            }
            body.extend(dated(str_of(p, "created_at"), spans, inner, look));
        }
        lines.extend(tree(body, look));
    }

    let notes = gig_tui::data::parse_notes(str_of(o, "notes").unwrap_or(""));
    if notes.is_empty() {
        missing.push("no notes".into());
    } else {
        heading(&mut lines, "Notes", Some(notes.len()), look);
        let mut body = Vec::new();
        for n in &notes {
            let at = Some(n.at.as_str()).filter(|a| !a.is_empty());
            body.extend(dated(
                at,
                vec![Span::styled(n.text.clone(), t.text())],
                inner,
                look,
            ));
        }
        lines.extend(tree(body, look));
    }

    if let Some(events) = list(data, "events") {
        heading(&mut lines, "Events", Some(events.len()), look);
        let skip = events.len().saturating_sub(RECENT_EVENTS);
        let mut body = Vec::new();
        if skip > 0 {
            body.push(Line::from(Span::styled(
                format!("{skip} earlier {DOT} gig show --json lists all"),
                t.muted(),
            )));
        }
        for e in &events[skip..] {
            let mut spans = vec![Span::styled(
                words(str_of(e, "kind").unwrap_or("")),
                t.text(),
            )];
            if let Some(d) = str_of(e, "detail") {
                spans.push(Span::styled(format!("  {}", text::flatten(d)), t.muted()));
            }
            body.extend(dated(str_of(e, "at"), spans, inner, look));
        }
        lines.extend(tree(body, look));
    }

    match data.get("scorecard").filter(|s| s.is_object()) {
        None => missing.push("no scorecard".into()),
        Some(sc) => {
            heading(&mut lines, "Scorecard", None, look);
            lines.extend(tree(scorecard(sc, inner, look), look));
        }
    }

    if !missing.is_empty() {
        lines.push(Line::default());
        for row in pack(&missing, &format!(" {DOT} "), width) {
            lines.push(Line::from(Span::styled(row, t.muted())));
        }
    }
    lines
}

// A warranty end reads as the meta line's does: the dashboard's list column
// has no room for the year, a printed line has.
fn next_words(next: &str, look: &Look) -> String {
    match next.strip_prefix("warranty until ") {
        Some(d) => format!("warranty until {}", day(d, look)),
        None => next.to_string(),
    }
}

// The chip, then `#id slug` and the order's facts, wrapped whole at their
// separators under the text after the chip.
fn meta(o: &Value, next: Option<&str>, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let status = status_of(o).unwrap_or(OrderStatus::InProgress);
    let chip = status_chip(status, next, false, look);
    let m = |s: String| vec![Span::styled(s, t.muted())];
    let id = o.get("id").and_then(Value::as_i64).unwrap_or(0);
    let mut items = vec![vec![Span::styled(
        format!("#{id} {}", str_of(o, "slug").unwrap_or("?")),
        t.text(),
    )]];
    if let Some(p) = str_of(o, "project_type") {
        items.push(m(p.to_string()));
    }
    match (str_of(o, "platform"), str_of(o, "external_id")) {
        (Some(p), Some(id)) => items.push(m(format!("{p} {id}"))),
        (Some(p), None) => items.push(m(p.to_string())),
        (None, Some(id)) => items.push(m(format!("client {id}"))),
        (None, None) => {}
    }
    let currency = str_of(o, "currency").unwrap_or("CNY");
    let cut = o.get("cut_ratio").and_then(Value::as_f64);
    match o.get("price_minor").and_then(Value::as_i64) {
        Some(p) => {
            items.push(m(format!("{} {currency}", money(p))));
            if let Some(c) = cut {
                items.push(m(format!("cut {:.0}%", c * 100.0)));
                items.push(m(format!("take-home {}", money(take_home(p, c)))));
            }
        }
        None => items.push(m("no price".into())),
    }
    if let Some(w) = str_of(o, "warranty_until") {
        items.push(m(format!("warranty until {}", day(w, look))));
    }
    if let Some(r) = str_of(o, "cancel_reason").filter(|_| status == OrderStatus::Cancelled) {
        items.push(m(format!("cancelled: {}", text::flatten(r))));
    }

    let lead = text::width(&chip.content) + 2;
    let room = look.width.saturating_sub(lead).max(1);
    let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    for item in items {
        let row = rows.last_mut().expect("one row at least");
        if !row.is_empty() && spans_width(row) + 3 + spans_width(&item) > room {
            rows.push(item);
            continue;
        }
        if !row.is_empty() {
            row.push(sep(look));
        }
        row.extend(item);
    }
    rows.into_iter()
        .enumerate()
        .map(|(i, row)| {
            let mut spans = if i == 0 {
                vec![chip.clone(), gap(2)]
            } else {
                vec![gap(lead)]
            };
            spans.extend(row);
            Line::from(spans)
        })
        .collect()
}

// `MM-DD  text`, the text hanging under its own start.
fn dated(
    at: Option<&str>,
    body: Vec<Span<'static>>,
    width: usize,
    look: &Look,
) -> Vec<Line<'static>> {
    let mut spans = Vec::new();
    let mut hang = 0;
    if let Some(a) = at {
        let shown = day(a, look);
        hang = text::width(&shown) + 2;
        spans.push(Span::styled(format!("{shown}  "), look.theme.muted()));
    }
    spans.extend(body);
    wrapped(&spans, width, hang)
}

fn scorecard(sc: &Value, width: usize, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let n = |key: &str, one: &str, many: &str| {
        let v = sc.get(key).and_then(Value::as_i64)?;
        Some(format!("{v} {}", if v == 1 { one } else { many }))
    };
    let score = match sc.get("score").and_then(Value::as_i64) {
        Some(v) => format!("score {v}/5"),
        None => format!("score {DOT}"),
    };
    let mut all = vec![score.clone()];
    all.extend(
        [
            n("decisions", "decision", "decisions"),
            n("repeat_questions", "repeat question", "repeat questions"),
            n("days_to_preview", "day to preview", "days to preview"),
            n("cleanups", "cleanup", "cleanups"),
            n("check_rejections", "check rejection", "check rejections"),
            n("report_reworks", "report rework", "report reworks"),
        ]
        .into_iter()
        .flatten(),
    );
    let mut lines = Vec::new();
    for (i, row) in pack(&all, &format!(" {DOT} "), width)
        .into_iter()
        .enumerate()
    {
        match row.strip_prefix(&score).filter(|_| i == 0) {
            Some(rest) => lines.push(Line::from(vec![
                Span::styled(score.clone(), t.title()),
                Span::styled(rest.to_string(), t.muted()),
            ])),
            None => lines.push(Line::from(Span::styled(row, t.muted()))),
        }
    }
    if let Some(note) = str_of(sc, "note") {
        lines.extend(prose(note, width, t.muted()));
    }
    lines
}

// A Folder Copy holds the copy's path, not a link (CONTEXT.md).
fn folder_copy(channel: Option<&str>, uploader: Option<&str>) -> bool {
    channel == Some(Channel::Folder.as_str()) || uploader.is_some_and(is_folder_uploader)
}

// The link row under a package or an artifact: the link and its expiry, or
// a Folder Copy's path in `muted`.
fn link_row(item: &Value, folder: bool, look: &Look) -> Option<Line<'static>> {
    let t = &look.theme;
    if folder {
        let path = str_of(item, "remote_url")?;
        return Some(Line::from(Span::styled(path.to_string(), t.muted())));
    }
    let url = str_of(item, "short_url").or(str_of(item, "remote_url"))?;
    let mut spans = link(url, look);
    if let Some(exp) = str_of(item, "expires_at") {
        spans.push(Span::styled(
            format!("  until {}", day(exp, look)),
            t.muted(),
        ));
    }
    Some(Line::from(spans))
}

// `icon label  facts`; the facts go to a row of their own under the label
// when both do not fit, since the label (an id JC types) is never cut.
fn item_rows(
    icon: &str,
    label: &str,
    facts: Vec<Span<'static>>,
    width: usize,
    look: &Look,
) -> Vec<Line<'static>> {
    let t = &look.theme;
    let mut head = Vec::new();
    if !icon.is_empty() {
        head.push(Span::styled(icon.to_string(), t.muted()));
        head.push(Span::raw(" "));
    }
    let lead = spans_width(&head);
    head.push(Span::styled(label.to_string(), t.text()));
    if facts.is_empty() {
        return vec![Line::from(head)];
    }
    if spans_width(&head) + 2 + spans_width(&facts) <= width {
        head.push(gap(2));
        head.extend(facts);
        return vec![Line::from(head)];
    }
    let mut under = vec![gap(lead)];
    under.extend(facts);
    vec![Line::from(head), Line::from(under)]
}

fn package_rows(pkgs: &[Value], width: usize, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let mut lines = Vec::new();
    for p in pkgs {
        let status = str_of(p, "status").unwrap_or("");
        let status_ink = match status {
            "checked" => t.text().fg(t.queued),
            "legacy" => t.muted(),
            _ => t.text(),
        };
        let mut facts = vec![
            Span::styled(str_of(p, "kind").unwrap_or("").to_string(), t.muted()),
            sep(look),
            Span::styled(status.to_string(), status_ink),
        ];
        if let Some(c) = str_of(p, "channel") {
            let sent = match str_of(p, "sent_at") {
                Some(at) => format!("{c} {}", day(at, look)),
                None => c.to_string(),
            };
            facts.push(sep(look));
            facts.push(Span::styled(sent, t.muted()));
        }
        if let Some(n) = p.get("file_count").and_then(Value::as_i64) {
            let noun = if n == 1 { "file" } else { "files" };
            facts.push(sep(look));
            facts.push(Span::styled(format!("{n} {noun}"), t.muted()));
        }
        let id = str_of(p, "package_id").unwrap_or("?");
        lines.extend(item_rows(look.icons.package(), id, facts, width, look));
        let folder = folder_copy(str_of(p, "channel"), str_of(p, "uploader"));
        lines.extend(link_row(p, folder, look));
    }
    lines
}

fn artifact_rows(arts: &[Value], width: usize, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let mut lines = Vec::new();
    for a in arts {
        let mut facts = Vec::new();
        if let Some(at) = str_of(a, "uploaded_at") {
            facts.push(Span::styled(day(at, look), t.muted()));
        }
        if let Some(u) = str_of(a, "uploader") {
            if !facts.is_empty() {
                facts.push(sep(look));
            }
            facts.push(Span::styled(u.to_string(), t.muted()));
        }
        let name = str_of(a, "local_path")
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                format!(
                    "artifact {}",
                    a.get("id").and_then(Value::as_i64).unwrap_or(0)
                )
            });
        lines.extend(item_rows(look.icons.artifact(), &name, facts, width, look));
        lines.extend(link_row(a, folder_copy(None, str_of(a, "uploader")), look));
    }
    lines
}

/// `gig package ls`: the Client packages section of `gig show`.
pub fn packages(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let Some(pkgs) = data.as_array().filter(|a| !a.is_empty()) else {
        return vec![Line::from(Span::styled(
            "no packages yet",
            look.theme.muted(),
        ))];
    };
    let mut lines = Vec::new();
    heading(&mut lines, "Client packages", Some(pkgs.len()), look);
    let body = package_rows(pkgs, look.width.saturating_sub(TREE), look);
    lines.extend(tree(body, look));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::human::ansi;
    use crate::human::tests::{assert_fits, coloured};
    use serde_json::json;

    fn plain(lines: Vec<Line<'static>>) -> String {
        ansi::to_string(&lines, false)
    }

    fn shown() -> Value {
        json!({
            "order": { "id": 41, "slug": "ich", "status": "delivered", "title": "返修",
                       "price_minor": 250000, "currency": "CNY", "cut_ratio": 0.6,
                       "project_type": "research_writing", "platform": "xianyu",
                       "created_at": "2026-11-23T09:22:06Z", "delivered_at": "2025-12-01T00:00:00Z",
                       "dev_path": "/home/jc/dev/ich", "client_words": "客户原话",
                       "notes": "[2026-12-02T08:00:00Z] first\n[2026-12-03T08:00:00Z] second" },
            "next_action": "await client confirmation",
            "awaiting_payout": false,
            "packages": [ { "package_id": "ich-v1", "kind": "full", "status": "sent",
                            "sent_at": "2026-11-24T01:00:00Z", "channel": "pan", "file_count": 3,
                            "remote_url": "https://pan.baidu.com/s/x?pwd=ab12",
                            "expires_at": "2026-12-01T00:00:00Z" },
                          { "package_id": "ich-preview", "kind": "preview", "status": "sent",
                            "channel": "folder", "uploader": "folder:vm",
                            "remote_url": "/mnt/virtiofs/ich/ich-preview.pdf" } ],
            "events": [], "artifacts": [], "price_history": [], "requirement_changes": [],
            "scorecard": null
        })
    }

    #[test]
    fn show_reads_as_the_detail_page() {
        let out = plain(show(&shown(), &Look::plain(80)));
        assert_eq!(
            out,
            "返修\n\
             [delivered]  #41 ich · research_writing · xianyu · 2,500 CNY · cut 60%\n\
             \x20            take-home 1,500\n\
             \n\
             Next\n\
             └  await client confirmation\n\
             \n\
             Dates\n\
             └  created    11-23\n\
             \x20  delivered  2025-12-01\n\
             \n\
             Paths\n\
             └  project  /home/jc/dev/ich\n\
             \n\
             Client words\n\
             └  客户原话\n\
             \n\
             Client packages  2\n\
             └  ich-v1  full · sent · pan 11-24 · 3 files\n\
             \x20  https://pan.baidu.com/s/x?pwd=ab12  until 12-01\n\
             \x20  ich-preview  preview · sent · folder\n\
             \x20  /mnt/virtiofs/ich/ich-preview.pdf\n\
             \n\
             Notes  2\n\
             └  12-02  first\n\
             \x20  12-03  second\n\
             \n\
             no artifacts · no requirement changes · no scorecard\n"
        );
    }

    #[test]
    fn show_meta_items_wrap_whole_under_the_text_after_the_chip() {
        let out = plain(show(&shown(), &Look::plain(80)));
        let meta: Vec<&str> = out.lines().skip(1).take(2).collect();
        assert_eq!(meta[1], "             take-home 1,500", "{out}");
    }

    #[test]
    fn show_links_carry_the_link_icon_and_underline() {
        let look = coloured(80);
        let lines = show(&shown(), &look);
        let row = lines
            .iter()
            .find(|l| l.spans.iter().any(|s| s.content.contains("pan.baidu.com")))
            .unwrap();
        let icon = row.spans.iter().find(|s| s.content == "\u{f0c1}").unwrap();
        assert_eq!(icon.style, look.theme.accent());
        let url = row
            .spans
            .iter()
            .find(|s| s.content.contains("pan.baidu"))
            .unwrap();
        assert_eq!(url.style, look.theme.link());
        // A Folder Copy's path is no link.
        let path = lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .find(|s| s.content.contains("/mnt/virtiofs"))
            .unwrap();
        assert_eq!(path.style, look.theme.muted());
    }

    #[test]
    fn show_long_ids_keep_whole_and_the_facts_move_under_them() {
        let mut data = shown();
        data["packages"][0]["package_id"] =
            json!("lake-sediment-paper-opt-preview-2026-12-14-second-round");
        let mut look = coloured(80);
        look.color = false;
        let out = plain(show(&data, &look));
        assert!(
            out.contains(
                "└  \u{f1c6} lake-sediment-paper-opt-preview-2026-12-14-second-round\n\
                 \x20    full · sent · pan 11-24 · 3 files\n\
                 \x20  \u{f0c1} https://pan.baidu.com/s/x?pwd=ab12  until 12-01\n"
            ),
            "{out}"
        );
        assert_fits(&out, 80);
    }

    #[test]
    fn show_counts_older_events_and_names_a_scorecard() {
        let mut data = shown();
        let events: Vec<Value> = (1..=12)
            .map(|i| {
                json!({ "kind": "check_rejected", "detail": format!("e{i}"),
                             "at": format!("2026-12-{i:02}T00:00:00Z") })
            })
            .collect();
        data["events"] = Value::Array(events);
        data["scorecard"] = json!({ "score": 4, "decisions": 3, "repeat_questions": 1,
                                    "note": "清楚的需求" });
        let out = plain(show(&data, &Look::plain(80)));
        assert!(
            out.contains("Events  12\n└  2 earlier · gig show --json lists all\n   12-03  check rejected  e3\n"),
            "{out}"
        );
        assert!(
            out.contains(
                "Scorecard\n└  score 4/5 · 3 decisions · 1 repeat question\n   清楚的需求\n"
            ),
            "{out}"
        );
        assert!(
            out.ends_with("no artifacts · no requirement changes\n"),
            "{out}"
        );
    }

    #[test]
    fn show_of_a_closed_order_has_no_next_step() {
        let mut data = shown();
        data["order"]["status"] = json!("cancelled");
        data["order"]["cancel_reason"] = json!("client left");
        data["next_action"] = json!("none");
        let out = plain(show(&data, &Look::plain(120)));
        assert!(out.contains("[cancelled]  #41 ich"), "{out}");
        assert!(out.contains("cancelled: client left"), "{out}");
        assert!(out.contains("Next\n└  none\n"), "{out}");
    }

    #[test]
    fn show_next_keeps_the_year_of_a_warranty_ending_next_year() {
        let mut data = shown();
        data["order"]["status"] = json!("paid");
        data["order"]["warranty_until"] = json!("2027-01-02");
        data["next_action"] = json!("warranty until 2027-01-02");
        let out = plain(show(&data, &Look::plain(120)));
        assert!(
            out.contains("Next\n└  warranty until 2027-01-02\n"),
            "{out}"
        );
        data["next_action"] = json!("warranty until 2026-12-30");
        let out = plain(show(&data, &Look::plain(120)));
        assert!(out.contains("Next\n└  warranty until 12-30\n"), "{out}");
    }

    #[test]
    fn package_ls_is_the_show_section() {
        let data = shown()["packages"].clone();
        let out = plain(packages(&data, &Look::plain(80)));
        assert!(
            out.starts_with("Client packages  2\n└  ich-v1  full · sent"),
            "{out}"
        );
        assert_eq!(
            plain(packages(&json!([]), &Look::plain(80))),
            "no packages yet\n"
        );
    }
}
