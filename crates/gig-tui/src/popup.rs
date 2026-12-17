//! Action popups: messages (an upload's link, a new order's files, a
//! NOTES.md tail) and upload progress. Confirmations are numbered dialogs
//! and forms are docked in the dock (`dialog`, `form`). Pure state plus
//! drawing; the gig-core calls live in `actions` and `app`.

use crate::mouse::{Hits, Pane};
use crate::text;
use crate::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use ratatui::Frame;
use std::cell::Cell;

/// Vertical scroll of a long popup body. `max` is written by the renderer
/// (it knows the wrapped height), so keys clamp against the last drawn size.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scroll {
    pub offset: u16,
    pub max: Cell<u16>,
}

impl Scroll {
    /// Up/Down/PgUp/PgDn/Home/End (and j/k); true when the key was a
    /// scroll key. An offset past the end (set to open at the bottom)
    /// counts as the end.
    pub(crate) fn key(&mut self, code: KeyCode) -> bool {
        let max = self.max.get();
        self.offset = self.offset.min(max);
        let page = 10;
        self.offset = match code {
            KeyCode::Up | KeyCode::Char('k') => self.offset.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.offset.saturating_add(1),
            KeyCode::PageUp => self.offset.saturating_sub(page),
            KeyCode::PageDown => self.offset.saturating_add(page),
            KeyCode::Home => 0,
            KeyCode::End => max,
            _ => return false,
        }
        .min(max);
        true
    }
    /// Scroll by `rows` (negative: up), clamped to the last drawn size
    /// (the mouse wheel).
    pub(crate) fn by(&mut self, rows: i32) {
        let max = i32::from(self.max.get());
        let at = i32::from(self.offset).min(max) + rows;
        self.offset = at.clamp(0, max) as u16;
    }
}

/// What a popup shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Popup {
    /// A running upload. Drawn by the blocking upload loop, which reads no
    /// keys, so it never closes by key.
    Progress {
        title: String,
        /// Bytes sent and total, as the uploader reports them (S3 per part,
        /// baidupcs per baidupcs-go progress line); total 0 means it has
        /// not reported yet (a single PUT reports only at the end): show a
        /// spinner.
        sent: u64,
        total: u64,
        /// Spinner frame counter.
        frame: usize,
    },
    /// Information to read (an archive preview, a new order's files, a
    /// NOTES.md tail, an upload's link); Enter/Esc/q/Space closes, scroll
    /// keys scroll. Results and refusals go to the activity line instead.
    Message {
        title: String,
        lines: Vec<String>,
        scroll: Scroll,
    },
}

/// What a key press in a popup asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupKey {
    None,
    Close,
}

impl Popup {
    pub fn message(title: impl Into<String>, lines: Vec<String>) -> Self {
        Popup::Message {
            title: title.into(),
            lines,
            scroll: Scroll::default(),
        }
    }

    /// A message opened scrolled to its end (the newest lines of a tail).
    pub fn message_at_end(title: impl Into<String>, lines: Vec<String>) -> Self {
        let mut p = Self::message(title, lines);
        if let Popup::Message { scroll, .. } = &mut p {
            scroll.offset = u16::MAX;
        }
        p
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> PopupKey {
        if matches!(self, Popup::Progress { .. }) {
            return PopupKey::None;
        }
        if key.code == KeyCode::Esc {
            return PopupKey::Close;
        }
        match self {
            Popup::Progress { .. } => PopupKey::None,
            Popup::Message { scroll, .. } => match key.code {
                KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char(' ') => PopupKey::Close,
                code => {
                    scroll.key(code);
                    PopupKey::None
                }
            },
        }
    }
}

/// Frame and title colour of a popup (TUI-DESIGN.md section 12.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Information, the theme picker: `border`.
    Plain,
    /// A running upload: `warranty`.
    External,
}

impl Tone {
    fn color(self, t: &Theme) -> ratatui::style::Color {
        match self {
            Tone::Plain => t.border,
            Tone::External => t.warranty,
        }
    }
}

