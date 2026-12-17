//! The frame (TUI-SPEC section 2, TUI-DESIGN sections 6 and 7): the header
//! on row 0, the view body from row 2, and the bottom dock (`dock.rs`).

use crate::app::{UiState, View};
use crate::dock;
use crate::icons::Icons;
use crate::mouse::Pane;
use crate::theme::Theme;
use crate::{text, views};
use gig_core::models::OrderStatus;
use ratatui::buffer::CellWidth;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;
use std::time::Instant;

/// Borrowed bundle passed to every render function.
pub struct RenderCx<'a> {
    pub state: &'a UiState,
    pub theme: &'a Theme,
    pub icons: &'a Icons,
    // Passed in rather than read while drawing, so a frame is a function of
    // its inputs and tests draw "2s ago" exactly.
    pub now: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WidthClass {
    Compact,
    Narrow,
    Medium,
    Wide,
}

impl WidthClass {
    pub fn of(width: u16) -> Self {
        match width {
            0..80 => WidthClass::Compact,
            80..100 => WidthClass::Narrow,
            100..140 => WidthClass::Medium,
            _ => WidthClass::Wide,
        }
    }
}

pub const TALL_ENOUGH: u16 = 24;

pub fn tall_enough(height: u16) -> bool {
    height >= TALL_ENOUGH
}

/// Smallest frame the dashboard draws into.
pub const MIN_WIDTH: u16 = 60;
pub const MIN_HEIGHT: u16 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shell {
    pub header: Rect,
    /// The view body, inside the margins.
    pub body: Rect,
    pub dock: dock::Dock,
}

pub fn shell(area: Rect, state: &UiState) -> Shell {
    let dock = dock::layout(area, state);
    let body_h = dock.activity.y.saturating_sub(area.y + 2);
    let body = Rect::new(area.x + 1, area.y + 2, area.width.saturating_sub(2), body_h);
    Shell {
        header: Rect::new(area.x, area.y, area.width, 1),
        body,
        dock,
    }
}

pub fn draw(frame: &mut Frame, cx: &RenderCx) {
    // The theme picker previews the highlighted theme on the whole screen.
    if let Some(preview) = cx.state.picker.as_ref().and_then(|p| p.preview()) {
        if preview != cx.theme {
            let cx = RenderCx {
                state: cx.state,
                theme: preview,
                icons: cx.icons,
                now: cx.now,
            };
            return draw_frame(frame, &cx);
        }
    }
    draw_frame(frame, cx)
}

fn draw_frame(frame: &mut Frame, cx: &RenderCx) {
    let area = frame.area();
    let t = cx.theme;
    // Every frame records its own mouse regions (TUI-SPEC 8.2).
    let hits = &cx.state.hits;
    hits.clear();
    if !t.no_color() {
        frame.render_widget(Block::new().style(t.base()), area);
    }
    let too_small = area.width < MIN_WIDTH || area.height < MIN_HEIGHT;
    cx.state.too_small.set(too_small);
    if too_small {
        let msg = format!(
            "gig needs {MIN_WIDTH}x{MIN_HEIGHT}, this is {}x{}",
            area.width, area.height
        );
        let y = area.y + area.height / 2;
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                text::truncate(&msg, usize::from(area.width)),
                t.muted(),
            )))
            .centered(),
            Rect::new(area.x, y, area.width, 1),
        );
        return;
    }
    let s = shell(area, cx.state);
    draw_header(frame, s.header, cx, area);
    let body_pane = if cx.state.settings.is_some() {
        Pane::Settings
    } else if cx.state.detail_open {
        Pane::Detail
    } else {
        Pane::List
    };
    hits.pane(s.body, body_pane);
    if s.body.height > 0 {
        if let Some(settings) = &cx.state.settings {
            crate::settings::render(frame, s.body, cx, settings);
        } else if cx.state.detail_open {
            views::detail::render(frame, s.body, cx);
        } else {
            views::render(frame, s.body, cx.state.view, cx);
        }
    }
    dock::render(frame, &s.dock, cx);
    settle_wide_glyphs(frame.buffer_mut(), t);
}

/// Last pass over the frame (section 14.4: bg on every cell of every frame).
///
/// The cells a wide glyph covers are reset to the default cell. Paragraph
/// leaves them holding the style painted underneath, so after a redraw that
/// moves CJK text one cell to the left the previous and next frame agree on
/// such a cell and ratatui's diff skips it, while the terminal has already
/// cleared it (it was the orphaned half of the old glyph) to its own default
/// background: a hole in the page. With every covered cell at its default in
/// every frame, a covered cell that becomes visible always differs and is
/// redrawn. Any other cell still on the default background gets `bg`.
fn settle_wide_glyphs(buf: &mut ratatui::buffer::Buffer, t: &Theme) {
    let area = buf.area;
    for y in area.top()..area.bottom() {
        let mut x = area.left();
        while x < area.right() {
            let cell = &mut buf[(x, y)];
            if !t.no_color() && cell.bg == ratatui::style::Color::Reset {
                cell.bg = t.bg;
            }
            // The width ratatui's diff uses, so both agree on what is covered.
            let w = cell.cell_width().max(1);
            for k in x + 1..x.saturating_add(w).min(area.right()) {
                buf[(k, y)].reset();
            }
            x = x.saturating_add(w);
        }
    }
}

pub fn month_name(date: &str) -> &'static str {
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    date.get(5..7)
        .and_then(|m| m.parse::<usize>().ok())
        .and_then(|m| M.get(m.wrapping_sub(1)))
        .copied()
        .unwrap_or("Month")
}

// Tiles, the blank row under them, and the 4 rows the list needs to show
// the selected row between the lines that count hidden rows.
const TILES_BODY: u16 = 3 + 1 + 4;

// Orders and Money draw the tiles; every other view, and these two at
// Compact, under 24 rows or while a tall dock leaves the body too few rows,
// shows the money summary in the header instead: form changes before the
// list is squeezed.
pub fn tiles_shown(state: &UiState, area: Rect) -> bool {
    matches!(state.view, View::Orders | View::Money)
        && !state.detail_open
        && state.settings.is_none()
        && WidthClass::of(area.width) != WidthClass::Compact
        && tall_enough(area.height)
        && shell(area, state).body.height >= TILES_BODY
}

// The owed chip outranks the rest of a long view name (a slug in Detail),
// which in turn outranks this month and this year.
const NAME_MIN: usize = 12;

fn draw_header(frame: &mut Frame, row: Rect, cx: &RenderCx, area: Rect) {
    let t = cx.theme;
    let width = usize::from(row.width);
    let lead = vec![
        Span::raw(" "),
        Span::styled("\u{2736}", t.accent()),
        Span::raw(" "),
        Span::styled("gig", t.title()),
        Span::raw("  "),
    ];
    let fixed = Line::from(lead.clone()).width();
    let name = dock::view_name(cx.state);
    let name_w = text::width(&name);
    let summaries = if tiles_shown(cx.state, area) {
        Vec::new()
    } else {
        money_summaries(cx)
    };
    let with_whole_name = summaries
        .iter()
        .find(|r| fixed + name_w + 2 + r.width() <= width);
    let chip_only = summaries
        .last()
        .filter(|r| fixed + name_w.min(NAME_MIN) + 2 + r.width() <= width);
    let right = with_whole_name.or(chip_only);
    let name_room = match right {
        Some(r) => width.saturating_sub(fixed + 2 + r.width()),
        None => width.saturating_sub(fixed + 1),
    };
    let mut spans = lead;
    spans.push(Span::styled(text::truncate(&name, name_room), t.muted()));
    frame.render_widget(Paragraph::new(Line::from(spans)), row);
    if let Some(r) = right {
        frame.render_widget(Paragraph::new(r.clone().right_aligned()), row);
    }
}

