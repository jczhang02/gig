// The bottom dock of TUI-SPEC section 2 and TUI-DESIGN section 13: the
// activity line, then the input box (with the command menu under it) or
// one docked panel (a dialog, a form, the theme picker, the shortcuts),
// then the status line.
// Nothing here floats over the body; the body gets what the dock leaves.

use crate::app::UiState;
use crate::mouse::{Pane, Target};
use crate::text;
use crate::ui::RenderCx;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::Frame;
use std::time::{Duration, Instant};

pub const RESULT_TTL: Duration = Duration::from_secs(8);

pub const INPUT_ROWS: u16 = 3;

// Dock text starts where the input box's text starts: margin, frame,
// padding.
pub const TEXT_X: u16 = 3;

pub const PLACEHOLDER: &str = "/ commands \u{b7} f filter \u{b7} ? shortcuts";

// Money and Detail have no list for `f` to filter.
pub const PLACEHOLDER_NO_LIST: &str = "/ commands \u{b7} ? shortcuts";

// Command menu rows shown at once (TUI-DESIGN section 13.2); one more row
// says how many are left out.
pub const MENU_ROWS: usize = 8;

const MENU_NAME: usize = 14;

// A result line's link keeps at least this many cells, as many as JC's
// Short Links take (`go.jczhang.cc/0a1b2c3d`), and its last LINK_TAIL
// whole, as the expansion cuts links (TUI-DESIGN section 9).
const LINK_MIN: usize = 22;
const LINK_TAIL: usize = 10;

// The upload's figures stay only while its words keep this many cells.
const MIN_WORDS: usize = 12;

