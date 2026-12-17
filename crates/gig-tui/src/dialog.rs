// Numbered dialogs (TUI-SPEC section 5, TUI-DESIGN section 13.3): docked
// in place of the input box. A digit chooses and confirms at once, `↑` `↓`
// and `Enter` also work, `Esc` is the last option unless the dialog names
// another (the quit dialog during an upload). Each option carries what
// it does, so the builders in `actions` decide the flow and this module
// only shows and picks.

use crate::actions::Action;
use crate::dock::TEXT_X;
use crate::form::Form;
use crate::mouse::Target;
use crate::text;
use crate::ui::RenderCx;
use crate::upload::UploadJob;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::Frame;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Text,
    Muted,
    Refused,
    Warning,
    // A link: underlined `accent` after the link icon, without its scheme,
    // cut in the middle so its end (a Pan Share's `?pwd=`) stays.
    Link,
}

// One line of facts; labels (archive report, warnings) share a column so
// their values line up, and a line without one starts at the left edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub label: Option<&'static str>,
    pub parts: Vec<(String, Tone)>,
}

impl Fact {
    pub fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            label: None,
            parts: vec![(text.into(), tone)],
        }
    }

    pub fn labelled(label: &'static str, text: impl Into<String>, tone: Tone) -> Self {
        Self {
            label: Some(label),
            parts: vec![(text.into(), tone)],
        }
    }

    pub fn and(mut self, text: impl Into<String>, tone: Tone) -> Self {
        self.parts.push((text.into(), tone));
        self
    }

    pub fn text(&self) -> String {
        let value: String = self.parts.iter().map(|(s, _)| s.as_str()).collect();
        match self.label {
            Some(l) => format!("{l}: {value}"),
            None => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Then {
    // No, OK, Keep it, Discard: the dialog closes and any kept form goes.
    Nothing,
    Call(Action),
    Form(Form),
    Upload(UploadJob),
    // A link to the clipboard (Detail's package and artifact dialogs).
    Copy(String),
    // Quit while an upload runs, which stops it.
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub then: Then,
}

impl Choice {
    pub fn new(label: impl Into<String>, then: Then) -> Self {
        Self {
            label: label.into(),
            then,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    pub title: String,
    pub target: Option<(String, String)>,
    pub facts: Vec<Fact>,
    pub question: String,
    pub choices: Vec<Choice>,
    pub chosen: usize,
    pub danger: bool,
    // The option `Esc` picks when it is not the last one.
    pub esc: Option<usize>,
}

// Digits reach the first nine options; more are chosen with the arrows.
const DIGITS: usize = 9;

impl Dialog {
    pub fn new(title: impl Into<String>, question: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            target: None,
            facts: Vec::new(),
            question: question.into(),
            choices: Vec::new(),
            chosen: 0,
            danger: false,
            esc: None,
        }
    }

    pub fn target(mut self, slug: &str, title: &str) -> Self {
        self.target = Some((slug.to_string(), title.to_string()));
        self
    }

    pub fn fact(mut self, fact: Fact) -> Self {
        self.facts.push(fact);
        self
    }

    pub fn choice(mut self, label: impl Into<String>, then: Then) -> Self {
        self.choices.push(Choice::new(label, then));
        self
    }

    // The destructive dialog starts on its last option, so an Enter typed
    // ahead from the form before it keeps the order.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self.chosen = self.choices.len().saturating_sub(1);
        self
    }

    // For a dialog whose last option is the one to keep away from Esc.
    pub fn esc_chooses(mut self, i: usize) -> Self {
        self.esc = Some(i);
        self
    }

    pub fn last(&self) -> usize {
        self.choices.len().saturating_sub(1)
    }

    pub fn quits(&self) -> bool {
        self.choices.iter().any(|c| c.then == Then::Quit)
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<usize> {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        let last = self.last();
        match key.code {
            KeyCode::Esc => Some(self.esc.unwrap_or(last).min(last)),
            KeyCode::Enter => Some(self.chosen.min(last)),
            KeyCode::Up => {
                self.chosen = self.chosen.saturating_sub(1);
                None
            }
            KeyCode::Down => {
                self.chosen = (self.chosen + 1).min(last);
                None
            }
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i > last {
                    return None;
                }
                self.chosen = i;
                Some(i)
            }
            _ => None,
        }
    }

    pub fn footer(&self) -> String {
        let n = self.choices.len();
        if n <= 1 {
            return "esc close \u{b7} enter".into();
        }
        format!("esc cancel \u{b7} \u{2191}\u{2193} or 1-{}", n.min(DIGITS))
    }
}

// The facts give way first, then the target line, then the blank row: the
// question and its options are what a dialog is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    target: bool,
    facts: usize,
    cut: bool,
    blank: bool,
}

fn shape(d: &Dialog, rows: u16, fact_rows: usize) -> Shape {
    let inner = usize::from(rows.saturating_sub(2));
    let fixed = 2 + d.choices.len();
    let target = usize::from(d.target.is_some());
    let full = fixed + target + 1 + fact_rows;
    if inner >= full {
        return Shape {
            target: d.target.is_some(),
            facts: fact_rows,
            cut: false,
            blank: true,
        };
    }
    let room = inner.saturating_sub(fixed + target + 1);
    if room > 0 {
        return Shape {
            target: d.target.is_some(),
            facts: room,
            cut: true,
            blank: true,
        };
    }
    let room = inner.saturating_sub(fixed);
    Shape {
        target: d.target.is_some() && room >= 1,
        facts: 0,
        cut: fact_rows > 0,
        blank: room > target,
    }
}

// The text column inside the frame of a dialog docked `area_width` wide.
fn text_width(area_width: u16) -> usize {
    usize::from(area_width.saturating_sub(2 + 4))
}

fn label_width(d: &Dialog) -> usize {
    d.facts
        .iter()
        .filter_map(|f| f.label.map(text::width))
        .max()
        .map_or(0, |l| l + 2)
}

// A `blocked` or `warning` line is a reason to read whole: it wraps at
// word boundaries under its value column. Other facts take one row.
fn wrapped(f: &Fact, label_w: usize, w: usize) -> Option<Vec<String>> {
    let [(value, Tone::Refused | Tone::Warning)] = f.parts.as_slice() else {
        return None;
    };
    f.label?;
    let room = w.saturating_sub(label_w);
    if room < 12 || text::width(value) <= room {
        return None;
    }
    Some(text::wrap(value, room))
}

fn fact_rows(d: &Dialog, w: usize) -> usize {
    let label_w = label_width(d);
    d.facts
        .iter()
        .map(|f| wrapped(f, label_w, w).map_or(1, |rows| rows.len()))
        .sum()
}

pub fn height(d: &Dialog, area_width: u16) -> u16 {
    let facts = fact_rows(d, text_width(area_width));
    let rows = 2 + 1 + usize::from(d.target.is_some()) + facts + 1 + 1 + d.choices.len();
    u16::try_from(rows).unwrap_or(u16::MAX)
}

fn fact_lines(d: &Dialog, w: usize, cx: &RenderCx) -> Vec<Line<'static>> {
    let t = cx.theme;
    let label_w = label_width(d);
    let mut lines = Vec::new();
    for f in &d.facts {
        let label = f
            .label
            .map(|l| Span::styled(format!("{l:<label_w$}"), t.muted()));
        if let Some(rows) = wrapped(f, label_w, w) {
            let style = tone_style(cx, f.parts[0].1);
            for (i, row) in rows.into_iter().enumerate() {
                let lead = match (i, &label) {
                    (0, Some(l)) => l.clone(),
                    _ => Span::raw(" ".repeat(label_w)),
                };
                lines.push(Line::from(vec![lead, Span::styled(row, style)]));
            }
            continue;
        }
        let mut spans: Vec<Span<'static>> = label.into_iter().collect();
        for (s, tone) in &f.parts {
            if *tone == Tone::Link {
                let icon = cx.icons.link();
                if !icon.is_empty() {
                    spans.push(Span::styled(icon.to_string(), t.accent()));
                    spans.push(Span::raw(" "));
                }
                let used: usize = spans.iter().map(Span::width).sum();
                let room = w.saturating_sub(used);
                spans.push(Span::styled(
                    text::truncate_middle(text::strip_scheme(s), room, LINK_KEEP),
                    t.link(),
                ));
                continue;
            }
            spans.push(Span::styled(s.clone(), tone_style(cx, *tone)));
        }
        lines.push(Line::from(crate::views::orders::clip(spans, w)));
    }
    lines
}

