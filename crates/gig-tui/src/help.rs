// The shortcuts panel (`?`, TUI-DESIGN section 13.5): docked in place of
// the input box, three columns of keys grouped by what they act on.

use crate::app::{UiState, View};
use crate::commands::{self, Group};
use crate::dock::TEXT_X;
use crate::mouse::Pane;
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

// Groups flow down `n` columns, column after column, so the panel stays as
// short as the keys allow; a heading never ends a column.
pub fn grid(state: &UiState, n: usize) -> Vec<Vec<Cell>> {
    let mut items = Vec::new();
    for (heading, keys) in groups(state) {
        items.push(Cell::Heading(heading));
        items.extend(keys.into_iter().map(Cell::Key));
    }
    let n = n.max(1);
    let mut rows = items.len().div_ceil(n).max(1);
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
        if cols.len() <= n {
            return cols;
        }
        rows += 1;
    }
}

// A description is never cut below this; fewer columns come first.
const MIN_DESC: usize = 12;
const KEY_GAP: usize = 2;
const COL_GAP: usize = 1;

/// The panel as drawn in `width` cells (the dock's text width): its
/// columns, each column's key width, and the column width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub cols: Vec<Vec<Cell>>,
    pub key_w: Vec<usize>,
    pub col_w: usize,
}

impl Layout {
    pub fn rows(&self) -> usize {
        self.cols.iter().map(Vec::len).max().unwrap_or(0)
    }

    fn desc_w(&self, i: usize) -> usize {
        self.col_w.saturating_sub(self.key_w[i] + KEY_GAP + COL_GAP)
    }

    // Every description whole, or none cut below MIN_DESC.
    fn cuts(&self) -> (bool, bool) {
        let mut whole = true;
        let mut readable = true;
        for (i, col) in self.cols.iter().enumerate() {
            let longest = col
                .iter()
                .filter_map(|c| match c {
                    Cell::Key((_, d)) => Some(text::width(d)),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            whole &= self.desc_w(i) >= longest;
            readable &= self.desc_w(i) >= longest.min(MIN_DESC);
        }
        (whole, readable)
    }
}

// Each column is as wide as its own widest key, so one long key (`pgup
// pgdn`) does not narrow every column. The most columns that show every
// description whole and fit in `rows` (the theme row included); else the
// most that cut none below MIN_DESC and fit; else the most that cut none
// below MIN_DESC, scrolling; else one.
pub fn layout(state: &UiState, width: usize, rows: usize) -> Layout {
    let build = |n: usize| {
        let cols = grid(state, n);
        let key_w = cols
            .iter()
            .map(|col| {
                col.iter()
                    .filter_map(|c| match c {
                        Cell::Key((k, _)) => Some(text::width(k)),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(1)
            })
            .collect();
        Layout {
            cols,
            key_w,
            col_w: width / n,
        }
    };
    let candidates: Vec<Layout> = (1..=COLUMNS).rev().map(build).collect();
    let fits = |l: &&Layout| l.rows() < rows;
    candidates
        .iter()
        .filter(fits)
        .find(|l| l.cuts().0)
        .or_else(|| candidates.iter().filter(fits).find(|l| l.cuts().1))
        .or_else(|| candidates.iter().find(|l| l.cuts().1))
        .cloned()
        .unwrap_or_else(|| build(1))
}

fn text_width(area_width: u16) -> usize {
    usize::from(area_width.saturating_sub(2 * TEXT_X))
}

pub fn panel_height(state: &UiState, area_width: u16, room: u16) -> u16 {
    let rows = layout(state, text_width(area_width), usize::from(room)).rows();
    // The theme row under the keys.
    u16::try_from(rows + 1).unwrap_or(u16::MAX)
}

// Any key closes the panel, so when the dock is too short for it the
// wheel scrolls it (`shortcuts_offset`) and the theme row counts the rest.
pub fn render_panel(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    if area.height == 0 {
        return;
    }
    let x = area.x + TEXT_X;
    let width = area.width.saturating_sub(2 * TEXT_X);
    let l = layout(cx.state, usize::from(width), usize::from(area.height));
    let visible = usize::from(area.height.saturating_sub(1));
    let hidden = l.rows().saturating_sub(visible);
    let offset = cx.state.shortcuts_offset.min(hidden);
    cx.state.hits.pane(area, Pane::Shortcuts);
    for (i, col) in l.cols.iter().enumerate() {
        let cx0 = x + (l.col_w * i) as u16;
        let key_w = l.key_w[i];
        let desc_w = l.desc_w(i);
        for (r, cell) in col.iter().enumerate().skip(offset).take(visible) {
            let line = match cell {
                Cell::Heading(h) => Line::from(Span::styled(*h, t.title())),
                Cell::Key((k, d)) => Line::from(vec![
                    Span::styled(format!("{k:<key_w$}"), t.key()),
                    Span::raw(" ".repeat(KEY_GAP)),
                    Span::styled(text::truncate(d, desc_w), t.muted()),
                ]),
                Cell::Blank => continue,
            };
            frame.render_widget(
                Paragraph::new(line),
                Rect::new(cx0, area.y + (r - offset) as u16, l.col_w as u16, 1),
            );
        }
    }
    let theme = if cx.state.theme_auto {
        format!("theme {} (auto)", t.name)
    } else {
        format!("theme {}", t.name)
    };
    let mut more = Vec::new();
    if offset > 0 {
        more.push(format!("\u{2191} {offset} more"));
    }
    if hidden > offset {
        more.push(format!("\u{2193} {} more", hidden - offset));
    }
    let more = more.join("  ");
    let room =
        usize::from(width).saturating_sub(text::width(&more) + 2 * usize::from(!more.is_empty()));
    let row = Rect::new(x, area.bottom() - 1, width, 1);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text::truncate(&theme, room),
            t.muted(),
        ))),
        row,
    );
    if !more.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(more, t.muted()))).right_aligned(),
            row,
        );
    }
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
            let cols = grid(&state, COLUMNS);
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
        assert_eq!(
            grid(&orders, COLUMNS)[0].first(),
            Some(&Cell::Heading("global"))
        );
        assert_eq!(panel_height(&orders, 120, 40), 12);
    }

    // Principle 7: a description is never squeezed below its use. Narrow
    // widths take fewer columns; one long key narrows only its column.
    #[test]
    fn descriptions_stay_readable_at_every_width() {
        let detail = UiState {
            detail_open: true,
            ..UiState::default()
        };
        for state in [UiState::default(), detail] {
            for (width, rows) in [(54, 11), (74, 19), (114, 31), (194, 45)] {
                let l = layout(&state, width, rows);
                for (i, col) in l.cols.iter().enumerate() {
                    for c in col {
                        if let Cell::Key((_, d)) = c {
                            let shown = text::truncate(d, l.desc_w(i));
                            assert!(
                                shown == *d || text::width(&shown) >= MIN_DESC,
                                "{width}: {d:?} shown as {shown:?}"
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(layout(&UiState::default(), 114, 31).cols.len(), 3);
        assert!(layout(&UiState::default(), 54, 11).cols.len() < 3);
    }
}
