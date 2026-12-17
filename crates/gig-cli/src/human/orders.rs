use super::{
    cell, cell_right, chip, days_since, days_style, gap, money, status_chip, status_of, str_of,
    Look, DOT,
};
use gig_core::models::{OrderStatus, ProjectType};
use gig_tui::data::Group;
use gig_tui::text;
use gig_tui::ui::WidthClass;
use gig_tui::views::orders::{group_hue, next_with_payout};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::Value;

const MARKER: usize = 2;
const GAP: usize = 2;
const MIN_TITLE: usize = 10;
// What a widened slug column leaves the title (TUI-DESIGN 15: 18 at 80).
const KEEP_TITLE: usize = 18;

// Zero means the column is not printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    icon: usize,
    slug: usize,
    chip: usize,
    short: bool,
    days: usize,
    price: usize,
    title: usize,
    next: usize,
}

// TUI-DESIGN 6.2's columns, except that days stay at every width (a
// printed row has no expansion to move them into), the price takes 7 cells
// below 100 columns, so 80 columns still leave the title 18, and the slug
// column widens to the longest slug while the title keeps 18: a printed
// slug is what JC copies into the next command.
fn columns(width: usize, icons: bool, longest_slug: usize, widest_price: usize) -> Columns {
    let class = WidthClass::of(u16::try_from(width).unwrap_or(u16::MAX));
    let (icon, slug, chip, days, price, next) = match class {
        WidthClass::Wide => (2, 28, 15, 5, 9, 25),
        WidthClass::Medium => (2, 26, 15, 5, 9, 0),
        WidthClass::Narrow => (2, 24, 15, 4, 7, 0),
        WidthClass::Compact => (0, 22, 10, 4, 7, 0),
    };
    let mut c = Columns {
        icon: if icons { icon } else { 0 },
        slug,
        chip: if icons { chip } else { chip - 2 },
        short: class == WidthClass::Compact,
        days,
        // A cut amount is a wrong amount: the column takes what the widest
        // price needs, from the title.
        price: price.max(widest_price),
        title: 0,
        next,
    };
    let next_w = if next > 0 { GAP + next } else { 0 };
    let fixed = MARKER + c.icon + c.slug + GAP + c.chip + GAP + c.days + GAP + c.price + next_w;
    let title = width.saturating_sub(fixed + GAP);
    let grow = longest_slug
        .saturating_sub(c.slug)
        .min(title.saturating_sub(KEEP_TITLE));
    c.slug += grow;
    let title = title - grow;
    c.title = if title >= MIN_TITLE { title } else { 0 };
    c
}

// The dashboard's group order; archived and cancelled orders (`--all`, or
// archived ones still waiting for the platform payout) close the list.
const GROUPS: [Group; 5] = [
    Group::Unpaid,
    Group::Warranty,
    Group::InProgress,
    Group::Queued,
    Group::Closed,
];

fn group_heading(g: Group, summary: String, look: &Look) -> Line<'static> {
    let t = &look.theme;
    Line::from(vec![
        Span::styled("\u{25cf}", Style::new().fg(group_hue(t, g))),
        Span::raw(" "),
        Span::styled(g.label(), t.title()),
        Span::raw("  "),
        Span::styled(summary, t.muted()),
    ])
}

// Totals per currency in the order they appear: a group may mix them.
// Closed orders are counted only, since a cancelled price was never earned.
fn summary(g: Group, rows: &[&Value]) -> String {
    if g == Group::Closed {
        return rows.len().to_string();
    }
    let totals = text::totals_by_currency(rows.iter().filter_map(|o| {
        let p = o.get("price_minor").and_then(Value::as_i64)?;
        Some((str_of(o, "currency").unwrap_or("CNY"), p))
    }));
    let mut parts = vec![rows.len().to_string()];
    parts.extend(totals.iter().map(|(c, sum)| format!("{} {c}", money(*sum))));
    parts.join(&format!(" {DOT} "))
}

/// `gig ls`: one group per status, rows by days in status, longest first.
pub fn orders(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let rows: Vec<&Value> = data
        .get("orders")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    if rows.is_empty() {
        let all = data.get("all").and_then(Value::as_bool) == Some(true);
        let words = if all {
            "no orders yet".to_string()
        } else {
            format!("no open orders {DOT} gig ls --all lists closed ones too")
        };
        return vec![Line::from(Span::styled(words, t.muted()))];
    }
    let longest = rows
        .iter()
        .map(|o| text::width(str_of(o, "slug").unwrap_or("")))
        .max()
        .unwrap_or(0);
    let widest_price = rows
        .iter()
        .filter_map(|o| o.get("price_minor").and_then(Value::as_i64))
        .map(|p| text::width(&money(p)))
        .max()
        .unwrap_or(0);
    let cols = columns(look.width, look.icons.enabled, longest, widest_price);
    let mut lines = Vec::new();
    for g in GROUPS {
        let mut members: Vec<&Value> = rows
            .iter()
            .copied()
            .filter(|o| Group::of(status_of(o).unwrap_or(OrderStatus::InProgress)) == g)
            .collect();
        if members.is_empty() {
            continue;
        }
        members.sort_by_key(|o| std::cmp::Reverse(days_in_status(o)));
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(group_heading(g, summary(g, &members), look));
        lines.extend(members.into_iter().map(|o| order_row(o, &cols, look)));
    }
    lines
}

