//! Money (TUI-SPEC 3.3, TUI-DESIGN section 12): the tiles of Orders, the
//! money received per month as unboxed bars (the geometry of the
//! 2026-09-29 design, 11.2), the orders paid in the picked month as rows of
//! the Orders list, and the outstanding table. `←` `→` and a bar click pick
//! the month; `↑` `↓` move through the month's rows, then the outstanding
//! ones.

use super::orders::{self, Columns, Kind};
use super::{banded, gap, tiles, DOT};
use crate::data::money::Month;
use crate::data::Entry;
use crate::mouse::Target;
use crate::text;
use crate::theme::OVERDUE_DAYS;
use crate::ui::{tiles_shown, RenderCx, WidthClass};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

// Outstanding columns: slug, price, days since delivery (11.3 of the
// 2026-09-29 design, without the type glyph).
const SLUG: usize = 22;
const PRICE: usize = 6;
const SINCE: usize = 5;
const GAP: usize = 2;
const MARKER: usize = 2;
// A title narrower than this is left out.
const MIN_TITLE: usize = 10;

// The heading, the chart's label, baseline, month and year rows, and the
// blank rows around them; the plot rows come on top.
const CHART_FIXED: u16 = 1 + 1 + 4 + 1;
// The outstanding table keeps its heading, header and two rows; the plot
// gives way to it.
const TABLE_KEEP: u16 = 4;

/// `(year, month index 0..12)` of a `YYYY-MM` label.
fn year_month(label: &str) -> Option<(&str, usize)> {
    let y = label.get(..4)?;
    let m = label.get(5..7)?.parse::<usize>().ok()?;
    (1..=12).contains(&m).then_some((y, m - 1))
}

fn month_title(m: &Month) -> String {
    year_month(&m.label).map_or(m.label.clone(), |(y, k)| format!("{} {y}", MONTH_NAMES[k]))
}

/// Rows of bar in the chart at terminal height `height`.
pub fn plot_height(height: u16) -> u16 {
    match height {
        34.. => 10,
        24..=33 => 6,
        _ => 4,
    }
}

/// Slot and bar widths for a chart `width` cells wide at terminal width
/// `term_width` (2026-09-29 section 11.2).
pub fn geometry(width: u16, term_width: u16) -> (u16, u16) {
    let s = width / 12;
    let b = match term_width {
        100.. => 5.min(s.saturating_sub(2)),
        80..=99 => 3.min(s.saturating_sub(2)),
        _ => 2.min(s.saturating_sub(1)),
    };
    (s, b.max(1))
}

pub fn render(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let term = frame.area();
    let mut y = area.y;
    if tiles_shown(cx.state, term) && area.height > tiles::ROWS {
        tiles::render(frame, Rect::new(area.x, y, area.width, tiles::ROWS), cx);
        y += tiles::ROWS + 1;
    }
    let rest = area.bottom().saturating_sub(y);
    // In a short body the plot shrinks; below one plot row the chart and
    // its heading are left out rather than drawn empty.
    let spare = rest.saturating_sub(CHART_FIXED + TABLE_KEEP);
    let h = plot_height(term.height).min(spare);
    if h > 0 {
        chart_heading(frame, Rect::new(area.x, y, area.width, 1), cx);
        let chart_r = Rect::new(area.x, y + 2, area.width, h + 4);
        chart(frame, chart_r, cx, h, term.width);
        y = chart_r.bottom() + 1;
    }
    let below = Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y));
    if below.height == 0 {
        return;
    }
    // Drawn with or without the chart: the commands act on the month's
    // rows first (app.rs money_ids), and the heading names the month.
    let month = cx
        .state
        .money_month
        .as_deref()
        .and_then(|l| cx.state.data.money.by_month.iter().find(|m| m.label == l));
    let Some(m) = month else {
        outstanding(frame, below, cx);
        return;
    };
    // Heading and one row per order (or the line saying there are none);
    // the table's heading, header and rows, and the awaiting line.
    let drill_want = 1 + m.order_ids.len().max(1) as u16;
    let owed = &cx.state.data.money;
    let table_want = match owed.owed.len() {
        0 => 2,
        n => 2 + n as u16,
    } + if owed.awaiting_orders > 0 { 2 } else { 0 };
    let in_month = cx
        .state
        .selected_money()
        .is_some_and(|id| m.order_ids.contains(&id));
    let [drill_h, table_h] = split(below.height, [drill_want, table_want], [2, 3], in_month);
    if drill_h > 0 {
        month_orders(
            frame,
            Rect {
                height: drill_h,
                ..below
            },
            cx,
            m,
        );
    }
    if table_h > 0 {
        let y = below.y + if drill_h > 0 { drill_h + 1 } else { 0 };
        let height = below.bottom().saturating_sub(y);
        outstanding(frame, Rect { y, height, ..below }, cx);
    }
}

