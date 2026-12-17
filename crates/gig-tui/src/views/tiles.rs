// The money tiles of TUI-DESIGN section 8: Owed, Received in <Mon> and
// Received in <year>, side by side on `surface`. When the terminal is
// Compact or under 24 rows the header carries the same figures instead
// (`ui::tiles_shown`).

use crate::app::View;
use crate::data::Group;
use crate::mouse::Target;
use crate::text;
use crate::ui::{month_name, RenderCx};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;

pub const ROWS: u16 = 3;
pub const GAP: u16 = 2;
// Left padding inside a tile; the right keeps one cell so text never
// touches the next tile's fill.
const PAD: u16 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub label: String,
    pub value: String,
    // Owed when something is owed: the value turns `unpaid`.
    pub alarm: bool,
    // Joined by ` · `; a narrow tile drops them from the end, whole.
    pub note: Vec<String>,
}

// Whole parts go before anything is cut (TUI-DESIGN principle 7).
pub fn note(parts: &[String], room: usize) -> String {
    let mut keep = parts.len();
    loop {
        let joined = parts[..keep].join(" \u{b7} ");
        if keep <= 1 || text::width(&joined) <= room {
            return text::truncate(&joined, room);
        }
        keep -= 1;
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn tiles(cx: &RenderCx) -> [Tile; 3] {
    let data = &cx.state.data;
    let m = &data.money;
    let currency = data.currency();
    let year = data.today.get(..4).unwrap_or("this year");
    let paid_months = m
        .by_month
        .iter()
        .filter(|mo| mo.label.get(..4) == Some(year) && mo.amount.gross > 0)
        .count();
    let value = |gross: i64| format!("{} {currency}", text::money(gross));
    let take_home = |th: i64| format!("take-home {}", text::money(th));
    // Other currencies lead the note, so a narrow tile keeps them longest.
    let others = |list: &[(String, i64)]| -> Vec<String> {
        list.iter()
            .map(|(c, gross)| format!("+{} {c}", text::money(*gross)))
            .collect()
    };
    let mut owed_note = others(&m.others.outstanding);
    owed_note.extend([
        count(m.owed.len(), "order", "orders"),
        take_home(m.outstanding.take_home),
    ]);
    let mut month_note = others(&m.others.month);
    month_note.push(take_home(m.month.take_home));
    let mut year_note = others(&m.others.year);
    year_note.push(take_home(m.year.take_home));
    if paid_months > 0 {
        year_note.push(count(paid_months, "month", "months"));
    }
    [
        Tile {
            label: "Owed".into(),
            value: value(m.outstanding.gross),
            alarm: m.outstanding.gross > 0 || !m.others.outstanding.is_empty(),
            note: owed_note,
        },
        Tile {
            label: format!("Received in {}", month_name(&data.today)),
            value: value(m.month.gross),
            alarm: false,
            note: month_note,
        },
        Tile {
            label: format!("Received in {year}"),
            value: value(m.year.gross),
            alarm: false,
            note: year_note,
        },
    ]
}

pub fn spans(x: u16, width: u16) -> [Rect; 3] {
    let w = width.saturating_sub(2 * GAP) / 3;
    let last = width.saturating_sub(2 * (w + GAP));
    [
        Rect::new(x, 0, w, ROWS),
        Rect::new(x + w + GAP, 0, w, ROWS),
        Rect::new(x + 2 * (w + GAP), 0, last, ROWS),
    ]
}

pub fn render(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    let fill = Style::new().bg(t.surface);
    let first_owed = cx
        .state
        .data
        .active_orders()
        .into_iter()
        .find(|r| r.group == Group::Unpaid)
        .map(|r| r.order.id);
    for (i, (tile, col)) in tiles(cx).iter().zip(spans(area.x, area.width)).enumerate() {
        let r = Rect {
            y: area.y,
            height: ROWS.min(area.height),
            ..col
        };
        frame.render_widget(Block::new().style(fill), r);
        let room = usize::from(r.width.saturating_sub(PAD + 1));
        let icon = cx.icons.money();
        let label = cx.icons.label(icon, &tile.label);
        let value = if tile.alarm {
            t.title().fg(t.unpaid)
        } else {
            t.title()
        };
        let lines = vec![
            Line::from(Span::styled(text::truncate(&label, room), t.muted())),
            Line::from(Span::styled(text::truncate(&tile.value, room), value)),
            Line::from(Span::styled(note(&tile.note, room), t.muted())),
        ];
        let inner = Rect {
            x: r.x + PAD,
            width: r.width.saturating_sub(PAD),
            ..r
        };
        frame.render_widget(Paragraph::new(lines).style(fill), inner);
        let target = match (i, first_owed) {
            (0, Some(id)) => Some(Target::Order(id)),
            (0, None) => None,
            _ => Some(Target::View(View::Money)),
        };
        if let Some(target) = target {
            cx.state.hits.add(r, target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_tile_drops_note_parts_whole() {
        let parts = vec!["2 orders".to_string(), "take-home 1,560".to_string()];
        assert_eq!(note(&parts, 40), "2 orders \u{b7} take-home 1,560");
        assert_eq!(note(&parts, 21), "2 orders");
        assert_eq!(note(&parts, 5), "2 or\u{2026}");
        assert_eq!(note(&[], 5), "");
    }

    #[test]
    fn three_columns_two_apart_with_the_remainder_last() {
        // 80 columns: inner 78, (78 - 4) / 3 = 24, the last 26.
        let [a, b, c] = spans(1, 78);
        assert_eq!((a.x, a.width), (1, 24));
        assert_eq!((b.x, b.width), (27, 24));
        assert_eq!((c.x, c.width), (53, 26));
        assert_eq!(c.right(), 79);
        for w in 40..300 {
            let [a, b, c] = spans(1, w);
            assert_eq!(c.right(), 1 + w, "{w}");
            assert_eq!(b.x - a.right(), GAP);
            assert_eq!(c.x - b.right(), GAP);
        }
    }
}