/// Dim everything already drawn: fg to `dim`, bold and underline removed,
/// backgrounds kept (section 12.2). Under NO_COLOR only the modifiers go.
pub fn scrim(frame: &mut Frame, theme: &Theme) {
    let buf = frame.buffer_mut();
    let area = buf.area;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            if !theme.no_color() {
                cell.set_fg(theme.dim);
            }
            let m = cell.modifier - Modifier::BOLD - Modifier::UNDERLINED;
            cell.modifier = m;
        }
    }
}

/// Rows and cells between the frame and the content.
const PAD_Y: u16 = 1;
pub(crate) const PAD_X: u16 = 2;

/// Where a popup of `width` x `height` goes: centred horizontally, its top
/// on the upper third, inside `area` less one row.
pub fn place(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height.saturating_sub(2).max(1));
    let x = area.x + (area.width - width) / 2;
    let y = area.y
        + ((area.height.saturating_sub(height)) / 3)
            .max(1)
            .min(area.height - height);
    Rect::new(x, y, width, height)
}

/// Scrim, clear, frame and fill a popup for `rows` rows of content and
/// return the padded content area. `width` is the outer width. The popup
/// becomes the mouse's modal layer: a click outside it closes it.
#[allow(clippy::too_many_arguments)]
pub fn open(
    frame: &mut Frame,
    area: Rect,
    width: u16,
    rows: u16,
    title: &str,
    tone: Tone,
    theme: &Theme,
    hits: &Hits,
) -> Rect {
    scrim(frame, theme);
    let rect = place(area, width, rows.saturating_add(2 + 2 * PAD_Y));
    hits.modal(rect);
    frame.render_widget(Clear, rect);
    // A wide glyph cut by the popup edge leaves half a character on screen.
    let buf = frame.buffer_mut();
    for y in rect.top()..rect.bottom() {
        if rect.left() > buf.area.left() {
            let left = &mut buf[(rect.left() - 1, y)];
            if text::width(left.symbol()) > 1 {
                left.set_symbol(" ");
            }
        }
        if rect.right() < buf.area.right() {
            let right = &mut buf[(rect.right(), y)];
            if right.symbol().is_empty() {
                right.set_symbol(" ");
            }
        }
    }
    let color = tone.color(theme);
    let title_style = match tone {
        Tone::Plain => theme.title(),
        _ => theme.title().fg(color),
    };
    let fill = if theme.no_color() {
        Style::new()
    } else {
        Style::new().bg(theme.surface).fg(theme.text)
    };
    // `╭─ title ─╮`: one edge cell before the padded title (section 12.1).
    let border = Style::new().fg(color);
    let max_title = usize::from(rect.width.saturating_sub(7));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Line::from(vec![
            Span::styled("\u{2500}", border),
            Span::styled(
                format!(" {} ", text::truncate(title, max_title)),
                title_style,
            ),
        ]))
        .style(fill);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    Rect {
        x: inner.x + PAD_X,
        y: inner.y + PAD_Y,
        width: inner.width.saturating_sub(2 * PAD_X),
        height: inner.height.saturating_sub(2 * PAD_Y),
    }
}

/// Outer width of section 12.1, before clamping to the frame.
const NOTE_WIDTH: u16 = 56;

/// A key hint line: keys bold `key`, labels `muted`, pairs 2 apart.
pub(crate) fn hint_line(t: &Theme, pairs: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (k, label)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(k.to_string(), t.key()));
        spans.push(Span::styled(format!(" {label}"), t.muted()));
    }
    Line::from(spans)
}

