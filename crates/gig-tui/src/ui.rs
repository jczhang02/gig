//! The frame (TUI-SPEC section 2, TUI-DESIGN sections 6 and 7): the header
//! on row 0, the view body from row 2, and the bottom dock (`dock.rs`).
//! The 2026-09-29 view bodies draw inside it until they are rewritten.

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

// The 2026-09-29 bodies keep their own breakpoints (detail pane from 110
// columns, `next` column from 160) until issues 03 and 07 replace them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BodyClass {
    Narrow,
    Medium,
    Wide,
}

impl BodyClass {
    pub fn of(width: u16) -> Self {
        match width {
            0..110 => BodyClass::Narrow,
            110..160 => BodyClass::Medium,
            _ => BodyClass::Wide,
        }
    }
}

/// Smallest frame the dashboard draws into.
pub const MIN_WIDTH: u16 = 60;
pub const MIN_HEIGHT: u16 = 16;

/// Orders cells before the title column, gap included (section 6.3).
const FIXED: i32 = 57;
/// The same with the Wide `next` column.
const FIXED_WIDE: i32 = 72;
/// Narrowest title column worth drawing.
pub const MIN_TITLE: usize = 10;

/// List and pane widths at terminal width `width` (section 6.3 arithmetic;
/// margins 1 + 1, gutter 2). The pane is 0 at Narrow.
pub fn split(width: u16) -> (u16, u16) {
    let w = i32::from(width);
    let (l, p) = match BodyClass::of(width) {
        BodyClass::Narrow => (w - 2, 0),
        BodyClass::Medium => {
            let p = (w - 4 - FIXED - 20).clamp(40, 64);
            let l = w - 4 - p;
            if l - FIXED < MIN_TITLE as i32 {
                // No room for a title: the list keeps its columns and the
                // pane takes the rest.
                (FIXED - 2, w - 4 - (FIXED - 2))
            } else {
                (l, p)
            }
        }
        BodyClass::Wide => {
            let title = (w - 4 - FIXED_WIDE - 2 - 60).clamp(24, 40);
            let l = FIXED_WIDE + 2 + title;
            (l, w - 4 - l)
        }
    };
    (l.max(0) as u16, p.max(0) as u16)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shell {
    pub header: Rect,
    /// The view body (the list when a pane is open), inside the margins.
    pub body: Rect,
    /// The right pane: Orders detail, or the Drafts notes tail.
    pub pane: Option<Rect>,
    pub dock: dock::Dock,
}

pub fn shell(area: Rect, state: &UiState) -> Shell {
    let dock = dock::layout(area, state);
    let body_h = dock.activity.y.saturating_sub(area.y + 2);
    let inner_w = area.width.saturating_sub(2);
    let class = BodyClass::of(area.width);
    let has_pane = class != BodyClass::Narrow
        && !state.detail_open
        && state.settings.is_none()
        && match state.view {
            View::Orders => true,
            View::Drafts => state.notes_pane.is_some(),
            _ => false,
        };
    let (body, pane) = if state.detail_open && state.settings.is_none() {
        // Full-screen detail: left margin 2, prose measure 76.
        let w = area.width.saturating_sub(4).min(76);
        (Rect::new(area.x + 2, area.y + 2, w, body_h), None)
    } else if has_pane {
        let (l, p) = split(area.width);
        (
            Rect::new(area.x + 1, area.y + 2, l, body_h),
            Some(Rect::new(area.x + 1 + l + 2, area.y + 2, p, body_h)),
        )
    } else {
        (Rect::new(area.x + 1, area.y + 2, inner_w, body_h), None)
    };
    Shell {
        header: Rect::new(area.x, area.y, area.width, 1),
        body,
        pane,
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
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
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
    if let Some(pane) = s.pane {
        // The NOTES.md pane follows the draft selection, so the wheel over
        // it moves the selection (12.6); the order detail scrolls.
        let kind = if cx.state.view == View::Drafts {
            Pane::List
        } else {
            Pane::Detail
        };
        hits.pane(pane, kind);
    }
    if s.body.height > 0 {
        if let Some(settings) = &cx.state.settings {
            crate::settings::render(frame, s.body, cx, settings);
        } else if cx.state.detail_open {
            views::detail::render(frame, s.body, cx, true);
        } else {
            views::render(frame, s.body, cx.state.view, cx);
        }
        if let Some(pane) = s.pane {
            match cx.state.view {
                View::Drafts => views::drafts::render_notes(frame, pane, cx),
                _ => views::detail::render(frame, pane, cx, false),
            }
        }
    }
    dock::render(frame, &s.dock, cx);
    if let Some(p) = &cx.state.picker {
        crate::picker::render(frame, area, p, cx.theme, hits);
    }
    if let Some(p) = &cx.state.popup {
        crate::popup::render(frame, area, p, cx.theme, hits);
    }
    // A popup scrims the whole screen, the activity line included; that
    // line is the only feedback of keys pressed in the popup (`c` in the
    // picker, a hot reload), so it is drawn again unless the popup covers it.
    if let Some(modal) = hits.map().modal {
        if !modal.intersects(s.dock.activity) {
            dock::render_activity(frame, s.dock.activity, cx);
        }
    }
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

// Until issue 03 gives Orders its tiles, only the 2026-09-29 Money body
// draws them; every other view shows the money summary in the header.
pub fn tiles_shown(state: &UiState, area: Rect) -> bool {
    state.view == View::Money
        && !state.detail_open
        && state.settings.is_none()
        && WidthClass::of(area.width) != WidthClass::Compact
        && tall_enough(area.height)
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
    use crate::popup;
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
    fn shell_at_80x24_hides_detail() {
        let state = UiState::default();
        let buf = render(80, 24, &state, false);
        let text = all(&buf);
        assert!(text.contains("nothing needs you"), "{text}");
        assert!(text.contains("N new order"), "{text}");
        assert!(!text.contains("no order selected"), "no detail pane");
        assert!(shell(buf.area, &state).pane.is_none());
    }

    #[test]
    fn shell_at_200x50_shows_detail_and_money() {
        let state = UiState::default();
        let buf = render(200, 50, &state, true);
        let top = row(&buf, 0);
        assert!(top.contains("orders"));
        assert!(top.contains("owed"));
        let s = shell(buf.area, &state);
        let detail = s.pane.expect("detail pane at 200 columns");
        assert!(detail.x > s.body.x + s.body.width);
        // Beside an empty list the pane is blank.
        assert!(!all(&buf).contains("no order selected"));
        // Pane layout stays inside the frame and above the dock.
        assert!(detail.right() <= 200 && detail.bottom() <= s.dock.activity.y);
        assert_eq!(s.dock.status.bottom(), 50);
    }

    #[test]
    fn header_shows_the_money_summary_when_no_tiles_are_drawn() {
        let mut state = UiState::default();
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
        // Money draws its own tiles: the header's right side is empty, until
        // the tiles collapse (Compact, or under 24 rows).
        state.view = View::Money;
        let top = row(&render(120, 36, &state, true), 0);
        assert_eq!(top.trim_end(), " \u{2736} gig  money");
        assert!(row(&render(79, 36, &state, true), 0).contains("owed 0"));
        assert!(row(&render(120, 23, &state, true), 0).contains("owed 0"));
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
        let top = row(&render(80, 24, &state, true), 0);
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
    fn width_classes_and_split() {
        assert_eq!(WidthClass::of(60), WidthClass::Compact);
        assert_eq!(WidthClass::of(79), WidthClass::Compact);
        assert_eq!(WidthClass::of(80), WidthClass::Narrow);
        assert_eq!(WidthClass::of(99), WidthClass::Narrow);
        assert_eq!(WidthClass::of(100), WidthClass::Medium);
        assert_eq!(WidthClass::of(139), WidthClass::Medium);
        assert_eq!(WidthClass::of(140), WidthClass::Wide);
        assert!(!tall_enough(23) && tall_enough(24));
        assert_eq!(BodyClass::of(109), BodyClass::Narrow);
        assert_eq!(BodyClass::of(110), BodyClass::Medium);
        assert_eq!(BodyClass::of(160), BodyClass::Wide);
        assert_eq!(split(80), (78, 0));
        assert_eq!(split(110), (55, 51));
        assert_eq!(split(120), (76, 40));
        assert_eq!(split(139), (77, 58));
        assert_eq!(split(159), (91, 64));
        assert_eq!(split(160), (98, 58));
        assert_eq!(split(200), (114, 82));
        for w in 60..300 {
            let (l, p) = split(w);
            if p > 0 {
                assert_eq!(l + p, w - 4, "{w}");
                assert!(p >= 40, "{w}");
            }
        }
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
        state.handle_key(
            crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Down,
                crossterm::event::KeyModifiers::NONE,
            ),
            80,
        );
        let r = state.result.clone().expect("kept over a key");
        let at = r.until.unwrap() - crate::dock::RESULT_TTL;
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
                text: "checking the package...".into(),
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
            "   \u{280b} checking the package..."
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
        for (v, head) in [
            (View::Drafts, "draft"),
            (View::Money, "outstanding"),
            (View::History, "warranty"),
        ] {
            let state = UiState {
                view: v,
                ..UiState::default()
            };
            let buf = render(200, 50, &state, true);
            assert!(shell(buf.area, &state).pane.is_none());
            assert!(row(&buf, 2).contains(head), "{v:?}: {}", row(&buf, 2));
        }
    }

    #[test]
    fn empty_list_leaves_the_pane_blank() {
        for w in [120, 200] {
            let text = all(&render(w, 36, &UiState::default(), true));
            assert!(text.contains("nothing needs you"), "{text}");
            assert!(!text.contains("no order selected"), "{text}");
        }
    }

    #[test]
    fn closed_orders_have_an_empty_next_cell() {
        let mut state = sample();
        state.show_closed = true;
        let buf = render(200, 50, &state, true);
        let text = all(&buf);
        for slug in ["o8", "o9"] {
            let (y, line) = line_of(&text, &format!(" {slug} ")).unwrap();
            assert!(!line.contains("none"), "{line}");
            let x = crate::text::width(&line[..line.find("\u{b7}").unwrap()]) as u16;
            assert_eq!(buf[(x, y as u16)].fg, Theme::DARK.dim, "{line}");
        }
        assert!(text.contains("archive"), "open rows keep their next step");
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
    fn shortcuts_panel_replaces_the_input_box() {
        for (w, h) in [(60, 16), (80, 24), (120, 36), (200, 50)] {
            let state = UiState {
                focus: Focus::Panel(Panel::Shortcuts),
                ..UiState::default()
            };
            let buf = render(w, h, &state, true);
            let text = all(&buf);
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
            assert_eq!(s.dock.middle.height, crate::help::panel_height(&state));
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
        assert_eq!(state.handle_key(q, 80), crate::app::Outcome::None);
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

    #[test]
    fn orders_rows_at_80x24_120x36_and_200x50() {
        let state = sample();
        for (w, h, icons) in [
            (80, 24, false),
            (120, 36, true),
            (200, 50, true),
            (80, 24, true),
        ] {
            let buf = render(w, h, &state, icons);
            let body = shell(buf.area, &state).body;
            let list: Vec<String> = (0..h)
                .map(|y| span_text(&buf, y, body.x..body.right()))
                .collect();
            let find = |needle: &str| list.iter().position(|l| l.contains(needle));
            // The selected row: marker, bold slug, chip, overdue days,
            // price; the JOB.md status entry on the next line.
            let y = find("tk-denoise").expect("selected row");
            let row7 = &list[y];
            assert!(row7.starts_with("\u{258e} "), "{w}x{h}: {row7:?}");
            for part in ["delivered", "59d", "0.01"] {
                assert!(row7.contains(part), "{w}x{h}: {part:?} in {row7:?}");
            }
            assert_eq!(row7.contains("await confirm"), w >= 160, "{w}: next column");
            let below = &list[y + 1];
            assert!(below.contains("09-20  预览已发送"), "{w}x{h}: {below:?}");
            assert!(!list.iter().any(|l| l.contains("(no status entry")));
            // Groups in the spec order, each under its heading.
            let owed = find("  owed  3").expect("owed heading");
            let paid = find("  paid  2").expect("paid heading");
            let prog = find("  in progress  1").expect("in progress heading");
            let queued = find("  queued  2").expect("queued heading");
            assert!(
                owed < y && y < paid && paid < prog && prog < queued,
                "{w}x{h}"
            );
            assert!(
                list[owed - 1].trim().is_empty(),
                "a blank row above a group"
            );
            // Archived orders are hidden until `a`.
            assert!(find(" o8 ").is_none());
            // Styles: marker accent, band behind the row, bold slug,
            // unpaid chip, overdue days bold unpaid.
            let y = y as u16;
            let at = |needle: &str| {
                let l = &list[usize::from(y)];
                body.x + crate::text::width(&l[..l.find(needle).unwrap()]) as u16
            };
            assert_eq!(buf[(body.x, y)].fg, Theme::DARK.accent);
            let slug = &buf[(at("tk-denoise"), y)];
            assert_eq!(slug.bg, Theme::DARK.sel);
            assert!(slug.modifier.contains(Modifier::BOLD));
            assert!(!slug.modifier.contains(Modifier::REVERSED));
            assert_eq!(
                buf[(body.right() - 1, y)].bg,
                Theme::DARK.sel,
                "band to the list edge"
            );
            assert_eq!(buf[(at("delivered"), y)].fg, Theme::DARK.unpaid);
            let days = &buf[(at("59d"), y)];
            assert_eq!(days.fg, Theme::DARK.unpaid);
            assert!(days.modifier.contains(Modifier::BOLD));
            // Unselected rows are not bold.
            let (y6, l6) = list
                .iter()
                .enumerate()
                .find(|(_, l)| l.contains(" o6 "))
                .unwrap();
            let x6 = body.x + crate::text::width(&l6[..l6.find("o6").unwrap()]) as u16;
            assert!(!buf[(x6, y6 as u16)].modifier.contains(Modifier::BOLD));
        }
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

    #[test]
    fn chinese_titles_are_cut_by_width() {
        let state = sample();
        for (w, h, title) in [(80, 24, 21), (120, 36, 19), (200, 50, 40)] {
            let buf = render(w, h, &state, true);
            let body = shell(buf.area, &state).body;
            let (y, list_part) = (0..h)
                .map(|y| (y, span_text(&buf, y, body.x..body.right())))
                .find(|(_, l)| l.contains("tk-denoise"))
                .unwrap();
            let start = list_part.find("图像去噪").expect("title shown");
            let shown = &list_part[start..];
            assert!(
                shown.contains('\u{2026}'),
                "cut with an ellipsis: {list_part}"
            );
            assert!(
                crate::text::width(shown.trim_end()) <= title,
                "{w}: {shown:?} in {title} cells"
            );
            assert!(crate::text::width(shown.trim_end()) >= title - 1);
            // Nothing of the list row spills into the gutter.
            if let Some(pane) = shell(buf.area, &state).pane {
                for x in body.right()..pane.x {
                    assert_eq!(buf[(x, y)].symbol(), " ", "gutter at {x}");
                }
            }
        }
        // The full title is in the detail pane header.
        let text = all(&render(200, 50, &state, true));
        assert!(text.contains("图像去噪与超分辨率批处理工具开发及交付, 含批量脚本"));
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
        let state = rich();
        let buf = render(200, 50, &state, true);
        let pane = shell(buf.area, &state).pane.unwrap();
        let rows: Vec<String> = (0..50)
            .map(|y| {
                span_text(&buf, y, pane.x..pane.right())
                    .trim_end()
                    .to_string()
            })
            .collect();
        let text = rows.join("\n");
        for s in [
            "tk-denoise \u{b7} \u{f0ad} tool \u{b7} xianyu",
            "delivered \u{b7} 59 days in status",
            "price          800 CNY",
            "cut             60%",
            "take-home      480 CNY",
            "Next",
            "Packages  1",
            "  ftir-polymer-analysis-delivery-2026-08-26",
            "  full \u{b7} sent \u{b7} oss \u{b7} 08-26  go.jczhang.cc/0a1b2c3d",
            "Latest status  1",
            "  09-20  预览已发送, 等客户确认.",
            "Client questions  1",
            "  ? 09-21  输出 PNG 还是 TIFF?",
            "Requirement changes  1",
            "Notes  1",
            "  09-21  client paid half",
            "Scorecard",
            "  score 4/5  \u{b7}  3 decisions  \u{b7}  0 repeat questions  \u{b7}  1 cleanup",
        ] {
            assert!(text.contains(s), "{s:?}\n{text}");
        }
        let next = rows
            .iter()
            .find(|l| l.contains("await client confirmation"))
            .unwrap();
        assert!(next.ends_with("p paid"), "{next:?}");
        // Headings bold, link underlined.
        let (hy, _) = rows
            .iter()
            .enumerate()
            .find(|(_, l)| l.starts_with("Packages"))
            .unwrap();
        assert!(buf[(pane.x, hy as u16)].modifier.contains(Modifier::BOLD));
        let (ly, l) = rows
            .iter()
            .enumerate()
            .find(|(_, l)| l.contains("go.jczhang"))
            .unwrap();
        let lx = pane.x + crate::text::width(&l[..l.find("go.jczhang").unwrap()]) as u16;
        assert!(buf[(lx, ly as u16)].modifier.contains(Modifier::UNDERLINED));
        // Overdue days are bold unpaid.
        let (sy, l) = rows
            .iter()
            .enumerate()
            .find(|(_, l)| l.contains("59 days"))
            .unwrap();
        let sx = pane.x + crate::text::width(&l[..l.find("59 days").unwrap()]) as u16;
        assert_eq!(buf[(sx, sy as u16)].fg, Theme::DARK.unpaid);
        // The empty sections are named once, together.
        let state = sample();
        let text = all(&render(200, 50, &state, true));
        assert!(
            text.contains("no packages \u{b7} no client questions \u{b7} no requirement changes"),
            "{text}"
        );
        assert!(!text.contains("(none)"));
        // Narrow: Enter shows the same detail full screen.
        let narrow = UiState {
            detail_open: true,
            ..rich()
        };
        let text = all(&render(80, 24, &narrow, false));
        assert!(text.contains("tk-denoise") && text.contains("Next"));
    }

    #[test]
    fn pane_at_120x36_keeps_links_whole_and_titles_long() {
        let state = rich();
        let buf = render(120, 36, &state, true);
        let s = shell(buf.area, &state);
        let pane = s.pane.unwrap();
        assert_eq!((s.body.width, pane.width), (76, 40));
        let rows: Vec<String> = (pane.y..pane.bottom())
            .map(|y| span_text(&buf, y, pane.x..pane.right()).trim().to_string())
            .collect();
        for r in &rows {
            assert!(crate::text::width(r) != 1, "a one-character row: {rows:?}");
        }
        assert!(
            rows.iter().any(|r| r == "go.jczhang.cc/0a1b2c3d"),
            "{rows:?}"
        );
        // Pane entries are capped at 2 rows, the second ending in an ellipsis.
        let at = rows.iter().position(|r| r.starts_with("08-21")).unwrap();
        assert!(rows[at + 1].ends_with('\u{2026}'), "{rows:?}");
        // Every unselected order row shows at least 18 cells of its title.
        for r in state.order_list() {
            if r.order.id == 7 {
                continue;
            }
            let slug = format!(" {} ", r.order.slug);
            let l = (0..36)
                .map(|y| span_text(&buf, y, s.body.x..s.body.right()))
                .find(|l| l.contains(&slug))
                .unwrap();
            let title = l[l.find("Order ").unwrap()..].trim_end();
            assert!(
                crate::text::width(title) >= 18 || title == r.order.title,
                "{l:?}"
            );
        }
    }

    #[test]
    fn full_screen_detail_scrolls_to_every_section() {
        let mut state = UiState {
            detail_open: true,
            ..rich()
        };
        // A long note list and a multi-line change, so it overflows 24 rows.
        for r in &mut state.data.orders {
            if r.order.id == 7 {
                r.notes = crate::data::parse_notes(
                    &(1..=5)
                        .map(|i| {
                            format!("[2026-09-2{i}T10:00:00Z] note number {i} with some words\n")
                        })
                        .collect::<String>(),
                );
            }
        }
        let press = |s: &mut UiState, code| {
            s.handle_key(
                crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE),
                80,
            )
        };
        let text = all(&render(80, 24, &state, false));
        assert!(text.contains("more  PgDn"), "{text}");
        assert!(!text.contains("Scorecard"), "{text}");
        let mut seen = String::new();
        for _ in 0..5 {
            press(&mut state, crossterm::event::KeyCode::PageDown);
            seen.push_str(&all(&render(80, 24, &state, false)));
        }
        for s in ["Notes", "note number 5", "Scorecard", "score 4", "PgUp"] {
            assert!(seen.contains(s), "{s}: {seen}");
        }
        // Moving the selection starts the next order at the top.
        press(&mut state, crossterm::event::KeyCode::Down);
        assert_eq!(state.detail_scroll.offset, 0);
        // Continuation rows keep the item indent.
        let narrow = all(&render(40, 40, &state, false));
        for l in narrow.lines() {
            assert!(!l.starts_with(" report"), "{l}");
        }
    }

    #[test]
    fn light_theme_band_marker_and_status_colours() {
        let mut state = sample();
        let buf = render_with(80, 24, &state, false, Theme::LIGHT);
        let text = all(&buf);
        let (y, row7) = line_of(&text, "tk-denoise").unwrap();
        let y = y as u16;
        assert!(row7.starts_with(" \u{258e}"), "selection marker: {row7}");
        assert_eq!(buf[(1, y)].fg, Theme::LIGHT.accent);
        let x = crate::text::width(&row7[..row7.find("tk-denoise").unwrap()]) as u16;
        assert_eq!(buf[(x, y)].bg, Theme::LIGHT.sel);
        let chip_x = crate::text::width(&row7[..row7.find("delivered").unwrap()]) as u16;
        assert_eq!(buf[(chip_x, y)].fg, Theme::LIGHT.unpaid);
        // The second line: on the band, marker too, date and entry muted.
        let below = text.lines().nth(usize::from(y) + 1).unwrap();
        assert!(below.starts_with(" \u{258e}"), "{below}");
        let sx = crate::text::width(&below[..below.find("预览").unwrap()]) as u16;
        assert_eq!(buf[(sx, y + 1)].fg, Theme::LIGHT.muted);
        assert_eq!(buf[(sx, y + 1)].bg, Theme::LIGHT.sel);
        // Paid in warranty is amber; paid with the warranty over is muted.
        let mut paid = 0;
        for r in &state.data.orders {
            if r.order.status == gig_core::models::OrderStatus::Paid {
                paid += 1;
                let (py, l) = line_of(&text, &format!(" {} ", r.order.slug)).unwrap();
                let px = crate::text::width(&l[..l.find("paid").unwrap()]) as u16;
                let want = if r.next_action == "archive" {
                    Theme::LIGHT.muted
                } else {
                    Theme::LIGHT.warranty
                };
                assert_eq!(buf[(px, py as u16)].fg, want, "{}", r.order.slug);
            }
        }
        assert_eq!(paid, 2, "one in warranty, one to archive");
        state.view = View::History;
        let buf = render_with(120, 36, &state, true, Theme::LIGHT);
        let text = all(&buf);
        assert!(
            text.contains("2026-10-10") && text.contains("4/5"),
            "{text}"
        );
        // Archived rows entirely in `archived`.
        let (ay, l) = line_of(&text, " o8 ").unwrap();
        let ax = crate::text::width(&l[..l.find("o8").unwrap()]) as u16;
        assert_eq!(buf[(ax, ay as u16)].fg, Theme::LIGHT.archived);
        // Empty cells are dim dots, never `-`.
        let (_, l2) = line_of(&text, " o2 ").unwrap();
        assert!(l2.contains('\u{b7}') && !l2.contains(" - "), "{l2}");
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
    fn money_matches_mockup_17_3() {
        let state = money_state();
        let buf = render(120, 36, &state, true);
        let rows: Vec<String> = (0..36)
            .map(|y| row(&buf, y).trim_end().to_string())
            .collect();
        assert_eq!(rows[2], " outstanding                            received in September                  received in 2026");
        assert_eq!(rows[3], " 1,600 CNY                              0 CNY                                  29,550 CNY");
        assert_eq!(rows[4], " take-home 960 \u{b7} 2 orders               take-home 0                            take-home 17,730 \u{b7} 4 months");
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
        assert_eq!(rows[23], " Outstanding  2               1,600");
        assert_eq!(
            rows[24],
            "     order                      CNY  since  title"
        );
        assert!(
            rows[25].starts_with(" \u{258e} \u{f0ad} o7                         800    34d  "),
            "{:?}",
            rows[25]
        );
        // Colours: current month's zero footprint in bar_now, past bars in
        // bar, labels not in the bar colour, owed value bold unpaid.
        assert_eq!(buf[(104, 19)].fg, Theme::DARK.bar_now);
        assert_eq!(buf[(3, 19)].fg, Theme::DARK.dim);
        assert_eq!(buf[(1, 19)].fg, Theme::DARK.border);
        assert_eq!(buf[(76, 9)].fg, Theme::DARK.bar);
        assert_eq!(buf[(76, 8)].fg, Theme::DARK.text);
        assert_eq!(buf[(1, 3)].fg, Theme::DARK.unpaid);
        assert!(buf[(1, 3)].modifier.contains(Modifier::BOLD));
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
            state.handle_key(
                crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::Down,
                    crossterm::event::KeyModifiers::NONE,
                ),
                120,
            );
        }
        assert_eq!(state.selected_owed(), Some(119));
        let text = all(&render(120, 36, &state, false));
        let (_, l) = line_of(&text, "owed-19").expect("selected row in view");
        assert!(l.starts_with(" \u{258e}"), "{l}");
        // `f` does nothing in Money.
        let f = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('f'),
            crossterm::event::KeyModifiers::NONE,
        );
        state.handle_key(f, 80);
        assert_eq!(state.focus, Focus::List);
    }

    fn new_order_popup(error: bool) -> popup::Popup {
        use crate::popup::{Field, Form};
        let mut slug = Field::text("slug", "ftir-polymer-v2");
        if error {
            slug.error = Some("slug already exists".into());
        }
        popup::Popup::Form(Form::new(
            "new order",
            crate::actions::FormKind::NewOrder,
            vec![
                slug,
                Field::text("title", "高分子薄膜 FTIR 二期"),
                Field::text("price", ""),
                Field::select("type", &["tool", "cv_ml"], "cv_ml"),
                Field::toggle("from draft", false),
                Field::editor("client words", ""),
            ],
        ))
    }

    #[test]
    fn popups_scrim_the_screen_and_fix_cut_glyphs() {
        for (w, h) in [(80, 24), (120, 36), (200, 50)] {
            let state = UiState {
                popup: Some(new_order_popup(false)),
                ..sample()
            };
            let buf = render(w, h, &state, true);
            // The box: 64 wide (or W - 4), top on the upper third.
            let top = (0..h).find(|&y| row(&buf, y).contains("\u{256d}")).unwrap();
            let r = row(&buf, top);
            let left = crate::text::width(&r[..r.find('\u{256d}').unwrap()]) as u16;
            let width = 64.min(w - 4);
            assert_eq!(left, (w - width) / 2, "{w}x{h}");
            let height = (top..h)
                .find(|&y| row(&buf, y).contains('\u{256f}'))
                .unwrap()
                + 1
                - top;
            assert_eq!(top, ((h - height) / 3).max(1), "{w}x{h}");
            let rect = Rect::new(left, top, width, height);
            for y in 0..h {
                for x in 0..w {
                    let c = &buf[(x, y)];
                    // The backend never styles the trailing half of a
                    // wide glyph.
                    let trailing = x > 0 && crate::text::width(buf[(x - 1, y)].symbol()) > 1;
                    if rect.contains((x, y).into()) || trailing {
                        continue;
                    }
                    assert_eq!(c.fg, Theme::DARK.dim, "{w}x{h} scrim at {x},{y}");
                    assert!(!c.modifier.contains(Modifier::BOLD | Modifier::UNDERLINED));
                }
            }
            // No half glyph on either side of the box.
            for y in rect.top()..rect.bottom() {
                assert_ne!(buf[(rect.right(), y)].symbol(), "", "{w}x{h} at row {y}");
                let l = buf[(rect.left() - 1, y)].symbol();
                assert!(
                    crate::text::width(l) <= 1,
                    "{w}x{h} wide glyph cut at row {y}"
                );
            }
            // The fill is `surface`.
            assert_eq!(buf[(left + 3, top + 1)].bg, Theme::DARK.surface);
        }
    }

    #[test]
    fn form_anatomy() {
        let state = UiState {
            popup: Some(new_order_popup(true)),
            ..UiState::default()
        };
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let icons = Icons::new(true);
        let theme = Theme::DARK;
        term.draw(|f| {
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
        let buf = term.backend().buffer().clone();
        let text = all(&buf);
        let (y, slug) = line_of(&text, "ftir-polymer-v2").unwrap();
        let y = y as u16;
        // Marker in the padding, label right-aligned in 14 cells, the band.
        assert!(
            slug.contains("\u{2502}\u{258e}           slug  ftir-polymer-v2"),
            "{slug}"
        );
        let mx = crate::text::width(&slug[..slug.find('\u{258e}').unwrap()]) as u16;
        assert_eq!(buf[(mx, y)].fg, Theme::DARK.accent);
        assert_eq!(buf[(mx + 30, y)].bg, Theme::DARK.sel);
        // The validation line under the value.
        let below = text.lines().nth(usize::from(y) + 1).unwrap();
        assert!(
            below.contains("                  ! slug already exists"),
            "{below}"
        );
        // Placeholder, select arrows, toggle, editor hint, footer.
        for s in [
            "price  e.g. 800",
            "type  \u{2039} cv_ml \u{203a}",
            "from draft  [ ] no",
            "client words  Enter opens $EDITOR",
            "Tab next  Space choose  Enter submit  Esc cancel",
        ] {
            assert!(text.contains(s), "{s}\n{text}");
        }
        let (py, p) = line_of(&text, "e.g. 800").unwrap();
        let px = crate::text::width(&p[..p.find("e.g.").unwrap()]) as u16;
        assert!(buf[(px, py as u16)].modifier.contains(Modifier::ITALIC));
        // The terminal cursor sits after the typed slug.
        let cur = term.get_cursor_position().unwrap();
        let sx = crate::text::width(&slug[..slug.find("sers").unwrap()]) as u16;
        assert_eq!((cur.x, cur.y), (sx + 15, y));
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

    #[test]
    fn every_view_every_theme_every_size() {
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
        states.push(UiState {
            focus: Focus::Panel(Panel::Shortcuts),
            ..base.clone()
        });
        states.push(UiState {
            focus: Focus::Input(InputMode::Filter),
            filters: ["o".into(), String::new(), String::new(), String::new()],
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
                text: "checking the package...".into(),
                since: Instant::now(),
            }),
            error: Some("db: locked".into()),
            ..base.clone()
        });
        states.push(UiState {
            popup: Some(new_order_popup(true)),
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
        let mut themes: Vec<Theme> = Theme::BUILTIN.to_vec();
        themes.push(Theme::DARK.for_mode(crate::theme::ColorMode::NoColor));
        themes.push(Theme::DARK.for_mode(crate::theme::ColorMode::Indexed));
        for theme in &themes {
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
                        // The key texts: the header, and the status line
                        // unless a popup scrims and covers it.
                        assert!(row(&buf, 0).contains("gig"), "{w}x{h}");
                        if st.popup.is_none() {
                            assert!(row(&buf, h - 1).contains("\u{25b8}\u{25b8}"), "{w}x{h}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn toggle_and_filter_change_the_rows() {
        let mut state = sample();
        state.show_closed = true;
        let text = all(&render(80, 30, &state, false));
        assert!(line_of(&text, " o8 ").is_some(), "archived shown with a");
        state.filters[0] = "denoise".into();
        let text = all(&render(80, 24, &state, false));
        assert!(line_of(&text, "tk-denoise").is_some());
        assert!(line_of(&text, " o6 ").is_none());
        state.filters[0] = "nothing-matches".into();
        let text = all(&render(80, 24, &state, false));
        assert!(text.contains("no order matches the filter"));
    }

    #[test]
    fn selection_stays_visible_in_a_short_terminal() {
        let mut state = sample();
        state.selected = Some(2); // last row (queued, newest)
        let buf = render(80, 16, &state, false);
        let text = all(&buf);
        assert!(line_of(&text, "o2 ").is_some(), "{text}");
        // Sticky heading: the first row under the header names the group
        // of the first visible order.
        assert_eq!(row(&buf, 2).split_whitespace().next(), Some("order"));
        for h in 16..30 {
            let buf = render(80, h, &state, false);
            let first = (3..h)
                .map(|y| row(&buf, y))
                .find(|l| !l.trim().is_empty())
                .unwrap();
            let heading = ["owed  ", "paid  ", "in progress  ", "queued  "]
                .iter()
                .any(|w| first.starts_with(&format!("   {w}")));
            assert!(heading, "{h}: {first:?}");
            assert!(all(&buf).contains(" o2 "), "{h}");
        }
    }

    #[test]
    fn history_money_and_drafts_render() {
        let mut state = sample();
        state.view = View::History;
        let text = all(&render(200, 50, &state, true));
        assert!(text.contains("4/5"), "scorecard score");
        assert!(line_of(&text, " o8 ").is_some(), "archived in history");

        state.view = View::Drafts;
        state.data.drafts.push(gig_core::models::Draft {
            id: 1,
            slug: "dr-ocr".into(),
            title: Some("发票识别".into()),
            material_path: Some("/mnt/m/ocr".into()),
            project_type: None,
            notes_dir: "/nonexistent".into(),
            status: gig_core::models::DraftStatus::Open,
            drop_reason: None,
            notes_snapshot: None,
            promoted_order_id: None,
            created_at: "2026-09-19T00:00:00Z".into(),
            closed_at: None,
        });
        let text = all(&render(80, 24, &state, false));
        let (_, l) = line_of(&text, "dr-ocr").unwrap();
        assert!(l.contains("10d") && l.contains("发票识别") && l.contains("/mnt/m/ocr"));
    }

    fn settings_state() -> UiState {
        use gig_core::config::Config;
        let file = Config::default();
        let mut running = file.clone();
        running.tui.icons = false;
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/x".into());
        let mut s = crate::settings::Settings::new(
            Ok(file),
            &running,
            &std::path::Path::new(&home).join(".config/gig/config.toml"),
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
            assert_eq!(buf[(1, y)].symbol(), crate::views::SELECTED_MARK);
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
    fn a_result_keeps_its_colour_over_a_popup() {
        let mut state = picker_state("gig-dark");
        state.result = Some(ResultLine::warning(
            "c copies a built-in; mocha-soft is a theme file already",
        ));
        let buf = render(120, 36, &state, true);
        let y = shell(buf.area, &state).dock.activity.y;
        let x = col_of(&buf, y, "c copies");
        assert_eq!(buf[(x - 2, y)].fg, Theme::DARK.warranty, "bullet");
        assert_eq!(buf[(x, y)].fg, Theme::DARK.text, "not scrimmed");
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
            // Five swatches: bg (`Aa` in the theme's text on its bg, so
            // it shows on any popup fill), text, accent, unpaid, warranty.
            let x = l.find("Aa ").map(|b| l[..b].chars().count()).unwrap() as u16;
            let t = Theme::DARK;
            let aa = &buf[(x, y as u16)];
            assert_eq!((aa.fg, aa.bg), (t.text, t.bg), "bg swatch");
            for (k, c) in [t.bg, t.text, t.accent, t.unpaid, t.warranty]
                .iter()
                .enumerate()
                .skip(1)
            {
                assert_eq!(buf[(x + 3 * k as u16, y as u16)].fg, *c, "swatch {k}");
            }
            assert!(text.contains("Enter keep  c copy  Esc restore"), "{text}");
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