const SPINNER: [&str; 10] = [
    "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}", "\u{2827}",
    "\u{2807}", "\u{280f}",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    Input(InputMode),
    Panel(Panel),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Filter,
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Shortcuts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultKind {
    Done,
    Refused,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultLine {
    pub kind: ResultKind,
    pub text: String,
    // Drawn after the text as a link (underlined accent).
    pub link: Option<String>,
    // When it goes; set by `shown` when the event loop first sees it, so
    // building one reads no clock.
    pub until: Option<Instant>,
}

impl ResultLine {
    fn new(kind: ResultKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            link: None,
            until: None,
        }
    }

    // The 8 s start at `now`, the first time the line is shown.
    pub fn shown(&mut self, now: Instant) {
        if self.until.is_none() {
            self.until = now.checked_add(RESULT_TTL);
        }
    }

    pub fn done(text: impl Into<String>) -> Self {
        Self::new(ResultKind::Done, text)
    }

    pub fn refused(text: impl Into<String>) -> Self {
        Self::new(ResultKind::Refused, text)
    }

    pub fn warning(text: impl Into<String>) -> Self {
        Self::new(ResultKind::Warning, text)
    }

    // The code first, as the refresh error shows it, so a cut line keeps it.
    pub fn refusal(e: &gig_core::Error) -> Self {
        Self::refused(format!("{}: {e}", e.code()))
    }

    pub fn with_link(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.until.is_some_and(|u| now >= u)
    }

    pub fn full_text(&self) -> String {
        match &self.link {
            Some(l) => format!("{} {l}", self.text),
            None => self.text.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    pub text: String,
    pub since: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dock {
    pub activity: Rect,
    pub middle: Rect,
    pub status: Rect,
}

// One row even when empty: a result that comes and goes 8 s later would
// otherwise move the whole body up and down. A blocking call and an upload
// share the spinner row.
pub fn activity_rows(state: &UiState) -> u16 {
    let result = state.result.is_some() || state.error.is_some();
    let spinner = state.busy.is_some() || state.upload.is_some();
    (u16::from(spinner) + u16::from(result)).max(1)
}

// The frame of a spinner started at `since`: 10 a second.
fn spinner_at(since: Instant, now: Instant) -> &'static str {
    let n = now.saturating_duration_since(since).as_millis() / 100;
    SPINNER[usize::try_from(n % 10).unwrap_or(0)]
}

// When the spinner started at `since` turns next, so the loop can wake
// for it.
pub fn next_spinner_frame(since: Instant, now: Instant) -> Instant {
    let n = now.saturating_duration_since(since).as_millis() / 100;
    let next = u64::try_from(n + 1).unwrap_or(u64::MAX).saturating_mul(100);
    since
        .checked_add(Duration::from_millis(next))
        .unwrap_or(now)
}

pub fn layout(area: Rect, state: &UiState) -> Dock {
    let activity = activity_rows(state);
    // The header row and the blank row under it are never given up, nor is
    // one body row: the selected order a dialog or the menu is about stays
    // on screen, and the dock gives way (TUI-DESIGN 9).
    let room = area.height.saturating_sub(2 + activity + 1 + 1);
    let middle = match (&state.dialog, &state.form, state.focus) {
        (Some(d), _, _) => crate::dialog::height(d, area.width).min(room),
        (None, Some(f), _) => crate::form::height(f, area.width).min(room),
        (None, None, _) if state.picker.is_some() => state
            .picker
            .as_ref()
            .map_or(0, crate::picker::height)
            .min(room),
        (None, None, Focus::Panel(Panel::Shortcuts)) => {
            crate::help::panel_height(state, area.width, room).min(room)
        }
        (None, None, Focus::Input(InputMode::Command)) => {
            (INPUT_ROWS + menu_height(state)).min(room)
        }
        _ => INPUT_ROWS.min(room),
    };
    let status_y = area.bottom().saturating_sub(1);
    let middle_y = status_y.saturating_sub(middle);
    let activity_y = middle_y.saturating_sub(activity);
    Dock {
        activity: Rect::new(area.x, activity_y, area.width, activity),
        middle: Rect::new(area.x, middle_y, area.width, middle),
        status: Rect::new(area.x, status_y, area.width, 1),
    }
}

pub fn render(frame: &mut Frame, dock: &Dock, cx: &RenderCx) {
    // An open panel makes the whole dock modal: a click above it is Esc
    // (TUI-SPEC section 9), the status line buttons stay live.
    let panel = matches!(cx.state.focus, Focus::Panel(_));
    let open = cx.state.dialog.is_some() || cx.state.form.is_some() || cx.state.picker.is_some();
    if panel || open {
        cx.state.hits.modal(dock.activity.union(dock.status));
    }
    render_activity(frame, dock.activity, cx);
    if let Some(d) = &cx.state.dialog {
        crate::dialog::render(frame, dock.middle, d, cx);
    } else if let Some(f) = &cx.state.form {
        crate::form::render(frame, dock.middle, f, cx);
    } else if let Some(p) = &cx.state.picker {
        crate::picker::render(frame, dock.middle, p, cx);
    } else {
        match cx.state.focus {
            Focus::Panel(Panel::Shortcuts) => crate::help::render_panel(frame, dock.middle, cx),
            Focus::Input(InputMode::Command) => {
                render_input(frame, dock.middle, cx);
                let below = dock.middle.height.saturating_sub(INPUT_ROWS);
                let menu = Rect::new(
                    dock.middle.x,
                    dock.middle.y + INPUT_ROWS.min(dock.middle.height),
                    dock.middle.width,
                    below,
                );
                render_menu(frame, menu, cx);
            }
            _ => render_input(frame, dock.middle, cx),
        }
    }
    render_status(frame, dock.status, cx);
}

pub fn menu_height(state: &UiState) -> u16 {
    let n = state.menu_items().len();
    let rows = match n {
        0 => 1,
        n if n <= MENU_ROWS => n,
        _ => MENU_ROWS + 1,
    };
    rows as u16
}

pub fn menu_window(n: usize, highlighted: usize) -> std::ops::Range<usize> {
    let start = highlighted.saturating_sub(MENU_ROWS - 1);
    start..n.min(start + MENU_ROWS)
}

pub fn render_menu(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    if area.height == 0 {
        return;
    }
    let t = cx.theme;
    let state = cx.state;
    let x = area.x + TEXT_X;
    let width = area.width.saturating_sub(2 * TEXT_X);
    let w = usize::from(width);
    let items = state.menu_items();
    if items.is_empty() {
        let msg = format!("no command matches /{}", state.menu_query());
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(text::truncate(&msg, w), t.muted()))),
            Rect::new(x, area.y, width, 1),
        );
        return;
    }
    let highlighted = state.menu_row.min(items.len() - 1);
    let window = menu_window(items.len(), highlighted);
    let (above, below) = (window.start, items.len() - window.end);
    state.hits.pane(area, Pane::Menu);
    let mut y = area.y;
    for i in window {
        if y >= area.bottom() {
            return;
        }
        let item = &items[i];
        let chosen = i == highlighted;
        let applies = item.applies.is_ok();
        let name_style = match (chosen, applies) {
            (true, _) => t.accent().add_modifier(Modifier::BOLD),
            (false, true) => t.muted(),
            (false, false) => t.dim(),
        };
        let desc_style = match (chosen, applies) {
            (true, true) => t.text(),
            (true, false) => t.muted(),
            (false, _) => t.dim(),
        };
        let mut spans = vec![Span::styled("/", name_style)];
        for (at, c) in item.cmd.name.chars().enumerate() {
            let style = if item.positions.contains(&at) {
                name_style.add_modifier(Modifier::BOLD)
            } else {
                name_style
            };
            spans.push(Span::styled(c.to_string(), style));
        }
        let name_w = 1 + text::width(item.cmd.name);
        spans.push(Span::raw(
            " ".repeat(MENU_NAME.saturating_sub(name_w).max(1)),
        ));
        let room = w.saturating_sub(MENU_NAME.max(name_w + 1));
        // The reason is what the row is for when it does not apply, so the
        // description gives way to it.
        let reason = match item.applies {
            Ok(()) => String::new(),
            Err(why) => format!(" \u{b7} {why}"),
        };
        let desc_room = room.saturating_sub(text::width(&reason));
        spans.push(Span::styled(
            text::truncate(&item.description, desc_room),
            desc_style,
        ));
        if !reason.is_empty() {
            spans.push(Span::styled(text::truncate(&reason, room), desc_style));
        }
        let row = Rect::new(x, y, width, 1);
        frame.render_widget(Paragraph::new(Line::from(spans)), row);
        // As in dialogs and the picker: the highlight still shows where
        // colour does not (NO_COLOR), and a whole-name match is bold too.
        if chosen && area.width > 2 {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    "\u{276f}",
                    t.accent().add_modifier(Modifier::BOLD),
                )),
                Rect::new(area.x + 1, y, 1, 1),
            );
        }
        state.hits.add(
            Rect::new(area.x, y, area.width, 1),
            Target::Command(item.cmd.name),
        );
        y += 1;
    }
    if y >= area.bottom() || above + below == 0 {
        return;
    }
    let mut more = Vec::new();
    if above > 0 {
        more.push(format!("\u{2191} {above} more"));
    }
    if below > 0 {
        more.push(format!("\u{2193} {below} more"));
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(more.join("  "), t.muted()))),
        Rect::new(x, y, width, 1),
    );
}