// Rows for two blocks one blank row apart, `want` each at most. When they
// do not both fit, the block holding the selection (`first` for the upper
// one) keeps at least its `min`, and the other is shown only while it gets
// its own `min`: the selected row stays on screen.
fn split(total: u16, want: [u16; 2], min: [u16; 2], first: bool) -> [u16; 2] {
    if want[0] + 1 + want[1] <= total {
        return want;
    }
    let (p, o) = if first { (0, 1) } else { (1, 0) };
    let mut out = [0, 0];
    out[p] = want[p]
        .min(total.saturating_sub(min[o] + 1))
        .max(want[p].min(min[p]))
        .min(total);
    let left = total.saturating_sub(out[p] + 1);
    if left >= min[o] {
        out[o] = left.min(want[o]);
    } else {
        out[p] = want[p].min(total);
    }
    out
}

fn chart_heading(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    let months = &cx.state.data.money.by_month;
    let name = |mo: &Month| {
        year_month(&mo.label).map_or(mo.label.clone(), |(y, m)| format!("{} {y}", MONTHS[m]))
    };
    let span = match (months.first(), months.last()) {
        (Some(a), Some(b)) => format!("{} - {}", name(a), name(b)),
        _ => String::new(),
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled("Received per month", t.title()))),
        area,
    );
    frame.render_widget(
        Paragraph::new(
            Line::from(vec![
                Span::styled(span, t.muted()),
                Span::raw("  "),
                Span::styled(DOT, t.dim()),
                Span::raw("  "),
                Span::styled(cx.state.data.currency().to_string(), t.muted()),
            ])
            .right_aligned(),
        ),
        area,
    );
}

/// Eighths of a cell: ` ▁▂▃▄▅▆▇█`.
const EIGHTHS: [&str; 9] = [
    " ", "\u{2581}", "\u{2582}", "\u{2583}", "\u{2584}", "\u{2585}", "\u{2586}", "\u{2587}",
    "\u{2588}",
];

