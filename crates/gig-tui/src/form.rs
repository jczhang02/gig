// Docked forms (TUI-SPEC section 5 "Forms", TUI-DESIGN section 13.4). A
// form replaces the input box: one row per field, a multi-line field
// edited in place with ratatui-textarea and grown to 4 rows. This module
// holds the state, the keys and the drawing; the checks that call gig-core
// and what a submitted form turns into live in `actions`.

use crate::actions::FormKind;
use crate::dock::TEXT_X;
use crate::mouse::Target;
use crate::text;
use crate::ui::RenderCx;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::Frame;
use ratatui_textarea::{CursorMove, Input, Key, TextArea, WrapMode};

const LABEL: usize = 14;

const MAX_LINES: u16 = 4;

const GAP: u16 = 2;

const VALUE_X: u16 = TEXT_X + LABEL as u16 + GAP;

const FOCUS_BAR: &str = "\u{258c}";

// A text field's editor. The textarea keeps the cursor, the undo history
// and its scroll between frames; forms compare by text and cursor only.
#[derive(Debug, Clone)]
pub struct Editor(TextArea<'static>);

impl PartialEq for Editor {
    fn eq(&self, other: &Self) -> bool {
        self.0.lines() == other.0.lines() && self.0.cursor() == other.0.cursor()
    }
}

impl Eq for Editor {}

impl Editor {
    fn new(value: &str, multi: bool) -> Self {
        let lines = if multi {
            value.split('\n').map(str::to_string).collect()
        } else {
            vec![one_line(value)]
        };
        let mut area = TextArea::new(lines);
        // The real terminal cursor marks the position, and underline means
        // only "link"; the textarea's reversed cursor and underlined cursor
        // line would break both rules.
        area.set_cursor_style(Style::default());
        area.set_cursor_line_style(Style::default());
        if multi {
            area.set_wrap_mode(WrapMode::WordOrGlyph);
        }
        area.move_cursor(CursorMove::Bottom);
        area.move_cursor(CursorMove::End);
        Self(area)
    }

    pub fn text(&self) -> String {
        self.0.lines().join("\n")
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    // A move the textarea refuses (Up on its first row) leaves the cursor
    // where it was, which is how the form knows to change field.
    fn moved(&mut self, m: CursorMove) -> bool {
        let before = self.0.cursor();
        self.0.move_cursor(m);
        self.0.cursor() != before
    }

    // Shift is dropped: a selection would need a highlight, and reverse
    // video is banned (TUI-DESIGN section 3).
    fn input(&mut self, key: KeyEvent, multi: bool) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let code = match key.code {
            // Readline's Ctrl+U, as in the input box; the textarea would undo.
            KeyCode::Char('u') if ctrl => {
                self.0.delete_line_by_head();
                return;
            }
            KeyCode::Char('m') if ctrl && !multi => return,
            KeyCode::Enter if !multi => return,
            KeyCode::Char(c) => Key::Char(c),
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Delete => Key::Delete,
            KeyCode::Enter => Key::Enter,
            KeyCode::Left => Key::Left,
            KeyCode::Right => Key::Right,
            KeyCode::Up => Key::Up,
            KeyCode::Down => Key::Down,
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            _ => return,
        };
        self.0.input(Input {
            key: code,
            ctrl,
            alt,
            shift: false,
        });
    }

    fn paste(&mut self, s: &str, multi: bool) {
        let clean: String = if multi {
            s.replace("\r\n", "\n")
                .chars()
                .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
                .collect()
        } else {
            one_line(s)
        };
        self.0.insert_str(clean);
    }

    // Where the terminal cursor goes once the textarea has been drawn into
    // `area`: the drawn frame decides the wrap and the scroll.
    fn cursor_in(&self, area: Rect) -> Position {
        let at = self.0.screen_cursor();
        let (top, left) = self.0.scroll_offset();
        let x = at.col.saturating_sub(usize::from(left));
        let y = at.row.saturating_sub(usize::from(top));
        Position::new(
            area.x + clamp_u16(x, area.width.saturating_sub(1)),
            area.y + clamp_u16(y, area.height.saturating_sub(1)),
        )
    }
}

fn clamp_u16(n: usize, max: u16) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX).min(max)
}

