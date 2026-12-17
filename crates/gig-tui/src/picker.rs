//! The theme picker (TUI-SPEC section 7, TUI-DESIGN 13.5), opened by `T`
//! and by the theme rows of Settings and docked in place of the input box:
//! `auto` first when the key takes it, then built-ins, user files, and the
//! files that failed to load. Moving the cursor previews the theme on the
//! whole screen (`ui::draw` draws with `preview()`); Enter writes it to the
//! picker's config key, Esc restores the one in use.

use crate::dock::TEXT_X;
use crate::mouse::{Pane, Target};
use crate::text;
use crate::theme::{ColorMode, Theme};
use crate::themes::Catalog;
use crate::ui::RenderCx;
use crate::views::orders::clip;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gig_core::config::THEME_AUTO;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::Frame;
use std::cell::Cell;

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// The theme as this terminal draws it; `None` for a broken file.
    pub theme: Option<Theme>,
    /// A built-in (not shadowed by a file): `c` can copy it.
    pub builtin: bool,
    /// Why the file did not load.
    pub error: Option<String>,
    // The row that writes `auto`. Its `theme` and `builtin` describe the
    // theme auto shows now, so its preview and `c` act on what the screen
    // would show.
    pub auto: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picker {
    pub rows: Vec<Row>,
    pub cursor: usize,
    /// The theme the picker's key held when it opened; marked `current`.
    pub current: String,
    pub key: &'static str,
    /// The colours in use, kept when their file is gone from the catalogue
    /// (deleted while the dashboard runs): listed first (after `auto`) as
    /// `current`, so opening the picker previews nothing else.
    pub in_use: Option<Theme>,
    /// First drawn row, kept between frames.
    pub offset: Cell<usize>,
}

/// What a key in the picker asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickCmd {
    None,
    /// Esc: close, the theme in use stays.
    Close,
    /// Enter: write the name to the picker's key.
    Keep(String),
    /// `c` on a built-in: copy it to a file and open it in `$EDITOR`.
    Copy(String),
    /// `c` on something that is not a built-in.
    NotBuiltin(String),
}

impl Picker {
    /// Rows from `catalog` drawn in `mode`, the cursor on `current`;
    /// Enter writes `key`. With `auto` (the theme `auto` shows now, for a
    /// key that takes `auto`) the list starts with a row that writes `auto`.
    pub fn new(
        catalog: &Catalog,
        current: &str,
        key: &'static str,
        mode: ColorMode,
        auto: Option<&Theme>,
    ) -> Self {
        let builtin = |name: &str| !catalog.user.contains(name) && Theme::builtin(name).is_some();
        let mut rows: Vec<Row> = auto
            .map(|t| Row {
                name: THEME_AUTO.to_string(),
                builtin: builtin(&t.name),
                theme: Some(t.for_mode(mode)),
                error: None,
                auto: true,
            })
            .into_iter()
            .collect();
        rows.extend(catalog.themes.iter().map(|t| Row {
            name: t.name.to_string(),
            builtin: builtin(&t.name),
            theme: Some(t.for_mode(mode)),
            error: None,
            auto: false,
        }));
        rows.extend(catalog.broken.iter().map(|b| Row {
            name: if b.name.is_empty() {
                b.path.display().to_string()
            } else {
                b.name.clone()
            },
            theme: None,
            builtin: false,
            error: Some(b.detail.clone()),
            auto: false,
        }));
        let cursor = rows
            .iter()
            .position(|r| r.theme.is_some() && r.name == current)
            .unwrap_or(0);
        Self {
            rows,
            cursor,
            current: current.to_string(),
            key,
            in_use: None,
            offset: Cell::new(0),
        }
    }

    /// `theme` is what the screen is drawn with. When the catalogue no
    /// longer lists it (its file was deleted), it gets a row of its own at
    /// the top (after `auto`), with the cursor on it.
    pub fn with_in_use(mut self, theme: &Theme) -> Self {
        let listed = self
            .rows
            .iter()
            .any(|r| r.theme.is_some() && r.name == self.current);
        if listed {
            return self;
        }
        let at = self.rows.iter().take_while(|r| r.auto).count();
        self.rows.insert(
            at,
            Row {
                name: self.current.clone(),
                theme: Some(theme.clone()),
                builtin: false,
                error: None,
                auto: false,
            },
        );
        self.cursor = at;
        self.in_use = Some(theme.clone());
        self
    }