/// The chart: a value-label row, `h` plot rows, the baseline, the month
/// row and the year row (`h + 4` rows). The picked month's slot is on the
/// `sel` band with `❯` before its name.
fn chart(frame: &mut Frame, area: Rect, cx: &RenderCx, h: u16, term_width: u16) {
    let t = cx.theme;
    let months = &cx.state.data.money.by_month;
    let (s, b) = geometry(area.width, term_width);
    if months.is_empty() || s == 0 {
        return;
    }
    let off = (s - b) / 2;
    let whole = |g: i64| (g.max(0) + 50) / 100;
    let max = months
        .iter()
        .map(|m| whole(m.amount.gross))
        .max()
        .unwrap_or(0);
    let last = months.len() - 1;
    let picked = cx.state.money_month.as_deref();
    let buf = frame.buffer_mut();
    let base_y = area.y + 1 + h;
    let put = |buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, sym: &str, style: Style| {
        if x < area.right() && y < area.bottom() {
            buf[(x, y)].set_symbol(sym).set_style(style);
        }
    };
    let set_str = |buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, s: &str, style: Style| {
        if y < area.bottom() && x < area.right() {
            buf.set_stringn(x, y, s, usize::from(area.right() - x), style);
        }
    };
    for (i, mo) in months.iter().enumerate() {
        if picked == Some(mo.label.as_str()) && !t.no_color() {
            let x0 = area.x + i as u16 * s;
            buf.set_style(Rect::new(x0, area.y, s, area.height), t.selected());
        }
    }
    for i in 0..(12 * s) {
        put(
            buf,
            area.x + i,
            base_y,
            "\u{2500}",
            Style::new().fg(t.border),
        );
    }
    for (i, mo) in months.iter().enumerate() {
        let now = i == last;
        let x0 = area.x + i as u16 * s;
        let bx = x0 + off;
        // Mouse: the whole slot (label, bar, month and year) picks the
        // month.
        cx.state
            .hits
            .add(Rect::new(x0, area.y, s, area.height), Target::Month(i));
        let value = whole(mo.amount.gross);
        if value == 0 {
            let style = Style::new().fg(if now { t.bar_now } else { t.dim });
            for dx in 0..b {
                put(buf, bx + dx, base_y, "\u{2508}", style);
            }
        } else {
            let color = if now { t.bar_now } else { t.bar };
            let style = Style::new().fg(color);
            let mut e = ((value as f64 / max as f64) * f64::from(h) * 8.0).round() as u16;
            e = e.max(1);
            // NO_COLOR: past bars are textured whole rows.
            let texture = t.no_color() && !now;
            if texture {
                e = e.div_ceil(8) * 8;
            }
            let full = e / 8;
            let cap = e % 8;
            for row in 0..full {
                let y = base_y - 1 - row;
                for dx in 0..b {
                    let sym = if texture { "\u{2592}" } else { EIGHTHS[8] };
                    put(buf, bx + dx, y, sym, style);
                }
            }
            let mut top = base_y - full;
            if cap > 0 {
                top -= 1;
                for dx in 0..b {
                    put(buf, bx + dx, top, EIGHTHS[usize::from(cap)], style);
                }
            }
            // Value label on the row above the bar's top cell.
            let label = text::compact(value);
            let lw = text::width(&label) as u16;
            if lw < s && top > area.y {
                let lx = centred(bx, b, lw).clamp(x0, x0 + s - lw);
                let style = if now { t.title() } else { t.text() };
                set_str(buf, lx, top - 1, &label, style);
            }
        }
        let Some((year, m)) = year_month(&mo.label) else {
            continue;
        };
        let lx = centred(bx, b, 3).clamp(x0, x0 + s.saturating_sub(3));
        let chosen = picked == Some(mo.label.as_str());
        let style = if chosen || now { t.title() } else { t.muted() };
        set_str(buf, lx, base_y + 1, MONTHS[m], style);
        if chosen && lx > x0 {
            let mark = t.accent().add_modifier(Modifier::BOLD);
            set_str(buf, lx - 1, base_y + 1, "\u{276f}", mark);
        }
        if i == 0 || m == 0 {
            set_str(buf, lx, base_y + 2, year, t.muted());
        }
    }
    if max == 0 {
        for i in 0..(12 * s) {
            put(buf, area.x + i, base_y, "\u{2508}", Style::new().fg(t.dim));
        }
        // The current month keeps its `bar_now` footprint.
        let bx = area.x + last as u16 * s + off;
        for dx in 0..b {
            put(buf, bx + dx, base_y, "\u{2508}", Style::new().fg(t.bar_now));
        }
        let msg = "no payments in the last 12 months";
        let mx = area.x + (12 * s).saturating_sub(msg.len() as u16) / 2;
        set_str(buf, mx, area.y + 1 + h / 2, msg, t.muted());
    }
}