fn inner_width(area: Rect) -> usize {
    usize::from(area.width.saturating_sub(2 * TEXT_X))
}

pub fn render_activity(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    let width = inner_width(area);
    let mut y = area.y;
    // A blocking call holds the UI thread, so while it runs the upload's
    // row could not turn anyway: the call has the row.
    let spinner = match (&cx.state.busy, &cx.state.upload) {
        (Some(b), _) => Some(spinner_line(cx, b.since, &b.text, None, width)),
        (None, Some(u)) => Some(spinner_line(
            cx,
            u.since,
            &format!("{}\u{2026}", u.job.label()),
            Some(format!("({})", u.stats(cx.now))),
            width,
        )),
        (None, None) => None,
    };
    if let Some(line) = spinner {
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(area.x + TEXT_X, y, width as u16, 1),
        );
        y += 1;
    }
    let shown = cx.state.result.clone().or_else(|| {
        cx.state
            .error
            .as_ref()
            .map(|e| ResultLine::refused(e.clone()))
    });
    let Some(r) = shown else { return };
    if y >= area.bottom() {
        return;
    }
    let bullet = match r.kind {
        ResultKind::Done => t.active,
        ResultKind::Refused => t.unpaid,
        ResultKind::Warning => t.warranty,
    };
    let room = width.saturating_sub(2);
    let mut spans = vec![
        Span::styled("\u{25cf}", Style::new().fg(bullet)),
        Span::raw(" "),
    ];
    // The link is what the line is for when it has one: the words give
    // way to it down to LINK_MIN cells, and it keeps its end, where a Pan
    // Share has its code.
    let link_min = r
        .link
        .as_ref()
        .map_or(0, |l| text::width(text::strip_scheme(l)).min(LINK_MIN) + 1);
    let msg = text::truncate(&r.text, room.saturating_sub(link_min));
    let left = room.saturating_sub(text::width(&msg));
    spans.push(Span::styled(msg, t.text()));
    let row = Rect::new(area.x + TEXT_X, y, width as u16, 1);
    if let Some(link) = r.link.as_ref().filter(|_| left > 2) {
        let shown = text::truncate_middle(text::strip_scheme(link), left - 1, LINK_TAIL);
        let at = Line::from(spans.clone()).width() as u16 + 1;
        let w = text::width(&shown) as u16;
        spans.push(Span::raw(" "));
        spans.push(Span::styled(shown, link_style(cx)));
        // A click copies the whole link, as on a list row (TUI-SPEC 9).
        cx.state
            .hits
            .add(Rect::new(row.x + at, y, w, 1), Target::Link(link.clone()));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), row);
}

