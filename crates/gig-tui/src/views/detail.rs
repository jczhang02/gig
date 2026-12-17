//! Detail (TUI-SPEC 3.2, TUI-DESIGN section 11): one order, or one quote
//! draft, full screen under the header. An order's sections are trees; its
//! packages, artifacts and links take a focus that `↑` `↓` move and `Enter`
//! acts on (`UiState::detail_enter`). A quote draft shows its NOTES.md.
//!
//! Rows are built here rather than by a Paragraph, so continuation rows keep
//! their hanging indent and the page knows its height: a page taller than
//! the body scrolls (`Page`), counting what it hides as `↑ n more` and
//! `↓ n more`.

use super::orders::{self, clip, hinted, split_dated, TreeLine};
use super::DOT;
use crate::actions::{self, Created};
use crate::commands::{self, Subject};
use crate::data::money::take_home;
use crate::data::{date_prefix, day_part, Entry, Group, OrderRow};
use crate::mouse::{span_x, Target};
use crate::text::{self, spans_width};
use crate::ui::RenderCx;
use crossterm::event::KeyCode;
use gig_core::models::{Artifact, Draft, OrderStatus, Package, PackageStatus};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use std::cell::Cell;

/// Notes shown (the newest).
pub const NOTES: usize = 5;
// A long title wraps to this many rows; the rest is cut with `…`.
const TITLE_ROWS: usize = 2;
// The `└` sits under the heading's first cell; text starts 3 cells right.
const TREE: usize = 3;
// A package id keeps its date and a Pan Share its code: the last cells.
const KEEP: usize = 10;
const BAR: &str = "\u{258c}";
// PgUp and PgDn move this many rows.
const PAGE: usize = 10;

// The offset is written by the renderer, which alone knows the rows: it
// keeps the focused item in view after `↑` `↓`, and clamps every offset to
// the last page drawn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub offset: Cell<usize>,
    pub max: Cell<usize>,
    pub focus: usize,
    pub follow: bool,
}

impl Page {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    // With nothing to focus, the arrows scroll the page instead.
    pub fn move_focus(&mut self, delta: isize, items: usize) {
        let Some(last) = items.checked_sub(1) else {
            self.scroll(delta);
            return;
        };
        let at = self.focus.min(last) as isize + delta;
        self.focus = at.clamp(0, last as isize) as usize;
        self.follow = true;
    }

    // Scrolling leaves the focus where it is, on screen or not.
    pub fn scroll(&mut self, rows: isize) {
        let max = self.max.get() as isize;
        let at = (self.offset.get() as isize).saturating_add(rows);
        self.offset.set(at.clamp(0, max) as usize);
        self.follow = false;
    }

    pub fn key(&mut self, code: KeyCode) -> bool {
        let page = PAGE as isize;
        match code {
            KeyCode::PageUp => self.scroll(-page),
            KeyCode::PageDown => self.scroll(page),
            KeyCode::Home => self.scroll(-(self.max.get() as isize) - 1),
            KeyCode::End => self.scroll(self.max.get() as isize + 1),
            _ => return false,
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Package(String),
    Artifact(i64),
    Link(String),
}

// Legacy packages too: Detail shows the whole record.
pub fn packages(r: &OrderRow) -> Vec<&Package> {
    let mut v: Vec<&Package> = r.packages.iter().collect();
    v.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    v
}

pub fn artifacts(r: &OrderRow) -> Vec<&Artifact> {
    let mut v: Vec<&Artifact> = r.artifacts.iter().collect();
    v.sort_by(|a, b| b.uploaded_at.cmp(&a.uploaded_at).then(b.id.cmp(&a.id)));
    v
}

pub fn items(r: &OrderRow) -> Vec<Item> {
    let mut out = Vec::new();
    for p in packages(r) {
        out.push(Item::Package(p.package_id.clone()));
        if let Some(l) = actions::package_link(p) {
            out.push(Item::Link(l.to_string()));
        }
    }
    for a in artifacts(r) {
        out.push(Item::Artifact(a.id));
        if let Some(l) = actions::artifact_link(a) {
            out.push(Item::Link(l.to_string()));
        }
    }
    out
}

pub fn artifact_name(a: &Artifact) -> String {
    a.local_path
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("artifact {}", a.id))
}

struct Row {
    line: Line<'static>,
    item: Option<usize>,
    link: Option<String>,
    // The hints and the cell they start at, so clicks find their keys.
    hints: Option<(usize, Line<'static>)>,
    // A blank row or a section heading: a page cut short never ends on
    // one, so the `↓` line sits under content it counts.
    gap: bool,
}

impl Row {
    fn plain(line: Line<'static>) -> Self {
        Self {
            line,
            item: None,
            link: None,
            hints: None,
            gap: false,
        }
    }
}

struct Builder<'a> {
    cx: &'a RenderCx<'a>,
    width: usize,
    rows: Vec<Row>,
    // Sections with nothing in them, named together at the end.
    missing: Vec<String>,
    items: usize,
}

impl<'a> Builder<'a> {
    fn new(cx: &'a RenderCx<'a>, width: usize) -> Self {
        Self {
            cx,
            width,
            rows: Vec::new(),
            missing: Vec::new(),
            items: 0,
        }
    }