/// Left edge of a `w`-cell label centred on the bar at `bx`, `b` wide.
fn centred(bx: u16, b: u16, w: u16) -> u16 {
    ((2 * bx + b).saturating_sub(w)) / 2
}

// `title  n` with `total` ending at the price column, as the list's group
// headings count and sum their rows.
fn heading(cx: &RenderCx, title: &str, n: usize, total: i64, price_end: usize) -> Line<'static> {
    let t = cx.theme;
    let count = format!("  {n}");
    let total = text::money(total);
    let used = text::width(title) + text::width(&count) + text::width(&total);
    Line::from(vec![
        Span::styled(title.to_string(), t.title()),
        Span::styled(count, t.muted()),
        gap(price_end.saturating_sub(used).max(2)),
        Span::styled(total, t.muted()),
    ])
}

// `↑ n more` and `↓ n more` around a window of rows, as in Orders.
fn more(cx: &RenderCx, arrow: &str, n: usize, indent: usize) -> Line<'static> {
    Line::from(vec![
        gap(indent),
        Span::styled(format!("{arrow} {n} more"), cx.theme.muted()),
    ])
}

/// The orders paid in the picked month (TUI-SPEC 3.3): a heading with the
/// count and the total, then one row of the Orders list per order, newest
/// payment first; `Enter` on one jumps to it.
fn month_orders(frame: &mut Frame, area: Rect, cx: &RenderCx, m: &Month) {
    let t = cx.theme;
    if area.height == 0 {
        return;
    }
    let width = usize::from(area.width);
    let class = WidthClass::of(frame.area().width);
    let cols = Columns::of(width, class, cx.icons.enabled);
    let name = month_title(m);
    let title = format!("Received in {name}");
    let rows: Vec<&crate::data::OrderRow> = m
        .order_ids
        .iter()
        .filter_map(|id| cx.state.data.order(*id))
        .collect();
    let mut lines = vec![heading(
        cx,
        &title,
        rows.len(),
        m.amount.gross,
        cols.price_end(),
    )];
    if rows.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("no payments in {name}"),
            t.muted(),
        )));
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }
    let selected = cx.state.selected_money();
    let at = rows.iter().position(|r| Some(r.order.id) == selected);
    let kinds = vec![Kind::Row; rows.len()];
    let room = usize::from(area.height) - 1;
    let sel = at.map_or(0..1, |a| a..a + 1);
    let win = orders::window(&kinds, sel, room);
    if win.above > 0 {
        lines.push(more(cx, "\u{2191}", win.above, cols.indent()));
    }
    for (k, r) in rows.iter().enumerate().take(win.end).skip(win.start) {
        let y = area.y + lines.len() as u16;
        cx.state.hits.add(
            Rect::new(area.x, y, area.width, 1),
            Target::Order(r.order.id),
        );
        let on = Some(k) == at;
        let line = orders::row(cx, &cols, Entry::Order(r), on);
        lines.push(if on {
            banded(line, area.width, t)
        } else {
            line
        });
    }
    if win.below > 0 {
        lines.push(more(cx, "\u{2193}", win.below, cols.indent()));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

// `Confirmed, awaiting platform payout  2  2,500 CNY  take-home 1,500`:
// heading bold, count `muted`, amounts `text`. A narrow row drops the
// take-home whole, then the total, as a tile's note does; only a lone
// part is cut, with `…`, so no figure is ever shown cut short.
pub(crate) fn awaiting_line(cx: &RenderCx, width: usize) -> Line<'static> {
    let t = cx.theme;
    let m = &cx.state.data.money;
    let currency = cx.state.data.currency();
    let heading = "Confirmed, awaiting platform payout";
    let count = m.awaiting_orders.to_string();
    let total = format!("{} {currency}", text::money(m.awaiting.gross));
    let take_home = format!("take-home {}", text::money(m.awaiting.take_home));
    let parts = [(count, t.muted()), (total, t.text()), (take_home, t.text())];
    let mut keep = parts.len();
    while keep > 0 {
        let w = text::width(heading)
            + parts[..keep]
                .iter()
                .map(|(p, _)| 2 + text::width(p))
                .sum::<usize>();
        if w <= width {
            break;
        }
        keep -= 1;
    }
    let mut spans = vec![Span::styled(text::truncate(heading, width), t.title())];
    for (p, style) in &parts[..keep] {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(p.clone(), *style));
    }
    Line::from(spans)
}