// Spinner, the words in `accent`, then the live figures in `dim`; the
// words are cut before the figures, which are what changes.
fn spinner_line(
    cx: &RenderCx,
    since: Instant,
    words: &str,
    stats: Option<String>,
    width: usize,
) -> Line<'static> {
    let t = cx.theme;
    let room = width.saturating_sub(2);
    let stats = stats.filter(|s| text::width(s) + 1 + MIN_WORDS <= room);
    let stats_w = stats.as_ref().map_or(0, |s| text::width(s) + 1);
    let mut spans = vec![
        Span::styled(spinner_at(since, cx.now), t.accent()),
        Span::raw(" "),
        Span::styled(text::truncate(words, room - stats_w), t.accent()),
    ];
    if let Some(s) = stats {
        spans.push(Span::styled(format!(" {s}"), t.dim()));
    }
    Line::from(spans)
}

pub fn link_style(cx: &RenderCx) -> Style {
    cx.theme.accent().add_modifier(Modifier::UNDERLINED)
}

fn frame_block(cx: &RenderCx, focused: bool) -> Block<'static> {
    let t = cx.theme;
    let colour = if focused { t.accent } else { t.border };
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(colour));
    if !t.no_color() {
        block = block.style(Style::new().bg(t.bg));
    }
    block
}