    fn push(&mut self, line: Line<'static>) {
        self.rows.push(Row::plain(line));
    }

    fn blank(&mut self) {
        self.rows.push(Row {
            gap: true,
            ..Row::plain(Line::raw(""))
        });
    }

    fn title(&mut self, title: &str) {
        let style = self.cx.theme.title();
        let mut rows = wrap_spans(&[Span::styled(title.to_string(), style)], self.width, 0);
        if rows.len() > TITLE_ROWS {
            rows.truncate(TITLE_ROWS);
            if let Some(last) = rows.last_mut() {
                ellipsize(last, self.width);
            }
        }
        for r in rows {
            self.push(r);
        }
    }

    // Meta items wrap whole at their separators, under the text after the
    // chip.
    fn meta(&mut self, chip: Span<'static>, items: Vec<Vec<Span<'static>>>) {
        let t = self.cx.theme;
        let lead = text::width(&chip.content) + 2;
        let room = self.width.saturating_sub(lead).max(1);
        let mut lines: Vec<Vec<Span<'static>>> = vec![Vec::new()];
        for item in items {
            let line = lines.last_mut().expect("one line at least");
            let sep = if line.is_empty() { 0 } else { 3 };
            if !line.is_empty() && spans_width(line) + sep + spans_width(&item) > room {
                lines.push(item);
                continue;
            }
            if sep > 0 {
                line.push(Span::styled(format!(" {DOT} "), t.dim()));
            }
            line.extend(item);
        }
        for (i, l) in lines.into_iter().enumerate() {
            let mut spans = if i == 0 {
                vec![chip.clone(), Span::raw("  ")]
            } else {
                vec![Span::raw(" ".repeat(lead))]
            };
            spans.extend(clip(l, room));
            self.push(Line::from(spans));
        }
    }

    fn heading(&mut self, title: &str, count: Option<usize>) {
        let t = self.cx.theme;
        self.blank();
        let mut spans = vec![Span::styled(title.to_string(), t.title())];
        if let Some(n) = count {
            spans.push(Span::styled(format!("  {n}"), t.muted()));
        }
        self.rows.push(Row {
            gap: true,
            ..Row::plain(Line::from(spans))
        });
    }

    fn tree(&self, first: bool) -> Vec<Span<'static>> {
        let branch = if first { "\u{2514}" } else { " " };
        vec![Span::styled(branch, self.cx.theme.dim()), Span::raw("  ")]
    }

    fn tree_line(&mut self, tl: TreeLine, item: Option<usize>) {
        self.rows.push(Row {
            line: tl.line,
            item,
            link: tl.link,
            hints: tl.hints,
            gap: false,
        });
    }

    // `body` after the tree prefix, wrapped with continuation rows at
    // `hang` cells.
    fn wrapped(&mut self, first: bool, body: Vec<Span<'static>>, hang: usize) {
        let mut spans = self.tree(first);
        spans.extend(body);
        for r in wrap_spans(&spans, self.width, hang) {
            self.push(r);
        }
    }

    // `MM-DD  text`, the text hanging under its own start.
    fn dated(&mut self, first: bool, day: Option<&str>, body: Vec<Span<'static>>) {
        let t = self.cx.theme;
        let mut spans = Vec::new();
        let mut hang = TREE;
        if let Some(d) = day {
            let shown = self.date(d);
            hang += text::width(&shown) + 2;
            spans.push(Span::styled(format!("{shown}  "), t.muted()));
        }
        spans.extend(body);
        self.wrapped(first, spans, hang);
    }