    /// The same picker over a reloaded catalog, the cursor on `name` when it
    /// is still there; `auto` as for `new`.
    pub fn rebuilt(
        &self,
        catalog: &Catalog,
        name: &str,
        mode: ColorMode,
        auto: Option<&Theme>,
    ) -> Self {
        let mut p = Self::new(catalog, &self.current, self.key, mode, auto);
        if let Some(t) = &self.in_use {
            p = p.with_in_use(t);
        }
        if let Some(i) = p
            .rows
            .iter()
            .position(|r| r.theme.is_some() && r.name == name)
        {
            p.cursor = i;
        }
        p.offset.set(self.offset.get());
        p
    }

    /// Name under the cursor.
    pub fn highlighted(&self) -> Option<&str> {
        self.rows.get(self.cursor).map(|r| r.name.as_str())
    }

    /// The theme to draw the screen with while the picker is open.
    pub fn preview(&self) -> Option<&Theme> {
        self.rows.get(self.cursor).and_then(|r| r.theme.as_ref())
    }

    /// Selectable rows (broken files are listed, not chosen).
    fn movable(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|&i| self.rows[i].theme.is_some())
            .collect()
    }

    pub fn key(&mut self, key: KeyEvent) -> PickCmd {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return PickCmd::None;
        }
        let ok = self.movable();
        let at = ok.iter().position(|&i| i == self.cursor).unwrap_or(0);
        let go = |k: usize| ok.get(k).copied();
        let moved = match key.code {
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => go(at.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                go((at + 1).min(ok.len().saturating_sub(1)))
            }
            KeyCode::Home => go(0),
            KeyCode::End => go(ok.len().saturating_sub(1)),
            KeyCode::PageUp => go(at.saturating_sub(8)),
            KeyCode::PageDown => go((at + 8).min(ok.len().saturating_sub(1))),
            KeyCode::Esc | KeyCode::Char('T') => return PickCmd::Close,
            KeyCode::Enter => {
                return match self.rows.get(self.cursor) {
                    Some(r) if r.auto => PickCmd::Keep(THEME_AUTO.to_string()),
                    Some(Row { theme: Some(t), .. }) => PickCmd::Keep(t.name.to_string()),
                    _ => PickCmd::None,
                }
            }
            KeyCode::Char('c') => {
                let Some(r) = self.rows.get(self.cursor) else {
                    return PickCmd::None;
                };
                let name = match (&r.theme, r.auto) {
                    (Some(t), true) => t.name.to_string(),
                    _ => r.name.clone(),
                };
                return if r.builtin {
                    PickCmd::Copy(name)
                } else {
                    PickCmd::NotBuiltin(name)
                };
            }
            _ => None,
        };
        if let Some(i) = moved {
            self.cursor = i;
        }
        PickCmd::None
    }
}

// Rows of themes shown at once; more scroll, counted in the frame.
pub const ROWS: usize = 12;
// Cells of the tag column (`current`, `file`).
const TAG_W: usize = 7;

/// The five swatches, 2 cells each: `Aa` in the theme's text on its bg,
/// then accent, unpaid, warranty, active. A block in the bg or the text
/// colour would vanish on a dock of the same lightness, so both are
/// shown by the `Aa` alone.
fn swatches(t: &Theme) -> Vec<Span<'static>> {
    let paint = |c: Color| {
        if c == Color::Reset {
            Style::new()
        } else {
            Style::new().fg(c)
        }
    };
    let mut bg = paint(t.text);
    if t.bg != Color::Reset {
        bg = bg.bg(t.bg);
    }
    let mut out = vec![Span::styled("Aa", bg)];
    for c in [t.accent, t.unpaid, t.warranty, t.active] {
        out.push(Span::raw(" "));
        out.push(Span::styled("\u{2588}\u{2588}", paint(c)));
    }
    out
}

pub fn height(p: &Picker) -> u16 {
    let rows = p.rows.len().clamp(1, ROWS);
    u16::try_from(rows + 3).unwrap_or(u16::MAX)
}

fn footer(t: &Theme) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (k, word)) in [
        ("\u{2191}\u{2193}", "preview"),
        ("enter", "keep"),
        ("c", "copy"),
        ("esc", "restore"),
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            spans.push(Span::styled(" \u{b7} ", t.dim()));
        }
        spans.push(Span::styled(k, t.key()));
        spans.push(Span::styled(format!(" {word}"), t.dim()));
    }
    Line::from(spans)
}

fn more(n: usize, arrow: &str) -> Option<Line<'static>> {
    (n > 0).then(|| Line::from(format!(" {arrow} {n} more ")).right_aligned())
}