// The collapsed tiles, fullest first: the owed chip, then this month and
// this year, dropping CNY, then the year, then the month.
fn money_summaries(cx: &RenderCx) -> Vec<Line<'static>> {
    let t = cx.theme;
    let data = &cx.state.data;
    let m = &data.money;
    let owed = format!("owed {}", text::money(m.outstanding.gross));
    let chip = if t.no_color() {
        Span::styled(
            format!("[{owed}]"),
            Style::new().add_modifier(Modifier::BOLD),
        )
    } else if m.outstanding.gross > 0 {
        let (fg, bg) = t.chip(OrderStatus::Delivered);
        Span::styled(
            format!(" {owed} "),
            Style::new().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(owed, t.muted())
    };
    let month = format!("{} {}", month_name(&data.today), text::money(m.month.gross));
    let year = format!(
        "{} {}",
        data.today.get(..4).unwrap_or("year"),
        text::money(m.year.gross)
    );
    let currency = format!(" {}", data.currency());
    let tries: [Vec<String>; 4] = [
        vec![month.clone(), year.clone() + &currency],
        vec![month.clone(), year],
        vec![month],
        vec![],
    ];
    tries
        .into_iter()
        .map(|parts| {
            let mut spans = vec![chip.clone()];
            if !parts.is_empty() {
                spans.push(Span::styled(
                    format!("  {}", parts.join(" \u{b7} ")),
                    t.muted(),
                ));
            }
            spans.push(Span::raw(" "));
            Line::from(spans)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::View;
    use crate::dock::{Busy, Focus, InputMode, Panel, ResultLine};
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::Terminal;
    use std::time::Duration;

    fn render(width: u16, height: u16, state: &UiState, icons: bool) -> Buffer {
        render_with(width, height, state, icons, Theme::DARK)
    }

    fn render_with(width: u16, height: u16, state: &UiState, icons: bool, theme: Theme) -> Buffer {
        render_at(width, height, state, icons, theme, Instant::now())
    }

    fn render_at(
        width: u16,
        height: u16,
        state: &UiState,
        icons: bool,
        theme: Theme,
        now: Instant,
    ) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        let icons = Icons::new(icons);
        term.draw(|f| {
            draw(
                f,
                &RenderCx {
                    state,
                    theme: &theme,
                    icons: &icons,
                    now,
                },
            )
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    // The dashboard and `gig ls` total the same group the same way.
    #[test]
    fn a_group_heading_totals_each_currency_apart() {
        use crate::data::tests::order;
        use gig_core::models::OrderStatus;
        let mut usd = order(3, OrderStatus::Delivered, 5_000);
        usd.currency = "USD".into();
        let rows = [
            order(1, OrderStatus::Delivered, 100_000),
            order(2, OrderStatus::Delivered, 100_000),
            usd,
        ];
        let s = UiState {
            data: crate::data::tests::snapshot_of(&rows, "2026-09-29"),
            ..UiState::default()
        };
        let text = all(&render(120, 36, &s, false));
        let (_, l) = line_of(&text, "Owed  3").expect("the Owed heading");
        assert!(l.contains("3 \u{b7} 2,000 CNY \u{b7} 50 USD"), "{l}");
    }

    #[test]
    fn a_filter_over_no_orders_says_there_are_none() {
        for view in [View::Orders, View::History] {
            let mut s = UiState {
                view,
                ..UiState::default()
            };
            s.filters[view.index()] = "zzz".into();
            let text = all(&render(80, 24, &s, false));
            assert!(text.contains("no orders yet"), "{view:?}: {text}");
            assert!(!text.contains("matches the filter"), "{view:?}");
        }
    }

    // TUI-DESIGN 6.1: behind the size notice only q quits; nothing can be
    // answered there unseen.
    #[test]
    fn keys_do_nothing_behind_the_size_notice() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
        let mut s = UiState {
            data: crate::data::tests::sample_snapshot("2026-09-29"),
            ..UiState::default()
        };
        s.selected = Some(7);
        let key = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        render(59, 16, &s, true);
        for c in ['p', '1', '/', 'x', 'n', 'T', ','] {
            assert_eq!(s.handle_key(key(c)), crate::app::Outcome::None, "{c}");
        }
        assert_eq!(s.dialog, None);
        assert_eq!(s.form, None);
        assert_eq!(s.picker, None);
        assert!(s.settings.is_none());
        let wheel = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(
            s.handle_mouse(wheel, Instant::now()),
            crate::app::Outcome::None
        );
        assert_eq!(s.selected, Some(7));
        assert_eq!(s.handle_key(key('q')), crate::app::Outcome::Quit);
        // Back at a size it draws at, keys work again.
        render(60, 16, &s, true);
        s.handle_key(key('p'));
        assert!(s.dialog.is_some());
    }

    /// Row `y` as text; the cell after a wide character is skipped.
    fn row(buf: &Buffer, y: u16) -> String {
        span_text(buf, y, 0..buf.area.width)
    }

    fn span_text(buf: &Buffer, y: u16, xs: std::ops::Range<u16>) -> String {
        let mut out = String::new();
        let mut x = xs.start;
        while x < xs.end {
            let sym = buf[(x, y)].symbol();
            out.push_str(sym);
            x += (crate::text::width(sym) as u16).max(1);
        }
        out
    }

    fn all(buf: &Buffer) -> String {
        (0..buf.area.height)
            .map(|y| row(buf, y))
            .collect::<Vec<_>>()
            .join("\n")
    }

    // Cell column of `needle` in row `y`.
    fn col_of(buf: &Buffer, y: u16, needle: &str) -> u16 {
        let r = row(buf, y);
        let at = r
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} in {r:?}"));
        crate::text::width(&r[..at]) as u16
    }

    #[test]
    fn frame_at_the_four_sizes_of_section_10() {
        let state = sample();
        for (w, h) in [(60, 16), (80, 24), (120, 36), (200, 50)] {
            for theme in Theme::BUILTIN {
                let buf = render_with(w, h, &state, true, theme.clone());
                assert_eq!(buf.area, Rect::new(0, 0, w, h));
                let top = row(&buf, 0);
                assert!(top.starts_with(" \u{2736} gig  orders"), "{w}x{h}: {top}");
                assert_eq!(buf[(1, 0)].fg, theme.accent, "the mark is accent");
                assert!(buf[(3, 0)].modifier.contains(Modifier::BOLD));
                assert!(row(&buf, 1).trim().is_empty(), "row 1 is blank");
                // The input box: rounded, 3 rows, 1 cell in from each side.
                let s = shell(buf.area, &state);
                let boxed = s.dock.middle;
                assert_eq!((boxed.height, boxed.bottom()), (3, h - 1), "{w}x{h}");
                assert_eq!(buf[(1, boxed.y)].symbol(), "\u{256d}");
                assert_eq!(buf[(w - 2, boxed.y)].symbol(), "\u{256e}");
                assert_eq!(buf[(1, boxed.y + 2)].symbol(), "\u{2570}");
                assert_eq!(buf[(1, boxed.y)].fg, theme.border, "unfocused frame");
                assert_eq!(buf[(0, boxed.y)].symbol(), " ", "1-cell margin");
                let inside = row(&buf, boxed.y + 1);
                assert!(inside.contains("\u{276f} / commands"), "{w}x{h}: {inside}");
                assert_eq!(buf[(3, boxed.y + 1)].fg, theme.dim, "unfocused prompt");
                // The status line on the last row.
                let status = row(&buf, h - 1);
                assert!(status.starts_with("   ? "), "{w}x{h}: {status}");
                assert!(status.contains("\u{25b8}\u{25b8} orders"), "{status}");
                assert!(buf[(3, h - 1)].modifier.contains(Modifier::BOLD));
                // One blank activity row between the body and the box.
                assert_eq!(s.dock.activity.height, 1);
                assert!(row(&buf, s.dock.activity.y).trim().is_empty());
                assert_eq!(s.body.bottom(), s.dock.activity.y);
                // bg on every cell but the covered half of a wide glyph;
                // nothing outside the frame.
                for y in 0..h {
                    assert!(crate::text::width(&row(&buf, y)) <= usize::from(w));
                    for x in 0..w {
                        let covered = x > 0 && crate::text::width(buf[(x - 1, y)].symbol()) > 1;
                        if !covered {
                            assert_ne!(buf[(x, y)].bg, ratatui::style::Color::Reset, "{x},{y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_empty_dashboard_says_how_to_start() {
        let state = UiState::default();
        for (w, h) in [(60, 16), (80, 24), (200, 50)] {
            let buf = render(w, h, &state, false);
            let text = all(&buf);
            assert!(
                text.contains("no orders yet \u{b7} /new registers one"),
                "{text}"
            );
            assert!(!text.contains("Recent"), "{text}");
            let s = shell(buf.area, &state);
            assert_eq!((s.body.x, s.body.width), (1, w - 2), "full width");
            assert_eq!(s.dock.status.bottom(), h);
        }
    }

    #[test]
    fn header_shows_the_money_summary_when_no_tiles_are_drawn() {
        let mut state = UiState {
            view: View::History,
            ..UiState::default()
        };
        state.data.money.outstanding.gross = 130000;
        state.data.money.month.gross = 80050;
        state.data.money.year.gross = 1_200_000;
        state.data.today = "2026-09-29".into();
        let buf = render(200, 50, &state, true);
        let top = row(&buf, 0);
        assert!(
            top.ends_with(" owed 1,300   Sep 800.50 \u{b7} 2026 12,000 CNY "),
            "{top}"
        );
        // The owed chip: unpaid chip colours, bold; the rest muted.
        let (fg, bg) = Theme::DARK.chip(OrderStatus::Delivered);
        let x = col_of(&buf, 0, "owed");
        assert_eq!((buf[(x, 0)].fg, buf[(x, 0)].bg), (fg, bg));
        assert_eq!(buf[(x - 1, 0)].bg, bg, "padding inside the chip");
        assert!(buf[(x, 0)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(col_of(&buf, 0, "Sep"), 0)].fg, Theme::DARK.muted);
        // Nothing owed: no chip, plain muted.
        state.data.money.outstanding.gross = 0;
        let buf = render(200, 50, &state, true);
        let x = col_of(&buf, 0, "owed 0");
        assert_eq!(buf[(x, 0)].fg, Theme::DARK.muted);
        assert_eq!(buf[(x, 0)].bg, Theme::DARK.bg);
        // Orders and Money draw tiles: the header's right side is empty,
        // until the tiles collapse (Compact, or under 24 rows).
        for (view, name) in [(View::Orders, "orders"), (View::Money, "money")] {
            state.view = view;
            let top = row(&render(120, 36, &state, true), 0);
            assert_eq!(top.trim_end(), format!(" \u{2736} gig  {name}"));
            assert!(row(&render(79, 36, &state, true), 0).contains("owed 0"));
            assert!(row(&render(120, 23, &state, true), 0).contains("owed 0"));
        }
        // Detail names the slug, Settings itself.
        let mut d = sample();
        d.detail_open = true;
        assert!(row(&render(80, 24, &d, true), 0).starts_with(" \u{2736} gig  tk-denoise"));
    }

    #[test]
    fn header_degrades_from_the_right_and_cuts_a_long_slug() {
        let mut state = sample();
        state.data.money.outstanding.gross = 123_456_700;
        state.data.money.month.gross = 234_567_800;
        state.data.money.year.gross = 987_654_321;
        state.data.today = "2026-09-29".into();
        let top = row(&render(80, 23, &state, true), 0);
        assert!(
            top.ends_with(" owed 1,234,567   Sep 2,345,678 \u{b7} 2026 9,876,543.21 CNY "),
            "{top}"
        );
        // 60 columns: CNY and the year go first, then the month.
        let top = row(&render(60, 16, &state, true), 0);
        assert!(top.starts_with(" \u{2736} gig  orders"), "{top}");
        assert!(top.ends_with(" owed 1,234,567   Sep 2,345,678 "), "{top}");
        // A long slug in Detail: the chip alone, and the slug cut with `…`.
        for r in &mut state.data.orders {
            if r.order.id == 7 {
                r.order.slug = "a-very-long-order-slug-for-the-header-row".into();
            }
        }
        state.detail_open = true;
        let top = row(&render(60, 16, &state, true), 0);
        assert!(top.ends_with(" owed 1,234,567  "), "{top}");
        assert!(top.contains("a-very-long-order-slug-for"), "{top}");
        assert!(top.contains("\u{2026}   owed"), "{top}");
        assert_eq!(crate::text::width(&top), 60);
    }

    #[test]
    fn below_min_size_only_the_notice() {
        let buf = render(59, 16, &sample(), true);
        let text: Vec<String> = (0..16)
            .map(|y| row(&buf, y).trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(text, vec!["gig needs 60x16, this is 59x16"]);
        assert!(!all(&render(60, 16, &sample(), true)).contains("gig needs"));
        let buf = render(60, 15, &sample(), true);
        assert!(all(&buf).contains("gig needs 60x16, this is 60x15"));
    }

    #[test]
    fn width_classes() {
        assert_eq!(WidthClass::of(60), WidthClass::Compact);
        assert_eq!(WidthClass::of(79), WidthClass::Compact);
        assert_eq!(WidthClass::of(80), WidthClass::Narrow);
        assert_eq!(WidthClass::of(99), WidthClass::Narrow);
        assert_eq!(WidthClass::of(100), WidthClass::Medium);
        assert_eq!(WidthClass::of(139), WidthClass::Medium);
        assert_eq!(WidthClass::of(140), WidthClass::Wide);
        assert!(!tall_enough(23) && tall_enough(24));
    }

    #[test]
    fn results_show_in_the_activity_line() {
        let mut state = UiState {
            result: Some(ResultLine::done("copied").with_link("https://go.jczhang.cc/0a1b2c3d")),
            ..UiState::default()
        };
        let buf = render(80, 24, &state, false);
        let y = shell(buf.area, &state).dock.activity.y;
        assert_eq!(y, 19, "above the input box");
        assert_eq!(
            row(&buf, y),
            "   \u{25cf} copied go.jczhang.cc/0a1b2c3d".to_string() + &" ".repeat(46)
        );
        assert_eq!(buf[(3, y)].fg, Theme::DARK.active, "done bullet");
        assert_eq!(buf[(5, y)].fg, Theme::DARK.text);
        let link = &buf[(col_of(&buf, y, "go.jczhang"), y)];
        assert_eq!(link.fg, Theme::DARK.accent);
        assert!(link.modifier.contains(Modifier::UNDERLINED));
        for (r, hue) in [
            (
                ResultLine::warning("unknown theme \"nrod\", using gig-dark"),
                Theme::DARK.warranty,
            ),
            (
                ResultLine::refused("invalid_state: invalid state: x"),
                Theme::DARK.unpaid,
            ),
        ] {
            state.result = Some(r);
            let buf = render(80, 24, &state, false);
            assert_eq!(buf[(3, y)].fg, hue);
            assert_eq!(buf[(5, y)].fg, Theme::DARK.text, "the words stay text");
        }
        // A key does not clear it; 8 seconds do.
        state.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        ));
        let mut r = state.result.clone().expect("kept over a key");
        let at = Instant::now();
        assert!(!r.expired(at + crate::dock::RESULT_TTL), "not shown yet");
        r.shown(at);
        r.shown(at + Duration::from_secs(5));
        assert!(!r.expired(at + Duration::from_millis(7900)));
        assert!(r.expired(at + crate::dock::RESULT_TTL));
        // A long result is cut, never wrapped.
        state.result = Some(ResultLine::refused("x".repeat(200)));
        let buf = render(80, 24, &state, false);
        assert!(row(&buf, y).contains('\u{2026}'));
        assert!(!row(&buf, y + 1).contains('x'));
    }

    #[test]
    fn busy_and_a_result_take_two_activity_rows() {
        let now = Instant::now();
        let mut state = UiState {
            busy: Some(Busy {
                text: "checking the package\u{2026}".into(),
                since: now,
            }),
            ..UiState::default()
        };
        let buf = render_at(80, 24, &state, false, Theme::DARK, now);
        let s = shell(buf.area, &state);
        assert_eq!(s.dock.activity.height, 1);
        let y = s.dock.activity.y;
        assert_eq!(
            row(&buf, y).trim_end(),
            "   \u{280b} checking the package\u{2026}"
        );
        assert_eq!(buf[(3, y)].fg, Theme::DARK.accent);
        // The spinner turns 10 frames a second.
        let later = render_at(
            80,
            24,
            &state,
            false,
            Theme::DARK,
            now + Duration::from_millis(250),
        );
        assert_eq!(later[(3, y)].symbol(), "\u{2839}");
        state.result = Some(ResultLine::done("added a note to o7"));
        let buf = render_at(80, 24, &state, false, Theme::DARK, now);
        let s = shell(buf.area, &state);
        assert_eq!(s.dock.activity.height, 2);
        assert!(row(&buf, s.dock.activity.y).contains("checking the package"));
        assert!(row(&buf, s.dock.activity.y + 1).contains("\u{25cf} added a note to o7"));
        assert_eq!(s.body.bottom(), s.dock.activity.y);
    }

    #[test]
    fn an_upload_turns_the_spinner_with_its_time_and_bytes() {
        use crate::upload::{Running, UploadJob, UploadKind};
        let now = Instant::now();
        let job = |uploader| {
            UploadJob::new(
                UploadKind::Package {
                    slug: "lake-sediment-paper-opt".into(),
                    package_id: "lake-sediment-paper-opt-v1.0.0".into(),
                },
                uploader,
            )
        };
        let mut running = Running::new(job("s3:r2"), now - Duration::from_secs(12));
        let mut state = UiState {
            upload: Some(running.clone()),
            ..UiState::default()
        };
        let buf = render_at(80, 24, &state, false, Theme::DARK, now);
        let s = shell(buf.area, &state);
        assert_eq!(s.dock.activity.height, 1);
        let y = s.dock.activity.y;
        assert_eq!(
            row(&buf, y).trim_end(),
            "   \u{280b} Uploading lake-sediment-paper-opt-v1.0.0\u{2026} (12s)"
        );
        assert_eq!(buf[(3, y)].fg, Theme::DARK.accent, "spinner");
        assert_eq!(buf[(5, y)].fg, Theme::DARK.accent, "words");
        assert_eq!(buf[(col_of(&buf, y, "(12s"), y)].fg, Theme::DARK.dim);
        const MB: u64 = 1024 * 1024;
        running.sent = 34 * MB + MB / 5;
        running.total = 80 * MB;
        state.upload = Some(running.clone());
        let buf = render_at(80, 24, &state, false, Theme::DARK, now);
        assert!(
            row(&buf, y).contains("v1.0.0\u{2026} (12s \u{b7} 34.2 / 80.0 MB)"),
            "{}",
            row(&buf, y)
        );
        // At 60 columns the words give way, the figures stay.
        let buf = render_at(60, 16, &state, false, Theme::DARK, now);
        let y60 = shell(buf.area, &state).dock.activity.y;
        let r = row(&buf, y60);
        assert!(r.contains("(12s \u{b7} 34.2 / 80.0 MB)"), "{r}");
        assert!(r.contains("Uploading lake-sediment"), "{r}");
        // A Folder Copy says it copies; a result takes the second row.
        state.upload = Some(Running::new(job("folder:vm"), now));
        state.result = Some(ResultLine::done("added a note to o7"));
        let buf = render_at(80, 24, &state, false, Theme::DARK, now);
        let s = shell(buf.area, &state);
        assert_eq!(s.dock.activity.height, 2);
        assert!(row(&buf, s.dock.activity.y)
            .contains("Copying lake-sediment-paper-opt-v1.0.0 into folder:vm\u{2026} (0s)"));
        assert!(row(&buf, s.dock.activity.y + 1).contains("\u{25cf} added a note to o7"));
        // A blocking call has the spinner row while it runs.
        state.busy = Some(Busy {
            text: "checking the package\u{2026}".into(),
            since: now,
        });
        let buf = render_at(80, 24, &state, false, Theme::DARK, now);
        let s = shell(buf.area, &state);
        assert_eq!(s.dock.activity.height, 2);
        assert!(row(&buf, s.dock.activity.y).contains("checking the package"));
    }

    #[test]
    fn a_result_link_keeps_its_room_and_its_end() {
        let pan = "https://pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2";
        let state = UiState {
            result: Some(
                ResultLine::done(
                    "uploaded lake-sediment-paper-opt-v1.0.0 \u{b7} copied \u{b7} code x7k2 \u{b7} order delivered",
                )
                .with_link(pan),
            ),
            ..UiState::default()
        };
        let buf = render(80, 24, &state, false);
        let y = shell(buf.area, &state).dock.activity.y;
        let r = row(&buf, y);
        assert!(
            r.contains("uploaded lake-sediment-paper-opt-v1.0.0 \u{b7} copied"),
            "{r}"
        );
        assert!(r.trim_end().ends_with("Q?pwd=x7k2"), "{r}");
        let at = col_of(&buf, y, "pan.baidu");
        assert!(buf[(at, y)].modifier.contains(Modifier::UNDERLINED));
        assert_eq!(r.trim_end().chars().count(), 77, "{r}");
    }

    #[test]
    fn refresh_errors_show_in_the_activity_line() {
        let mut state = UiState {
            error: Some("db: locked".into()),
            ..UiState::default()
        };
        let buf = render(80, 24, &state, false);
        let y = shell(buf.area, &state).dock.activity.y;
        assert_eq!(row(&buf, y).trim_end(), "   \u{25cf} db: locked");
        assert_eq!(buf[(3, y)].fg, Theme::DARK.unpaid);
        // A newer result shows instead; the error comes back after it.
        state.result = Some(ResultLine::done("saved tui.icons = false"));
        assert!(row(&render(80, 24, &state, false), y).contains("saved tui.icons"));
    }

    #[test]
    fn other_views_are_full_width() {
        for (v, head) in [(View::Money, "Owed"), (View::History, "no orders yet")] {
            let state = UiState {
                view: v,
                ..UiState::default()
            };
            let buf = render(200, 50, &state, true);
            assert_eq!(shell(buf.area, &state).body.width, 198);
            assert!(row(&buf, 2).contains(head), "{v:?}: {}", row(&buf, 2));
        }
    }

    #[test]
    fn narrow_enter_shows_detail_full_screen() {
        let state = UiState {
            detail_open: true,
            ..UiState::default()
        };
        let buf = render(80, 24, &state, false);
        assert!(row(&buf, 2).contains("no order selected"));
        let status = row(&buf, 23);
        assert!(
            status.contains("\u{25b8}\u{25b8} detail \u{b7} esc to go back"),
            "{status}"
        );
    }

    #[test]
    fn arrow_and_page_keys_scroll_an_overflowing_shortcuts_panel() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut state = UiState {
            focus: Focus::Panel(Panel::Shortcuts),
            ..UiState::default()
        };
        let key = |state: &mut UiState, code| {
            state.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        };
        let text = |state: &UiState| all(&render(60, 16, state, true));
        assert!(text(&state).contains("\u{2193} 7 more"), "{}", text(&state));
        assert!(!text(&state).contains("\u{2191} 1 more"));
        key(&mut state, KeyCode::Down);
        assert_eq!(state.focus, Focus::Panel(Panel::Shortcuts));
        assert_eq!(state.shortcuts_offset, 1);
        assert!(text(&state).contains("\u{2191} 1 more"));
        key(&mut state, KeyCode::Up);
        assert_eq!(state.shortcuts_offset, 0);
        key(&mut state, KeyCode::Up);
        assert_eq!(state.shortcuts_offset, 0);
        key(&mut state, KeyCode::PageDown);
        key(&mut state, KeyCode::PageDown);
        key(&mut state, KeyCode::PageDown);
        let end = text(&state);
        assert!(
            end.contains("\u{2191} 7 more") && !end.contains("\u{2193} 7"),
            "{end}"
        );
        assert_eq!(state.focus, Focus::Panel(Panel::Shortcuts));
        key(&mut state, KeyCode::PageUp);
        assert!(state.shortcuts_offset < 99);
        key(&mut state, KeyCode::Char('x'));
        assert_eq!(state.focus, Focus::List);
        // A panel that fits has nothing to scroll: the arrow closes it.
        let mut roomy = UiState {
            focus: Focus::Panel(Panel::Shortcuts),
            ..UiState::default()
        };
        render(120, 36, &roomy, true);
        key(&mut roomy, KeyCode::Down);
        assert_eq!(roomy.focus, Focus::List);
    }

    #[test]
    fn shortcuts_panel_replaces_the_input_box() {
        for (w, h) in [(60, 16), (80, 24), (120, 36), (200, 50)] {
            let mut state = UiState {
                focus: Focus::Panel(Panel::Shortcuts),
                ..UiState::default()
            };
            let buf = render(w, h, &state, true);
            let mut text = all(&buf);
            // A dock too short for the panel counts the rest; the wheel
            // brings it in.
            if text.contains("more") {
                state.shortcuts_offset = 99;
                text.push_str(&all(&render(w, h, &state, true)));
                state.shortcuts_offset = 0;
            }
            for s in [
                "global",
                "order",
                "package",
                "commands",
                "filter",
                "mark sent",
                "theme gig-dark",
            ] {
                assert!(text.contains(s), "{w}x{h}: {s}\n{text}");
            }
            let s = shell(buf.area, &state);
            let room = h - 2 - 1 - 1 - 1;
            let want = crate::help::panel_height(&state, w, room);
            assert_eq!(s.dock.middle.height, want.min(room), "{w}x{h}");
            assert!(!text.contains("/ commands \u{b7} f filter"), "no input box");
            assert!(!text.contains('\u{256d}'), "the panel has no frame");
            // Keys bold `key`, descriptions `muted`, headings bold.
            let y = s.dock.middle.y;
            assert_eq!(row(&buf, y).split_whitespace().next(), Some("global"));
            let k = col_of(&buf, y + 1, "/");
            assert_eq!(buf[(k, y + 1)].fg, Theme::DARK.key);
            assert!(buf[(k, y + 1)].modifier.contains(Modifier::BOLD));
            assert_eq!(
                buf[(col_of(&buf, y + 1, "commands"), y + 1)].fg,
                Theme::DARK.muted
            );
            // The theme row sits last, the status line stays under it.
            assert!(row(&buf, s.dock.middle.bottom() - 1).contains("theme gig-dark"));
            assert!(row(&buf, h - 1).contains("for shortcuts"));
        }
        // Any key closes it, and does nothing else.
        let mut state = UiState {
            focus: Focus::Panel(Panel::Shortcuts),
            ..UiState::default()
        };
        let q = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('q'),
            crossterm::event::KeyModifiers::NONE,
        );
        assert_eq!(state.handle_key(q), crate::app::Outcome::None);
        assert_eq!(state.focus, Focus::List);
    }

    #[test]
    fn filter_mode_types_in_the_input_box_with_a_count() {
        let mut state = sample();
        state.focus = Focus::Input(InputMode::Filter);
        state.filters[0] = "tk-".into();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let icons = Icons::new(false);
        term.draw(|f| {
            draw(
                f,
                &RenderCx {
                    state: &state,
                    theme: &Theme::DARK,
                    icons: &icons,
                    now: Instant::now(),
                },
            )
        })
        .unwrap();
        let buf = term.backend().buffer().clone();
        let y = shell(buf.area, &state).dock.middle.y;
        let inside = row(&buf, y + 1);
        assert!(inside.starts_with(" \u{2502} \u{276f} tk-"), "{inside}");
        assert!(inside.ends_with("1 of 8 \u{2502} "), "{inside}");
        assert_eq!(buf[(1, y)].fg, Theme::DARK.accent, "focused frame");
        assert_eq!(buf[(3, y + 1)].fg, Theme::DARK.accent, "focused prompt");
        assert_eq!(
            buf[(col_of(&buf, y + 1, "1 of 8"), y + 1)].fg,
            Theme::DARK.muted
        );
        // The real cursor sits after the text.
        let cur = term.get_cursor_position().unwrap();
        assert_eq!((cur.x, cur.y), (8, y + 1));
        // The list is filtered live.
        assert!(all(&buf).contains("tk-denoise"));
        assert!(!all(&buf).contains(" o6 "));
        // Kept after Enter: the box shows it, unfocused, with the count.
        state.focus = Focus::List;
        let buf = render(80, 24, &state, false);
        assert!(row(&buf, y + 1).contains("\u{276f} tk-"));
        assert!(row(&buf, y + 1).contains("1 of 8"));
        assert_eq!(buf[(1, y)].fg, Theme::DARK.border);
        // A long filter keeps its end.
        state.focus = Focus::Input(InputMode::Filter);
        state.filters[0] = format!("{}END", "x".repeat(100));
        assert!(row(&render(80, 24, &state, false), y + 1).contains("END"));
    }

    #[test]
    fn command_mode_shows_the_slash() {
        let state = UiState {
            focus: Focus::Input(InputMode::Command),
            command: "/pa".into(),
            ..sample()
        };
        let buf = render(80, 24, &state, false);
        let y = shell(buf.area, &state).dock.middle.y;
        let inside = row(&buf, y + 1);
        assert!(inside.starts_with(" \u{2502} \u{276f} /pa "), "{inside}");
        assert!(!inside.contains(" of "), "no count for a command");
    }

    fn menu_state(typed: &str) -> UiState {
        UiState {
            focus: Focus::Input(InputMode::Command),
            command: typed.into(),
            ..sample()
        }
    }

    // TUI-DESIGN 9: for a tall dialog at 60x16 the selected row stays and
    // the rest gives way.
    #[test]
    fn the_selected_row_stays_on_screen_under_a_tall_dock() {
        use crate::dialog::{Dialog, Fact, Then, Tone};
        let tall = (0..12)
            .fold(Dialog::new("Archive", "Archive it?"), |d, i| {
                d.fact(Fact::labelled(
                    "blocked",
                    format!("reason {i}"),
                    Tone::Warning,
                ))
            })
            .choice("OK", Then::Nothing);
        let mut with_dialog = sample();
        with_dialog.dialog = Some(tall);
        for (what, state) in [("menu", menu_state("/")), ("dialog", with_dialog)] {
            let slug = state.selected_order().unwrap().order.slug.clone();
            let buf = render(60, 16, &state, false);
            let body = shell(buf.area, &state).body;
            assert!(body.height >= 1, "{what}: no body row");
            let shown: Vec<String> = (body.y..body.bottom()).map(|y| row(&buf, y)).collect();
            assert!(
                shown.iter().any(|r| r.contains(&slug)),
                "{what}: {slug} not in {shown:?}"
            );
        }
    }

    #[test]
    fn the_menu_lists_eight_commands_under_the_input_box() {
        let state = menu_state("/");
        let buf = render(80, 24, &state, false);
        let dock = shell(buf.area, &state).dock;
        // Box, 8 rows, the `↓ n more` row, then the status line.
        assert_eq!(dock.middle.height, 3 + 9);
        let first = dock.middle.y + 3;
        let rows: Vec<String> = (first..first + 9).map(|y| row(&buf, y)).collect();
        // o7 is delivered: what applies first, in registry order.
        assert!(
            rows[0].starts_with(" \u{276f} /start        Start a revision of tk-denoise"),
            "{}",
            rows[0]
        );
        assert!(
            rows[1].starts_with("   /paid         Record a payment for tk-denoise"),
            "{}",
            rows[1]
        );
        assert_eq!(
            col_of(&buf, first, "Start a"),
            17,
            "descriptions at column 17"
        );
        let more = crate::commands::ALL.len() - 8;
        assert_eq!(rows[8].trim(), format!("\u{2193} {more} more"));
        assert!(
            row(&buf, 23).contains("\u{25b8}\u{25b8}"),
            "status line kept"
        );
        // The highlighted name is bold accent, its description text; the
        // rest muted names and dim descriptions.
        let t = Theme::DARK;
        let (name, desc) = (&buf[(4, first)], &buf[(17, first)]);
        assert_eq!(name.fg, t.accent);
        assert!(name.modifier.contains(Modifier::BOLD));
        assert_eq!(desc.fg, t.text);
        assert_eq!(buf[(4, first + 1)].fg, t.muted);
        assert_eq!(buf[(17, first + 1)].fg, t.dim);
        // Down to the commands that do not apply: dim, with the reason.
        // 14 commands apply to a delivered order; /score and /cancel are
        // the first two that do not.
        let state = UiState {
            menu_row: 15,
            ..menu_state("/")
        };
        let buf = render(120, 36, &state, false);
        let text = all(&buf);
        let line = text
            .lines()
            .find(|l| l.contains("/cancel"))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(
            line.contains(
                "Cancel tk-denoise, with a reason \u{b7} needs a queued or in-progress order"
            ),
            "{line}"
        );
        assert!(text.contains("\u{2191} 8 more  \u{2193} 6 more"), "{text}");
        let y = (0..36).find(|&y| row(&buf, y).contains("/cancel")).unwrap();
        // Highlighted but not applying: accent name, muted description.
        assert_eq!(buf[(4, y)].fg, t.accent);
        assert_eq!(buf[(17, y)].fg, t.muted);
    }

    #[test]
    fn typing_narrows_the_menu_and_bolds_the_matched_letters() {
        let state = menu_state("/ud");
        let buf = render(80, 24, &state, false);
        let y = shell(buf.area, &state).dock.middle.y + 3;
        assert!(
            row(&buf, y).starts_with(" \u{276f} /upload "),
            "{}",
            row(&buf, y)
        );
        let t = Theme::DARK;
        // `u` and `d` of the highlighted /upload are bold; so is the
        // rest, being highlighted. A row below shows the difference.
        assert!(buf[(4, y)].modifier.contains(Modifier::BOLD));
        let state = menu_state("/nothing-matches-this");
        let buf = render(80, 24, &state, false);
        let y = shell(buf.area, &state).dock.middle.y + 3;
        assert_eq!(
            row(&buf, y).trim(),
            "no command matches /nothing-matches-this"
        );
        assert_eq!(buf[(3, y)].fg, t.muted);
        // Every size keeps the status line and the header.
        for (w, h) in [(60, 16), (80, 24), (120, 36), (200, 50)] {
            let buf = render(w, h, &menu_state("/"), true);
            assert!(row(&buf, 0).contains("gig"));
            assert!(row(&buf, h - 1).contains("\u{25b8}\u{25b8}"), "{w}x{h}");
        }
    }

    fn with_dialog(d: crate::dialog::Dialog) -> UiState {
        UiState {
            dialog: Some(d),
            ..sample()
        }
    }

    #[test]
    fn a_dialog_docks_in_place_of_the_input_box() {
        let state = sample();
        let r = state.data.order(7).unwrap().clone();
        let state = with_dialog(crate::actions::paid_dialog(&r, "2026-09-29"));
        let buf = render(80, 24, &state, false);
        let dock = shell(buf.area, &state).dock;
        // Frame, title, target, fact, blank, question, 3 options, frame.
        assert_eq!(dock.middle.height, 10);
        let y = dock.middle.y;
        let t = Theme::DARK;
        assert_eq!(buf[(1, y)].symbol(), "\u{256d}");
        assert_eq!(buf[(1, y)].fg, t.accent);
        assert_eq!(buf[(78, y + 9)].symbol(), "\u{256f}");
        assert!(row(&buf, y + 1).starts_with(" \u{2502} Record payment"));
        assert_eq!(buf[(3, y + 1)].fg, t.accent);
        assert!(buf[(3, y + 1)].modifier.contains(Modifier::BOLD));
        assert!(
            row(&buf, y + 2).contains("tk-denoise  图像去噪"),
            "{}",
            row(&buf, y + 2)
        );
        assert!(
            row(&buf, y + 3).contains("0.01 CNY  paid today, 2026-09-29"),
            "{}",
            row(&buf, y + 3)
        );
        assert_eq!(row(&buf, y + 4).trim(), "\u{2502}                                                                            \u{2502}".trim());
        assert!(row(&buf, y + 5).contains("Record this payment?"));
        assert!(
            row(&buf, y + 6).starts_with(" \u{2502} \u{276f} 1. Yes"),
            "{}",
            row(&buf, y + 6)
        );
        assert_eq!(buf[(5, y + 6)].fg, t.accent);
        assert!(row(&buf, y + 7).starts_with(" \u{2502}   2. Change the amount or date"));
        assert_eq!(buf[(5, y + 7)].fg, t.text);
        // The footer sits right-aligned on the last option's row.
        let last = row(&buf, y + 8);
        assert!(last.starts_with(" \u{2502}   3. No"), "{last}");
        assert!(
            last.trim_end()
                .ends_with("esc cancel \u{b7} \u{2191}\u{2193} or 1-3 \u{2502}"),
            "{last}"
        );
        // No input box: its placeholder is gone; the status line stays.
        assert!(!all(&buf).contains(crate::dock::PLACEHOLDER));
        assert!(row(&buf, 23).contains("\u{25b8}\u{25b8}"));
        // The destructive dialog draws its frame and title in `unpaid`.
        let state = with_dialog(crate::actions::cancel_dialog(
            "tk-denoise",
            "x",
            "client left",
        ));
        let buf = render(80, 24, &state, false);
        let y = shell(buf.area, &state).dock.middle.y;
        assert_eq!(buf[(1, y)].fg, t.unpaid);
        assert_eq!(buf[(3, y + 1)].fg, t.unpaid);
    }

    #[test]
    fn a_long_dialog_gives_its_facts_way_and_never_passes_row_2() {
        use crate::dialog::{Dialog, Fact, Then, Tone};
        let mut d = Dialog::new("Archive preview", "Have the agent archive this order.")
            .target("tk-denoise", "图像去噪");
        for i in 0..20 {
            d = d.fact(Fact::labelled("dirty", format!("file {i}"), Tone::Text));
        }
        let d = d.choice("OK", Then::Nothing);
        for (w, h) in [(60, 16), (80, 24), (120, 36), (200, 50)] {
            let state = with_dialog(d.clone());
            let buf = render(w, h, &state, true);
            let dock = shell(buf.area, &state).dock;
            assert!(dock.middle.y >= 2, "{w}x{h}");
            let text = all(&buf);
            assert!(text.contains("1. OK"), "{w}x{h}: {text}");
            assert!(text.contains("Have the agent archive"), "{w}x{h}");
            let room = h - 5;
            if crate::dialog::height(&d, w) > room {
                assert!(text.contains("more"), "{w}x{h}: the cut facts are counted");
                assert!(text.contains("file 0"), "{w}x{h}: the first facts stay");
            } else {
                assert!(text.contains("file 19"), "{w}x{h}: every fact");
            }
            assert!(row(&buf, 0).contains("gig"));
        }
    }

    #[test]
    fn status_line_names_view_theme_refresh_and_mouse() {
        let now = Instant::now();
        let mut state = UiState {
            refreshed_at: now.checked_sub(Duration::from_secs(2)),
            theme_auto: true,
            ..UiState::default()
        };
        let buf = render_at(120, 36, &state, false, Theme::DARK, now);
        let status = row(&buf, 35);
        assert!(
            status.starts_with("   ? for shortcuts   \u{25b8}\u{25b8} orders \u{b7} tab to switch"),
            "{status}"
        );
        assert!(
            status.ends_with("gig-dark (auto) \u{b7} refreshed 2s ago   "),
            "{status}"
        );
        assert_eq!(buf[(3, 35)].fg, Theme::DARK.key);
        assert_eq!(buf[(5, 35)].fg, Theme::DARK.dim);
        let arrows = col_of(&buf, 35, "\u{25b8}");
        assert_eq!(buf[(arrows, 35)].fg, Theme::DARK.accent);
        assert_eq!(buf[(arrows + 3, 35)].fg, Theme::DARK.muted);
        assert_eq!(buf[(col_of(&buf, 35, "gig-dark"), 35)].fg, Theme::DARK.dim);
        // Mouse off is said; a pinned theme has no `(auto)`.
        state.mouse_on = false;
        state.theme_auto = false;
        state.view = View::History;
        let status = row(&render_at(120, 36, &state, false, Theme::DARK, now), 35);
        assert!(status.contains("\u{25b8}\u{25b8} history"), "{status}");
        assert!(
            status.ends_with("gig-dark \u{b7} refreshed 2s ago \u{b7} mouse off   "),
            "{status}"
        );
        // Narrow: parts drop, the halves never meet, mouse off stays.
        for w in 60..=120 {
            let status = row(&render_at(w, 24, &state, false, Theme::DARK, now), 23);
            assert!(status.contains("\u{25b8}\u{25b8} history"), "{w}: {status}");
            assert!(status.contains("mouse off"), "{w}: {status}");
            assert!(
                status.contains("history  ") || status.contains("switch  "),
                "{w}: {status}"
            );
        }
        assert_eq!(crate::dock::ago(Duration::from_secs(59)), "59s ago");
        assert_eq!(crate::dock::ago(Duration::from_secs(61)), "1m ago");
        assert_eq!(crate::dock::ago(Duration::from_secs(7300)), "2h ago");
        let at = now;
        assert_eq!(
            crate::dock::next_status_change(at, at),
            at + Duration::from_secs(1)
        );
        assert_eq!(
            crate::dock::next_status_change(at, at + Duration::from_secs(90)),
            at + Duration::from_secs(120)
        );
    }

    /// Sample orders with a long Chinese title, a JOB.md status on the
    /// selected row, a package, a note and a scorecard.
    fn sample() -> UiState {
        use crate::data::tests::sample_snapshot;
        use crate::data::JobMd;
        let mut data = sample_snapshot("2026-09-29");
        for r in &mut data.orders {
            if r.order.id == 7 {
                r.order.title =
                    "图像去噪与超分辨率批处理工具开发及交付, 含批量脚本, 使用说明和演示视频".into();
                r.order.slug = "tk-denoise".into();
                r.job = JobMd::parse("## Status\n\n- 2026-09-20: 预览已发送, 等客户确认.\n");
                r.notes = crate::data::parse_notes("[2026-09-21T10:00:00Z] client paid half\n");
                r.scorecard = Some(gig_core::models::Scorecard {
                    order_id: 7,
                    decisions: Some(3),
                    repeat_questions: Some(0),
                    days_to_preview: None,
                    cleanups: Some(1),
                    check_rejections: None,
                    report_reworks: Some(0),
                    score: Some(4),
                    note: None,
                    created_at: "2026-09-22T00:00:00Z".into(),
                });
            }
        }
        UiState {
            data,
            selected: Some(7),
            ..UiState::default()
        }
    }

    fn line_of<'a>(text: &'a str, needle: &str) -> Option<(usize, &'a str)> {
        text.lines().enumerate().find(|(_, l)| l.contains(needle))
    }

    fn body_rows(buf: &Buffer, state: &UiState) -> Vec<String> {
        let body = shell(buf.area, state).body;
        (0..buf.area.height)
            .map(|y| span_text(buf, y, body.x..body.right()))
            .collect()
    }

    #[test]
    fn orders_rows_groups_and_the_selected_tree() {
        let state = sample();
        for (w, h, icons) in [
            (80, 24, false),
            (80, 24, true),
            (120, 36, true),
            (200, 50, true),
        ] {
            let buf = render(w, h, &state, icons);
            let body = shell(buf.area, &state).body;
            let list = body_rows(&buf, &state);
            let find = |needle: &str| list.iter().position(|l| l.contains(needle));
            // The selected row: `❯`, chip, price; days in their column from
            // Medium on, else on the `Next` line.
            let y = find("tk-denoise").expect("selected row");
            let row7 = &list[y];
            assert!(row7.starts_with("\u{276f} "), "{w}x{h}: {row7:?}");
            assert!(
                row7.contains("delivered") && row7.contains("0.01"),
                "{row7:?}"
            );
            let next = &list[y + 1];
            assert!(
                next.contains("\u{2514}  Next     await client confirmation"),
                "{next:?}"
            );
            assert_eq!(row7.contains("59d"), w >= 100, "{w}: {row7:?}");
            assert_eq!(next.contains("\u{b7} 59d"), w < 100, "{w}: {next:?}");
            assert!(next.trim_end().ends_with("p paid  n note"), "{next:?}");
            assert!(
                list[y + 2].contains("Latest   09-20  预览已发送"),
                "{:?}",
                list[y + 2]
            );
            // The tree starts under the slug's first cell.
            let slug_x = crate::text::width(&row7[..row7.find("tk-denoise").unwrap()]);
            let branch_x = crate::text::width(&next[..next.find('\u{2514}').unwrap()]);
            assert_eq!(slug_x, branch_x, "{w}x{h}");
            // Groups in the spec order, a blank row between them.
            if h >= 36 {
                let owed = find("\u{25cf} Owed  3 \u{b7} 0.03 CNY").expect("owed heading");
                let warranty = find("\u{25cf} In warranty  2").unwrap();
                let progress = find("\u{25cf} In progress  1").unwrap();
                let queued = find("\u{25cf} Queued  2").unwrap();
                assert!(owed < y && y < warranty && warranty < progress && progress < queued);
                assert!(list[warranty - 1].trim().is_empty());
                assert!(!list
                    .iter()
                    .any(|l| l.contains(" o8 ") || l.contains(" o9 ")));
                let dot = &buf[(body.x, owed as u16)];
                assert_eq!(dot.fg, Theme::DARK.unpaid, "the dot in the group's hue");
                assert_eq!(buf[(body.x, progress as u16)].fg, Theme::DARK.active);
                let label = &buf[(body.x + 2, owed as u16)];
                assert!(label.modifier.contains(Modifier::BOLD));
            }
            // Styles: marker bold accent, band across the list on every
            // line of the row and its tree, bold slug, tinted chip,
            // overdue days bold `unpaid`.
            let yy = y as u16;
            let at = |line: usize, needle: &str| {
                let l = &list[line];
                body.x + crate::text::width(&l[..l.find(needle).unwrap()]) as u16
            };
            let marker = &buf[(body.x, yy)];
            assert_eq!(marker.fg, Theme::DARK.accent);
            assert!(marker.modifier.contains(Modifier::BOLD));
            let slug = &buf[(at(y, "tk-denoise"), yy)];
            assert_eq!(slug.bg, Theme::DARK.sel);
            assert!(slug.modifier.contains(Modifier::BOLD));
            for dy in 0..3 {
                assert_eq!(buf[(body.right() - 1, yy + dy)].bg, Theme::DARK.sel, "{dy}");
            }
            assert_ne!(buf[(body.right() - 1, yy + 3)].bg, Theme::DARK.sel);
            let chip = &buf[(at(y, "delivered"), yy)];
            assert_eq!((chip.fg, chip.bg), Theme::DARK.chip(OrderStatus::Delivered));
            let (dl, dn) = if w >= 100 { (y, "59d") } else { (y + 1, "59d") };
            let days = &buf[(at(dl, dn), dl as u16)];
            assert_eq!(days.fg, Theme::DARK.unpaid);
            assert!(days.modifier.contains(Modifier::BOLD));
            let (y6, l6) = list
                .iter()
                .enumerate()
                .find(|(_, l)| l.contains(" o6 "))
                .unwrap();
            let x6 = body.x + crate::text::width(&l6[..l6.find("o6").unwrap()]) as u16;
            assert!(!buf[(x6, y6 as u16)].modifier.contains(Modifier::BOLD));
            assert_ne!(buf[(x6, y6 as u16)].bg, Theme::DARK.sel);
        }
    }

    fn long_titles() -> UiState {
        let mut state = sample();
        for r in &mut state.data.orders {
            r.order.title = format!(
                "{} 号订单: 图像去噪与超分辨率批处理工具开发及交付",
                r.order.id
            );
        }
        state
    }

    #[test]
    fn rows_at_80x24_show_18_cells_of_title() {
        let state = long_titles();
        for icons in [true, false] {
            let buf = render(80, 24, &state, icons);
            let list = body_rows(&buf, &state);
            let mut seen = 0;
            for r in state.order_list() {
                let slug = format!(" {} ", r.order.slug);
                let Some(l) = list.iter().find(|l| l.contains(&slug)) else {
                    continue;
                };
                let start = l.find(&format!("{} 号订单", r.order.id)).expect("title");
                let shown = l[start..].trim_end();
                assert!(crate::text::width(shown) >= 18, "{icons}: {l:?}");
                assert!(shown.ends_with('\u{2026}'), "{l:?}");
                seen += 1;
            }
            assert!(seen >= 3, "{seen} rows on screen");
        }
    }

    #[test]
    fn chinese_titles_are_cut_by_width() {
        let state = sample();
        for (w, h, title) in [(80, 24, 20), (120, 36, 51)] {
            let buf = render(w, h, &state, true);
            let list = body_rows(&buf, &state);
            let l = list.iter().find(|l| l.contains("tk-denoise")).unwrap();
            let shown = &l[l.find("图像去噪").expect("title shown")..];
            assert!(shown.contains('\u{2026}'), "cut with an ellipsis: {l}");
            let cells = crate::text::width(shown.trim_end());
            assert!(
                cells <= title && cells >= title - 1,
                "{w}: {shown:?} in {title} cells"
            );
        }
        // Wide has room for the whole title and the next action after it.
        let list = body_rows(&render(200, 50, &state, true), &state);
        let l = list.iter().find(|l| l.contains("tk-denoise")).unwrap();
        assert!(l.contains("使用说明和演示视频  "), "{l}");
        assert!(l.trim_end().ends_with("  await client confirmation"), "{l}");
    }

    #[test]
    fn the_expansion_holds_at_most_5_lines() {
        let mut state = rich();
        for r in &mut state.data.orders {
            if r.order.id == 7 {
                let p = r.packages[0].clone();
                r.packages = (0..3)
                    .map(|i| gig_core::models::Package {
                        id: i,
                        package_id: format!("p{i}"),
                        created_at: format!("2026-08-2{i}T10:00:00Z"),
                        ..p.clone()
                    })
                    .collect();
            }
        }
        for (w, h) in [(80, 24), (120, 36), (200, 50)] {
            let buf = render(w, h, &state, true);
            let body = shell(buf.area, &state).body;
            let list = body_rows(&buf, &state);
            let y = list.iter().position(|l| l.contains("tk-denoise")).unwrap();
            let banded = (y..list.len())
                .take_while(|&k| buf[(body.right() - 1, k as u16)].bg == Theme::DARK.sel)
                .count();
            assert_eq!(banded, 1 + 5, "{w}x{h}: the row and 5 tree lines");
            let tree = &list[y + 1..y + 6];
            let labels: Vec<&str> = tree
                .iter()
                .map(|l| {
                    l.trim_start()
                        .trim_start_matches('\u{2514}')
                        .split_whitespace()
                        .next()
                        .unwrap()
                })
                .collect();
            assert_eq!(
                labels,
                ["Next", "Package", "Package", "Latest", "Client"],
                "{w}"
            );
            // The two newest packages; links underlined `accent`.
            assert!(
                tree[1].contains("full \u{b7} sent \u{b7} oss 08-26"),
                "{:?}",
                tree[1]
            );
            let lx =
                body.x + crate::text::width(&tree[1][..tree[1].find("go.jczhang").unwrap()]) as u16;
            let link = &buf[(lx, (y + 2) as u16)];
            assert_eq!(link.fg, Theme::DARK.accent);
            assert!(link.modifier.contains(Modifier::UNDERLINED));
            assert!(tree[4].contains("1 open question"), "{:?}", tree[4]);
        }
    }

    #[test]
    fn tiles_show_from_80x24_and_collapse_at_79_columns_or_23_rows() {
        let mut state = sample();
        state.data.money.outstanding = crate::data::money::Amount {
            gross: 260_000,
            take_home: 156_000,
        };
        let buf = render(80, 24, &state, true);
        let top = row(&buf, 0);
        assert_eq!(
            top.trim_end(),
            " \u{2736} gig  orders",
            "the header leaves the money to the tiles"
        );
        assert!(row(&buf, 2).contains("\u{f0d6} Owed"), "{}", row(&buf, 2));
        assert!(row(&buf, 2).contains("\u{f0d6} Received in Sep"));
        assert!(row(&buf, 2).contains("\u{f0d6} Received in 2026"));
        assert!(row(&buf, 3).contains("2,600 CNY"));
        // A narrow tile drops `take-home 1,560` whole rather than cut it.
        assert!(
            row(&buf, 4).starts_with("   3 orders  "),
            "{}",
            row(&buf, 4)
        );
        let wide = render(120, 36, &state, true);
        assert!(
            row(&wide, 4).contains("3 orders \u{b7} take-home 1,560"),
            "{}",
            row(&wide, 4)
        );
        // Fill `surface`, 2 cells padding, the owed value bold `unpaid`.
        assert_eq!(buf[(1, 2)].bg, Theme::DARK.surface);
        assert_eq!(buf[(24, 4)].bg, Theme::DARK.surface);
        assert_eq!(buf[(25, 3)].bg, Theme::DARK.bg, "2 cells between tiles");
        assert_eq!(col_of(&buf, 3, "2,600"), 3);
        assert_eq!(buf[(3, 3)].fg, Theme::DARK.unpaid);
        assert!(buf[(3, 3)].modifier.contains(Modifier::BOLD));
        assert!(
            row(&buf, 5).trim().is_empty(),
            "a blank row before the list"
        );
        assert!(row(&buf, 6).contains("Owed  3"), "{}", row(&buf, 6));
        // No icons: the words stay.
        let plain = render(80, 24, &state, false);
        assert!(row(&plain, 2).starts_with("   Owed"), "{}", row(&plain, 2));
        for (w, h) in [(79, 24), (80, 23), (60, 16)] {
            let buf = render(w, h, &state, true);
            assert!(!all(&buf).contains("Received in"), "{w}x{h}");
            assert!(row(&buf, 0).contains("owed 2,600"), "{w}x{h}");
            assert!(
                row(&buf, 2).contains("Owed  3"),
                "{w}x{h}: {}",
                row(&buf, 2)
            );
        }
    }

    // A tall dialog leaves the body few rows: the tiles fold into the
    // header rather than squeeze the list below the selected row.
    #[test]
    fn tiles_fold_when_the_dock_leaves_the_list_under_4_rows() {
        use crate::dialog::{Dialog, Fact, Then, Tone};
        let tall = |facts: usize| {
            let mut d = Dialog::new("Archive preview", "q").target("tk-denoise", "t");
            for i in 0..facts {
                d = d.fact(Fact::new(format!("fact {i}"), Tone::Text));
            }
            with_dialog(d.choice("OK", Then::Nothing))
        };
        // 2 + title + target + 5 facts + blank + question + OK = 12: the
        // body keeps 8 rows, tiles and 4 list rows.
        let state = tall(5);
        let buf = render(80, 24, &state, false);
        assert_eq!(shell(buf.area, &state).body.height, 8);
        assert!(row(&buf, 2).contains("Owed"), "{}", row(&buf, 2));
        assert!(all(&buf).contains("Received in"));
        // One fact more: the tiles fold, the header shows the money, and
        // the selected row is in the list.
        let state = tall(6);
        let buf = render(80, 24, &state, false);
        assert!(!all(&buf).contains("Received in"));
        assert!(row(&buf, 0).contains("owed"), "{}", row(&buf, 0));
        let body: String = (2..9).map(|y| row(&buf, y)).collect::<Vec<_>>().join("\n");
        assert!(body.contains("tk-denoise"), "{body}");
        // At 60x16 a dialog of 9 rows leaves 3: the selected row is one.
        let state = tall(2);
        let buf = render(60, 16, &state, false);
        assert_eq!(shell(buf.area, &state).body.height, 3);
        let body: String = (2..5).map(|y| row(&buf, y)).collect::<Vec<_>>().join("\n");
        assert!(body.contains("tk-denoise"), "{body}");
    }

    #[test]
    fn compact_rows_use_short_chip_words_and_no_type_icon() {
        let state = sample();
        for (w, h) in [(79, 24), (60, 16)] {
            let buf = render(w, h, &state, true);
            let list = body_rows(&buf, &state);
            let find = |slug: &str| {
                list.iter()
                    .find(|l| l.contains(&format!(" {slug} ")))
                    .unwrap_or_else(|| panic!("{w}x{h}: {slug}\n{}", list.join("\n")))
                    .clone()
            };
            let selected = list.iter().find(|l| l.contains("tk-denoise")).unwrap();
            assert!(
                selected.starts_with("\u{276f} tk-denoise"),
                "no type icon: {selected:?}"
            );
            assert!(selected.contains(" \u{f06a} owed "), "{selected:?}");
            assert!(!selected.contains("delivered"), "{selected:?}");
            assert!(find("o6").starts_with("  o6 "), "slug in column 3");
            if h >= 24 {
                assert!(find("o5").contains(" \u{f013} doing "));
                assert!(find("o3").contains(" \u{f132} paid "));
            }
            // Days go to the Next line, the title keeps the rest.
            let next = list.iter().find(|l| l.contains("Next")).unwrap();
            assert!(next.contains("\u{b7} 59d"), "{next:?}");
            for l in &list {
                assert!(crate::text::width(l) <= usize::from(w) - 2, "{l:?}");
            }
        }
    }

    #[test]
    fn recent_takes_the_rows_left_when_4_or_more() {
        let state = sample();
        // 17 list lines (Owed 3 + tree 2, In warranty 2, In progress 1,
        // Queued 2, headings, 3 blank rows) under the tiles: at 120xH the
        // list has H - 11 rows, so H - 28 are left.
        for h in 24..=40u16 {
            let buf = render(120, h, &state, true);
            let list = body_rows(&buf, &state);
            let free = i32::from(h) - 28;
            let at = list.iter().position(|l| l.starts_with("Recent"));
            assert_eq!(at.is_some(), free >= 4, "120x{h}");
            let Some(at) = at else { continue };
            assert!(list[at - 1].trim().is_empty(), "a blank row before Recent");
            let dock = shell(buf.area, &state).dock.activity.y;
            let items = (at + 1..usize::from(dock))
                .filter(|&k| list[k].starts_with('\u{25cf}'))
                .count();
            assert_eq!(items as i32, free - 2, "120x{h}: one item per row left");
            let first = &list[at + 1];
            assert!(first.starts_with("\u{25cf} 09-28  o6"), "{first:?}");
            assert_eq!(buf[(1, at as u16 + 1)].fg, Theme::DARK.dim);
            assert!(buf[(1, at as u16)].modifier.contains(Modifier::BOLD));
        }
    }

    #[test]
    fn a_quote_draft_is_the_last_group() {
        let mut state = sample();
        state.data.drafts.push(gig_core::models::Draft {
            material_path: Some("/mnt/m/ocr".into()),
            title: Some("发票识别".into()),
            ..crate::data::tests::draft(31, "dr-ocr", "2026-09-19T00:00:00Z")
        });
        state
            .data
            .last_notes_line
            .insert(31, "- 2026-09-20: 报价 800, 等客户回复".into());
        let buf = render(120, 40, &state, true);
        let list = body_rows(&buf, &state);
        let head = list
            .iter()
            .position(|l| l.starts_with("\u{25cf} Quote drafts  1"))
            .unwrap();
        assert!(
            list[head].trim_end().ends_with("Quote drafts  1"),
            "no money total"
        );
        assert_eq!(buf[(1, head as u16)].fg, Theme::DARK.archived);
        let r = &list[head + 1];
        assert!(r.contains("\u{f040} dr-ocr"), "{r}");
        assert!(
            r.contains("\u{f040} draft") && r.contains("10d") && r.contains("发票识别"),
            "{r}"
        );
        let x = crate::text::width(&r[..r.find("\u{f040} draft").unwrap()]) as u16 + 1;
        let chip = &buf[(x, head as u16 + 1)];
        assert_eq!((chip.fg, chip.bg), Theme::DARK.chip(OrderStatus::Archived));
        // Selected: the material path, the last NOTES.md line, its keys.
        state.selected_draft = Some(31);
        let list = body_rows(&render(120, 40, &state, true), &state);
        let y = list.iter().position(|l| l.contains("dr-ocr")).unwrap();
        assert!(list[y].starts_with("\u{276f} "), "{:?}", list[y]);
        assert!(
            list[y + 1].contains("Material /mnt/m/ocr"),
            "{:?}",
            list[y + 1]
        );
        assert!(list[y + 1]
            .trim_end()
            .ends_with("P promote  enter NOTES.md"));
        assert!(
            list[y + 2].contains("Notes    09-20  报价 800, 等客户回复"),
            "{:?}",
            list[y + 2]
        );
        assert!(
            !list.iter().any(|l| l.contains("\u{2514}  Next")),
            "the order is not expanded"
        );
    }

    #[test]
    fn no_icons_moves_the_slug_two_cells_left() {
        let state = sample();
        let col = |icons| {
            let buf = render(80, 24, &state, icons);
            let text = all(&buf);
            let l = text
                .lines()
                .find(|l| l.contains(" o6 "))
                .unwrap()
                .to_string();
            crate::text::width(&l[..l.find("o6").unwrap()])
        };
        assert_eq!(col(true), col(false) + 2);
        assert_eq!(col(true), 5);
    }

    /// `sample()` with a sent package, a client question and a long
    /// requirement change on the selected order.
    fn rich() -> UiState {
        let mut state = sample();
        for r in &mut state.data.orders {
            if r.order.id == 7 {
                r.order.platform = Some("xianyu".into());
                r.order.price_minor = Some(80000);
                r.job = crate::data::JobMd::parse(
                    "## Status\n\n- 2026-09-20: 预览已发送, 等客户确认.\n\n## Client questions\n\n- 2026-09-21: 输出 PNG 还是 TIFF?\n",
                );
                r.requirement_changes = vec![gig_core::models::RequirementChange {
                    id: 1,
                    order_id: 7,
                    description: "JC要求把模型优化的验证方案改为客户现有代码重跑方案, 每6条文件排序光谱划为一个伪小鼠, 按伪小鼠做5折分层交叉验证".into(),
                    price_delta_minor: 0,
                    created_at: "2026-08-21T10:00:00Z".into(),
                }];
                r.packages = vec![gig_core::models::Package {
                    id: 1,
                    order_id: 7,
                    package_id: "ftir-polymer-analysis-delivery-2026-08-26".into(),
                    kind: gig_core::models::PackageKind::Full,
                    dir: String::new(),
                    manifest_path: String::new(),
                    zip_path: String::new(),
                    zip_sha256: None,
                    file_count: Some(3),
                    status: gig_core::models::PackageStatus::Sent,
                    checked_at: None,
                    sent_at: Some("2026-08-26T10:00:00Z".into()),
                    channel: Some(gig_core::models::Channel::Oss),
                    uploader: None,
                    remote_url: None,
                    short_url: Some("https://go.jczhang.cc/0a1b2c3d".into()),
                    expires_at: None,
                    created_at: "2026-08-26T10:00:00Z".into(),
                    updated_at: "2026-08-26T10:00:00Z".into(),
                }];
            }
        }
        state
    }

    #[test]
    fn detail_sections_are_drawn() {
        let state = UiState {
            detail_open: true,
            ..rich()
        };
        let buf = render(200, 50, &state, true);
        let body = shell(buf.area, &state).body;
        let rows: Vec<String> = (0..50)
            .map(|y| {
                span_text(&buf, y, body.x..body.right())
                    .trim_end()
                    .to_string()
            })
            .collect();
        let text = rows.join("\n");
        if std::env::var_os("GIG_PRINT").is_some() {
            println!("{}", all(&buf));
        }
        // Header row names the slug; the body starts with the title.
        assert!(row(&buf, 0).contains("tk-denoise"), "{}", row(&buf, 0));
        assert!(rows[2].starts_with("图像去噪"), "{text}");
        for s in [
            "\u{f06a} delivered   tool \u{b7} xianyu \u{b7} 800 CNY \u{b7} cut 60% \u{b7} take-home 480",
            "Next",
            "\u{2514}  await client confirmation \u{b7} 59d",
            "Client packages  1",
            "\u{2514}  \u{f1c6} ftir-polymer-analysis-delivery-2026-08-26  full \u{b7} sent \u{b7} oss 08-26 \u{b7} 3 files",
            "   \u{f0c1} go.jczhang.cc/0a1b2c3d",
            "Latest status  1",
            "\u{2514}  09-20  预览已发送, 等客户确认.",
            "Client questions  1",
            "\u{2514}  09-21  输出 PNG 还是 TIFF?",
            "Requirement changes  1",
            "Notes  1",
            "\u{2514}  09-21  client paid half",
            "Scorecard",
            "\u{2514}  score 4/5 \u{b7} 3 decisions \u{b7} 0 repeat questions \u{b7} 1 cleanup",
            "no artifacts",
        ] {
            assert!(text.contains(s), "{s:?}\n{text}");
        }
        let next = rows
            .iter()
            .find(|l| l.contains("await client confirmation"))
            .unwrap();
        assert!(next.ends_with("p paid  y copy link  n note"), "{next:?}");
        // Headings bold, the link underlined accent, overdue days bold
        // unpaid, the chip in its colours.
        let (hy, _) = rows
            .iter()
            .enumerate()
            .find(|(_, l)| l.starts_with("Client packages"))
            .unwrap();
        assert!(buf[(body.x, hy as u16)].modifier.contains(Modifier::BOLD));
        let at = |needle: &str| {
            let (y, l) = rows
                .iter()
                .enumerate()
                .find(|(_, l)| l.contains(needle))
                .unwrap();
            let x = body.x + crate::text::width(&l[..l.find(needle).unwrap()]) as u16;
            (x, y as u16)
        };
        let (lx, ly) = at("go.jczhang");
        assert_eq!(buf[(lx, ly)].fg, Theme::DARK.accent);
        assert!(buf[(lx, ly)].modifier.contains(Modifier::UNDERLINED));
        let (dx, dy) = at("59d");
        assert_eq!(buf[(dx, dy)].fg, Theme::DARK.unpaid);
        assert!(buf[(dx, dy)].modifier.contains(Modifier::BOLD));
        let (cx, cy) = at("delivered");
        let c = &buf[(cx, cy)];
        assert_eq!((c.fg, c.bg), Theme::DARK.chip(OrderStatus::Delivered));
        // The first item has the focus: `▌` in the margin, the row banded.
        let (_, py) = at("ftir-polymer-analysis-delivery");
        assert_eq!(buf[(0, py)].symbol(), "\u{258c}");
        assert_eq!(buf[(0, py)].fg, Theme::DARK.accent);
        assert_eq!(buf[(100, py)].bg, Theme::DARK.sel);
        assert_ne!(
            buf[(100, ly)].bg,
            Theme::DARK.sel,
            "the link is not focused"
        );
        // The empty sections are named once, together.
        let state = UiState {
            detail_open: true,
            ..sample()
        };
        let text = all(&render(200, 50, &state, true));
        assert!(
            text.contains("no packages \u{b7} no artifacts \u{b7} no client questions \u{b7} no requirement changes"),
            "{text}"
        );
        assert!(!text.contains("(none)"));
    }

    #[test]
    fn detail_scrolls_and_follows_the_focus() {
        let mut state = UiState {
            detail_open: true,
            ..rich()
        };
        // Long notes, so it overflows 24 rows, and a second package with a
        // link, so there are three items.
        for r in &mut state.data.orders {
            if r.order.id == 7 {
                r.notes = crate::data::parse_notes(
                    &(1..=5)
                        .map(|i| {
                            format!("[2026-09-2{i}T10:00:00Z] note number {i} with some words\n")
                        })
                        .collect::<String>(),
                );
                let mut older = r.packages[0].clone();
                older.package_id = "tk-denoise-preview-2026-08-01".into();
                older.created_at = "2026-08-01T10:00:00Z".into();
                older.short_url = Some("https://go.jczhang.cc/0ld0ld00".into());
                r.packages.push(older);
            }
        }
        let press = |s: &mut UiState, code| {
            s.handle_key(crossterm::event::KeyEvent::new(
                code,
                crossterm::event::KeyModifiers::NONE,
            ))
        };
        let text = all(&render(80, 24, &state, false));
        assert!(text.contains("\u{2193} "), "{text}");
        assert!(!text.contains("Scorecard"), "{text}");
        let mut seen = String::new();
        for _ in 0..5 {
            press(&mut state, crossterm::event::KeyCode::PageDown);
            seen.push_str(&all(&render(80, 24, &state, false)));
        }
        for s in [
            "Notes",
            "note number 5",
            "Scorecard",
            "score 4",
            "\u{2191} ",
        ] {
            assert!(seen.contains(s), "{s}: {seen}");
        }
        // The arrows move the focus and scroll it into view.
        press(&mut state, crossterm::event::KeyCode::Home);
        assert_eq!(state.detail.offset.get(), 0);
        for _ in 0..3 {
            press(&mut state, crossterm::event::KeyCode::Down);
        }
        assert_eq!(state.detail.focus, 3, "two packages and their links");
        let buf = render(60, 16, &state, false);
        let text = all(&buf);
        let (y, l) = line_of(&text, "0ld0ld00").expect("the focused link in view");
        assert_eq!(buf[(0, y as u16)].symbol(), "\u{258c}", "{l}");
        assert!(state.detail.offset.get() > 0);
        // Continuation rows keep the entry's indent.
        let narrow = all(&render(40, 40, &state, false));
        for l in narrow.lines() {
            assert!(!l.starts_with(" report"), "{l}");
        }
        // Esc leaves; another order opens at the top with the first item.
        // (40 columns showed the size notice, behind which keys do nothing.)
        render(60, 16, &state, false);
        press(&mut state, crossterm::event::KeyCode::Esc);
        press(&mut state, crossterm::event::KeyCode::Down);
        press(&mut state, crossterm::event::KeyCode::Enter);
        assert_eq!((state.detail.offset.get(), state.detail.focus), (0, 0));
    }

    #[test]
    fn a_quote_draft_detail_shows_its_notes() {
        let mut state = sample();
        state.data.drafts.push(crate::data::tests::draft(
            41,
            "pcb-defect-yolo",
            "2026-09-20T00:00:00Z",
        ));
        state.data.draft_notes.insert(
            41,
            "# pcb-defect-yolo\n\nmaterial: /mnt/pcb\n- 2026-09-25: 客户要 mAP@0.5 不低于 0.9\n"
                .into(),
        );
        state.selected_draft = Some(41);
        state.detail_open = true;
        let text = all(&render(120, 36, &state, true));
        for s in [
            "Draft 41",
            "\u{f040} draft",
            "9d old",
            "P promote",
            "NOTES.md  4",
            "\u{2514}  # pcb-defect-yolo",
            "material: /mnt/pcb",
            "客户要 mAP@0.5 不低于 0.9",
        ] {
            assert!(text.contains(s), "{s:?}\n{text}");
        }
        assert!(row(&render(120, 36, &state, true), 0).contains("pcb-defect-yolo"));
    }

    #[test]
    fn a_new_orders_detail_lists_its_files_until_left() {
        let mut state = sample();
        state.show_created(crate::actions::Created {
            order_id: 6,
            slug: "o6".into(),
            files: vec![".gig/JOB.md".into(), "AGENTS.md".into()],
            warnings: vec!["templates missing README.md.j2".into()],
        });
        assert!(state.detail_open);
        let text = all(&render(120, 36, &state, true));
        for s in [
            "Created files  2",
            "\u{2514}  .gig/JOB.md",
            "   AGENTS.md",
            "warning  templates missing README.md.j2",
        ] {
            assert!(text.contains(s), "{s:?}\n{text}");
        }
        state.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        state.open_detail();
        assert!(!all(&render(120, 36, &state, true)).contains("Created files"));
    }

    #[test]
    fn light_theme_band_marker_and_status_colours() {
        let mut state = sample();
        let buf = render_with(120, 36, &state, false, Theme::LIGHT);
        let text = all(&buf);
        let (y, row7) = line_of(&text, "tk-denoise").unwrap();
        let y = y as u16;
        assert!(row7.starts_with(" \u{276f} "), "selection marker: {row7}");
        assert_eq!(buf[(1, y)].fg, Theme::LIGHT.accent);
        let x = crate::text::width(&row7[..row7.find("tk-denoise").unwrap()]) as u16;
        assert_eq!(buf[(x, y)].bg, Theme::LIGHT.sel);
        let chip_x = crate::text::width(&row7[..row7.find("delivered").unwrap()]) as u16;
        let chip = &buf[(chip_x, y)];
        assert_eq!(
            (chip.fg, chip.bg),
            Theme::LIGHT.chip(OrderStatus::Delivered)
        );
        // The tree under it: on the band, `└` dim, labels muted.
        let below = text.lines().nth(usize::from(y) + 1).unwrap();
        let bx = crate::text::width(&below[..below.find('\u{2514}').unwrap()]) as u16;
        assert_eq!(buf[(bx, y + 1)].fg, Theme::LIGHT.dim);
        assert_eq!(buf[(bx, y + 1)].bg, Theme::LIGHT.sel);
        assert_eq!(buf[(bx + 3, y + 1)].fg, Theme::LIGHT.muted);
        // Paid in warranty has the warranty chip; paid with the warranty
        // over waits for the archive and has the archived one.
        let mut paid = 0;
        for r in &state.data.orders {
            if r.order.status == OrderStatus::Paid {
                paid += 1;
                let (py, l) = line_of(&text, &format!(" {} ", r.order.slug)).unwrap();
                let px = crate::text::width(&l[..l.find("paid").unwrap()]) as u16;
                let want = if r.next_action == "archive" {
                    Theme::LIGHT.chip(OrderStatus::Archived)
                } else {
                    Theme::LIGHT.chip(OrderStatus::Paid)
                };
                let c = &buf[(px, py as u16)];
                assert_eq!((c.fg, c.bg), want, "{}", r.order.slug);
            }
        }
        assert_eq!(paid, 2, "one in warranty, one to archive");
        state.view = View::History;
        let buf = render_with(120, 36, &state, true, Theme::LIGHT);
        let text = all(&buf);
        assert!(text.contains("10-10") && text.contains("4/5"), "{text}");
        // Archived and cancelled rows carry the archived chip.
        let (ay, l) = line_of(&text, " o8 ").unwrap();
        let ax = crate::text::width(&l[..l.find("archived").unwrap()]) as u16;
        let c = &buf[(ax, ay as u16)];
        assert_eq!((c.fg, c.bg), Theme::LIGHT.chip(OrderStatus::Archived));
        // Empty cells are dim dots, never `-`.
        let (_, l2) = line_of(&text, " o2 ").unwrap();
        assert!(l2.contains('\u{b7}') && !l2.contains(" - "), "{l2}");
    }

    #[test]
    fn no_color_chips_are_bracketed_words() {
        let state = sample();
        let theme = Theme::DARK.for_mode(crate::theme::ColorMode::NoColor);
        let buf = render_with(120, 36, &state, false, theme);
        let text = all(&buf);
        let (_, l) = line_of(&text, "tk-denoise").unwrap();
        assert!(l.contains("[delivered]"), "{l}");
        assert!(l.starts_with(" \u{276f} "), "{l}");
        assert!(text.contains("\u{25cf} Owed"), "group dots stay");
    }

    /// Money with the months of mockup 17.3: Apr to Jul paid, Sep (the
    /// current month) zero.
    fn money_state() -> UiState {
        let mut state = sample();
        state.view = View::Money;
        state.data.money = crate::data::money::Money::default();
        state.data.money.by_month = crate::data::money::last_months("2026-09-29", 12)
            .into_iter()
            .map(|label| {
                let gross = match label.as_str() {
                    "2026-04" => 1_000_000,
                    "2026-05" => 310_000,
                    "2026-06" => 1_285_000,
                    "2026-07" => 360_000,
                    _ => 0,
                };
                crate::data::money::Month {
                    label,
                    amount: crate::data::money::Amount {
                        gross,
                        take_home: gross * 6 / 10,
                    },
                    order_ids: Vec::new(),
                }
            })
            .collect();
        state.data.money.outstanding.gross = 160_000;
        state.data.money.outstanding.take_home = 96_000;
        state.data.money.year.gross = 2_955_000;
        state.data.money.year.take_home = 1_773_000;
        for (id, days) in [(7, 34), (6, 0)] {
            state.data.money.owed.push(crate::data::money::Owed {
                order_id: id,
                slug: format!("o{id}"),
                price_minor: Some(80_000),
                currency: "CNY".into(),
                days: Some(days),
            });
        }
        state
    }

    #[test]
    fn money_lists_confirmed_orders_awaiting_payout_apart_from_received() {
        let mut state = money_state();
        state.data.money.awaiting_orders = 2;
        state.data.money.awaiting.gross = 150_000;
        state.data.money.awaiting.take_home = 90_000;
        let buf = render(120, 36, &state, true);
        let rows: Vec<String> = (0..36)
            .map(|y| row(&buf, y).trim_end().to_string())
            .collect();
        let line = rows
            .iter()
            .find(|r| r.contains("Confirmed, awaiting platform payout"))
            .expect("awaiting line");
        assert!(
            line.contains("1,500") && line.contains("take-home 900"),
            "{line}"
        );
        // The received tiles are not touched.
        assert!(rows[3].contains("29,550 CNY"));
    }

    #[test]
    fn money_keeps_the_awaiting_line_where_one_row_can_be_found() {
        for (w, h) in [(60, 16), (80, 24), (120, 36)] {
            let mut state = money_state();
            state.data.money.awaiting_orders = 2;
            state.data.money.awaiting.gross = 150_000;
            state.data.money.awaiting.take_home = 90_000;
            let buf = render(w, h, &state, true);
            let text = all(&buf);
            assert!(
                text.contains("awaiting platform payout"),
                "{w}x{h}: awaiting line\n{text}"
            );
            assert!(
                text.contains("\u{276f} o7"),
                "{w}x{h}: selected row\n{text}"
            );
        }
    }

    #[test]
    fn money_matches_mockup_17_3() {
        let state = money_state();
        let buf = render(120, 36, &state, true);
        let rows: Vec<String> = (0..36)
            .map(|y| row(&buf, y).trim_end().to_string())
            .collect();
        if std::env::var_os("GIG_PRINT").is_some() {
            println!("{}", rows.join("\n"));
        }
        // The tiles of Orders (section 8) on `surface`.
        assert_eq!(rows[2], "   \u{f0d6} Owed                                  \u{f0d6} Received in Sep                       \u{f0d6} Received in 2026");
        assert_eq!(rows[3], "   1,600 CNY                               0 CNY                                   29,550 CNY");
        assert_eq!(rows[4], "   2 orders \u{b7} take-home 960                take-home 0                             take-home 17,730 \u{b7} 4 months");
        assert_eq!(buf[(1, 2)].bg, Theme::DARK.surface);
        assert_eq!(rows[6], " Received per month                                                                         Oct 2025 - Sep 2026  \u{b7}  CNY");
        assert_eq!(rows[8], format!("{}12.9k", " ".repeat(75)));
        assert_eq!(
            rows[10],
            format!(
                "{}10.0k{}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}",
                " ".repeat(57),
                " ".repeat(13)
            )
        );
        let baseline: String = (0..12)
            .map(|m| {
                let mid = if (6..10).contains(&m) {
                    "\u{2500}"
                } else {
                    "\u{2508}"
                };
                format!("\u{2500}\u{2500}{}\u{2500}\u{2500}", mid.repeat(5))
            })
            .collect();
        assert_eq!(rows[19], format!(" {baseline}"));
        assert_eq!(rows[20], "    Oct      Nov      Dec      Jan      Feb      Mar      Apr      May      Jun      Jul      Aug      Sep");
        assert_eq!(rows[21], "    2025                       2026");
        // The outstanding table, without the type glyph; the selected row
        // has `❯` and the band.
        assert_eq!(rows[23], " Outstanding  2             1,600");
        assert_eq!(rows[24], "   order                      CNY  since  title");
        assert!(
            rows[25].starts_with(" \u{276f} o7                         800    34d  "),
            "{:?}",
            rows[25]
        );
        assert_eq!(buf[(1, 25)].fg, Theme::DARK.accent);
        assert_eq!(buf[(60, 25)].bg, Theme::DARK.sel);
        assert!(rows[26].starts_with("   o6 "), "{:?}", rows[26]);
        // Colours: current month's zero footprint in bar_now, past bars in
        // bar, labels not in the bar colour, owed value bold unpaid.
        assert_eq!(buf[(104, 19)].fg, Theme::DARK.bar_now);
        assert_eq!(buf[(3, 19)].fg, Theme::DARK.dim);
        assert_eq!(buf[(1, 19)].fg, Theme::DARK.border);
        assert_eq!(buf[(76, 9)].fg, Theme::DARK.bar);
        assert_eq!(buf[(76, 8)].fg, Theme::DARK.text);
        assert_eq!(buf[(3, 3)].fg, Theme::DARK.unpaid);
        assert!(buf[(3, 3)].modifier.contains(Modifier::BOLD));
        let sep = &buf[(103, 20)];
        assert!(
            sep.modifier.contains(Modifier::BOLD),
            "current month label bold"
        );
    }

    #[test]
    fn money_chart_rows_and_months_at_every_size() {
        let state = money_state();
        // 80x24 gives the dock's rows back from the plot (views/money.rs).
        for (w, h, plot) in [(80, 24, 2u16), (80, 30, 6), (120, 36, 10), (200, 50, 10)] {
            let buf = render(w, h, &state, true);
            let rows: Vec<String> = (0..h).map(|y| row(&buf, y)).collect();
            let months = rows.iter().position(|r| r.contains("Nov")).unwrap();
            for m in [
                "Oct", "Nov", "Dec", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep",
            ] {
                assert!(rows[months].contains(m), "{w}x{h}: {m}");
            }
            // Chart: label row, plot rows, baseline, months, years.
            let heading = rows
                .iter()
                .position(|r| r.contains("Received per month"))
                .unwrap();
            let first = heading + 2;
            let baseline = months - 1;
            assert_eq!(baseline - first, usize::from(plot) + 1, "{w}x{h}");
            assert_eq!(months + 1 - first + 1, usize::from(plot) + 4);
            assert!(rows[baseline].contains('\u{2508}') && rows[baseline].contains('\u{2500}'));
            assert!(rows[months + 1].contains("2025") && rows[months + 1].contains("2026"));
            assert!(rows.iter().any(|r| r.contains("12.9k")));
        }
        // No payments: a dotted baseline and a line saying so.
        let mut empty = money_state();
        for m in &mut empty.data.money.by_month {
            m.amount = crate::data::money::Amount::default();
        }
        let buf = render(120, 36, &empty, true);
        let text = all(&buf);
        assert!(text.contains("no payments in the last 12 months"));
        let body = shell(buf.area, &empty).body;
        let chart: String = (body.y..body.bottom()).map(|y| row(&buf, y)).collect();
        assert!(!chart.contains('\u{2500}'), "{text}");
        // The current month's footprint is `bar_now`, the rest `dim`.
        let (y, base) = line_of(&text, "\u{2508}").unwrap();
        let fgs: Vec<_> = (0..buf.area.width)
            .filter(|&x| buf[(x, y as u16)].symbol() == "\u{2508}")
            .map(|x| buf[(x, y as u16)].fg)
            .collect();
        assert!(fgs.contains(&Theme::DARK.dim), "{base}");
        let now = fgs.iter().filter(|&&c| c == Theme::DARK.bar_now).count();
        assert!(now > 0 && now < 10, "{base}");
        let first_now = fgs.iter().position(|&c| c == Theme::DARK.bar_now).unwrap();
        assert!(first_now > fgs.len() * 10 / 12, "{base}");
    }

    // The commands act on the picked month's row first (app.rs
    // money_ids), so that row stays on screen where the chart gives way:
    // always at 60x16, and at 80x24 while the dock holds the menu.
    #[test]
    fn a_picked_month_keeps_its_rows_when_the_chart_gives_way() {
        let mut state = money_state();
        state.data.money.by_month[9].order_ids = vec![8, 3];
        state.money_month = Some(state.data.money.by_month[9].label.clone());
        state.selected = Some(8);
        assert_eq!(state.selected_money(), Some(8));
        let mut menu = state.clone();
        menu.focus = Focus::Input(InputMode::Command);
        menu.command = "/".into();
        for (w, h, st) in [(60, 16, &state), (80, 24, &menu)] {
            let text = all(&render(w, h, st, true));
            if std::env::var_os("GIG_PRINT").is_some() {
                println!("{text}");
            }
            assert!(
                !text.contains("Received per month"),
                "{w}x{h}: the chart gives way\n{text}"
            );
            assert!(text.contains("Received in July 2026"), "{w}x{h}\n{text}");
            let (_, l) = line_of(&text, " o8 ").unwrap_or_else(|| panic!("{w}x{h}: o8\n{text}"));
            assert!(l.starts_with(" \u{276f} "), "{w}x{h}: {l}");
        }
    }

    #[test]
    fn money_table_selects_and_says_what_it_leaves_out() {
        let mut state = money_state();
        for i in 0..20 {
            state.data.money.owed.push(crate::data::money::Owed {
                order_id: 100 + i,
                slug: format!("owed-{i:02}"),
                price_minor: Some(100_000 + i),
                currency: "CNY".into(),
                days: Some(30 - i),
            });
        }
        let text = all(&render(80, 24, &state, false));
        assert!(text.contains("\u{2193} 21 more"), "{text}");
        let text = all(&render(120, 36, &state, false));
        assert!(text.contains("owed-00") && text.contains(" more"), "{text}");
        assert!(!text.contains("owed-19"));
        // The selection moves in the table and stays in view.
        for _ in 0..21 {
            state.handle_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Down,
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        assert_eq!(state.selected_money(), Some(119));
        let text = all(&render(120, 36, &state, false));
        let (_, l) = line_of(&text, "owed-19").expect("selected row in view");
        assert!(l.starts_with(" \u{276f} owed-19"), "{l}");
        // Scrolled: what it leaves out above is counted too.
        assert!(text.contains("\u{2191} "), "{text}");
        // `f` does nothing in Money.
        let f = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('f'),
            crossterm::event::KeyModifiers::NONE,
        );
        state.handle_key(f);
        assert_eq!(state.focus, Focus::List);
    }

    fn new_order_form(error: bool) -> crate::form::Form {
        use crate::form::{Field, Form};
        let mut slug = Field::text("slug", "ftir-polymer-v2");
        if error {
            slug.error = Some("slug already exists".into());
        }
        Form::new(
            "New order",
            crate::actions::FormKind::NewOrder,
            vec![
                slug,
                Field::text("title", "高分子薄膜 FTIR 二期"),
                Field::text("price", ""),
                Field::select("type", &["tool", "cv_ml"], "cv_ml"),
                Field::text("material", ""),
                Field::text("platform", "xianyu"),
                Field::lines("client words", "please\ndenoise"),
                Field::toggle("from draft", false),
            ],
        )
    }

    fn draw_with_cursor(state: &UiState, w: u16, h: u16) -> (Buffer, ratatui::layout::Position) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let icons = Icons::new(true);
        let theme = Theme::DARK;
        term.draw(|f| {
            draw(
                f,
                &RenderCx {
                    state,
                    theme: &theme,
                    icons: &icons,
                    now: Instant::now(),
                },
            )
        })
        .unwrap();
        let cursor = term.get_cursor_position().unwrap();
        (term.backend().buffer().clone(), cursor)
    }

    #[test]
    fn a_form_docks_in_place_of_the_input_box() {
        let state = UiState {
            form: Some(new_order_form(true)),
            ..sample()
        };
        let (buf, cursor) = draw_with_cursor(&state, 80, 24);
        let t = Theme::DARK;
        let dock = shell(buf.area, &state).dock;
        // Frame, slug and its error, 5 one-row fields, 2 rows of client
        // words, the toggle, the footer, frame.
        assert_eq!(dock.middle.height, 13);
        let y = dock.middle.y;
        assert_eq!(buf[(1, y)].symbol(), "\u{256d}");
        assert_eq!(buf[(1, y)].fg, t.border, "a form frame is `border`");
        assert_eq!(buf[(78, y + 12)].symbol(), "\u{256f}");
        assert!(row(&buf, y).starts_with(" \u{256d}\u{2500} New order \u{2500}"));
        assert_eq!(buf[(4, y)].fg, t.text);
        assert!(buf[(4, y)].modifier.contains(Modifier::BOLD));
        // The focused field: the bar at the inner edge, the label
        // right-aligned in 14 cells, the value from column 19, the band.
        let slug = row(&buf, y + 1);
        assert!(
            slug.starts_with(" \u{2502}\u{258c}          slug  ftir-polymer-v2"),
            "{slug}"
        );
        assert_eq!(buf[(2, y + 1)].fg, t.accent);
        assert_eq!(buf[(15, y + 1)].fg, t.text, "focused label");
        for x in 2..78 {
            assert_eq!(buf[(x, y + 1)].bg, t.sel, "band at {x}");
            assert_eq!(buf[(x, y + 2)].bg, t.sel, "the error row is the field's");
        }
        assert_eq!(buf[(1, y + 1)].bg, t.bg, "the band stays inside the frame");
        // The validation line under the value.
        assert!(
            row(&buf, y + 2).starts_with(" \u{2502}\u{258c}                ! slug already exists")
        );
        assert_eq!(buf[(19, y + 2)].fg, t.unpaid);
        // Unfocused rows: muted label, no band; placeholder dim, never
        // italic.
        assert!(row(&buf, y + 3).contains("         title  高分子薄膜 FTIR 二期"));
        assert_eq!(buf[(14, y + 3)].fg, t.muted);
        assert_eq!(buf[(30, y + 3)].bg, t.bg);
        assert!(row(&buf, y + 4).contains("         price  e.g. 800"));
        assert_eq!(buf[(19, y + 4)].fg, t.dim);
        assert!(!buf[(19, y + 4)].modifier.contains(Modifier::ITALIC));
        assert!(row(&buf, y + 5).contains("          type  \u{2039} cv_ml \u{203a}"));
        // The multi-line field shows its lines in place.
        assert!(row(&buf, y + 8).contains("  client words  please"));
        assert!(row(&buf, y + 9).starts_with(" \u{2502}                 denoise"));
        assert!(row(&buf, y + 10).contains("    from draft  [ ] no"));
        // The footer: keys bold `key`, words `dim`; ctrl+e only on a
        // multi-line field.
        let footer = row(&buf, y + 11);
        assert!(
            footer.starts_with(" \u{2502} tab next \u{b7} ctrl+s submit \u{b7} esc cancel"),
            "{footer}"
        );
        assert_eq!(buf[(3, y + 11)].fg, t.key);
        assert!(buf[(3, y + 11)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(7, y + 11)].fg, t.dim);
        // The real cursor after the typed slug; no input box, the status
        // line stays.
        assert_eq!((cursor.x, cursor.y), (19 + 15, y + 1));
        assert!(!all(&buf).contains(crate::dock::PLACEHOLDER));
        assert!(row(&buf, 23).contains("\u{25b8}\u{25b8}"));
        // Focus on the multi-line field: the cursor follows its text and
        // the footer offers the editor.
        let mut state = state;
        state.form.as_mut().unwrap().focus_on(6);
        let (buf, cursor) = draw_with_cursor(&state, 80, 24);
        assert_eq!((cursor.x, cursor.y), (19 + 7, y + 9));
        assert_eq!(buf[(2, y + 8)].symbol(), "\u{258c}");
        assert_eq!(buf[(2, y + 9)].symbol(), "\u{258c}");
        assert!(row(&buf, y + 11).contains("ctrl+e editor"));
    }

    #[test]
    fn form_heights_with_a_4_line_field_never_push_the_dock_above_row_2() {
        let mut form = new_order_form(true);
        form.field_mut("price").unwrap().error = Some("invalid amount \"x\"".into());
        form.set_text(6, "one\ntwo\nthree\nfour\nfive\nsix");
        form.focus_on(6);
        let busy = Busy {
            text: "creating the project directory\u{2026}".into(),
            since: Instant::now(),
        };
        for (w, h) in [(60, 16), (80, 24), (120, 36), (200, 50)] {
            for activity in [false, true] {
                let state = UiState {
                    form: Some(form.clone()),
                    busy: activity.then(|| busy.clone()),
                    result: activity.then(|| ResultLine::refused("invalid_input: x")),
                    ..sample()
                };
                let (buf, cursor) = draw_with_cursor(&state, w, h);
                let dock = shell(buf.area, &state).dock;
                let at = format!("{w}x{h} activity {activity}");
                assert!(dock.activity.y >= 2, "{at}");
                assert!(row(&buf, 0).contains("gig"), "{at}");
                assert!(row(&buf, 1).trim().is_empty(), "{at}");
                assert_eq!(buf[(1, dock.middle.y)].symbol(), "\u{256d}", "{at}");
                assert_eq!(
                    buf[(1, dock.middle.bottom() - 1)].symbol(),
                    "\u{2570}",
                    "{at}"
                );
                assert!(row(&buf, h - 1).contains("\u{25b8}\u{25b8}"), "{at}");
                // The focused multi-line field is on screen with the cursor
                // in it, whatever gave way.
                let text = all(&buf);
                assert!(text.contains("client words"), "{at}\n{text}");
                assert!(
                    cursor.y > dock.middle.y && cursor.y < dock.middle.bottom() - 1,
                    "{at}"
                );
                assert_eq!(buf[(2, cursor.y)].symbol(), "\u{258c}", "{at}");
                if h >= 24 {
                    // Room for all of it: four rows of the six lines.
                    assert_eq!(dock.middle.height, 16, "{at}");
                    assert!(text.contains("! slug already exists"), "{at}");
                    assert!(text.contains("ctrl+s submit"), "{at}");
                    let rows: Vec<String> = (dock.middle.y..dock.middle.bottom())
                        .map(|y| row(&buf, y))
                        .collect();
                    let lines = ["three", "four", "five", "six"];
                    for l in lines {
                        assert!(
                            rows.iter().any(|r| r.contains(&format!(" {l} "))),
                            "{at}: {l}"
                        );
                    }
                }
            }
        }
    }

    /// A terminal grid that, like tmux or xterm, clears the other half of a
    /// wide glyph to the default cell when either half is overwritten.
    struct Screen(Vec<Vec<(ratatui::buffer::Cell, u16)>>);

    impl Screen {
        fn new(w: u16, h: u16) -> Self {
            Screen(vec![
                vec![(Default::default(), 1); usize::from(w)];
                usize::from(h)
            ])
        }

        /// Width 0 marks the covered half of a wide glyph.
        fn put(&mut self, x: u16, y: u16, c: &ratatui::buffer::Cell) {
            let row = &mut self.0[usize::from(y)];
            let (x, w) = (usize::from(x), usize::from(c.cell_width().max(1)));
            for k in x..(x + w).min(row.len()) {
                let (start, len) = match row[k].1 {
                    0 => (k - 1, 2),
                    n => (k, usize::from(n)),
                };
                if len > 1 {
                    for j in start..(start + len).min(row.len()) {
                        row[j] = (Default::default(), 1);
                    }
                }
            }
            row[x] = (c.clone(), w as u16);
            for k in x + 1..(x + w).min(row.len()) {
                row[k] = (Default::default(), 0);
            }
        }
    }

    #[test]
    fn moving_cjk_leaves_no_hole_in_the_page() {
        let (w, h) = (120, 36);
        let icons = Icons::new(true);
        let theme = Theme::DARK;
        let frame = |title: &str| {
            let mut state = sample();
            for r in &mut state.data.orders {
                if r.order.id == 7 {
                    r.order.title = title.into();
                }
            }
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let done = term
                .draw(|f| {
                    draw(
                        f,
                        &RenderCx {
                            state: &state,
                            theme: &theme,
                            icons: &icons,
                            now: Instant::now(),
                        },
                    )
                })
                .unwrap();
            done.buffer.clone()
        };
        // The pane title shifts one cell left: `与` covered one more cell
        // than `具` now does.
        let titles = [
            "高分子薄膜 FTIR 光谱分析与图表改版",
            "KB PNG 素材图纵向压缩工具",
            "x高分子薄膜 FTIR 光谱分析与图表改版",
            "高分子薄膜 FTIR 光谱分析与图表改版",
        ];
        let mut prev = Buffer::empty(Rect::new(0, 0, w, h));
        let mut screen = Screen::new(w, h);
        for title in titles {
            let next = frame(title);
            for (x, y, c) in prev.diff(&next) {
                screen.put(x, y, c);
            }
            for (y, row) in screen.0.iter().enumerate() {
                for (x, (c, cw)) in row.iter().enumerate() {
                    assert!(
                        *cw == 0 || c.bg != ratatui::style::Color::Reset,
                        "{title}: hole at {x},{y}"
                    );
                }
            }
            prev = next;
        }
    }

    // Every view and dock state, for the render and glyph tests.
    fn every_state() -> Vec<UiState> {
        let base = rich();
        let mut states = Vec::new();
        for v in View::ALL {
            states.push(UiState {
                view: v,
                ..base.clone()
            });
        }
        states.push(UiState {
            detail_open: true,
            ..base.clone()
        });
        let mut drafted = base.clone();
        drafted.data.drafts.push(gig_core::models::Draft {
            material_path: Some("/mnt/materials/a-rather-long-path/for-the-tree".into()),
            ..crate::data::tests::draft(
                41,
                "dr-long-draft-slug-for-columns",
                "2026-09-01T00:00:00Z",
            )
        });
        drafted.data.last_notes_line.insert(
            41,
            "报价待定, 客户要 mAP@0.5 不低于 0.9 并部署到 Jetson Orin".repeat(3),
        );
        drafted.selected_draft = Some(41);
        states.push(drafted);
        states.push(UiState {
            focus: Focus::Panel(Panel::Shortcuts),
            ..base.clone()
        });
        states.push(UiState {
            focus: Focus::Input(InputMode::Filter),
            filters: ["o".into(), String::new(), String::new()],
            ..base.clone()
        });
        states.push(UiState {
            focus: Focus::Input(InputMode::Command),
            command: "/paid".into(),
            ..base.clone()
        });
        states.push(UiState {
            result: Some(ResultLine::refused("x".repeat(300)).with_link("https://go.x/y")),
            busy: Some(Busy {
                text: "checking the package\u{2026}".into(),
                since: Instant::now(),
            }),
            error: Some("db: locked".into()),
            ..base.clone()
        });
        states.push(UiState {
            form: Some(new_order_form(true)),
            ..base.clone()
        });
        let mut tall = new_order_form(true);
        tall.set_text(6, &"客户原话很长的一段需求描述 ".repeat(20));
        tall.focus_on(6);
        states.push(UiState {
            form: Some(tall),
            ..base.clone()
        });
        states.push(UiState {
            settings: Some(settings_state().settings.unwrap()),
            ..base.clone()
        });
        states.push(UiState {
            view: View::Money,
            ..money_state()
        });
        states.push(UiState::default());
        states.push(UiState {
            focus: Focus::Input(InputMode::Command),
            command: "/".into(),
            menu_row: 12,
            ..base.clone()
        });
        let r7 = base.data.order(7).unwrap().clone();
        for d in [
            crate::actions::paid_dialog(&r7, "2026-09-29"),
            crate::actions::start_dialog(&r7),
            crate::actions::cancel_dialog("tk-denoise", &"图".repeat(80), &"x".repeat(300)),
            crate::actions::discard_dialog(new_order_form(false)),
        ] {
            states.push(UiState {
                dialog: Some(d),
                ..base.clone()
            });
        }
        // An upload: its spinner row with a long name, the quit dialog it
        // brings up, and a Pan Share's result line.
        let job = crate::upload::UploadJob::new(
            crate::upload::UploadKind::Package {
                slug: "o7".into(),
                package_id: format!("{}-v1.0.0", "very-long-package-id-".repeat(4)),
            },
            "folder:vm",
        );
        let mut running = crate::upload::Running::new(job, Instant::now());
        running.sent = 1 << 30;
        running.total = 3 << 30;
        let mut uploading = UiState {
            upload: Some(running),
            result: Some(
                ResultLine::done("uploaded o7-v1 \u{b7} copied \u{b7} code x7k2")
                    .with_link("https://pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2"),
            ),
            ..base.clone()
        };
        states.push(uploading.clone());
        uploading.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('q'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(uploading.dialog.is_some(), "the quit dialog");
        states.push(uploading);
        // Detail: an order with the focus on a link, a quote draft, a new
        // order with its files, a package dialog, the shortcuts.
        let mut detail = UiState {
            detail_open: true,
            ..base.clone()
        };
        detail.detail.focus = 1;
        detail.detail.follow = true;
        states.push(detail.clone());
        detail.detail.focus = 0;
        detail.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(detail.dialog.is_some(), "the package dialog");
        states.push(detail.clone());
        detail.dialog = None;
        detail.focus = Focus::Panel(Panel::Shortcuts);
        states.push(detail);
        let mut draft = base.clone();
        draft.data.drafts.push(crate::data::tests::draft(
            42,
            "dr-notes",
            "2026-09-01T00:00:00Z",
        ));
        draft.data.draft_notes.insert(
            42,
            format!(
                "# dr-notes\n\n{}\n",
                "客户要 mAP@0.5 不低于 0.9, 部署到 Jetson Orin. ".repeat(6)
            ),
        );
        draft.selected_draft = Some(42);
        draft.open_detail();
        states.push(draft);
        let mut created = base.clone();
        created.show_created(crate::actions::Created {
            order_id: 1,
            slug: "o1".into(),
            files: vec![".gig/JOB.md".into(), format!("{}/x.md", "deep/".repeat(30))],
            warnings: vec!["w".repeat(300)],
        });
        states.push(created);
        // Money with a month picked and its row selected; History filtered.
        let mut month = money_state();
        month.data.money.by_month[9].order_ids = vec![8, 3];
        month.money_month = Some(month.data.money.by_month[9].label.clone());
        month.selected = Some(8);
        states.push(month);
        let mut history = UiState {
            view: View::History,
            ..base.clone()
        };
        history.filters[View::History.index()] = "o".into();
        states.push(history);
        // The theme picker docked over Orders and over Settings.
        states.push(UiState {
            picker: picker_state("gig-dark").picker,
            ..base.clone()
        });
        states.push(UiState {
            picker: picker_state("auto").picker,
            settings: settings_state().settings,
            ..base.clone()
        });
        states
    }

    // Every built-in theme, plus the degraded colour modes, at the sizes
    // of TUI-SPEC 10 and between, with and without icons. One test per
    // theme, so the test threads share the work.
    fn every_view_every_size(theme: &Theme) {
        let states = every_state();
        for (w, h) in [
            (80, 24),
            (120, 36),
            (200, 50),
            (60, 16),
            (110, 30),
            (160, 40),
        ] {
            for icons in [true, false] {
                for st in &states {
                    let buf = render_with(w, h, st, icons, theme.clone());
                    assert_eq!(buf.area, Rect::new(0, 0, w, h));
                    // Every row fits the frame exactly.
                    for y in 0..h {
                        assert!(crate::text::width(&row(&buf, y)) <= usize::from(w));
                    }
                    // The key texts: the header and the status line.
                    assert!(row(&buf, 0).contains("gig"), "{w}x{h}");
                    assert!(row(&buf, h - 1).contains("\u{25b8}\u{25b8}"), "{w}x{h}");
                }
            }
        }
    }

    #[test]
    fn every_builtin_theme_has_its_own_render_test() {
        assert_eq!(
            Theme::BUILTIN.len(),
            8,
            "add a test below for the new theme"
        );
    }

    #[test]
    fn every_view_every_size_theme_0() {
        every_view_every_size(&Theme::BUILTIN[0]);
    }

    #[test]
    fn every_view_every_size_theme_1() {
        every_view_every_size(&Theme::BUILTIN[1]);
    }

    #[test]
    fn every_view_every_size_theme_2() {
        every_view_every_size(&Theme::BUILTIN[2]);
    }

    #[test]
    fn every_view_every_size_theme_3() {
        every_view_every_size(&Theme::BUILTIN[3]);
    }

    #[test]
    fn every_view_every_size_theme_4() {
        every_view_every_size(&Theme::BUILTIN[4]);
    }

    #[test]
    fn every_view_every_size_theme_5() {
        every_view_every_size(&Theme::BUILTIN[5]);
    }

    #[test]
    fn every_view_every_size_theme_6() {
        every_view_every_size(&Theme::BUILTIN[6]);
    }

    #[test]
    fn every_view_every_size_theme_7() {
        every_view_every_size(&Theme::BUILTIN[7]);
    }

    #[test]
    fn every_view_every_size_without_colour() {
        every_view_every_size(&Theme::DARK.for_mode(crate::theme::ColorMode::NoColor));
    }

    #[test]
    fn every_view_every_size_in_256_colours() {
        every_view_every_size(&Theme::DARK.for_mode(crate::theme::ColorMode::Indexed));
    }

    // TUI-DESIGN section 15: every glyph the renderer draws is in the
    // table of section 5, or is text content from the state it shows.
    #[test]
    fn every_glyph_is_in_the_design_table_or_is_text() {
        let mut table: std::collections::HashSet<char> = concat!(
            "\u{2736}\u{276f}\u{25cf}\u{2514}\u{25b8}\u{258c}\u{2039}\u{203a}",
            "\u{280b}\u{2819}\u{2839}\u{2838}\u{283c}\u{2834}\u{2826}\u{2827}\u{2807}\u{280f}",
            "\u{256d}\u{256e}\u{2570}\u{256f}\u{2500}\u{2502}",
            "\u{2581}\u{2582}\u{2583}\u{2584}\u{2585}\u{2586}\u{2587}\u{2588}\u{2592}\u{2508}",
            "\u{b7}\u{2026}\u{2193}\u{2191}\u{2190}\u{2192}",
        )
        .chars()
        .collect();
        // The Nerd Font icons of section 5.
        table.extend(
            [
                0xf0ad, 0xf06e, 0xf1c0, 0xf02d, 0xf1b2, 0xf040, 0xf06a, 0xf132, 0xf013, 0xf017,
                0xf187, 0xf05e, 0xf0d6, 0xf1c6, 0xf0c6, 0xf0c1,
            ]
            .map(|c| char::from_u32(c).unwrap()),
        );
        let banned = "\u{23fa}\u{23bf}\u{273b}\u{23f5}\u{25cb}\u{25c6}\u{2605}\u{2713}\u{2715}\u{2717}\u{25a0}\u{25a1}\u{258e}";
        let themes = [
            Theme::DARK,
            Theme::LIGHT,
            Theme::DARK.for_mode(crate::theme::ColorMode::NoColor),
        ];
        for st in every_state() {
            let text: std::collections::HashSet<char> = format!("{st:?}").chars().collect();
            for theme in &themes {
                for (w, h) in [(60, 16), (80, 24), (120, 36), (200, 50)] {
                    for icons in [true, false] {
                        let buf = render_with(w, h, &st, icons, theme.clone());
                        // The ellipsis is one glyph (section 5), never `...`.
                        for y in 0..h {
                            let r = row(&buf, y);
                            assert!(!r.contains("..."), "{w}x{h}: {r}");
                        }
                        for c in buf.content().iter().flat_map(|c| c.symbol().chars()) {
                            if c.is_ascii() || text.contains(&c) {
                                continue;
                            }
                            assert!(!banned.contains(c), "{w}x{h}: banned {c:?}");
                            assert!(table.contains(&c), "{w}x{h}: {c:?} is not in section 5");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_filter_changes_the_rows_and_recent() {
        let mut state = sample();
        state.filters[0] = "denoise".into();
        let text = all(&render(120, 36, &state, false));
        assert!(line_of(&text, "tk-denoise").is_some());
        assert!(line_of(&text, " o6 ").is_none());
        // Recent follows the list: only the orders the filter keeps.
        let at = text
            .lines()
            .position(|l| l.starts_with(" Recent"))
            .expect("Recent");
        for l in text
            .lines()
            .skip(at + 1)
            .take_while(|l| l.starts_with(" \u{25cf}"))
        {
            assert!(l.contains("tk-denoise"), "{l}");
        }
        state.filters[0] = "nothing-matches".into();
        let text = all(&render(80, 24, &state, false));
        assert!(text.contains("no order matches the filter \u{b7} esc clears it"));
        assert!(!text.contains("Recent"));
    }

    #[test]
    fn selection_stays_visible_in_a_short_terminal() {
        let mut state = sample();
        state.selected = Some(2); // last row (queued, newest)
        for h in 16..34 {
            let buf = render(80, h, &state, false);
            let list = body_rows(&buf, &state);
            assert!(list.iter().any(|l| l.contains(" o2 ")), "{h}");
            // Scrolled: the rows above are counted, and the first order
            // shown sits under its group's heading.
            // Under the tiles and the blank row after them when tall enough.
            let top = if h >= 24 { 6 } else { 2 };
            let first = list
                .iter()
                .skip(top)
                .find(|l| !l.trim().is_empty())
                .unwrap()
                .clone();
            let starts = first.starts_with("\u{25cf} ") || first.contains("\u{2191} ");
            assert!(starts, "{h}: {first:?}");
            let ups = list.iter().filter(|l| l.contains("\u{2191} ")).count();
            assert!(ups <= 1, "{h}");
        }
        // The top of a long list: the rest is counted under it.
        state.selected = Some(7);
        let list = body_rows(&render(80, 16, &state, false), &state);
        let more = list
            .iter()
            .find(|l| l.contains("\u{2193} "))
            .expect("more below");
        assert!(more.trim().ends_with("more"), "{more:?}");
    }

    #[test]
    fn history_and_money_render() {
        let mut state = sample();
        state.view = View::History;
        let text = all(&render(200, 50, &state, true));
        assert!(text.contains("4/5"), "scorecard score");
        assert!(line_of(&text, " o8 ").is_some(), "archived in history");
        state.view = View::Money;
        let text = all(&render(120, 36, &state, true));
        assert!(text.contains("Received per month"), "{text}");
    }

    fn settings_state() -> UiState {
        use gig_core::config::Config;
        let file = Config::default();
        let mut running = file.clone();
        running.tui.icons = false;
        let home = std::path::Path::new("/home/x");
        let mut s = crate::settings::Settings::new(
            Ok(file),
            &running,
            &home.join(".config/gig/config.toml"),
            Some(home),
        );
        let refresh = crate::settings::Settings::index("tui.refresh_seconds").unwrap();
        s.cursor = refresh;
        s.errors[refresh] =
            Some("invalid input: tui.refresh_seconds must be a whole number from 0 to 60".into());
        UiState {
            settings: Some(s),
            ..sample()
        }
    }

    #[test]
    fn settings_overlay_at_80x28_and_160x49() {
        let state = settings_state();
        // The 2026-09-29 sizes plus the four rows the dock took.
        for (w, h) in [(80u16, 28u16), (160, 49)] {
            let buf = render(w, h, &state, true);
            let text = all(&buf);
            if std::env::var_os("GIG_PRINT").is_some() {
                println!("{text}");
            }
            // Every schema row that fits: key path, value and help. At
            // 80x28 the General rows are below the fold.
            let fits = |e: &&gig_core::config::schema::Entry| {
                h >= 49 || e.section == gig_core::config::schema::SECTION_DASHBOARD
            };
            for e in gig_core::config::schema::ENTRIES.iter().filter(fits) {
                assert!(text.contains(e.key), "{w}x{h}: {}\n{text}", e.key);
                assert!(text.contains(e.help), "{w}x{h}: {}\n{text}", e.help);
            }
            for s in [
                "Settings",
                "writes ~/.config/gig/config.toml",
                "Dashboard",
                "General",
                "\u{2039} auto \u{203a}",
                "\u{2039} gig-dark \u{203a}",
                "\u{2039} gig-light \u{203a}",
                "[x] yes",
                "this session no",
                "! invalid input: tui.refresh_seconds must be a whole number",
            ] {
                assert!(text.contains(s), "{w}x{h}: {s}\n{text}");
            }
            if h >= 49 {
                assert!(text.contains("0.6") && text.contains("CNY"), "{text}");
            } else {
                assert!(text.contains("\u{2193} 5 more"), "{text}");
            }
            // The orders list is hidden; the input box names the row's keys.
            assert!(!text.contains("tk-denoise"), "{text}");
            let boxed = row(&buf, h - 3);
            assert!(
                boxed.contains(
                    "\u{276f} + - step \u{b7} enter type \u{b7} esc close \u{b7} ? shortcuts"
                ),
                "{boxed}"
            );
            for y in 0..h {
                assert!(crate::text::width(&row(&buf, y)) <= usize::from(w));
            }
            // The cursor row: accent marker on the sel band.
            let (y, _) = line_of(&text, "tui.refresh_seconds").unwrap();
            let y = y as u16;
            assert_eq!(buf[(1, y)].symbol(), "\u{258c}");
            assert_eq!(buf[(1, y)].fg, Theme::DARK.accent);
            assert_eq!(buf[(40, y)].bg, Theme::DARK.sel);
            assert_eq!(buf[(40, y + 1)].bg, Theme::DARK.sel, "help line too");
        }
        // Typing: the value shows what is typed and the cursor sits after it.
        let mut state = settings_state();
        state.settings.as_mut().unwrap().edit = Some("61".into());
        let text = all(&render(80, 24, &state, true));
        let (_, l) = line_of(&text, "tui.refresh_seconds").unwrap();
        assert!(l.trim_end().ends_with("61"), "{l}");
        let boxed = row(&render(80, 24, &state, true), 21);
        assert!(boxed.contains("enter save \u{b7} esc cancel"), "{boxed}");
        assert!(!boxed.contains("shortcuts"), "`?` types while editing");
    }

    #[test]
    fn settings_scroll_keeps_the_cursor_row_in_view() {
        let mut state = settings_state();
        let last = gig_core::config::schema::ENTRIES.len() - 1;
        state.settings.as_mut().unwrap().cursor = last;
        let text = all(&render(60, 16, &state, false));
        assert!(text.contains("general.default_cut_ratio"), "{text}");
        assert!(text.contains("above"), "{text}");
        state.settings.as_mut().unwrap().cursor = 0;
        let text = all(&render(60, 16, &state, false));
        assert!(text.contains("tui.theme"), "{text}");
        assert!(text.contains("more"), "{text}");
    }

    #[test]
    fn settings_scroll_indicators_have_rows_of_their_own() {
        use gig_core::config::Config;
        let file = Config::default();
        let mut running = file.clone();
        running.tui.theme = "mocha-soft".into();
        for (w, h) in [(64u16, 16u16), (60, 16), (80, 17)] {
            for cursor in 0..gig_core::config::schema::ENTRIES.len() {
                let mut st = crate::settings::Settings::new(
                    Ok(file.clone()),
                    &running,
                    std::path::Path::new("/x/config.toml"),
                    None,
                );
                st.cursor = cursor;
                // Walk down to the cursor as the keys would, so the kept
                // offset is the one a person sees.
                let state = UiState {
                    settings: Some(st),
                    ..sample()
                };
                let buf = render(w, h, &state, false);
                let body: Vec<String> = (3..h - 1).map(|y| row(&buf, y)).collect();
                for (k, l) in body.iter().enumerate() {
                    let has_ind = l.contains('\u{2191}') || l.contains('\u{2193}');
                    if has_ind {
                        // Nothing but an indicator (and a sticky heading).
                        let rest = l
                            .replace("Dashboard", "")
                            .replace("General", "")
                            .trim()
                            .to_string();
                        assert!(
                            rest.starts_with('\u{2191}') || rest.starts_with('\u{2193}'),
                            "{w}x{h} cursor {cursor}: {l:?}\n{body:#?}"
                        );
                        assert!(!l.contains('.'), "no row content: {l:?}");
                    }
                    if l.contains('\u{2193}') {
                        // The line above the `↓` row is never a heading.
                        let above = body[k - 1].trim();
                        assert!(
                            above != "Dashboard" && above != "General",
                            "{w}x{h} cursor {cursor}: orphan heading\n{body:#?}"
                        );
                    }
                }
                // The cursor row's key path is on screen.
                let key = gig_core::config::schema::ENTRIES[cursor].key;
                assert!(body.iter().any(|l| l.contains(key)), "{key}\n{body:#?}");
            }
        }
        // Scrolled: the top row names the section of the first row shown.
        let mut st = crate::settings::Settings::new(
            Ok(file.clone()),
            &running,
            std::path::Path::new("/x/config.toml"),
            None,
        );
        st.cursor = 5;
        let state = UiState {
            settings: Some(st),
            ..sample()
        };
        let buf = render(64, 16, &state, false);
        let top = row(&buf, 3);
        if std::env::var_os("GIG_PRINT").is_some() {
            println!("{}", all(&buf));
        }
        assert!(top.contains("above"), "{top}");
        assert!(top.trim_start().starts_with("Dashboard"), "{top}");
    }

    #[test]
    fn settings_session_note_keeps_the_session_value() {
        use gig_core::config::Config;
        let file = Config::default();
        let mut running = file.clone();
        running.tui.theme = "catppuccin-latte".into();
        let st = crate::settings::Settings::new(
            Ok(file),
            &running,
            std::path::Path::new("/x/config.toml"),
            None,
        );
        for (w, h) in [(64u16, 24u16), (80, 24), (160, 45)] {
            let state = UiState {
                settings: Some(st.clone()),
                ..sample()
            };
            let text = all(&render(w, h, &state, false));
            let (_, l) = line_of(&text, "tui.theme").unwrap();
            assert!(l.contains("catppuccin-latte"), "{w}x{h}: {l}");
        }
    }

    #[test]
    fn a_result_shows_above_the_docked_picker() {
        let mut state = picker_state("gig-dark");
        state.result = Some(ResultLine::warning(
            "c copies a built-in; mocha-soft is a theme file already",
        ));
        let buf = render(120, 36, &state, true);
        let y = shell(buf.area, &state).dock.activity.y;
        let x = col_of(&buf, y, "c copies");
        assert_eq!(buf[(x - 2, y)].fg, Theme::DARK.warranty, "bullet");
        assert_eq!(buf[(x, y)].fg, Theme::DARK.text);
        // The picker sits right under it, in place of the input box.
        let top = row(&buf, y + 1);
        assert!(top.contains("\u{256d}\u{2500} theme "), "{top}");
    }

    fn picker_state(current: &str) -> UiState {
        let mut catalog = crate::themes::Catalog::load(std::path::Path::new("/nonexistent"));
        let mut mine = Theme::NORD.clone();
        mine.name = "mocha-soft".into();
        catalog.themes.push(mine);
        catalog.user.insert("mocha-soft".into());
        catalog.broken.push(crate::themes::Broken {
            path: "/t/murky.toml".into(),
            name: "murky".into(),
            detail: "missing key \"bar\"".into(),
        });
        UiState {
            picker: Some(crate::picker::Picker::new(
                &catalog,
                current,
                "tui.theme",
                crate::theme::ColorMode::TrueColor,
                None,
            )),
            ..sample()
        }
    }

    #[test]
    fn theme_picker_lists_marks_and_previews() {
        let mut state = picker_state("gig-dark");
        for (w, h) in [(80u16, 24u16), (160, 45)] {
            let buf = render(w, h, &state, true);
            let text = all(&buf);
            if std::env::var_os("GIG_PRINT").is_some() {
                println!("{text}");
            }
            let names: Vec<usize> = Theme::BUILTIN
                .iter()
                .map(|t| line_of(&text, &format!(" {} ", t.name)).unwrap().0)
                .collect();
            assert!(names.windows(2).all(|p| p[0] < p[1]), "built-in order");
            let (user, l) = line_of(&text, "mocha-soft").unwrap();
            assert!(user > names[7] && l.contains("file"), "{l}");
            let (broken, l) = line_of(&text, "murky").unwrap();
            assert!(broken > user && l.contains("! missing key \"bar\""), "{l}");
            let (y, l) = line_of(&text, "gig-dark ").unwrap();
            assert!(l.contains("current"), "{l}");
            // Five swatches: bg and text (`Aa` in the theme's text on its
            // bg, so both show on any dock fill), accent, unpaid,
            // warranty, active.
            let x = l.find("Aa ").map(|b| l[..b].chars().count()).unwrap() as u16;
            let t = Theme::DARK;
            let aa = &buf[(x, y as u16)];
            assert_eq!((aa.fg, aa.bg), (t.text, t.bg), "bg swatch");
            for (k, c) in [t.bg, t.accent, t.unpaid, t.warranty, t.active]
                .iter()
                .enumerate()
                .skip(1)
            {
                assert_eq!(buf[(x + 3 * k as u16, y as u16)].fg, *c, "swatch {k}");
            }
            assert!(
                text.contains("enter keep \u{b7} c copy \u{b7} esc restore"),
                "{text}"
            );
            // Docked: the status line stays under it.
            assert!(row(&buf, h - 1).contains("\u{25b8}\u{25b8}"));
        }
        // Moving previews the whole screen: the page bg is nord's.
        state.picker.as_mut().unwrap().cursor = 6;
        let buf = render(80, 24, &state, true);
        assert_eq!(buf[(0, 0)].bg, Theme::NORD.bg);
        let text = all(&buf);
        let (_, l) = line_of(&text, "gig-dark ").unwrap();
        assert!(l.contains("current"), "the current mark stays: {l}");
        // Closing restores (the app's theme was never changed).
        state.picker = None;
        assert_eq!(render(80, 24, &state, true)[(0, 0)].bg, Theme::DARK.bg);
    }

    #[test]
    fn the_auto_row_heads_the_picker_and_previews_its_theme() {
        let catalog = crate::themes::Catalog::load(std::path::Path::new("/nonexistent"));
        let state = UiState {
            picker: Some(crate::picker::Picker::new(
                &catalog,
                "auto",
                "tui.theme",
                crate::theme::ColorMode::TrueColor,
                Some(&Theme::LIGHT),
            )),
            ..sample()
        };
        let buf = render(80, 24, &state, true);
        let text = all(&buf);
        if std::env::var_os("GIG_PRINT").is_some() {
            println!("{text}");
        }
        let (auto, l) = line_of(&text, " auto ").unwrap();
        assert!(l.contains("current") && !l.contains("file"), "{l}");
        let (dark, l) = line_of(&text, " gig-dark ").unwrap();
        assert!(auto + 1 == dark && !l.contains("current"), "{l}");
        assert_eq!(buf[(0, 0)].bg, Theme::LIGHT.bg, "the screen previews it");
    }
}