    // `MM-DD` in the current year, else `YYYY-MM-DD`.
    fn date(&self, day: &str) -> String {
        let today = &self.cx.state.data.today;
        if day.get(..4) == today.get(..4) {
            day.get(5..10).unwrap_or(day).to_string()
        } else {
            day.to_string()
        }
    }

    fn item(&mut self) -> usize {
        self.items += 1;
        self.items - 1
    }
}

/// `spans` as rows of at most `width` cells; continuation rows start at
/// `hang` cells.
pub fn wrap_spans(spans: &[Span<'static>], width: usize, hang: usize) -> Vec<Line<'static>> {
    let mut flat = String::new();
    let mut bounds = Vec::new();
    for s in spans {
        let start = flat.len();
        flat.push_str(&text::flatten(&s.content));
        bounds.push((start..flat.len(), s.style));
    }
    let width = width.max(1);
    let hang = hang.min(width.saturating_sub(1));
    let mut out = Vec::new();
    for (i, r) in text::wrap_ranges(&flat, width, width - hang)
        .into_iter()
        .enumerate()
    {
        let mut line = Vec::new();
        if i > 0 && hang > 0 {
            line.push(Span::raw(" ".repeat(hang)));
        }
        for (b, style) in &bounds {
            let lo = b.start.max(r.start);
            let hi = b.end.min(r.end);
            if lo < hi {
                line.push(Span::styled(flat[lo..hi].to_string(), *style));
            }
        }
        out.push(Line::from(line));
    }
    out
}

// Cut the end of `line` so an ellipsis fits within `width`.
fn ellipsize(line: &mut Line<'static>, width: usize) {
    let mut room = width.saturating_sub(1);
    let mut spans = Vec::new();
    let mut style = Style::new();
    for s in line.spans.drain(..) {
        style = s.style;
        let w = text::width(&s.content);
        if w <= room {
            room -= w;
            spans.push(s);
            continue;
        }
        let mut cut = String::new();
        for g in unicode_segmentation::UnicodeSegmentation::graphemes(s.content.as_ref(), true) {
            let gw = text::width(g);
            if gw > room {
                break;
            }
            room -= gw;
            cut.push_str(g);
        }
        spans.push(Span::styled(cut, s.style));
        break;
    }
    spans.push(Span::styled(text::ELLIPSIS.to_string(), style));
    line.spans = spans;
}

/// `items` packed into rows of at most `width` cells, joined by `sep`;
/// rows break only between items.
pub fn pack(items: &[String], sep: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        match out.last_mut() {
            Some(row) if text::width(row) + text::width(sep) + text::width(item) <= width => {
                row.push_str(sep);
                row.push_str(item);
            }
            _ => out.push(text::truncate(item, width)),
        }
    }
    out
}

pub fn render(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let t = cx.theme;
    let width = usize::from(area.width);
    if width < 4 || area.height == 0 {
        return;
    }
    let rows = match cx.state.subject() {
        Subject::Order(r) => order_rows(cx, r, width),
        Subject::Draft(d) => draft_rows(cx, d, width),
        Subject::None => {
            let line = Line::from(Span::styled("no order selected", t.muted()));
            frame.render_widget(Paragraph::new(line), area);
            return;
        }
    };
    let page = &cx.state.detail;
    let height = usize::from(area.height);
    // A refresh can take items away from under the focus: it stays on the
    // last one.
    let items = rows
        .iter()
        .filter_map(|r| r.item)
        .max()
        .map_or(0, |m| m + 1);
    let focused = page.focus.min(items.saturating_sub(1));
    let focus = rows.iter().position(|r| r.item == Some(focused)).map(|a| {
        let b = rows.iter().rposition(|r| r.item == Some(focused));
        a..b.map_or(a + 1, |b| b + 1)
    });
    let mut offset = page.offset.get();
    if let (true, Some(f)) = (page.follow, &focus) {
        offset = follow(rows.len(), height, offset, f.clone());
    }
    let mut win = window(rows.len(), height, offset);
    while win.below && win.shown > 1 && rows[win.offset + win.shown - 1].gap {
        win.shown -= 1;
    }
    page.offset.set(win.offset);
    page.max.set(max_offset(rows.len(), height));
    let hits = &cx.state.hits;
    // The focus bar sits in the page margin, left of the body.
    let bar_x = area.x.saturating_sub(1);
    let band = Rect::new(bar_x, 0, area.right() - bar_x, 1);
    let more = |arrow: &str, n: usize| {
        Line::from(vec![
            Span::raw(" ".repeat(TREE)),
            Span::styled(format!("{arrow} {n} more"), t.muted()),
        ])
    };
    let mut y = area.y;
    if win.above {
        frame.render_widget(
            Paragraph::new(more("\u{2191}", win.offset)),
            Rect::new(area.x, y, area.width, 1),
        );
        y += 1;
    }
    for r in rows.iter().skip(win.offset).take(win.shown) {
        let row = Rect::new(area.x, y, area.width, 1);
        if let Some(i) = r.item {
            hits.add(Rect { y, ..band }, Target::DetailItem(i));
            if i == focused {
                let buf = frame.buffer_mut();
                if !t.no_color() {
                    buf.set_style(Rect { y, ..band }, t.selected());
                }
                buf[(bar_x, y)].set_symbol(BAR).set_fg(t.accent);
            }
        }
        if let (Some(url), Some((dx, w))) = (&r.link, span_x(&r.line, t.link())) {
            let w = w.min(area.right().saturating_sub(area.x + dx));
            hits.add(Rect::new(area.x + dx, y, w, 1), Target::Link(url.clone()));
        }
        if let Some((dx, hint)) = &r.hints {
            hits.hints(area.x + *dx as u16, y, hint, area.right());
        }
        frame.render_widget(Paragraph::new(r.line.clone()), row);
        y += 1;
    }
    let below = rows.len() - win.offset - win.shown;
    if win.below {
        frame.render_widget(
            Paragraph::new(more("\u{2193}", below)),
            Rect::new(area.x, y, area.width, 1),
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Window {
    offset: usize,
    shown: usize,
    // The `↑ n more` and `↓ n more` rows.
    above: bool,
    below: bool,
}

// Fewer rows than this have no room for the counting rows.
const MARKS_MIN: usize = 3;

// A scrolled page counts what it hides above and below on rows of their
// own, so the last offset shows the last row under the `↑` line.
fn max_offset(n: usize, height: usize) -> usize {
    if n <= height {
        return 0;
    }
    if height < MARKS_MIN {
        return n - height;
    }
    n + 1 - height
}

fn window(n: usize, height: usize, offset: usize) -> Window {
    let offset = offset.min(max_offset(n, height));
    if n <= height || height < MARKS_MIN {
        let shown = height.min(n - offset);
        return Window {
            offset,
            shown,
            above: false,
            below: false,
        };
    }
    let above = offset > 0;
    let mut shown = height - usize::from(above);
    let below = offset + shown < n;
    if below {
        shown -= 1;
    }
    Window {
        offset,
        shown,
        above,
        below,
    }
}

// The nearest offset that shows rows `want` whole (or its start, when it
// is taller than the page).
fn follow(n: usize, height: usize, offset: usize, want: std::ops::Range<usize>) -> usize {
    let mut at = offset.min(want.start);
    loop {
        let w = window(n, height, at);
        if w.offset + w.shown >= want.end || at >= want.start || at >= max_offset(n, height) {
            return w.offset;
        }
        at += 1;
    }
}

fn order_meta(cx: &RenderCx, r: &OrderRow) -> Vec<Vec<Span<'static>>> {
    let t = cx.theme;
    let o = &r.order;
    let m = |s: String| vec![Span::styled(s, t.muted())];
    let mut items = vec![m(o.project_type.as_str().to_string())];
    if let Some(p) = &o.platform {
        items.push(m(p.clone()));
    }
    match o.price_minor {
        Some(p) => {
            items.push(m(format!("{} {}", text::money(p), o.currency)));
            items.push(m(format!("cut {:.0}%", o.cut_ratio * 100.0)));
            items.push(m(format!(
                "take-home {}",
                text::money(take_home(p, o.cut_ratio))
            )));
        }
        None => items.push(m("no price".into())),
    }
    if let Some(w) = &o.warranty_until {
        items.push(m(format!("warranty until {}", short(cx, w))));
    }
    if let Some(reason) = o
        .cancel_reason
        .as_deref()
        .filter(|_| o.status == OrderStatus::Cancelled)
    {
        items.push(m(format!("cancelled: {}", text::flatten(reason))));
    }
    items
}

// The year goes when it is this year's.
fn short(cx: &RenderCx, day: &str) -> String {
    let d = day_part(day, &cx.state.data.zone).unwrap_or_else(|| day.to_string());
    if d.get(..4) == cx.state.data.today.get(..4) {
        d.get(5..10).unwrap_or(&d).to_string()
    } else {
        d
    }
}

fn order_rows(cx: &RenderCx, r: &OrderRow, width: usize) -> Vec<Row> {
    let t = cx.theme;
    let o = &r.order;
    let zone = &cx.state.data.zone;
    let e = Entry::Order(r);
    let mut b = Builder::new(cx, width);
    b.title(&o.title);
    b.meta(orders::entry_chip(cx, &e, false), order_meta(cx, r));

    b.heading("Next", None);
    let closed = r.group == Group::Closed;
    let next = if closed {
        "none"
    } else {
        r.next_action.as_str()
    };
    let mut value = vec![Span::styled(
        orders::next_with_payout(next, r.order.awaiting_payout()),
        t.text(),
    )];
    if let Some(d) = r.days_in_status.filter(|_| !closed) {
        value.push(Span::styled(format!(" {DOT} "), t.dim()));
        value.push(Span::styled(
            format!("{d}d"),
            orders::days_style(t, r.order.status, d),
        ));
    }
    let hints = if closed {
        Vec::new()
    } else {
        orders::order_hints(r, cx.state.upload.is_some())
    };
    let tl = hinted(cx, b.tree(true), value, hints, width);
    b.tree_line(tl, None);

    if let Some(c) = cx.state.created.as_ref().filter(|c| c.order_id == o.id) {
        created(&mut b, c);
    }
    package_section(&mut b, r);
    artifact_section(&mut b, r);

    if r.job.status.is_empty() {
        b.missing.push(if o.dev_path.is_none() {
            "no project directory".into()
        } else if !r.job.found {
            "no JOB.md".into()
        } else {
            "no status entries".into()
        });
    } else {
        b.heading("Latest status", Some(r.job.status.len()));
        for (i, s) in r.job.status.iter().enumerate() {
            let (day, rest) = split_dated(s);
            let body = vec![Span::styled(rest.to_string(), t.text())];
            b.dated(i == 0, day.and(date_prefix(s)), body);
        }
    }

    if r.job.open_questions.is_empty() {
        b.missing.push("no client questions".into());
    } else {
        b.heading("Client questions", Some(r.job.open_questions.len()));
        for (i, q) in r.job.open_questions.iter().enumerate() {
            let (day, rest) = split_dated(q);
            let body = vec![Span::styled(rest.to_string(), t.text())];
            b.dated(i == 0, day.and(date_prefix(q)), body);
        }
    }

    if r.requirement_changes.is_empty() {
        b.missing.push("no requirement changes".into());
    } else {
        b.heading("Requirement changes", Some(r.requirement_changes.len()));
        for (i, c) in r.requirement_changes.iter().enumerate() {
            let mut body = Vec::new();
            if c.price_delta_minor != 0 {
                let sign = if c.price_delta_minor > 0 { "+" } else { "" };
                body.push(Span::styled(
                    format!("{sign}{}  ", text::money(c.price_delta_minor)),
                    t.text(),
                ));
            }
            body.push(Span::styled(c.description.clone(), t.text()));
            b.dated(i == 0, day_part(&c.created_at, zone).as_deref(), body);
        }
    }

    if r.notes.is_empty() {
        b.missing.push("no notes".into());
    } else {
        b.heading("Notes", Some(r.notes.len()));
        let skip = r.notes.len().saturating_sub(NOTES);
        for (i, n) in r.notes.iter().skip(skip).enumerate() {
            let body = vec![Span::styled(n.text.clone(), t.text())];
            b.dated(i == 0, day_part(&n.at, zone).as_deref(), body);
        }
    }

    match &r.scorecard {
        None => b.missing.push("no scorecard (k records one)".into()),
        Some(s) => {
            b.heading("Scorecard", None);
            let n = |v: Option<i64>, one: &str, many: &str| {
                v.map(|v| format!("{v} {}", if v == 1 { one } else { many }))
            };
            let score = s
                .score
                .map_or(format!("score {DOT}"), |v| format!("score {v}/5"));
            let mut all = vec![score.clone()];
            all.extend(
                [
                    n(s.decisions, "decision", "decisions"),
                    n(s.repeat_questions, "repeat question", "repeat questions"),
                    n(s.days_to_preview, "day to preview", "days to preview"),
                    n(s.cleanups, "cleanup", "cleanups"),
                    n(s.check_rejections, "check rejection", "check rejections"),
                    n(s.report_reworks, "report rework", "report reworks"),
                ]
                .into_iter()
                .flatten(),
            );
            let sep = format!(" {DOT} ");
            let room = width.saturating_sub(TREE);
            for (i, row) in pack(&all, &sep, room).into_iter().enumerate() {
                let mut spans = b.tree(i == 0);
                match row.strip_prefix(&score).filter(|_| i == 0) {
                    Some(rest) => {
                        spans.push(Span::styled(score.clone(), t.title()));
                        spans.push(Span::styled(rest.to_string(), t.muted()));
                    }
                    None => spans.push(Span::styled(row, t.muted())),
                }
                b.push(Line::from(spans));
            }
            if let Some(note) = &s.note {
                b.wrapped(false, vec![Span::styled(note.clone(), t.muted())], TREE);
            }
        }
    }
    finish(b)
}

// Empty sections, named together and last.
fn finish(mut b: Builder) -> Vec<Row> {
    if b.missing.is_empty() {
        return b.rows;
    }
    let t = b.cx.theme;
    b.blank();
    let sep = format!(" {DOT} ");
    for row in pack(&b.missing, &sep, b.width) {
        b.push(Line::from(Span::styled(row, t.muted())));
    }
    b.rows
}

// The files `/new` scaffolded, shown until Detail is left: they are what
// the agent reads next, and the result line has room for few of them.
fn created(b: &mut Builder, c: &Created) {
    let t = b.cx.theme;
    b.heading("Created files", Some(c.files.len()));
    for (i, f) in c.files.iter().enumerate() {
        let body = vec![Span::styled(f.clone(), t.text())];
        b.wrapped(i == 0, body, TREE);
    }
    for (i, w) in c.warnings.iter().enumerate() {
        let body = vec![
            Span::styled("warning  ", t.muted()),
            Span::styled(w.clone(), t.text().fg(t.warranty)),
        ];
        b.wrapped(i == 0 && c.files.is_empty(), body, TREE + 9);
    }
}

fn package_section(b: &mut Builder, r: &OrderRow) {
    let list = packages(r);
    if list.is_empty() {
        b.missing.push("no packages".into());
        return;
    }
    b.heading("Client packages", Some(list.len()));
    for (i, p) in list.into_iter().enumerate() {
        package_rows(b, p, i == 0);
    }
}

fn package_rows(b: &mut Builder, p: &Package, first: bool) {
    let cx = b.cx;
    let t = cx.theme;
    let status = match p.status {
        PackageStatus::Checked => t.text().fg(t.queued),
        PackageStatus::Sent => t.text(),
        PackageStatus::Legacy => t.muted(),
    };
    let mut meta = vec![
        Span::styled(p.kind.as_str(), t.muted()),
        Span::styled(format!(" {DOT} "), t.dim()),
        Span::styled(p.status.as_str(), status),
    ];
    if let Some(c) = p.channel {
        let zone = &b.cx.state.data.zone;
        let day = p
            .sent_at
            .as_deref()
            .and_then(|s| day_part(s, zone))
            .map(|d| b.date(&d));
        let sent = match day {
            Some(d) => format!("{c} {d}"),
            None => c.to_string(),
        };
        meta.push(Span::styled(format!(" {DOT} "), t.dim()));
        meta.push(Span::styled(sent, t.muted()));
    }
    if let Some(n) = p.file_count {
        let noun = if n == 1 { "file" } else { "files" };
        meta.push(Span::styled(format!(" {DOT} "), t.dim()));
        meta.push(Span::styled(format!("{n} {noun}"), t.muted()));
    }
    let label = p.package_id.clone();
    let line = item_line(b, first, cx.icons.package(), &label, meta);
    let i = b.item();
    b.rows.push(Row {
        item: Some(i),
        ..Row::plain(line)
    });
    match actions::package_link(p) {
        Some(url) => link_row(b, url),
        // A Folder Copy holds the copy's path: shown, not a link.
        None if actions::folder_package(p) => {
            if let Some(path) = &p.remote_url {
                path_row(b, path);
            }
        }
        None => {}
    }
}

fn artifact_section(b: &mut Builder, r: &OrderRow) {
    let list = artifacts(r);
    if list.is_empty() {
        b.missing.push("no artifacts".into());
        return;
    }
    b.heading("Delivery artifacts", Some(list.len()));
    for (i, a) in list.into_iter().enumerate() {
        let t = b.cx.theme;
        let mut meta = Vec::new();
        if let Some(d) = day_part(&a.uploaded_at, &b.cx.state.data.zone) {
            meta.push(Span::styled(b.date(&d), t.muted()));
        }
        if let Some(u) = &a.uploader {
            if !meta.is_empty() {
                meta.push(Span::styled(format!(" {DOT} "), t.dim()));
            }
            meta.push(Span::styled(u.clone(), t.muted()));
        }
        let name = artifact_name(a);
        let line = item_line(b, i == 0, b.cx.icons.artifact(), &name, meta);
        let k = b.item();
        b.rows.push(Row {
            item: Some(k),
            ..Row::plain(line)
        });
        match actions::artifact_link(a) {
            Some(url) => link_row(b, url),
            None => {
                if let Some(path) = &a.remote_url {
                    path_row(b, path);
                }
            }
        }
    }
}

// `icon label  meta`: the label is cut in the middle (it keeps its date)
// so the meta stays whole while the label keeps 16 cells.
fn item_line(
    b: &Builder,
    first: bool,
    icon: &str,
    label: &str,
    meta: Vec<Span<'static>>,
) -> Line<'static> {
    let t = b.cx.theme;
    let mut spans = b.tree(first);
    if !icon.is_empty() {
        spans.push(Span::styled(icon.to_string(), t.muted()));
        spans.push(Span::raw(" "));
    }
    let room = b.width.saturating_sub(spans_width(&spans));
    let meta_w = spans_width(&meta);
    let label_room = room
        .saturating_sub(meta_w + 2)
        .max(16)
        .min(room)
        .min(text::width(label));
    spans.push(Span::styled(
        text::truncate_middle(label, label_room, KEEP),
        t.text(),
    ));
    if !meta.is_empty() {
        spans.push(Span::raw("  "));
        spans.extend(meta);
    }
    Line::from(clip(spans, b.width))
}

fn link_row(b: &mut Builder, url: &str) {
    let t = b.cx.theme;
    let mut spans = b.tree(false);
    let icon = b.cx.icons.link();
    if !icon.is_empty() {
        spans.push(Span::styled(icon.to_string(), t.accent()));
        spans.push(Span::raw(" "));
    }
    let room = b.width.saturating_sub(spans_width(&spans));
    spans.push(Span::styled(
        text::truncate_middle(text::strip_scheme(url), room, KEEP),
        t.link(),
    ));
    let i = b.item();
    b.rows.push(Row {
        line: Line::from(spans),
        item: Some(i),
        link: Some(url.to_string()),
        hints: None,
        gap: false,
    });
}

// A path keeps its end, the file name.
fn path_row(b: &mut Builder, path: &str) {
    let t = b.cx.theme;
    let mut spans = b.tree(false);
    let room = b.width.saturating_sub(spans_width(&spans));
    spans.push(Span::styled(text::truncate_left(path, room), t.muted()));
    b.push(Line::from(spans));
}

fn draft_rows(cx: &RenderCx, d: &Draft, width: usize) -> Vec<Row> {
    let t = cx.theme;
    let e = Entry::Draft(d);
    let mut b = Builder::new(cx, width);
    b.title(d.title.as_deref().unwrap_or(&d.slug));
    let m = |s: String| vec![Span::styled(s, t.muted())];
    let mut meta = Vec::new();
    if let Some(ty) = d.project_type {
        meta.push(m(ty.as_str().to_string()));
    }
    if let Some(days) = e.days(&cx.state.data.today, &cx.state.data.zone) {
        meta.push(m(format!("{days}d old")));
    }
    meta.push(m(match &d.material_path {
        Some(p) => format!("material {}", text::flatten(p)),
        None => "no material".into(),
    }));
    b.meta(orders::entry_chip(cx, &e, false), meta);

    b.heading("Next", None);
    let hints = commands::hint("promote", Subject::Draft(d))
        .into_iter()
        .collect();
    let value = vec![Span::styled(
        "promote it once the client accepts the quote",
        t.text(),
    )];
    let tl = hinted(cx, b.tree(true), value, hints, width);
    b.tree_line(tl, None);

    let Some(notes) = cx.state.data.draft_notes.get(&d.id) else {
        b.blank();
        let msg = format!("no NOTES.md in {}", d.notes_dir);
        b.push(Line::from(Span::styled(
            text::truncate(&msg, width),
            t.muted(),
        )));
        return b.rows;
    };
    let lines: Vec<&str> = notes.trim_matches('\n').lines().collect();
    b.heading("NOTES.md", Some(lines.len()));
    for (i, l) in lines.iter().enumerate() {
        let body = vec![Span::styled(l.trim_end().to_string(), t.text())];
        b.wrapped(i == 0, body, TREE);
    }
    b.rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_breaks_between_items() {
        let items: Vec<String> = [
            "no status entries",
            "no client questions",
            "no scorecard (k records one)",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            pack(&items, " \u{b7} ", 40),
            vec![
                "no status entries \u{b7} no client questions",
                "no scorecard (k records one)"
            ]
        );
    }

    #[test]
    fn a_cut_title_ends_in_an_ellipsis() {
        let mut line = Line::from(vec![Span::raw("abcdef"), Span::raw("ghij")]);
        ellipsize(&mut line, 8);
        assert_eq!(line.to_string(), "abcdefg\u{2026}");
    }

    // 10 rows on a page of 4: the first page shows 3 and counts 7 below;
    // a middle one counts both ends; the last shows the last row.
    #[test]
    fn the_window_counts_what_it_hides() {
        let w = |offset, shown, above, below| Window {
            offset,
            shown,
            above,
            below,
        };
        assert_eq!(window(3, 4, 5), w(0, 3, false, false));
        assert_eq!(window(10, 4, 0), w(0, 3, false, true));
        assert_eq!(window(10, 4, 3), w(3, 2, true, true));
        assert_eq!(max_offset(10, 4), 7);
        let last = window(10, 4, 99);
        assert_eq!(last, w(7, 3, true, false));
        assert_eq!(last.offset + last.shown, 10);
        // Two rows: no room to count, the rows alone.
        assert_eq!(window(10, 2, 99), w(8, 2, false, false));
        for n in 0..20 {
            for h in 0..8 {
                for o in 0..25 {
                    let got = window(n, h, o);
                    let marks = usize::from(got.above) + usize::from(got.below);
                    assert!(got.shown + marks <= h, "{n} {h} {o}: {got:?}");
                    assert!(got.offset + got.shown <= n, "{n} {h} {o}: {got:?}");
                    assert_eq!(got.below, got.offset + got.shown < n && h >= MARKS_MIN);
                }
            }
        }
    }

    #[test]
    fn following_the_focus_scrolls_as_little_as_needed() {
        // Rows 8..10 on a page of 5: from the top, the window moves until
        // they show; already in view, it stays.
        let at = follow(20, 5, 0, 8..10);
        let w = window(20, 5, at);
        assert!(w.offset <= 8 && w.offset + w.shown >= 10, "{w:?}");
        assert_eq!(follow(20, 5, 7, 8..10), 7);
        // Above the window: it starts there.
        assert_eq!(follow(20, 5, 12, 3..4), 3);
        // Taller than the page: its start.
        let at = follow(20, 3, 0, 5..15);
        assert_eq!(window(20, 3, at).offset, 5);
    }

    #[test]
    fn focus_moves_over_items_and_scrolls_without_them() {
        let mut p = Page::default();
        p.max.set(12);
        p.move_focus(1, 3);
        assert_eq!((p.focus, p.follow), (1, true));
        p.move_focus(5, 3);
        assert_eq!(p.focus, 2, "clamped at the last item");
        p.move_focus(-9, 3);
        assert_eq!(p.focus, 0);
        assert!(p.key(KeyCode::PageDown));
        assert_eq!((p.offset.get(), p.follow), (10, false));
        assert!(p.key(KeyCode::End));
        assert_eq!(p.offset.get(), 12);
        assert!(p.key(KeyCode::Home));
        assert_eq!(p.offset.get(), 0);
        assert!(!p.key(KeyCode::Up));
        // No items: the arrows scroll.
        p.move_focus(1, 0);
        assert_eq!((p.offset.get(), p.follow), (1, false));
    }
}