pub fn render(frame: &mut Frame, area: Rect, popup: &Popup, theme: &Theme, hits: &Hits) {
    let t = theme;
    let (width, tone) = match popup {
        Popup::Progress { .. } => (NOTE_WIDTH, Tone::External),
        Popup::Message { .. } => (NOTE_WIDTH, Tone::Plain),
    };
    let width = width.min(area.width.saturating_sub(4)).max(12);
    // Content width inside the frame and the padding.
    let inner_w = usize::from(width.saturating_sub(2 + 4)).max(1);
    let (title, body, footer, scroll): (String, Vec<Line>, Line, Option<&Scroll>) = match popup {
        Popup::Progress {
            title,
            sent,
            total,
            frame: n,
        } => (
            title.clone(),
            progress_lines(*sent, *total, *n, t, inner_w),
            Line::from(Span::styled("one upload at a time, keys wait", t.muted())),
            None,
        ),
        Popup::Message {
            title,
            lines,
            scroll,
        } => (
            title.clone(),
            message_lines(lines, t, inner_w),
            hint_line(t, &[("Enter", "close")]),
            Some(scroll),
        ),
    };
    // Body, a blank row, the footer.
    let want = (body.len() as u16).saturating_add(2);
    let inner = open(frame, area, width, want, &title, tone, t, hits);
    let footer_y = inner.bottom().saturating_sub(1);
    let body_h = inner.height.saturating_sub(2);
    // Mouse: the body scrolls under the wheel.
    if let Some(m) = hits.map().modal {
        hits.pane(m, Pane::Popup);
    }
    if inner.height > 0 {
        hits.hints(inner.x, footer_y, &footer, inner.right());
    }
    let hidden = (body.len() as u16).saturating_sub(body_h);
    let offset = match scroll {
        Some(s) => {
            s.max.set(hidden);
            s.offset.min(hidden)
        }
        None => 0,
    };
    let mut footer = footer;
    if hidden > 0 {
        let more = if scroll.is_some() {
            format!(
                "   \u{2191}\u{2193} scroll {}/{}",
                offset + body_h.min(body.len() as u16),
                body.len()
            )
        } else {
            format!("   \u{2193} {hidden} more")
        };
        footer.push_span(Span::styled(more, t.muted()));
    }
    frame.render_widget(
        Paragraph::new(body).scroll((offset, 0)),
        Rect {
            x: inner.x.saturating_sub(PAD_X),
            width: inner.width + PAD_X,
            height: body_h,
            ..inner
        },
    );
    if inner.height > 0 {
        frame.render_widget(
            Paragraph::new(footer),
            Rect::new(inner.x, footer_y, inner.width, 1),
        );
    }
}

/// `label: value` split, for lines that read as facts.
fn fact(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once(": ")?;
    let is_label = !k.is_empty()
        && k.len() <= 16
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c == ' ' || c == '_');
    is_label.then_some((k, v))
}

/// Rows of text wrapped at `width`, indented by the 2-cell padding.
fn rows(text: &str, style: Style, width: usize) -> Vec<Line<'static>> {
    text.split('\n')
        .flat_map(|l| text::wrap(l, width))
        .map(|r| Line::from(vec![gap(PAD_X), Span::styled(r, style)]))
        .collect()
}

fn gap(n: u16) -> Span<'static> {
    Span::raw(" ".repeat(usize::from(n)))
}

/// Result and information lines: facts as muted label and text value,
/// links underlined, clipboard notes muted. A refusal's first line (its
/// code) is bold.
fn message_lines(lines: &[String], t: &Theme, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for l in lines {
        let looks_like_link = !l.contains(' ') && (l.contains("://") || l.starts_with("go."));
        if looks_like_link {
            out.extend(rows(l, t.link(), width));
        } else if l.starts_with("copied to")
            || l.starts_with("clipboard unavailable")
            || l.starts_with("  ")
        {
            out.extend(rows(l, t.muted(), width));
        } else if let Some((k, v)) = fact(l) {
            let lead = format!("{k}  ");
            let mut spans = vec![gap(PAD_X), Span::styled(lead.clone(), t.muted())];
            let first = text::wrap(v, width.saturating_sub(text::width(&lead)));
            let hang = PAD_X as usize + text::width(&lead);
            for (j, r) in first.into_iter().enumerate() {
                if j == 0 {
                    spans.push(Span::styled(r, t.text()));
                    out.push(Line::from(std::mem::take(&mut spans)));
                } else {
                    out.push(Line::from(vec![
                        Span::raw(" ".repeat(hang)),
                        Span::styled(r, t.text()),
                    ]));
                }
            }
        } else {
            out.extend(rows(l, t.text(), width));
        }
    }
    out
}