/// The outstanding table: delivered, unpaid orders, longest waiting
/// first; confirmed orders awaiting the platform payout get a line of their
/// own under it, apart from received money.
fn outstanding(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    let m = &cx.state.data.money;
    // A blank row sets the line apart from the table when there is room;
    // at 4 rows it sits directly under the table's heading, header and
    // selected row. Below that the table keeps its rows.
    let area = if m.awaiting_orders > 0 && area.height >= 4 {
        let line = awaiting_line(cx, usize::from(area.width));
        let foot = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        frame.render_widget(Paragraph::new(line), foot);
        let used = if area.height >= 5 { 2 } else { 1 };
        Rect {
            height: area.height - used,
            ..area
        }
    } else {
        area
    };
    let owed = &m.owed;
    let price_end = MARKER + SLUG + GAP + PRICE;
    // The label currency's total; other currencies are named in the tile.
    let total = m.outstanding.gross;
    let mut lines = vec![heading(cx, "Outstanding", owed.len(), total, price_end)];
    if owed.is_empty() {
        lines.push(Line::from(Span::styled("nothing outstanding", t.muted())));
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }
    let fixed = price_end + GAP + SINCE;
    let title_w = usize::from(area.width).saturating_sub(fixed + GAP);
    let title_w = if title_w < MIN_TITLE { 0 } else { title_w };
    let muted = t.muted();
    let mut head = vec![
        gap(MARKER),
        Span::styled(text::fit("order", SLUG), muted),
        gap(GAP),
        right(cx.state.data.currency(), PRICE, muted),
        gap(GAP),
        right("since", SINCE, muted),
    ];
    if title_w > 0 {
        head.push(gap(GAP));
        head.push(Span::styled("title", muted));
    }
    lines.push(Line::from(head));
    let selected = cx.state.selected_money();
    let at = owed.iter().position(|o| Some(o.order_id) == selected);
    let kinds = vec![Kind::Row; owed.len()];
    let room = usize::from(area.height).saturating_sub(lines.len());
    let win = orders::window(&kinds, at.map_or(0..1, |a| a..a + 1), room);
    if win.above > 0 {
        lines.push(more(cx, "\u{2191}", win.above, MARKER));
    }
    for (i, o) in owed.iter().enumerate().take(win.end).skip(win.start) {
        let y = area.y + lines.len() as u16;
        cx.state.hits.add(
            Rect::new(area.x, y, area.width, 1),
            Target::Order(o.order_id),
        );
        let on = Some(i) == at;
        let mut spans = if on {
            vec![
                Span::styled("\u{276f}", t.accent().add_modifier(Modifier::BOLD)),
                Span::raw(" "),
            ]
        } else {
            vec![gap(MARKER)]
        };
        let slug = if on { t.title() } else { t.text() };
        spans.push(Span::styled(text::fit(&o.slug, SLUG), slug));
        spans.push(gap(GAP));
        spans.push(match o.price_minor {
            Some(p) => right(&text::money(p), PRICE, t.text()),
            None => right(DOT, PRICE, t.dim()),
        });
        spans.push(gap(GAP));
        spans.push(match o.days {
            Some(d) => {
                let style = if d >= OVERDUE_DAYS {
                    t.title().fg(t.unpaid)
                } else {
                    muted
                };
                right(&format!("{d}d"), SINCE, style)
            }
            None => right(DOT, SINCE, t.dim()),
        });
        if title_w > 0 {
            let title = cx
                .state
                .data
                .order(o.order_id)
                .map_or(String::new(), |r| text::flatten(&r.order.title));
            spans.push(gap(GAP));
            let style = if on { t.text() } else { muted };
            spans.push(Span::styled(text::fit(&title, title_w), style));
        }
        let line = Line::from(spans);
        lines.push(if on {
            banded(line, area.width, t)
        } else {
            line
        });
    }
    if win.below > 0 {
        lines.push(more(cx, "\u{2193}", win.below, MARKER));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn right(s: &str, cells: usize, style: Style) -> Span<'static> {
    let s = text::truncate(s, cells);
    let pad = cells.saturating_sub(text::width(&s));
    Span::styled(format!("{}{s}", " ".repeat(pad)), style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_holding_the_selection_keeps_its_rows() {
        // Room for both: each gets what it wants.
        assert_eq!(split(10, [3, 4], [2, 3], true), [3, 4]);
        // 80x24 leaves 4 rows: the selected block takes them.
        assert_eq!(split(4, [3, 4], [2, 3], false), [0, 4]);
        assert_eq!(split(4, [3, 4], [2, 3], true), [3, 0]);
        // Six rows: the selected month keeps its heading and a row, the
        // table its heading, header and a row.
        assert_eq!(split(6, [5, 6], [2, 3], true), [2, 3]);
        assert_eq!(split(7, [5, 6], [2, 3], false), [2, 4]);
        for total in 0..20 {
            for first in [true, false] {
                let [a, b] = split(total, [6, 7], [2, 3], first);
                let gap = u16::from(a > 0 && b > 0);
                assert!(a + gap + b <= total, "{total} {first}: {a} {b}");
                let kept = if first { a } else { b };
                assert!(
                    kept >= total.min(if first { 2 } else { 3 }),
                    "{total} {first}"
                );
            }
        }
    }

    #[test]
    fn geometry_follows_the_design() {
        // 120 columns: chart 118, slot 9, bar 5.
        assert_eq!(geometry(118, 120), (9, 5));
        // 80 columns: chart 78, slot 6, bar 3.
        assert_eq!(geometry(78, 80), (6, 3));
        // 200 columns: slot 16, bar 5.
        assert_eq!(geometry(198, 200), (16, 5));
        assert_eq!(geometry(58, 60), (4, 2));
        assert_eq!(plot_height(36), 10);
        assert_eq!(plot_height(24), 6);
        assert_eq!(plot_height(20), 4);
    }

    // No figure is shown cut short: the take-home goes whole, then the
    // total; the count and the amount read `muted` and `text`.
    #[test]
    fn the_awaiting_payout_line_drops_whole_figures() {
        use crate::data::tests::{order, snapshot_of};
        use gig_core::models::OrderStatus;
        let mut o = order(1, OrderStatus::Archived, 250_000);
        o.paid_at = Some("2026-09-01".into());
        o.received_at = None;
        let state = crate::app::UiState {
            data: snapshot_of(&[o], "2026-09-29"),
            ..Default::default()
        };
        let theme = crate::theme::Theme::DARK;
        let icons = crate::icons::Icons::new(false);
        let cx = RenderCx {
            state: &state,
            theme: &theme,
            icons: &icons,
            now: std::time::Instant::now(),
        };
        let text = |w: usize| -> String {
            awaiting_line(&cx, w)
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };
        assert_eq!(
            text(118),
            "Confirmed, awaiting platform payout  1  2,500 CNY  take-home 1,500"
        );
        assert_eq!(
            text(58),
            "Confirmed, awaiting platform payout  1  2,500 CNY"
        );
        assert_eq!(text(45), "Confirmed, awaiting platform payout  1");
        assert!(text(30).ends_with('\u{2026}'));
        let line = awaiting_line(&cx, 118);
        assert_eq!(line.spans[2].style.fg, Some(theme.muted));
        assert_eq!(line.spans[4].style.fg, Some(theme.text));
    }
}