fn days_in_status(o: &Value) -> Option<i64> {
    o.get("days_in_status").and_then(Value::as_i64)
}

fn order_row(o: &Value, cols: &Columns, look: &Look) -> Line<'static> {
    let t = &look.theme;
    let status = status_of(o).unwrap_or(OrderStatus::InProgress);
    let next = str_of(o, "next_action");
    let mut spans = vec![gap(MARKER)];
    if cols.icon > 0 {
        let kind = str_of(o, "project_type")
            .and_then(|p| ProjectType::parse(p).ok())
            .map(|p| look.icons.project_type(p))
            .unwrap_or(" ");
        spans.push(cell(kind, cols.icon, t.muted()));
    }
    spans.push(cell(str_of(o, "slug").unwrap_or("?"), cols.slug, t.text()));
    spans.push(gap(GAP));
    spans.extend(chip_cell(
        status_chip(status, next, cols.short, look),
        cols.chip,
    ));
    spans.push(gap(GAP));
    spans.push(match days_in_status(o) {
        Some(d) => cell_right(&format!("{d}d"), cols.days, days_style(status, d, look)),
        None => cell_right(DOT, cols.days, t.dim()),
    });
    spans.push(gap(GAP));
    spans.push(match o.get("price_minor").and_then(Value::as_i64) {
        Some(p) => cell_right(&money(p), cols.price, t.text()),
        None => cell_right(DOT, cols.price, t.dim()),
    });
    let title = text::flatten(str_of(o, "title").unwrap_or(""));
    if cols.title > 0 && cols.next > 0 {
        spans.push(gap(GAP));
        spans.push(cell(&title, cols.title, t.muted()));
    } else if cols.title > 0 {
        spans.push(gap(GAP));
        spans.push(Span::styled(text::truncate(&title, cols.title), t.muted()));
    }
    if cols.next > 0 {
        spans.push(gap(GAP));
        let awaiting = o.get("awaiting_payout").and_then(Value::as_bool) == Some(true);
        let next = next.map_or(String::new(), |n| next_with_payout(n, awaiting));
        spans.push(Span::styled(text::truncate(&next, cols.next), t.muted()));
    }
    Line::from(spans)
}

// The pad stays unstyled, so the chip's fill ends with its label.
fn chip_cell(chip: Span<'static>, cells: usize) -> [Span<'static>; 2] {
    let body = text::truncate(&chip.content, cells);
    let pad = cells.saturating_sub(text::width(&body));
    [Span::styled(body, chip.style), gap(pad)]
}

const DRAFT_GROUPS: [(&str, &str); 3] = [
    ("open", "Quote drafts"),
    ("promoted", "Promoted"),
    ("dropped", "Dropped"),
];

