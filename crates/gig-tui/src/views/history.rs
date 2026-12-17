//! History (TUI-SPEC 3.4, TUI-DESIGN section 12): every order, archived
//! and cancelled included, newest first, as rows of the Orders list with
//! the scorecard score and the warranty end at Medium and Wide. No
//! expansion; `Enter` opens Detail; the input box filters it.

use super::orders::{self, Columns as RowColumns, Kind, GAP, MARKER};
use super::{banded, gap, DOT};
use crate::data::{short_day, Entry, OrderRow};
use crate::mouse::Target;
use crate::text;
use crate::ui::{RenderCx, WidthClass};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub const SCORE: usize = 3;
pub const WARRANTY: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    pub row: RowColumns,
    // Score and warranty end, at Medium and Wide.
    pub extra: bool,
}

impl Columns {
    // Section 9's columns less the next action, which closed orders, most
    // of History, do not have.
    pub fn of(width: usize, class: WidthClass, icons: bool) -> Self {
        let mut row = RowColumns::of(width, class, icons);
        row.next = 0;
        let extra = class >= WidthClass::Medium;
        let extra_w = if extra {
            SCORE + GAP + WARRANTY + GAP
        } else {
            0
        };
        row.title = width.saturating_sub(row.fixed() + extra_w);
        Self { row, extra }
    }
}

pub fn render(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    let rows = cx.state.order_list();
    if area.height == 0 {
        return;
    }
    if rows.is_empty() {
        // A filter over nothing hid nothing.
        let msg = if cx.state.filter().trim().is_empty() || cx.state.data.orders.is_empty() {
            "no orders yet \u{b7} /new registers one"
        } else {
            "no order matches the filter \u{b7} esc clears it"
        };
        let line = Line::from(Span::styled(
            text::truncate(msg, usize::from(area.width)),
            t.muted(),
        ));
        frame.render_widget(Paragraph::new(line), Rect { height: 1, ..area });
        return;
    }
    let class = WidthClass::of(frame.area().width);
    let c = Columns::of(usize::from(area.width), class, cx.icons.enabled);
    let selected_id = cx.state.selected_order().map(|r| r.order.id);
    let at = rows
        .iter()
        .position(|r| Some(r.order.id) == selected_id)
        .unwrap_or(0);
    let kinds = vec![Kind::Row; rows.len()];
    let win = orders::window(&kinds, at..at + 1, usize::from(area.height));
    let more = |arrow: &str, n: usize| {
        Line::from(vec![
            gap(c.row.indent()),
            Span::styled(format!("{arrow} {n} more"), t.muted()),
        ])
    };
    let mut lines = Vec::new();
    if win.above > 0 {
        lines.push(more("\u{2191}", win.above));
    }
    for (i, r) in rows.iter().enumerate().take(win.end).skip(win.start) {
        // Mouse: click selects, double-click opens Detail.
        cx.state.hits.add(
            Rect::new(area.x, area.y + lines.len() as u16, area.width, 1),
            Target::Order(r.order.id),
        );
        let line = row(cx, &c, r, i == at);
        lines.push(if i == at {
            banded(line, area.width, t)
        } else {
            line
        });
    }
    if win.below > 0 {
        lines.push(more("\u{2193}", win.below));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

pub fn row(cx: &RenderCx, c: &Columns, r: &OrderRow, selected: bool) -> Line<'static> {
    let t = cx.theme;
    let cols = &c.row;
    let e = Entry::Order(r);
    let o = &r.order;
    let mut spans = if selected {
        vec![
            Span::styled("\u{276f}", t.accent().add_modifier(Modifier::BOLD)),
            Span::raw(" "),
        ]
    } else {
        vec![gap(MARKER)]
    };
    if cols.icon > 0 {
        spans.push(Span::styled(
            cx.icons.project_type(o.project_type),
            t.muted(),
        ));
        spans.push(Span::raw(" "));
    }
    let slug = if selected { t.title() } else { t.text() };
    spans.push(Span::styled(text::fit(&o.slug, cols.slug), slug));
    spans.push(gap(GAP));
    spans.extend(orders::chip(cx, cols, &e));
    spans.push(gap(GAP));
    if cols.days > 0 {
        spans.push(match r.days_in_status {
            Some(d) => right(&format!("{d}d"), cols.days, orders::days_style(t, &e)),
            None => right(DOT, cols.days, t.dim()),
        });
        spans.push(gap(GAP));
    }
    spans.push(match o.price_minor {
        Some(p) => right(&text::money(p), cols.price, t.text()),
        None => right(DOT, cols.price, t.dim()),
    });
    if c.extra {
        spans.push(gap(GAP));
        let score = r.scorecard.as_ref().and_then(|s| s.score);
        spans.push(match score {
            Some(s) => right(&format!("{s}/5"), SCORE, t.muted()),
            None => right(DOT, SCORE, t.dim()),
        });
        spans.push(gap(GAP));
        spans.push(match &o.warranty_until {
            Some(w) => right(&short_day(w, &cx.state.data.zone), WARRANTY, t.muted()),
            None => right(DOT, WARRANTY, t.dim()),
        });
    }
    if cols.title > 0 {
        spans.push(gap(GAP));
        let style = if selected { t.text() } else { t.muted() };
        spans.push(Span::styled(
            text::fit(&text::flatten(&o.title), cols.title),
            style,
        ));
    }
    Line::from(spans)
}

fn right(s: &str, cells: usize, style: Style) -> Span<'static> {
    let s = text::truncate(s, cells);
    let pad = cells.saturating_sub(text::width(&s));
    Span::styled(format!("{}{s}", " ".repeat(pad)), style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{UiState, View};
    use crate::data::tests::sample_snapshot;
    use crate::icons::Icons;
    use crate::theme::Theme;

    #[test]
    fn columns_add_score_and_warranty_at_medium_and_wide() {
        for icons in [true, false] {
            let narrow = Columns::of(78, WidthClass::Narrow, icons);
            assert!(!narrow.extra);
            assert_eq!(narrow.row.fixed() + narrow.row.title, 78);
            for (w, class) in [(118, WidthClass::Medium), (198, WidthClass::Wide)] {
                let c = Columns::of(w, class, icons);
                assert!(c.extra && c.row.next == 0, "{class:?}");
                let extra = SCORE + GAP + WARRANTY + GAP;
                assert_eq!(c.row.fixed() + extra + c.row.title, w, "{class:?}");
            }
        }
    }

    #[test]
    fn rows_fit_their_width_with_long_titles() {
        let mut data = sample_snapshot("2026-09-29");
        data.orders[0].order.title = "图像去噪与超分辨率批处理工具开发".repeat(4);
        data.orders[3].order.slug = "a-rather-long-slug-for-a-row-of-history".into();
        data.orders[2].order.price_minor = Some(123_456_789);
        let state = UiState {
            data,
            view: View::History,
            ..UiState::default()
        };
        for icons in [true, false] {
            let icons = Icons::new(icons);
            let cx = RenderCx {
                state: &state,
                theme: &Theme::DARK,
                icons: &icons,
                now: std::time::Instant::now(),
            };
            for width in 58..=250usize {
                let class = WidthClass::of(width as u16 + 2);
                let c = Columns::of(width, class, icons.enabled);
                for r in state.order_list() {
                    let w = row(&cx, &c, r, true).width();
                    assert!(w <= width, "{w} > {width}");
                }
            }
        }
    }
}