// A single-line field never holds a line break: a paste or a value from
// elsewhere becomes one line of spaces instead.
fn one_line(s: &str) -> String {
    s.trim_end_matches(['\r', '\n'])
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    Line(Editor),
    Lines(Editor),
    Select { options: Vec<String>, idx: usize },
    Toggle(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub kind: FieldKind,
    // Promoting a draft fixes its slug: shown, but no key reaches it.
    pub locked: bool,
    // Typing clears it: the next value has not been refused yet.
    pub error: Option<String>,
}

impl Field {
    pub fn text(label: &str, value: impl AsRef<str>) -> Self {
        Self::new(label, FieldKind::Line(Editor::new(value.as_ref(), false)))
    }

    pub fn lines(label: &str, value: impl AsRef<str>) -> Self {
        Self::new(label, FieldKind::Lines(Editor::new(value.as_ref(), true)))
    }

    pub fn select(label: &str, options: &[&str], selected: &str) -> Self {
        let idx = options.iter().position(|o| *o == selected).unwrap_or(0);
        Self::new(
            label,
            FieldKind::Select {
                options: options.iter().map(|s| s.to_string()).collect(),
                idx,
            },
        )
    }

    pub fn toggle(label: &str, on: bool) -> Self {
        Self::new(label, FieldKind::Toggle(on))
    }

    fn new(label: &str, kind: FieldKind) -> Self {
        Self {
            label: label.to_string(),
            kind,
            locked: false,
            error: None,
        }
    }

    pub fn locked(mut self) -> Self {
        self.locked = true;
        self
    }

    pub fn value(&self) -> String {
        match &self.kind {
            FieldKind::Line(e) | FieldKind::Lines(e) => e.text(),
            FieldKind::Select { options, idx } => options.get(*idx).cloned().unwrap_or_default(),
            FieldKind::Toggle(true) => "yes".into(),
            FieldKind::Toggle(false) => "no".into(),
        }
    }

    pub fn is_on(&self) -> bool {
        matches!(self.kind, FieldKind::Toggle(true))
    }

    pub fn is_multi_line(&self) -> bool {
        matches!(self.kind, FieldKind::Lines(_))
    }

    fn set_text(&mut self, value: &str) {
        match &mut self.kind {
            FieldKind::Line(e) => *e = Editor::new(value, false),
            FieldKind::Lines(e) => *e = Editor::new(value, true),
            _ => {}
        }
    }

    fn edit(&mut self, key: KeyEvent) {
        if self.locked {
            return;
        }
        let before = self.value();
        match (&mut self.kind, key.code) {
            (FieldKind::Line(e), _) => e.input(key, false),
            (FieldKind::Lines(e), _) => e.input(key, true),
            (FieldKind::Select { options, idx }, KeyCode::Right | KeyCode::Char(' ')) => {
                *idx = (*idx + 1) % options.len().max(1)
            }
            (FieldKind::Select { options, idx }, KeyCode::Left) => {
                let n = options.len().max(1);
                *idx = (*idx + n - 1) % n
            }
            (FieldKind::Toggle(on), KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right) => {
                *on = !*on
            }
            _ => {}
        }
        if self.value() != before {
            self.error = None;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormKey {
    None,
    Close,
    Submit,
    Editor(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    pub title: String,
    pub kind: FormKind,
    pub fields: Vec<Field>,
    pub focus: usize,
    // The values it opened with: Esc on a form that differs asks before
    // dropping what was typed.
    initial: Vec<String>,
}

impl Form {
    pub fn new(title: impl Into<String>, kind: FormKind, fields: Vec<Field>) -> Self {
        let initial = fields.iter().map(Field::value).collect();
        let mut f = Self {
            title: title.into(),
            kind,
            fields,
            focus: 0,
            initial,
        };
        if f.fields.first().is_some_and(|x| x.locked) {
            f.move_focus(1);
        }
        f
    }

    pub fn changed(&self) -> bool {
        self.fields
            .iter()
            .map(Field::value)
            .ne(self.initial.iter().cloned())
    }

    pub fn get(&self, label: &str) -> String {
        self.field(label).map_or_else(String::new, Field::value)
    }

    pub fn field(&self, label: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.label == label)
    }

    pub fn field_mut(&mut self, label: &str) -> Option<&mut Field> {
        self.fields.iter_mut().find(|f| f.label == label)
    }

    pub fn focused(&self) -> Option<&Field> {
        self.fields.get(self.focus)
    }

    pub fn set_text(&mut self, idx: usize, value: &str) {
        let Some(f) = self.fields.get_mut(idx) else {
            return;
        };
        let before = f.value();
        f.set_text(value);
        if f.value() != before {
            f.error = None;
        }
    }

    // A bracketed paste into the focused text field: line breaks stay in a
    // multi-line field and become spaces elsewhere, so a paste can never
    // submit anything.
    pub fn paste(&mut self, s: &str) {
        let Some(f) = self.fields.get_mut(self.focus) else {
            return;
        };
        if f.locked {
            return;
        }
        let before = f.value();
        match &mut f.kind {
            FieldKind::Line(e) => e.paste(s, false),
            FieldKind::Lines(e) => e.paste(s, true),
            _ => {}
        }
        if f.value() != before {
            f.error = None;
        }
    }

    // A refusal for field `label`: shown under it, and the focus moves
    // there so the next key fixes it.
    pub fn refuse(&mut self, label: &str, message: impl Into<String>) {
        let Some(i) = self.fields.iter().position(|f| f.label == label) else {
            return;
        };
        self.fields[i].error = Some(message.into());
        if !self.fields[i].locked {
            self.focus = i;
        }
    }

    pub fn focus_on(&mut self, i: usize) {
        if self.fields.get(i).is_some_and(|f| !f.locked) {
            self.focus = i;
        }
    }

    fn last_focusable(&self) -> Option<usize> {
        self.fields.iter().rposition(|f| !f.locked)
    }

    pub fn move_focus(&mut self, delta: isize) {
        let n = self.fields.len();
        if n == 0 {
            return;
        }
        for step in 1..=n {
            let i = (self.focus as isize + delta * step as isize).rem_euclid(n as isize) as usize;
            if !self.fields[i].locked {
                self.focus = i;
                return;
            }
        }
    }

    // Up and Down belong to the text while they can move in it, so a
    // multi-line field is left from its first or last row.
    fn line_move(&mut self, m: CursorMove) -> bool {
        match self.fields.get_mut(self.focus).map(|f| &mut f.kind) {
            Some(FieldKind::Lines(e)) => e.moved(m),
            _ => false,
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> FormKey {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let multi = self.focused().is_some_and(Field::is_multi_line);
        match key.code {
            KeyCode::Esc => return FormKey::Close,
            KeyCode::Char('s') if ctrl => return FormKey::Submit,
            KeyCode::Char('e') if ctrl && multi => return FormKey::Editor(self.focus),
            KeyCode::Tab => self.move_focus(1),
            KeyCode::BackTab => self.move_focus(-1),
            // A multi-line field needs Enter for its line breaks.
            KeyCode::Enter if !multi => {
                if Some(self.focus) == self.last_focusable() {
                    return FormKey::Submit;
                }
                self.move_focus(1);
            }
            KeyCode::Up => {
                if !self.line_move(CursorMove::Up) {
                    self.move_focus(-1);
                }
            }
            KeyCode::Down => {
                if !self.line_move(CursorMove::Down) {
                    self.move_focus(1);
                }
            }
            _ => {
                if let Some(f) = self.fields.get_mut(self.focus) {
                    f.edit(key);
                }
            }
        }
        FormKey::None
    }
}

pub fn value_width(width: u16) -> usize {
    usize::from(width.saturating_sub(VALUE_X + 3)).max(1)
}

fn natural_rows(f: &Field, value_w: usize) -> u16 {
    let FieldKind::Lines(e) = &f.kind else {
        return 1;
    };
    let rows: usize =
        e.0.lines()
            .iter()
            .map(|l| text::wrap(l, value_w).len())
            .sum();
    clamp_u16(rows, MAX_LINES).max(1)
}

pub fn height(form: &Form, width: u16) -> u16 {
    let value_w = value_width(width);
    let fields: u16 = form
        .fields
        .iter()
        .map(|f| natural_rows(f, value_w) + u16::from(f.error.is_some()))
        .sum();
    fields.saturating_add(2 + 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    rows: Vec<u16>,
    errors: Vec<bool>,
    window: std::ops::Range<usize>,
    footer: bool,
}

// Multi-line fields give way first (the unfocused ones to one row, then
// the focused one), then the fields around the focused one, then the
// footer: the focused field is what the form is for at that moment.
fn plan(form: &Form, value_w: usize, inner_h: u16) -> Plan {
    let n = form.fields.len();
    let mut rows: Vec<u16> = form
        .fields
        .iter()
        .map(|f| natural_rows(f, value_w))
        .collect();
    let mut errors: Vec<bool> = form.fields.iter().map(|f| f.error.is_some()).collect();
    let footer = inner_h >= 2;
    if n == 0 {
        return Plan {
            rows,
            errors,
            window: 0..0,
            footer,
        };
    }
    let focus = form.focus.min(n - 1);
    let budget = inner_h.saturating_sub(u16::from(footer));
    let size = |rows: &[u16], errors: &[bool], i: usize| rows[i] + u16::from(errors[i]);
    let total = |rows: &[u16], errors: &[bool]| (0..n).map(|i| size(rows, errors, i)).sum::<u16>();
    let others = (0..n).filter(|&i| i != focus);
    for i in others.chain(std::iter::once(focus)) {
        let over = total(&rows, &errors).saturating_sub(budget);
        rows[i] = rows[i].saturating_sub(over).max(1);
    }
    if size(&rows, &errors, focus) > budget {
        errors[focus] = budget > rows[focus];
        rows[focus] = rows[focus].min(budget.max(1));
        return Plan {
            rows,
            errors,
            window: focus..focus + 1,
            footer,
        };
    }
    let mut first = focus;
    let mut used = size(&rows, &errors, focus);
    while first > 0 && used + size(&rows, &errors, first - 1) <= budget {
        first -= 1;
        used += size(&rows, &errors, first);
    }
    let mut end = focus + 1;
    while end < n && used + size(&rows, &errors, end) <= budget {
        used += size(&rows, &errors, end);
        end += 1;
    }
    Plan {
        rows,
        errors,
        window: first..end,
        footer,
    }
}

fn placeholder(label: &str) -> Option<&'static str> {
    Some(match label {
        "slug" => "slug, lowercase-with-dashes",
        "title" => "short human title",
        "price" | "amount" => "e.g. 800",
        "price delta" => "e.g. 200 or -100",
        "date" => "YYYY-MM-DD",
        "material" | "path" => "~/path/to/file",
        "platform" => "xianyu, taobao, \u{2026}",
        "description" => "what the client asked to change",
        "text" => "what happened",
        "client words" => "the request as the client wrote it",
        "note" => "optional",
        "reason" => "why, in a few words (required)",
        _ => return None,
    })
}

fn footer(t: &crate::theme::Theme, multi: bool) -> Line<'static> {
    let mut pairs = vec![("tab", "next"), ("ctrl+s", "submit")];
    if multi {
        pairs.push(("ctrl+e", "editor"));
    }
    pairs.push(("esc", "cancel"));
    let mut spans = Vec::new();
    for (i, (k, word)) in pairs.into_iter().enumerate() {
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

pub fn render(frame: &mut Frame, area: Rect, form: &Form, cx: &RenderCx) {
    if area.height < 3 || area.width <= VALUE_X + 4 {
        return;
    }
    let t = cx.theme;
    let boxed = Rect::new(area.x + 1, area.y, area.width - 2, area.height);
    let inner = Rect::new(boxed.x + 1, boxed.y + 1, boxed.width - 2, boxed.height - 2);
    let value_w = value_width(area.width);
    let p = plan(form, value_w, inner.height);
    let border = t.border();
    let title_room = usize::from(boxed.width.saturating_sub(6));
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Line::from(vec![
            Span::styled("\u{2500}", border),
            Span::styled(
                format!(" {} ", text::truncate(&form.title, title_room)),
                t.title(),
            ),
        ]));
    // Fields scrolled out of a short dock are counted in the frame, so the
    // rows stay for fields.
    if let Some(l) = more(p.window.start, "\u{2191}") {
        block = block.title(l.style(t.muted()));
    }
    if let Some(l) = more(form.fields.len() - p.window.end, "\u{2193}") {
        block = block.title_bottom(l.style(t.muted()));
    }
    if !t.no_color() {
        block = block.style(Style::new().bg(t.bg));
    }
    frame.render_widget(block, boxed);
    let label_x = area.x + TEXT_X;
    let value_x = area.x + VALUE_X;
    let value_w16 = clamp_u16(value_w, u16::MAX);
    let mut y = inner.y;
    let mut cursor = None;
    for i in p.window.clone() {
        let f = &form.fields[i];
        let rows = p.rows[i];
        let h = rows + u16::from(p.errors[i]);
        let focused = i == form.focus && !f.locked;
        if focused {
            let band = Rect::new(inner.x, y, inner.width, h);
            let buf = frame.buffer_mut();
            if !t.no_color() {
                buf.set_style(band, Style::new().bg(t.sel));
            }
            for row in band.top()..band.bottom() {
                buf[(inner.x, row)].set_symbol(FOCUS_BAR).set_fg(t.accent);
            }
        }
        let label_style = if focused { t.text() } else { t.muted() };
        let label = format!("{:>LABEL$}", text::truncate(&f.label, LABEL));
        frame.render_widget(
            Paragraph::new(Span::styled(label, label_style)),
            Rect::new(label_x, y, LABEL as u16, 1),
        );
        let ink = if f.locked { t.muted() } else { t.text() };
        let value = Rect::new(value_x, y, value_w16, rows);
        match &f.kind {
            FieldKind::Line(e) | FieldKind::Lines(e) if e.is_empty() => {
                if let Some(ph) = placeholder(&f.label) {
                    frame.render_widget(
                        Paragraph::new(Span::styled(text::truncate(ph, value_w), t.dim())),
                        Rect::new(value_x, y, value_w16, 1),
                    );
                }
                if focused {
                    cursor = Some(Position::new(value_x, y));
                }
            }
            FieldKind::Line(e) if !focused => {
                frame.render_widget(
                    Paragraph::new(Span::styled(text::truncate(&e.text(), value_w), ink)),
                    value,
                );
            }
            FieldKind::Line(e) | FieldKind::Lines(e) => {
                frame.buffer_mut().set_style(value, ink);
                frame.render_widget(&e.0, value);
                if focused {
                    cursor = Some(e.cursor_in(value));
                }
            }
            FieldKind::Select { options, idx } => {
                let v = options.get(*idx).map_or("", String::as_str);
                let line = Line::from(vec![
                    Span::styled("\u{2039} ", t.muted()),
                    Span::styled(text::truncate(v, value_w.saturating_sub(4)), ink),
                    Span::styled(" \u{203a}", t.muted()),
                ]);
                frame.render_widget(Paragraph::new(line), value);
            }
            FieldKind::Toggle(on) => {
                let (mark, word) = if *on { ("[x]", "yes") } else { ("[ ]", "no") };
                let line = Line::from(vec![
                    Span::styled(mark, t.muted()),
                    Span::styled(format!(" {word}"), ink),
                ]);
                frame.render_widget(Paragraph::new(line), value);
            }
        }
        if let (true, Some(e)) = (p.errors[i], &f.error) {
            let msg = text::truncate(&format!("! {e}"), value_w);
            frame.render_widget(
                Paragraph::new(Span::styled(msg, t.error())),
                Rect::new(value_x, y + rows, value_w16, 1),
            );
        }
        cx.state
            .hits
            .add(Rect::new(boxed.x, y, boxed.width, h), Target::Field(i));
        y += h;
    }
    if p.footer {
        let multi = form.focused().is_some_and(Field::is_multi_line);
        let line = footer(t, multi);
        let width = inner.width.saturating_sub(2);
        let row = Rect::new(label_x, inner.bottom() - 1, width, 1);
        let shown = crate::views::orders::clip(line.spans.clone(), usize::from(width));
        frame.render_widget(Paragraph::new(Line::from(shown)), row);
        cx.state.hits.hints(row.x, row.y, &line, row.right());
    }
    if let Some(at) = cursor {
        frame.set_cursor_position(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn typed(f: &mut Form, s: &str) {
        for c in s.chars() {
            f.key(key(KeyCode::Char(c)));
        }
    }

    fn form() -> Form {
        Form::new(
            "t",
            FormKind::NewDraft,
            vec![
                Field::text("slug", "fixed").locked(),
                Field::text("title", ""),
                Field::lines("words", ""),
                Field::select("type", &["tool", "custom"], "custom"),
                Field::toggle("flag", false),
            ],
        )
    }

    #[test]
    fn focus_skips_locked_fields_and_wraps() {
        let mut f = form();
        assert_eq!(f.focus, 1);
        for _ in 0..4 {
            f.key(key(KeyCode::Tab));
        }
        assert_eq!(f.focus, 1, "wrapped past the locked slug");
        f.key(key(KeyCode::BackTab));
        assert_eq!(f.focus, 4);
        f.focus_on(0);
        assert_eq!(f.focus, 4, "a locked field takes no focus");
        f.focus_on(2);
        assert_eq!(f.focus, 2);
    }

    #[test]
    fn enter_moves_on_and_submits_from_the_last_field() {
        let mut f = form();
        typed(&mut f, "图 q1");
        f.key(key(KeyCode::Backspace));
        assert_eq!(f.get("title"), "图 q");
        assert_eq!(f.key(key(KeyCode::Enter)), FormKey::None);
        assert_eq!(f.focus, 2, "Enter on a single-line field moves on");
        // In the multi-line field Enter breaks the line.
        typed(&mut f, "one");
        assert_eq!(f.key(key(KeyCode::Enter)), FormKey::None);
        typed(&mut f, "two");
        assert_eq!(f.get("words"), "one\ntwo");
        assert_eq!(f.focus, 2);
        f.key(key(KeyCode::Tab));
        f.key(key(KeyCode::Right));
        assert_eq!(f.get("type"), "tool");
        f.key(key(KeyCode::Left));
        assert_eq!(f.get("type"), "custom");
        f.key(key(KeyCode::Enter));
        f.key(key(KeyCode::Char(' ')));
        assert!(f.field("flag").unwrap().is_on());
        assert_eq!(f.key(key(KeyCode::Enter)), FormKey::Submit);
        assert_eq!(f.get("slug"), "fixed");
        // Ctrl+S submits from any field; Esc asks to close.
        f.focus_on(1);
        assert_eq!(f.key(ctrl('s')), FormKey::Submit);
        assert_eq!(f.key(key(KeyCode::Esc)), FormKey::Close);
    }

    #[test]
    fn up_and_down_leave_a_multi_line_field_from_its_ends() {
        let mut f = form();
        f.key(key(KeyCode::Tab));
        typed(&mut f, "a");
        f.key(key(KeyCode::Enter));
        typed(&mut f, "b");
        f.key(key(KeyCode::Enter));
        typed(&mut f, "c");
        f.key(key(KeyCode::Up));
        f.key(key(KeyCode::Up));
        assert_eq!(f.focus, 2, "moved inside the text");
        typed(&mut f, "!");
        assert_eq!(f.get("words"), "a!\nb\nc");
        f.key(key(KeyCode::Up));
        assert_eq!(f.focus, 1, "left from the first row");
        f.key(key(KeyCode::Down));
        assert_eq!(f.focus, 2);
        f.key(key(KeyCode::Down));
        f.key(key(KeyCode::Down));
        f.key(key(KeyCode::Down));
        assert_eq!(f.focus, 3, "left from the last row");
        f.key(key(KeyCode::Down));
        assert_eq!(f.focus, 4, "single-line fields move at once");
    }

    #[test]
    fn ctrl_e_opens_the_editor_only_in_a_multi_line_field() {
        let mut f = form();
        assert_eq!(f.key(ctrl('e')), FormKey::None);
        f.key(key(KeyCode::Tab));
        assert_eq!(f.key(ctrl('e')), FormKey::Editor(2));
        f.set_text(2, "from\nthe editor");
        assert_eq!(f.get("words"), "from\nthe editor");
        // Readline's Ctrl+U clears to the start of the line.
        typed(&mut f, "x");
        f.key(ctrl('u'));
        assert_eq!(f.get("words"), "from\n");
    }

    #[test]
    fn a_form_knows_when_it_differs_from_how_it_opened() {
        let mut f = form();
        assert!(!f.changed());
        f.key(key(KeyCode::Char('x')));
        assert!(f.changed());
        f.key(key(KeyCode::Backspace));
        assert!(!f.changed(), "typed and deleted again");
        f.key(key(KeyCode::Tab));
        f.key(key(KeyCode::Tab));
        f.key(key(KeyCode::Right));
        assert!(f.changed(), "another option");
        f.key(key(KeyCode::Left));
        assert!(!f.changed());
        f.set_text(2, "words");
        assert!(f.changed(), "text back from $EDITOR");
    }

    #[test]
    fn pastes_keep_line_breaks_only_in_multi_line_fields() {
        let mut f = form();
        f.paste("client\r\nleft\n");
        assert_eq!(f.get("title"), "client  left");
        f.key(key(KeyCode::Tab));
        f.paste("one\r\ntwo\tthree");
        assert_eq!(f.get("words"), "one\ntwo three");
    }

    #[test]
    fn typing_clears_an_error_and_a_refusal_moves_the_focus() {
        let mut f = form();
        f.refuse("words", "words are empty");
        assert_eq!(f.focus, 2);
        f.key(key(KeyCode::Left));
        assert!(
            f.field("words").unwrap().error.is_some(),
            "a move types nothing"
        );
        typed(&mut f, "w");
        assert_eq!(f.field("words").unwrap().error, None);
        f.refuse("slug", "taken");
        assert_eq!(f.focus, 2, "a locked field keeps its error, not the focus");
    }

    fn tall() -> Form {
        let mut f = Form::new(
            "t",
            FormKind::NewOrder,
            vec![
                Field::text("slug", "a"),
                Field::text("title", "b"),
                Field::lines("words", "1\n2\n3\n4\n5\n6"),
                Field::lines("more", "1\n2\n3"),
                Field::text("price", ""),
            ],
        );
        f.fields[0].error = Some("taken".into());
        f
    }

    #[test]
    fn a_multi_line_field_grows_to_four_rows() {
        let f = tall();
        let p = plan(&f, 40, 40);
        assert_eq!(p.rows, [1, 1, 4, 3, 1]);
        assert_eq!(p.window, 0..5);
        assert!(p.footer);
        // Frame 2, slug and its error 2, title 1, 4 + 3, price 1, footer 1.
        assert_eq!(height(&f, 62), 14);
        // A long line wraps into rows of its own.
        let one = Form::new(
            "t",
            FormKind::NewDraft,
            vec![Field::lines("words", "x".repeat(100))],
        );
        assert_eq!(plan(&one, 40, 40).rows, [3]);
    }

    #[test]
    fn a_short_dock_shrinks_multi_line_fields_then_scrolls_the_fields() {
        let mut f = tall();
        f.focus = 2;
        // 11 rows: the unfocused `more` gives way first, by the one row
        // missing.
        let p = plan(&f, 40, 11);
        assert_eq!(p.rows, [1, 1, 4, 2, 1]);
        assert_eq!(p.window, 0..5);
        // 8 rows: the focused field shrinks too, down to one row.
        let p = plan(&f, 40, 8);
        assert_eq!(p.rows, [1, 1, 2, 1, 1]);
        assert_eq!(p.window, 0..5);
        // 4 rows: a window of fields around the focused one, the ones
        // above first.
        let p = plan(&f, 40, 4);
        assert_eq!(p.rows[2], 1);
        assert_eq!(p.window, 1..4);
        assert!(p.footer);
        // 1 row: the focused field alone, no footer.
        let p = plan(&f, 40, 1);
        assert_eq!((p.window.clone(), p.footer), (2..3, false));
        // An error row goes before the focused value does.
        f.focus = 0;
        let p = plan(&f, 40, 2);
        assert_eq!((p.window.clone(), p.errors[0]), (0..1, false));
    }
}