pub fn render_input(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    if area.height < INPUT_ROWS || area.width < 8 {
        return;
    }
    let t = cx.theme;
    let state = cx.state;
    let boxed = Rect::new(area.x + 1, area.y, area.width - 2, INPUT_ROWS);
    let focused = matches!(state.focus, Focus::Input(_));
    frame.render_widget(frame_block(cx, focused), boxed);
    let row = Rect::new(boxed.x + 2, boxed.y + 1, boxed.width.saturating_sub(4), 1);
    let width = usize::from(row.width);
    let prompt = if focused { t.accent() } else { t.dim() };
    let filter = state.filter();
    let filtering = state.has_list();
    let (typed, count) = match state.focus {
        Focus::Input(InputMode::Command) => (Some(state.command.as_str()), None),
        Focus::Input(InputMode::Filter) => (Some(filter), Some(crate::views::filter_count(state))),
        _ if filtering && !filter.is_empty() => {
            (Some(filter), Some(crate::views::filter_count(state)))
        }
        _ => (None, None),
    };
    let count_w = count.as_ref().map_or(0, |c| text::width(c) + 2);
    let room = width.saturating_sub(2 + count_w + 1);
    let mut spans = vec![Span::styled("\u{276f}", prompt), Span::raw(" ")];
    match typed {
        Some(s) => {
            let shown = text::tail(s, room);
            let cursor_x = row.x + 2 + text::width(&shown) as u16;
            spans.push(Span::styled(shown, t.text()));
            if focused {
                frame.set_cursor_position(Position::new(cursor_x, row.y));
            }
        }
        None => {
            let hint = match &state.settings {
                Some(s) => settings_hint(s),
                None if state.has_list() => PLACEHOLDER.to_string(),
                None => PLACEHOLDER_NO_LIST.to_string(),
            };
            spans.push(Span::styled(text::truncate(&hint, room), t.dim()));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), row);
    if let Some(c) = count {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(c, t.muted())).right_aligned()),
            row,
        );
    }
    // Settings takes every key itself, `/` and `f` included.
    if !focused && state.settings.is_none() {
        state.hits.add(boxed, Target::Input);
    }
}

// Settings takes every key itself, so the box names that view's keys.
fn settings_hint(s: &crate::settings::Settings) -> String {
    let mut pairs: Vec<String> = crate::settings::footer_keys(s)
        .into_iter()
        .map(|(k, l)| format!("{} {l}", k.to_lowercase()))
        .collect();
    if s.edit.is_none() {
        pairs.push("esc close".into());
        pairs.push("? shortcuts".into());
    }
    pairs.join(" \u{b7} ")
}

pub fn view_name(state: &UiState) -> String {
    if state.settings.is_some() {
        return "settings".into();
    }
    if state.detail_open {
        return match state.subject() {
            crate::commands::Subject::Order(r) => r.order.slug.clone(),
            crate::commands::Subject::Draft(d) => d.slug.clone(),
            crate::commands::Subject::None => "detail".into(),
        };
    }
    state.view.name().into()
}

fn status_view(state: &UiState) -> (&'static str, &'static str) {
    if state.settings.is_some() {
        return ("settings", "esc to go back");
    }
    if state.detail_open {
        return ("detail", "esc to go back");
    }
    (state.view.name(), "tab to switch")
}

// The unit an age is told in, by its seconds: what `ago` prints and when
// `next_status_change` wakes come from this one table.
fn age_unit(secs: u64) -> (u64, &'static str) {
    match secs {
        0..60 => (1, "s"),
        60..3600 => (60, "m"),
        _ => (3600, "h"),
    }
}

pub fn ago(age: Duration) -> String {
    let s = age.as_secs();
    let (unit, suffix) = age_unit(s);
    format!("{}{suffix} ago", s / unit)
}

// The instant the `refreshed ... ago` text changes next, so the loop can
// wake for it and no sooner.
pub fn next_status_change(refreshed: Instant, now: Instant) -> Instant {
    let age = now.saturating_duration_since(refreshed).as_secs();
    let (unit, _) = age_unit(age);
    let next = (age / unit + 1) * unit;
    refreshed
        .checked_add(Duration::from_secs(next))
        .unwrap_or(now)
}

// What the status line drops as the terminal narrows, last first: the
// mouse state stays, since off means the clicks do nothing.
#[derive(Clone, Copy)]
struct StatusParts {
    tab_hint: bool,
    shortcuts_word: bool,
    theme: bool,
    refreshed: bool,
}