// As Detail's links (TUI-DESIGN 9): the last 10 cells stay.
const LINK_KEEP: usize = 10;

fn tone_style(cx: &RenderCx, tone: Tone) -> Style {
    let t = cx.theme;
    match tone {
        Tone::Text => t.text(),
        Tone::Muted => t.muted(),
        Tone::Refused => t.text().fg(t.unpaid),
        Tone::Warning => t.text().fg(t.warranty),
        Tone::Link => t.link(),
    }
}

fn frame_colour(cx: &RenderCx, d: &Dialog) -> Color {
    if d.danger {
        cx.theme.unpaid
    } else {
        cx.theme.accent
    }
}

pub fn render(frame: &mut Frame, area: Rect, d: &Dialog, cx: &RenderCx) {
    if area.height < 3 || area.width < 8 {
        return;
    }
    let t = cx.theme;
    let colour = frame_colour(cx, d);
    let boxed = Rect::new(area.x + 1, area.y, area.width - 2, area.height);
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(colour));
    if !t.no_color() {
        block = block.style(Style::new().bg(t.bg));
    }
    frame.render_widget(block, boxed);
    let x = area.x + TEXT_X;
    let width = boxed.width.saturating_sub(4);
    let w = usize::from(width);
    let bottom = boxed.bottom().saturating_sub(1);
    let facts = fact_lines(d, w, cx);
    let s = shape(d, area.height, facts.len());
    let mut y = boxed.y + 1;
    let put = |frame: &mut Frame, y: &mut u16, line: Line<'static>| {
        if *y < bottom {
            frame.render_widget(Paragraph::new(line), Rect::new(x, *y, width, 1));
        }
        *y += 1;
    };
    let title = Style::new().fg(colour).add_modifier(Modifier::BOLD);
    put(
        frame,
        &mut y,
        Line::from(Span::styled(text::truncate(&d.title, w), title)),
    );
    if let (true, Some((slug, name))) = (s.target, &d.target) {
        let slug = text::truncate(slug, w);
        let room = w.saturating_sub(text::width(&slug) + 2);
        let mut spans = vec![Span::styled(slug, t.title())];
        if room > 0 {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(text::truncate(name, room), t.muted()));
        }
        put(frame, &mut y, Line::from(spans));
    }
    let shown = if s.cut {
        s.facts.saturating_sub(1)
    } else {
        s.facts
    };
    for line in facts.iter().take(shown) {
        put(frame, &mut y, line.clone());
    }
    if s.cut && s.facts > 0 {
        let more = facts.len() - shown;
        put(
            frame,
            &mut y,
            Line::from(Span::styled(format!("\u{2193} {more} more"), t.muted())),
        );
    }
    if s.blank {
        y += 1;
    }
    put(
        frame,
        &mut y,
        Line::from(Span::styled(text::truncate(&d.question, w), t.text())),
    );
    let footer = d.footer();
    let last = d.last();
    for (i, c) in d.choices.iter().enumerate() {
        if y >= bottom {
            break;
        }
        let label = format!("{}. {}", i + 1, c.label);
        let (mark, style) = if i == d.chosen {
            ("\u{276f} ", t.accent())
        } else {
            ("  ", t.text())
        };
        let shown = text::truncate(&label, w.saturating_sub(2));
        let used = 2 + text::width(&shown);
        let line = Line::from(vec![
            Span::styled(mark, t.accent()),
            Span::styled(shown, style),
        ]);
        frame.render_widget(Paragraph::new(line), Rect::new(x, y, width, 1));
        if i == last && used + 2 + text::width(&footer) <= w {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(footer.clone(), t.dim())).right_aligned()),
                Rect::new(x, y, width, 1),
            );
        }
        cx.state
            .hits
            .add(Rect::new(boxed.x, y, boxed.width, 1), Target::Choice(i));
        y += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn three() -> Dialog {
        Dialog::new("Record payment", "Record this payment?")
            .choice("Yes", Then::Nothing)
            .choice("Change the amount or date", Then::Nothing)
            .choice("No", Then::Nothing)
    }

    #[test]
    fn a_digit_chooses_and_confirms_at_once() {
        let mut d = three();
        assert_eq!(d.key(key(KeyCode::Char('2'))), Some(1));
        assert_eq!(d.chosen, 1);
        assert_eq!(three().key(key(KeyCode::Char('1'))), Some(0));
        assert_eq!(three().key(key(KeyCode::Char('3'))), Some(2));
        // Past the last option, and 0, mean nothing.
        let mut d = three();
        for c in ['4', '9', '0'] {
            assert_eq!(d.key(key(KeyCode::Char(c))), None, "{c}");
        }
        assert_eq!(d.chosen, 0);
    }

    #[test]
    fn esc_is_the_last_option() {
        assert_eq!(three().key(key(KeyCode::Esc)), Some(2));
        let ok = Dialog::new("Archive preview", "q").choice("OK", Then::Nothing);
        assert_eq!(ok.clone().key(key(KeyCode::Esc)), Some(0));
        assert_eq!(ok.footer(), "esc close \u{b7} enter");
        // Even moved to the first option, Esc still means the last.
        let mut d = three();
        d.key(key(KeyCode::Down));
        assert_eq!(d.key(key(KeyCode::Esc)), Some(2));
    }

    #[test]
    fn a_dialog_can_send_esc_to_another_option() {
        let mut d = Dialog::new("Quit during an upload", "q")
            .choice("Wait for the upload", Then::Nothing)
            .choice("Quit anyway (the upload stops)", Then::Quit)
            .esc_chooses(0);
        assert!(d.quits());
        assert_eq!(d.key(key(KeyCode::Esc)), Some(0));
        d.key(key(KeyCode::Down));
        assert_eq!(d.key(key(KeyCode::Esc)), Some(0), "wherever the arrow is");
        assert_eq!(d.key(key(KeyCode::Char('2'))), Some(1));
        assert!(!three().quits());
    }

    #[test]
    fn arrows_move_and_enter_confirms() {
        let mut d = three();
        assert_eq!(d.key(key(KeyCode::Up)), None);
        assert_eq!(d.chosen, 0, "clamped at the top");
        d.key(key(KeyCode::Down));
        d.key(key(KeyCode::Down));
        d.key(key(KeyCode::Down));
        assert_eq!(d.chosen, 2, "clamped at the bottom");
        d.key(key(KeyCode::Up));
        assert_eq!(d.key(key(KeyCode::Enter)), Some(1));
        // Other keys and chords do nothing.
        let mut d = three();
        assert_eq!(d.key(key(KeyCode::Char('y'))), None);
        assert_eq!(d.key(key(KeyCode::Char('q'))), None);
        let ctrl = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::CONTROL);
        assert_eq!(d.key(ctrl), None);
        assert_eq!(d.footer(), "esc cancel \u{b7} \u{2191}\u{2193} or 1-3");
    }

    #[test]
    fn a_danger_dialog_starts_on_its_last_option() {
        let mut d = Dialog::new("Cancel order", "Cancel this order?")
            .choice("Cancel the order", Then::Nothing)
            .choice("Keep it", Then::Nothing)
            .danger();
        assert_eq!(d.chosen, 1);
        assert_eq!(d.key(key(KeyCode::Enter)), Some(1));
        assert_eq!(d.key(key(KeyCode::Char('1'))), Some(0));
    }

    #[test]
    fn facts_give_way_first_then_the_target_and_the_blank_row() {
        let mut d = three().target("a", "A");
        for i in 0..6 {
            d = d.fact(Fact::new(format!("fact {i}"), Tone::Muted));
        }
        // 2 frame + title + target + 6 facts + blank + question + 3.
        assert_eq!(height(&d, 80), 15);
        let all = shape(&d, 15, d.facts.len());
        assert_eq!(
            (all.facts, all.cut, all.target, all.blank),
            (6, false, true, true)
        );
        let cut = shape(&d, 12, d.facts.len());
        assert_eq!(
            (cut.facts, cut.cut, cut.target, cut.blank),
            (3, true, true, true)
        );
        let none = shape(&d, 9, d.facts.len());
        assert_eq!((none.facts, none.target, none.blank), (0, true, true));
        let no_blank = shape(&d, 8, d.facts.len());
        assert_eq!((no_blank.target, no_blank.blank), (true, false));
        let tight = shape(&d, 7, d.facts.len());
        assert_eq!((tight.target, tight.blank), (false, false));
    }

    fn drawn(d: &Dialog, w: u16, icons: bool) -> Vec<String> {
        use ratatui::backend::TestBackend;
        let state = crate::app::UiState::default();
        let theme = crate::theme::Theme::DARK;
        let icons = crate::icons::Icons::new(icons);
        let h = height(d, w);
        let mut term = ratatui::Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let cx = RenderCx {
                state: &state,
                theme: &theme,
                icons: &icons,
                now: std::time::Instant::now(),
            };
            render(f, f.area(), d, &cx);
        })
        .unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    // A reason is read whole: it wraps under its value column instead of
    // losing its end (`does not exist`).
    #[test]
    fn a_blocker_wraps_under_its_value() {
        let d = Dialog::new("Archive preview", "Have the agent archive this order.")
            .fact(Fact::labelled(
                "blocked",
                "project directory /tmp/x/dev/some-long-project-name does not exist",
                Tone::Refused,
            ))
            .fact(Fact::labelled("dirty", "none", Tone::Text))
            .choice("OK", Then::Nothing);
        let rows = drawn(&d, 60, false);
        let text = rows.join("\n");
        assert!(
            text.contains("does not") && text.contains("exist"),
            "{text}"
        );
        assert!(!text.contains('\u{2026}'), "{text}");
        let first = rows.iter().position(|r| r.contains("blocked")).unwrap();
        let col = |r: &str, word: &str| r[..r.find(word).unwrap()].chars().count();
        assert_eq!(
            col(&rows[first], "project"),
            col(&rows[first + 1], "/tmp"),
            "{text}"
        );
    }

    #[test]
    fn a_link_fact_keeps_its_end_and_drops_its_scheme() {
        let url = "https://pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2";
        let d = Dialog::new("Client package", "Copy its link?")
            .fact(Fact::new(url, Tone::Link))
            .choice("Copy link", Then::Nothing)
            .choice("No", Then::Nothing);
        let rows = drawn(&d, 60, true);
        let line = rows
            .iter()
            .find(|r| r.contains("pwd=x7k2"))
            .expect("the code stays");
        assert!(!line.contains("https://"), "{line}");
        assert!(line.contains('\u{f0c1}'), "the link icon: {line}");
    }
}