// Docked in place of the input box (TUI-DESIGN 13.5); the screen around
// it is drawn in the highlighted theme, so `t` is that theme.
pub fn render(frame: &mut Frame, area: Rect, p: &Picker, cx: &RenderCx) {
    if area.height < 3 || area.width < 12 {
        return;
    }
    let t = cx.theme;
    let hits = &cx.state.hits;
    let boxed = Rect::new(area.x + 1, area.y, area.width - 2, area.height);
    let inner = Rect::new(boxed.x + 1, boxed.y + 1, boxed.width - 2, boxed.height - 2);
    let footer_row = inner.height >= 2;
    let body_h = usize::from(inner.height) - usize::from(footer_row);
    // Keep the cursor row in view.
    let mut offset = p.offset.get().min(p.rows.len().saturating_sub(body_h));
    if p.cursor < offset {
        offset = p.cursor;
    } else if body_h > 0 && p.cursor >= offset + body_h {
        offset = p.cursor + 1 - body_h;
    }
    p.offset.set(offset);
    let below = p.rows.len().saturating_sub(offset + body_h);
    let frame_style = Style::new().fg(t.accent);
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(frame_style)
        .title(Line::from(vec![
            Span::styled("\u{2500}", frame_style),
            Span::styled(" theme ", frame_style.add_modifier(Modifier::BOLD)),
        ]));
    if let Some(l) = more(offset, "\u{2191}") {
        block = block.title(l.style(t.muted()));
    }
    if let Some(l) = more(below, "\u{2193}") {
        block = block.title_bottom(l.style(t.muted()));
    }
    if !t.no_color() {
        block = block.style(Style::new().bg(t.bg));
    }
    frame.render_widget(block, boxed);
    hits.pane(inner, Pane::Picker);
    let x = area.x + TEXT_X;
    let width = usize::from(inner.right().saturating_sub(x + 1));
    let name_w = p
        .rows
        .iter()
        .map(|r| text::width(&r.name))
        .max()
        .unwrap_or(0)
        .clamp(8, 20)
        .min(width.saturating_sub(2 + TAG_W + 2));
    let show_swatches = width >= 2 + name_w + 2 + TAG_W + 2 + 14;
    for (k, i) in (offset..p.rows.len()).take(body_h).enumerate() {
        let r = &p.rows[i];
        let y = inner.y + k as u16;
        let selected = i == p.cursor;
        let band = Rect::new(inner.x, y, inner.width, 1);
        if selected && !t.no_color() {
            frame.buffer_mut().set_style(band, t.selected());
        }
        let mark = if selected {
            Span::styled("\u{276f}", t.accent().add_modifier(Modifier::BOLD))
        } else {
            Span::raw(" ")
        };
        let mut spans = vec![mark, Span::raw(" ")];
        match &r.theme {
            Some(theme) => {
                let style = if selected { t.title() } else { t.text() };
                spans.push(Span::styled(text::fit(&r.name, name_w), style));
                spans.push(Span::raw("  "));
                let (tag, style) = if r.name == p.current {
                    ("current", t.accent())
                } else if r.builtin || r.auto {
                    ("", t.muted())
                } else {
                    ("file", t.muted())
                };
                spans.push(Span::styled(text::fit(tag, TAG_W), style));
                if show_swatches {
                    spans.push(Span::raw("  "));
                    spans.extend(swatches(theme));
                }
                hits.add(band, Target::Theme(i));
            }
            None => {
                // The name dim, the reason muted: the dim slot never
                // carries a fact alone.
                spans.push(Span::styled(text::fit(&r.name, name_w), t.dim()));
                spans.push(Span::raw("  "));
                let err = format!("! {}", r.error.as_deref().unwrap_or(""));
                spans.push(Span::styled(
                    text::truncate(&err, width.saturating_sub(2 + name_w + 2)),
                    t.muted(),
                ));
            }
        }
        frame.render_widget(
            Paragraph::new(Line::from(clip(spans, width))),
            Rect::new(x, y, width as u16, 1),
        );
    }
    if footer_row {
        let line = footer(t);
        let row = Rect::new(x, inner.bottom() - 1, width as u16, 1);
        frame.render_widget(
            Paragraph::new(Line::from(clip(line.spans.clone(), width))),
            row,
        );
        hits.hints(row.x, row.y, &line, row.right());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::Broken;

    fn catalog() -> Catalog {
        let mut c = Catalog::load(std::path::Path::new("/nonexistent"));
        let mut user = Theme::NORD.clone();
        user.name = "zz-mine".into();
        c.themes.push(user);
        c.user.insert("zz-mine".into());
        c.broken.push(Broken {
            path: "/t/bad.toml".into(),
            name: "bad".into(),
            detail: "missing key \"bar\"".into(),
        });
        c
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn rows_cursor_and_keys() {
        let mut p = Picker::new(&catalog(), "nord", "tui.theme", ColorMode::TrueColor, None);
        assert_eq!(p.rows.len(), 10);
        assert_eq!(p.highlighted(), Some("nord"));
        assert!(p.rows[0].builtin && !p.rows[8].builtin);
        assert_eq!(p.preview().unwrap().name, "nord");
        p.key(key(KeyCode::Down));
        assert_eq!(p.preview().unwrap().name, "dracula");
        p.key(key(KeyCode::End));
        // The broken row is not selectable.
        assert_eq!(p.highlighted(), Some("zz-mine"));
        assert_eq!(
            p.key(key(KeyCode::Char('c'))),
            PickCmd::NotBuiltin("zz-mine".into())
        );
        p.key(key(KeyCode::Down));
        assert_eq!(p.highlighted(), Some("zz-mine"));
        p.key(key(KeyCode::Home));
        assert_eq!(
            p.key(key(KeyCode::Char('c'))),
            PickCmd::Copy("gig-dark".into())
        );
        assert_eq!(p.key(key(KeyCode::Enter)), PickCmd::Keep("gig-dark".into()));
        assert_eq!(p.key(key(KeyCode::Esc)), PickCmd::Close);
    }

    #[test]
    fn a_tui_theme_picker_lists_auto_first() {
        let mode = ColorMode::TrueColor;
        // Under auto: the auto row is current and previews what auto shows.
        let mut p = Picker::new(&catalog(), "auto", "tui.theme", mode, Some(&Theme::LIGHT));
        assert_eq!(p.rows.len(), 11);
        assert_eq!((p.cursor, p.highlighted()), (0, Some("auto")));
        assert_eq!(p.preview(), Some(&Theme::LIGHT));
        assert_eq!(p.key(key(KeyCode::Enter)), PickCmd::Keep("auto".into()));
        assert_eq!(
            p.key(key(KeyCode::Char('c'))),
            PickCmd::Copy("gig-light".into()),
            "c copies the theme the row shows"
        );
        p.key(key(KeyCode::Down));
        assert_eq!(p.highlighted(), Some("gig-dark"));
        assert_eq!(p.key(key(KeyCode::Enter)), PickCmd::Keep("gig-dark".into()));
        p.key(key(KeyCode::Home));
        assert_eq!(p.highlighted(), Some("auto"));

        // Pinned: the cursor on the pinned theme, auto still first.
        let p = Picker::new(&catalog(), "nord", "tui.theme", mode, Some(&Theme::DARK));
        assert_eq!(p.highlighted(), Some("nord"));
        assert_eq!(p.rows[0].name, "auto");

        // A theme whose file is gone comes after auto, and a rebuild keeps
        // both rows.
        let mut gone = Theme::NORD.clone();
        gone.name = "dracula-copy".into();
        let p = Picker::new(
            &catalog(),
            "dracula-copy",
            "tui.theme",
            mode,
            Some(&Theme::DARK),
        )
        .with_in_use(&gone);
        let names = |p: &Picker| [p.rows[0].name.clone(), p.rows[1].name.clone()];
        assert_eq!(names(&p), ["auto", "dracula-copy"]);
        assert_eq!(p.highlighted(), Some("dracula-copy"));
        let r = p.rebuilt(&catalog(), "auto", mode, Some(&Theme::DARK));
        assert_eq!(names(&r), ["auto", "dracula-copy"]);
        assert_eq!(r.highlighted(), Some("auto"));

        // Auto showing a theme file: c says it is a file already.
        let c = catalog();
        let mine = c.get("zz-mine").unwrap().clone();
        let mut p = Picker::new(&c, "auto", "tui.theme", mode, Some(&mine));
        assert_eq!(
            p.key(key(KeyCode::Char('c'))),
            PickCmd::NotBuiltin("zz-mine".into())
        );
    }

    #[test]
    fn a_theme_whose_file_is_gone_stays_current() {
        let mut gone = Theme::NORD.clone();
        gone.name = "dracula-copy".into();
        let p = Picker::new(
            &catalog(),
            "dracula-copy",
            "tui.theme",
            ColorMode::TrueColor,
            None,
        )
        .with_in_use(&gone);
        assert_eq!(p.cursor, 0);
        assert_eq!(p.rows[0].name, "dracula-copy");
        assert_eq!(p.preview(), Some(&gone), "opening previews nothing else");
        // Listed themes get no extra row.
        let p = Picker::new(&catalog(), "nord", "tui.theme", ColorMode::TrueColor, None)
            .with_in_use(&Theme::NORD);
        assert_eq!(p.rows.iter().filter(|r| r.name == "nord").count(), 1);
        assert_eq!(p.in_use, None);
        // A rebuild keeps the row.
        let p = Picker::new(
            &catalog(),
            "dracula-copy",
            "tui.theme",
            ColorMode::TrueColor,
            None,
        )
        .with_in_use(&gone);
        let r = p.rebuilt(&catalog(), "dracula-copy", ColorMode::TrueColor, None);
        assert_eq!(r.rows[0].name, "dracula-copy");
    }
}