/// `gig draft ls`: the Quote drafts group; `--all` adds Promoted and
/// Dropped.
pub fn drafts(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let Some(rows) = data.as_array().filter(|a| !a.is_empty()) else {
        return vec![Line::from(Span::styled("no open drafts", t.muted()))];
    };
    let state = |d: &Value| str_of(d, "status").unwrap_or("open").to_string();
    let colours = t.chip(OrderStatus::Archived);
    let chip_of = |d: &Value| {
        let word = match state(d).as_str() {
            "open" => "draft".to_string(),
            other => other.to_string(),
        };
        chip(&word, look.icons.draft(), colours, look)
    };
    let icon = if look.icons.enabled { 2 } else { 0 };
    let chip_w = rows
        .iter()
        .map(|d| text::width(&chip_of(d).content))
        .max()
        .unwrap_or(0);
    let days_w = 4;
    let others = MARKER + icon + GAP + chip_w + GAP + days_w + GAP;
    // Whole slugs, as in `gig ls`, while the title keeps 18 cells.
    let slug_room = look.width.saturating_sub(others + KEEP_TITLE).max(24);
    let slug_w = rows
        .iter()
        .map(|d| text::width(str_of(d, "slug").unwrap_or("")))
        .max()
        .unwrap_or(0)
        .clamp(5, slug_room);
    let title_w = look.width.saturating_sub(others + slug_w);
    let mut lines = Vec::new();
    for (key, label) in DRAFT_GROUPS {
        let members: Vec<&Value> = rows.iter().filter(|d| state(d) == key).collect();
        if members.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(vec![
            Span::styled("\u{25cf}", Style::new().fg(t.archived)),
            Span::raw(" "),
            Span::styled(label, t.title()),
            Span::raw("  "),
            Span::styled(members.len().to_string(), t.muted()),
        ]));
        for d in members {
            let mut spans = vec![gap(MARKER)];
            if icon > 0 {
                spans.push(cell(look.icons.draft(), icon, t.muted()));
            }
            spans.push(cell(str_of(d, "slug").unwrap_or("?"), slug_w, t.text()));
            spans.push(gap(GAP));
            spans.extend(chip_cell(chip_of(d), chip_w));
            spans.push(gap(GAP));
            spans.push(
                match str_of(d, "created_at").and_then(|c| days_since(c, look)) {
                    Some(n) => cell_right(&format!("{n}d"), days_w, t.muted()),
                    None => cell_right(DOT, days_w, t.dim()),
                },
            );
            // A dropped draft says why; an open one what it is about.
            let about = str_of(d, "drop_reason")
                .filter(|_| key == "dropped")
                .or(str_of(d, "title"))
                .or(str_of(d, "material_path"));
            spans.push(gap(GAP));
            spans.push(match about {
                Some(s) => Span::styled(text::truncate(&text::flatten(s), title_w), t.muted()),
                None => Span::styled(DOT, t.dim()),
            });
            lines.push(Line::from(spans));
        }
    }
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

    fn order(slug: &str, status: &str, days: i64, price: i64) -> Value {
        json!({ "id": 1, "slug": slug, "status": status, "days_in_status": days,
                "price_minor": price, "currency": "CNY", "title": "标题 title",
                "project_type": "tool", "next_action": "pack", "unpaid": status == "delivered" })
    }

    #[test]
    fn ls_groups_under_headings_with_counts_and_totals() {
        let data = json!({ "orders": [ order("alpha", "in_progress", 3, 250000),
                                       order("beta", "delivered", 20, 1285000),
                                       order("gamma", "in_progress", 9, 100000) ] });
        let out = plain(orders(&data, &Look::plain(80)));
        assert_eq!(
            out,
            "● Owed  1 · 12,850 CNY\n\
             \x20 beta                      [delivered]     20d   12,850  标题 title\n\
             \n\
             ● In progress  2 · 3,500 CNY\n\
             \x20 gamma                     [in progress]    9d    1,000  标题 title\n\
             \x20 alpha                     [in progress]    3d    2,500  标题 title\n"
        );
    }

    #[test]
    fn ls_at_80_columns_keeps_18_cells_of_title_with_icons() {
        let mut look = coloured(80);
        look.color = false;
        let mut o = order("lake-sediment-paper-opt", "delivered", 26, 160000);
        o["title"] = json!("南方水库底泥重金属预测模型优化与《环境科学学报》矢量图修订");
        let out = plain(orders(&json!({ "orders": [o] }), &look));
        let row = out.lines().nth(1).unwrap();
        // 18 cells hold 8 CJK glyphs and the ellipsis.
        assert_eq!(
            row,
            "  \u{f0ad} lake-sediment-paper-opt   [\u{f06a} delivered]     26d    1,600  南方水库底泥重金…"
        );
        assert_eq!(columns(80, true, 23, 0).title, 18);
        assert_fits(&out, 80);
    }

    #[test]
    fn ls_overdue_days_are_bold_unpaid() {
        let look = coloured(100);
        let lines = orders(
            &json!({ "orders": [order("a", "delivered", 14, 100)] }),
            &look,
        );
        let days = lines[1]
            .spans
            .iter()
            .find(|s| s.content.trim() == "14d")
            .unwrap();
        assert_eq!(days.style, look.theme.title().fg(look.theme.unpaid));
    }

    #[test]
    fn ls_columns_change_form_with_width() {
        assert_eq!(columns(140, true, 0, 0).next, 25);
        assert_eq!(columns(139, true, 0, 0).next, 0);
        assert_eq!(columns(100, true, 0, 0).title, 33);
        // Compact: no type icon, short chips, the title while it gets 10.
        let compact = columns(79, true, 0, 0);
        assert_eq!((compact.icon, compact.chip, compact.short), (0, 10, true));
        assert_eq!(columns(60, true, 0, 0).title, 0);
        // Without icons the chip column narrows and the title gets the cells.
        assert_eq!(columns(80, false, 0, 0).title, 22);
        let data = json!({ "orders": [ order("alpha", "in_progress", 3, 250000) ] });
        let out = plain(orders(&data, &Look::plain(60)));
        assert_eq!(
            out.lines().nth(1),
            Some("  alpha                   [doing]     3d    2,500")
        );
    }

    #[test]
    fn ls_slugs_stay_whole_while_the_title_keeps_18_cells() {
        let long = "music-education-review-paper";
        let wide = columns(120, true, text::width(long), 0);
        assert_eq!((wide.slug, wide.title), (28, 51));
        // At 80 the title has no cells to give.
        assert_eq!(columns(80, true, text::width(long), 0).slug, 24);
        assert_eq!(columns(90, true, text::width(long), 0).slug, 28);
        assert_eq!(columns(90, true, text::width(long), 0).title, 24);
        let data = json!({ "orders": [ order(long, "in_progress", 3, 100) ] });
        let out = plain(orders(&data, &Look::plain(120)));
        assert!(out.contains(&format!("  {long}  ")), "{out}");
    }

    #[test]
    fn ls_wide_shows_the_next_action() {
        let mut o = order("a", "paid", 2, 100);
        o["next_action"] = json!("warranty until 2026-12-31");
        let out = plain(orders(&json!({ "orders": [o] }), &Look::plain(150)));
        assert!(
            out.lines()
                .nth(1)
                .unwrap()
                .ends_with("warranty until 12-31"),
            "{out}"
        );
    }

    #[test]
    fn ls_says_which_orders_await_their_payout() {
        let mut o = order("a", "archived", 3, 100);
        o["next_action"] = json!("none");
        o["awaiting_payout"] = json!(true);
        let out = plain(orders(&json!({ "orders": [o] }), &Look::plain(150)));
        assert!(
            out.lines().nth(1).unwrap().ends_with("awaiting payout"),
            "{out}"
        );
    }

    #[test]
    fn ls_never_cuts_a_price() {
        let data = json!({ "orders": [ order("cents", "queued", 0, 120005), order("big", "queued", 1, 12345678) ] });
        for width in [80, 100, 120] {
            let out = plain(orders(&data, &Look::plain(width)));
            assert!(out.contains("1,200.05"), "{width}: {out}");
            assert!(out.contains("123,456.78"), "{width}: {out}");
            assert!(
                out.lines().all(|l| text::width(l) <= width),
                "{width}: {out}"
            );
        }
    }

    #[test]
    fn ls_mixed_currencies_total_apart() {
        let mut usd = order("b", "queued", 1, 5000);
        usd["currency"] = json!("USD");
        let data = json!({ "orders": [ order("a", "queued", 2, 100000), usd ] });
        let out = plain(orders(&data, &Look::plain(80)));
        assert!(
            out.starts_with("● Queued  2 · 1,000 CNY · 50 USD\n"),
            "{out}"
        );
    }

    #[test]
    fn ls_closed_orders_are_counted_without_a_total() {
        let data = json!({ "orders": [ order("a", "archived", 2, 100000),
                                       order("b", "cancelled", 9, 5000) ] });
        let out = plain(orders(&data, &Look::plain(80)));
        assert!(out.starts_with("● Closed  2\n"), "{out}");
    }

    #[test]
    fn ls_empty_says_how_to_see_more() {
        let out = plain(orders(&json!({ "orders": [] }), &Look::plain(80)));
        assert_eq!(out, "no open orders · gig ls --all lists closed ones too\n");
    }

    #[test]
    fn drafts_group_by_state_with_age_and_about() {
        let data = json!([
            { "slug": "pcb-defect-yolo", "status": "open", "title": "PCB 缺陷检测",
              "created_at": "2026-12-12T09:00:00Z" },
            { "slug": "mono", "status": "dropped", "drop_reason": "不做了", "title": "Mono",
              "created_at": "2026-10-24T07:55:00Z" } ]);
        let out = plain(drafts(&data, &Look::plain(80)));
        assert_eq!(
            out,
            "● Quote drafts  1\n\
             \x20 pcb-defect-yolo  [draft]      4d  PCB 缺陷检测\n\
             \n\
             ● Dropped  1\n\
             \x20 mono             [dropped]   53d  不做了\n"
        );
    }

    #[test]
    fn drafts_keep_long_slugs_whole_while_the_title_keeps_18() {
        let slug = "lake-sediment-follow-up-paper-2027";
        let data = json!([ { "slug": slug, "status": "open", "title": "续作",
                             "created_at": "2026-12-15T00:00:00Z" } ]);
        let out = plain(drafts(&data, &Look::plain(80)));
        assert!(out.contains(&format!("  {slug}  [draft]")), "{out}");
        let out = plain(drafts(&data, &Look::plain(60)));
        assert!(out.contains("  lake-sediment-follow-up…  [draft]"), "{out}");
        assert_fits(&out, 60);
    }

    #[test]
    fn drafts_empty() {
        assert_eq!(
            plain(drafts(&json!([]), &Look::plain(80))),
            "no open drafts\n"
        );
    }
}