const SPINNER: [&str; 10] = [
    "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}", "\u{2827}",
    "\u{2807}", "\u{280f}",
];

/// Partial cells of the progress fill: `▏▎▍▌▋▊▉`.
const PARTS: [&str; 7] = [
    "\u{258f}", "\u{258e}", "\u{258d}", "\u{258c}", "\u{258b}", "\u{258a}", "\u{2589}",
];

/// The fill on its track, the percentage and the sizes; or the spinner
/// while the uploader has not reported yet.
fn progress_lines(
    sent: u64,
    total: u64,
    frame: usize,
    t: &Theme,
    width: usize,
) -> Vec<Line<'static>> {
    let line = if total == 0 {
        Line::from(vec![
            gap(PAD_X),
            Span::styled(SPINNER[frame % SPINNER.len()], t.accent()),
            Span::styled(" uploading", t.muted()),
        ])
    } else {
        let ratio = (sent as f64 / total as f64).clamp(0.0, 1.0);
        let pct = format!("  {:>3}%", (ratio * 100.0).round() as u64);
        let sizes = format!(
            "  {} / {}",
            crate::upload::human_size(sent.min(total)),
            crate::upload::human_size(total)
        );
        let bar = width
            .saturating_sub(text::width(&pct) + text::width(&sizes))
            .clamp(1, 40);
        let eighths = (bar as f64 * 8.0 * ratio).round() as usize;
        let (full, part) = (eighths / 8, eighths % 8);
        let mut fill = "\u{2588}".repeat(full);
        let mut used = full;
        if part > 0 && used < bar {
            fill.push_str(PARTS[part - 1]);
            used += 1;
        }
        Line::from(vec![
            gap(PAD_X),
            Span::styled(fill, t.accent()),
            Span::styled("\u{2500}".repeat(bar - used), t.border()),
            Span::styled(pct, t.text()),
            Span::styled(sizes, t.muted()),
        ])
    };
    vec![line]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn renders_inside_small_frames() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let popups = [
            Popup::message("m", vec!["x".repeat(300)]),
            Popup::Progress {
                title: "uploading a-v1".into(),
                sent: 5,
                total: 10,
                frame: 0,
            },
            Popup::Progress {
                title: "uploading a-v1".into(),
                sent: 0,
                total: 0,
                frame: 3,
            },
        ];
        for (w, h) in [(80, 24), (30, 8), (200, 50)] {
            for p in &popups {
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|f| render(f, f.area(), p, &Theme::DARK, &Hits::default()))
                    .unwrap();
                let buf = term.backend().buffer();
                let text: String = buf.content().iter().map(|c| c.symbol()).collect();
                assert!(text.contains('\u{256d}'), "rounded corner at {w}x{h}");
            }
        }
    }

    #[test]
    fn long_paths_keep_the_close_hint_visible() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let long = format!("  /home/jc/dev/{}/.gig/JOB.md", "very-long-slug-".repeat(8));
        let p = Popup::message(
            "new order",
            vec!["created files:".into(), long.clone(), long],
        );
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| render(f, f.area(), &p, &Theme::DARK, &Hits::default()))
            .unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("close"), "{text}");
    }

    fn screen(p: &Popup, w: u16, h: u16) -> String {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(f, f.area(), p, &Theme::DARK, &Hits::default()))
            .unwrap();
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn long_messages_scroll_and_keep_the_hint() {
        let lines: Vec<String> = (1..=40).map(|i| format!("dirty file {i:02}")).collect();
        let mut p = Popup::message("archive preview", lines);
        let text = screen(&p, 80, 24);
        assert!(text.contains("dirty file 01"));
        assert!(!text.contains("dirty file 40"));
        assert!(text.contains("close"), "hint pinned");
        assert!(text.contains("scroll 16/40"), "{text}");
        // End scrolls to the bottom (max set by the last render).
        assert_eq!(p.handle_key(key(KeyCode::End)), PopupKey::None);
        let text = screen(&p, 80, 24);
        assert!(text.contains("dirty file 40"));
        assert!(!text.contains("dirty file 01"));
        // Scrolling never passes the end; Up comes straight back.
        p.handle_key(key(KeyCode::Down));
        p.handle_key(key(KeyCode::Up));
        let text = screen(&p, 80, 24);
        assert!(!text.contains("dirty file 40") && text.contains("dirty file 39"));
        assert_eq!(p.handle_key(key(KeyCode::Enter)), PopupKey::Close);
    }

    #[test]
    fn progress_ignores_keys_and_draws_a_bar_or_spinner() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut p = Popup::Progress {
            title: "uploading a-v1".into(),
            sent: 3 * 1024 * 1024,
            total: 12 * 1024 * 1024,
            frame: 0,
        };
        for code in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('q')] {
            assert_eq!(p.handle_key(key(code)), PopupKey::None);
        }
        let draw = |p: &Popup| {
            let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
            term.draw(|f| render(f, f.area(), p, &Theme::DARK, &Hits::default()))
                .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        let text = draw(&p);
        assert!(text.contains("  25%  3.0 MB / 12.0 MB"), "{text}");
        assert!(text.contains('\u{2588}') && text.contains('\u{2500}'));
        let spin = draw(&Popup::Progress {
            title: "uploading a-v1".into(),
            sent: 0,
            total: 0,
            frame: 1,
        });
        assert!(spin.contains("\u{2819} uploading"), "{spin}");
        assert!(!spin.contains('%'));
    }

    #[test]
    fn message_tones_and_a_tail_that_opens_at_its_end() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let title_fg = |p: &Popup| {
            let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
            term.draw(|f| render(f, f.area(), p, &Theme::DARK, &Hits::default()))
                .unwrap();
            let buf = term.backend().buffer().clone();
            // The title is the only capital T on screen.
            let (x, y) = (0..24u16)
                .flat_map(|y| (0..80u16).map(move |x| (x, y)))
                .find(|&(x, y)| buf[(x, y)].symbol() == "T")
                .unwrap();
            assert_eq!(
                buf[(12, y)].symbol(),
                "\u{256d}",
                "56-wide box at 80 columns"
            );
            assert_eq!(buf[(67, y)].symbol(), "\u{256e}");
            buf[(x, y)].fg
        };
        assert_eq!(title_fg(&Popup::message("Title", vec![])), Theme::DARK.text);
        let progress = Popup::Progress {
            title: "Title".into(),
            sent: 0,
            total: 0,
            frame: 0,
        };
        assert_eq!(title_fg(&progress), Theme::DARK.warranty);
        // A tail opens at its end; Up then moves back one line.
        let mut tail =
            Popup::message_at_end("notes", (1..=40).map(|i| format!("line {i:02}")).collect());
        let text = screen(&tail, 80, 24);
        assert!(
            text.contains("line 40") && !text.contains("line 01"),
            "{text}"
        );
        tail.handle_key(key(KeyCode::Up));
        let text = screen(&tail, 80, 24);
        assert!(
            text.contains("line 39") && !text.contains("line 40"),
            "{text}"
        );
    }

    #[test]
    fn long_titles_stay_inside_the_box() {
        let p = Popup::message("图".repeat(60), vec!["x".into()]);
        let text = screen(&p, 80, 24);
        assert!(text.contains("\u{256e}"), "right corner kept");
        assert!(text.contains('\u{2026}'));
    }
}