pub fn render_status(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    let state = cx.state;
    let width = inner_width(area);
    let (view, hint) = status_view(state);
    let theme_name = if state.theme_auto {
        format!("{} (auto)", t.name)
    } else {
        t.name.to_string()
    };
    let refreshed = state
        .refreshed_at
        .map(|r| format!("refreshed {}", ago(cx.now.saturating_duration_since(r))));
    let build = |p: StatusParts| -> (Line<'static>, Line<'static>) {
        let mut left = vec![Span::styled("?", t.key())];
        if p.shortcuts_word {
            left.push(Span::styled(" for shortcuts", t.dim()));
        }
        left.push(Span::raw("   "));
        left.push(Span::styled("\u{25b8}\u{25b8}", t.accent()));
        left.push(Span::styled(format!(" {view}"), t.muted()));
        if p.tab_hint {
            left.push(Span::styled(format!(" \u{b7} {hint}"), t.muted()));
        }
        let mut right: Vec<String> = Vec::new();
        if p.theme {
            right.push(theme_name.clone());
        }
        if p.refreshed {
            if let Some(r) = &refreshed {
                right.push(r.clone());
            }
        }
        if !state.mouse_on {
            right.push("mouse off".into());
        }
        let right = Line::from(Span::styled(right.join(" \u{b7} "), t.dim()));
        (Line::from(left), right)
    };
    let all = StatusParts {
        tab_hint: true,
        shortcuts_word: true,
        theme: true,
        refreshed: true,
    };
    let steps = [
        all,
        StatusParts {
            refreshed: false,
            ..all
        },
        StatusParts {
            refreshed: false,
            tab_hint: false,
            ..all
        },
        StatusParts {
            refreshed: false,
            tab_hint: false,
            theme: false,
            ..all
        },
        StatusParts {
            refreshed: false,
            tab_hint: false,
            theme: false,
            shortcuts_word: false,
        },
    ];
    let fits = |(l, r): &(Line, Line)| {
        let gap = if r.width() > 0 { 2 } else { 0 };
        l.width() + gap + r.width() <= width
    };
    let last = build(steps[steps.len() - 1]);
    let (left, right) = steps.into_iter().map(build).find(fits).unwrap_or(last);
    let row = Rect::new(area.x + TEXT_X, area.y, width as u16, 1);
    // `?` and the view indicator work as the keys they name, but rest
    // while a dialog, a form or the picker is open: that key would go to
    // it, typing `?` into a field or moving a form's focus.
    let open = state.dialog.is_some() || state.form.is_some() || state.picker.is_some();
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let q_w = left.spans.iter().take(2).map(Span::width).sum::<usize>() as u16;
    if !open {
        state.hits.add(
            Rect::new(row.x, row.y, q_w.min(row.width), 1),
            Target::Key(key(KeyCode::Char('?'))),
        );
    }
    let view_x = left
        .spans
        .iter()
        .take_while(|s| s.content != "\u{25b8}\u{25b8}")
        .map(Span::width)
        .sum::<usize>() as u16;
    let view_w = (left.width() as u16).saturating_sub(view_x);
    if !open && view_x < row.width && state.settings.is_none() && !state.detail_open {
        state.hits.add(
            Rect::new(row.x + view_x, row.y, view_w.min(row.width - view_x), 1),
            Target::Key(key(KeyCode::Tab)),
        );
    }
    frame.render_widget(Paragraph::new(left), row);
    frame.render_widget(Paragraph::new(right.right_aligned()), row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spinner_wakes_the_loop_at_its_next_frame() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(next_spinner_frame(t0, t0), t0 + ms(100));
        assert_eq!(next_spinner_frame(t0, t0 + ms(99)), t0 + ms(100));
        assert_eq!(next_spinner_frame(t0, t0 + ms(100)), t0 + ms(200));
        assert_eq!(next_spinner_frame(t0, t0 + ms(1234)), t0 + ms(1300));
        assert_eq!(spinner_at(t0, t0 + ms(250)), "\u{2839}");
        assert_eq!(spinner_at(t0, t0 + ms(1000)), SPINNER[0]);
    }
}
