// The shortcuts panel (`?`, TUI-DESIGN section 13.5): docked in place of
// the input box, three columns of keys grouped by what they act on.

use crate::app::{UiState, View};
use crate::commands::{self, Group};
use crate::dock::TEXT_X;
use crate::text;
use crate::ui::RenderCx;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub type Pair = (&'static str, &'static str);

pub const COLUMNS: usize = 3;

// Keys that move around rather than run a command; the commands follow
// from the registry.
const NAV: &[Pair] = &[
    ("/", "commands"),
    ("f", "filter"),
    ("tab", "next view"),
    ("1-3", "jump to a view"),
    ("enter", "open"),
    ("esc", "back, clear"),
    ("\u{2191}\u{2193}", "select"),
];

fn commands_of(group: Group) -> Vec<Pair> {
    commands::ALL
        .iter()
        .filter(|c| c.group == group)
        .map(|c| (c.key, c.label))
        .collect()
}

// `f` filters a list; Money and Detail have none, so they leave it out.
fn global(state: &UiState) -> Vec<Pair> {
    NAV.iter()
        .copied()
        .filter(|(k, _)| *k != "f" || state.has_list())
        .chain(commands_of(Group::Global))
        .collect()
}

// `y` and the other order keys act on the selected row: they are in the
// `order` group.
const MONEY: &[Pair] = &[
    ("\u{2190}\u{2192}", "pick a month"),
    ("enter", "go to the order"),
    ("esc", "close the month"),
];

const HISTORY: &[Pair] = &[("enter", "detail")];

const DETAIL: &[Pair] = &[
    ("\u{2191}\u{2193}", "move between items"),
    ("enter", "open the item"),
    ("pgup pgdn", "scroll"),
    ("esc", "back to the list"),
];

const SETTINGS: &[Pair] = &[
    ("\u{2191}\u{2193}", "select"),
    ("enter", "edit, choose"),
    ("space", "toggle"),
    ("+ -", "step"),
    ("esc", "cancel, close"),
];

const SETTINGS_GLOBAL: &[Pair] = &[
    ("T", "theme"),
    ("r", "refresh"),
    ("M", "mouse on/off"),
    ("q", "quit"),
];

pub fn groups(state: &UiState) -> Vec<(&'static str, Vec<Pair>)> {
    if state.settings.is_some() {
        return vec![
            ("settings", SETTINGS.to_vec()),
            ("global", SETTINGS_GLOBAL.to_vec()),
        ];
    }
    let order = ("order", commands_of(Group::Order));
    let package = ("package", commands_of(Group::Package));
    if state.detail_open {
        return vec![
            ("global", global(state)),
            order,
            package,
            ("detail", DETAIL.to_vec()),
        ];
    }
    match state.view {
        View::Orders => vec![
            ("global", global(state)),
            order,
            package,
            ("draft", commands_of(Group::Draft)),
        ],
        View::Money => vec![
            ("global", global(state)),
            order,
            package,
            ("money", MONEY.to_vec()),
        ],
        View::History => vec![
            ("global", global(state)),
            order,
            package,
            ("history", HISTORY.to_vec()),
        ],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Heading(&'static str),
    Key(Pair),
    Blank,
}

// Groups flow down the columns, column after column, so the panel stays as
// short as the keys allow; a heading never ends a column.
pub fn grid(state: &UiState) -> Vec<Vec<Cell>> {
    let mut items = Vec::new();
    for (heading, keys) in groups(state) {
        items.push(Cell::Heading(heading));
        items.extend(keys.into_iter().map(Cell::Key));
    }
    let mut rows = items.len().div_ceil(COLUMNS).max(1);
    loop {
        let mut cols: Vec<Vec<Cell>> = vec![Vec::new()];
        for &item in &items {
            if cols.last().is_some_and(|c| c.len() == rows) {
                cols.push(Vec::new());
            }
            let col = cols.last_mut().expect("one column at least");
            if matches!(item, Cell::Heading(_)) && col.len() + 1 == rows {
                col.push(Cell::Blank);
                cols.push(Vec::new());
            }
            cols.last_mut().expect("one column at least").push(item);
        }
        if cols.len() <= COLUMNS {
            return cols;
        }
        rows += 1;
    }
}

pub fn panel_height(state: &UiState) -> u16 {
    let rows = grid(state).iter().map(Vec::len).max().unwrap_or(0);
    // The theme row under the keys.
    u16::try_from(rows + 1).unwrap_or(u16::MAX)
}

pub fn render_panel(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    if area.height == 0 {
        return;
    }
    let x = area.x + TEXT_X;
    let width = area.width.saturating_sub(2 * TEXT_X);
    let cols = grid(cx.state);
    let key_w = cols
        .iter()
        .flatten()
        .filter_map(|c| match c {
            Cell::Key((k, _)) => Some(text::width(k)),
            _ => None,
        })
        .max()
        .unwrap_or(1);
    let col_w = width / COLUMNS as u16;
    let rows = area.height.saturating_sub(1);
    for (i, col) in cols.iter().enumerate() {
        let cx0 = x + col_w * i as u16;
        let desc_w = usize::from(col_w).saturating_sub(key_w + 2 + 1);
        for (r, cell) in col.iter().enumerate().take(usize::from(rows)) {
            let line = match cell {
                Cell::Heading(h) => Line::from(Span::styled(*h, t.title())),
                Cell::Key((k, d)) => Line::from(vec![
                    Span::styled(format!("{k:<key_w$}"), t.key()),
                    Span::raw("  "),
                    Span::styled(text::truncate(d, desc_w), t.muted()),
                ]),
                Cell::Blank => continue,
            };
            frame.render_widget(
                Paragraph::new(line),
                Rect::new(cx0, area.y + r as u16, col_w, 1),
            );
        }
    }
    let theme = if cx.state.theme_auto {
        format!("theme {} (auto)", t.name)
    } else {
        format!("theme {}", t.name)
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text::truncate(&theme, usize::from(width)),
            t.muted(),
        ))),
        Rect::new(x, area.bottom() - 1, width, 1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_flow_down_three_columns_and_no_heading_ends_one() {
        for view in View::ALL {
            let state = UiState {
                view,
                ..UiState::default()
            };
            let cols = grid(&state);
            assert!(cols.len() <= COLUMNS, "{view:?}");
            let rows = cols.iter().map(Vec::len).max().unwrap();
            for col in &cols {
                let last = col.iter().rev().find(|c| **c != Cell::Blank);
                assert!(
                    !matches!(last, Some(Cell::Heading(_))),
                    "{view:?}: {cols:?}"
                );
                assert!(col.len() <= rows);
            }
            let keys = cols
                .iter()
                .flatten()
                .filter(|c| matches!(c, Cell::Key(_)))
                .count();
            let want: usize = groups(&state).iter().map(|(_, k)| k.len()).sum();
            assert_eq!(keys, want, "every key shown once");
        }
        // Orders: 4 headings and 29 keys fit 11 rows plus the theme row.
        let orders = UiState::default();
        assert_eq!(grid(&orders)[0].first(), Some(&Cell::Heading("global")));
        assert_eq!(panel_height(&orders), 12);
    }
}
