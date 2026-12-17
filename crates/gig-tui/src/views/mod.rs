//! One module per view. Each exposes `render(frame, area, cx)`.
//!
//! Lists are drawn as plain lines (whitespace, fills and colour, no table
//! borders) with columns sized in display cells, so Chinese titles stay
//! aligned.

pub mod detail;
pub mod history;
pub mod money;
pub mod orders;
pub mod tiles;

use crate::app::View;
use crate::theme::Theme;
use crate::ui::RenderCx;
use gig_core::models::OrderStatus;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::Frame;

/// Draw the body of `view` into `area`.
pub fn render(frame: &mut Frame, area: Rect, view: View, cx: &RenderCx) {
    match view {
        View::Orders => orders::render(frame, area, cx),
        View::Money => money::render(frame, area, cx),
        View::History => history::render(frame, area, cx),
    }
}

/// `3 of 5`: rows the current view's filter keeps, of all its rows.
pub fn filter_count(state: &crate::app::UiState) -> String {
    let (shown, all) = match state.view {
        View::Orders => (state.entries().len(), state.data.orders_list().len()),
        View::History => (state.order_list().len(), state.data.orders.len()),
        View::Money => (0, 0),
    };
    format!("{shown} of {all}")
}

/// The empty-cell dot, and the separator between meta items.
pub(crate) const DOT: &str = "\u{b7}";

/// Blank cells.
pub(crate) fn gap(cells: usize) -> Span<'static> {
    Span::raw(" ".repeat(cells))
}

/// The status word as people read it: `in progress`, not `in_progress`.
pub fn status_word(status: OrderStatus) -> &'static str {
    match status {
        OrderStatus::InProgress => "in progress",
        s => s.as_str(),
    }
}

/// `line` on the selection band, padded to `width`.
pub(crate) fn banded(mut line: Line<'static>, width: u16, theme: &Theme) -> Line<'static> {
    let pad = usize::from(width).saturating_sub(line.width());
    if pad > 0 {
        line.push_span(Span::raw(" ".repeat(pad)));
    }
    line.style(theme.selected())
}
