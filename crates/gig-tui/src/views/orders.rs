//! Orders view (TUI-SPEC 3.1, TUI-DESIGN sections 8 to 10): the money
//! tiles, one list grouped Owed, In warranty, In progress, Queued and Quote
//! drafts whose selected row expands in place into a tree, and Recent
//! activity in the rows the list leaves.

use super::{banded, gap, tiles, DOT};
use crate::commands::{self, Subject};
use crate::data::{self, date_prefix, short_day, Entry, Group, OrderRow};
use crate::mouse::{span_x, Target};
use crate::text::{self, right, spans_width};
use crate::theme::{Theme, OVERDUE_DAYS};
use crate::ui::{tiles_shown, RenderCx, WidthClass};
use gig_core::models::{Draft, OrderStatus, Package, PackageStatus};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use std::collections::HashSet;
use std::ops::Range;

pub const MARKER: usize = 2;
pub const GAP: usize = 2;
// 25, one more than TUI-DESIGN first said, so the longest next action,
// `await client confirmation`, stays whole.
pub const NEXT: usize = 25;
pub const LABEL: usize = 9;
pub const TREE_MAX: usize = 5;
pub const RECENT_MIN: usize = 4;
pub const RECENT_SLUG: usize = 24;
// A Pan Share's `?pwd=` code sits in its last 10 cells.
const LINK_KEEP: usize = 10;

// Zero means the column is not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    pub class: WidthClass,
    pub icon: usize,
    pub slug: usize,
    pub chip: usize,
    pub days: usize,
    pub price: usize,
    pub title: usize,
    pub next: usize,
}

impl Columns {
    pub fn of(width: usize, class: WidthClass, icons: bool) -> Self {
        let (icon, slug, chip, days, price) = match class {
            WidthClass::Wide => (2, 28, 15, 5, 9),
            WidthClass::Medium => (2, 26, 15, 5, 9),
            WidthClass::Narrow => (2, 24, 15, 0, 9),
            WidthClass::Compact => (0, 22, 10, 0, 8),
        };
        let mut c = Self {
            class,
            icon: if icons { icon } else { 0 },
            slug,
            chip: if icons { chip } else { chip - 2 },
            days,
            price,
            title: 0,
            next: if class == WidthClass::Wide { NEXT } else { 0 },
        };
        c.title = width.saturating_sub(c.fixed());
        c
    }

    pub fn indent(&self) -> usize {
        MARKER + self.icon
    }

    pub fn fixed(&self) -> usize {
        let days = if self.days > 0 { self.days + GAP } else { 0 };
        let next = if self.next > 0 { GAP + self.next } else { 0 };
        self.indent() + self.slug + GAP + self.chip + GAP + days + self.price + GAP + next
    }

    // Where the price column ends: Money's headings right-align their
    // totals there.
    pub fn price_end(&self) -> usize {
        let days = if self.days > 0 { self.days + GAP } else { 0 };
        self.indent() + self.slug + GAP + self.chip + GAP + days + self.price
    }

    pub fn label_x(&self) -> usize {
        self.indent() + 3
    }

    pub fn value_x(&self) -> usize {
        self.label_x() + LABEL
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Blank,
    Heading,
    Row,
    Tree,
}

// `above` and `below` count rows, not lines: they are what the user moves
// through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub start: usize,
    pub end: usize,
    pub above: usize,
    pub sticky: bool,
    pub below: usize,
}

impl Window {
    pub fn height(&self) -> usize {
        usize::from(self.above > 0)
            + usize::from(self.sticky)
            + (self.end - self.start)
            + usize::from(self.below > 0)
    }
}

// Hidden rows are counted at each end, so a scrolled list never looks
// complete. A window cut short ends on a row: a trailing blank line or
// heading would set the `↓` line apart from the rows it counts.
pub fn window(kinds: &[Kind], sel: Range<usize>, rows: usize) -> Window {
    let n = kinds.len();
    if n <= rows {
        return Window {
            start: 0,
            end: n,
            above: 0,
            sticky: false,
            below: 0,
        };
    }
    let count = |r: &[Kind]| r.iter().filter(|k| **k == Kind::Row).count();
    let mut start = 0;
    loop {
        if kinds[start] == Kind::Blank && start + 1 < n {
            start += 1;
            continue;
        }
        let above = count(&kinds[..start]);
        let sticky = start > 0 && kinds[start] != Kind::Heading;
        let avail = rows.saturating_sub(usize::from(above > 0) + usize::from(sticky));
        let mut end = (start + avail).min(n);
        if count(&kinds[end..]) > 0 {
            end = (start + avail.saturating_sub(1)).min(n);
            while end > start + 1 && matches!(kinds[end - 1], Kind::Blank | Kind::Heading) {
                end -= 1;
            }
        }
        if sel.end <= end {
            return Window {
                start,
                end,
                above,
                sticky,
                below: count(&kinds[end..]),
            };
        }
        if start >= sel.start {
            return tight(kinds, sel, rows);
        }
        start += 1;
    }
}

// A tall dialog or the menu can leave the list a few rows. The selected
// row and its tree are what they act on, so they stay; the repeated
// heading goes first, then the `↑` line, then the `↓` line.
fn tight(kinds: &[Kind], sel: Range<usize>, rows: usize) -> Window {
    let count = |r: &[Kind]| r.iter().filter(|k| **k == Kind::Row).count();
    let start = sel.start;
    let end = sel.end.min(start + rows);
    let mut left = rows - (end - start);
    let below = count(&kinds[end..]);
    let below = if below > 0 && left > 0 {
        left -= 1;
        below
    } else {
        0
    };
    let above = count(&kinds[..start]);
    let above = if above > 0 && left > 0 { above } else { 0 };
    Window {
        start,
        end,
        above,
        sticky: false,
        below,
    }
}

enum Item<'a> {
    Blank,
    Heading(Group),
    Row(Entry<'a>),
    Tree(usize),
}

impl Item<'_> {
    fn kind(&self) -> Kind {
        match self {
            Item::Blank => Kind::Blank,
            Item::Heading(_) => Kind::Heading,
            Item::Row(_) => Kind::Row,
            Item::Tree(_) => Kind::Tree,
        }
    }
}

pub(crate) struct TreeLine {
    pub(crate) line: Line<'static>,
    pub(crate) link: Option<String>,
    // The hints and the cell they start at, so clicks find their keys.
    pub(crate) hints: Option<(usize, Line<'static>)>,
}

pub fn render(frame: &mut Frame, area: Rect, cx: &RenderCx) {
    let term = frame.area();
    let mut y = area.y;
    if tiles_shown(cx.state, term) && area.height > tiles::ROWS {
        tiles::render(frame, Rect::new(area.x, y, area.width, tiles::ROWS), cx);
        y += tiles::ROWS + 1;
    }
    let list = Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y));
    if list.height == 0 {
        return;
    }
    let t = cx.theme;
    let entries = cx.state.entries();
    if entries.is_empty() {
        // A filter over nothing hid nothing.
        let msg = if cx.state.filter().trim().is_empty() || cx.state.data.orders_list().is_empty() {
            "no orders yet \u{b7} /new registers one"
        } else {
            "no order matches the filter \u{b7} esc clears it"
        };
        let line = Line::from(Span::styled(
            text::truncate(msg, usize::from(list.width)),
            t.muted(),
        ));
        frame.render_widget(Paragraph::new(line), Rect { height: 1, ..list });
        return;
    }
    let class = WidthClass::of(term.width);
    let cols = Columns::of(usize::from(list.width), class, cx.icons.enabled);
    let width = usize::from(list.width);
    let selected = cx.state.selected_entry();
    let tree = selected.map_or_else(Vec::new, |e| tree(cx, &cols, e, width));
    let mut items: Vec<Item> = Vec::new();
    let mut sel = 0..0;
    let mut last: Option<Group> = None;
    for e in &entries {
        if last != Some(e.group()) {
            if last.is_some() {
                items.push(Item::Blank);
            }
            items.push(Item::Heading(e.group()));
            last = Some(e.group());
        }
        let at = items.len();
        items.push(Item::Row(*e));
        if Some(e.key()) == selected.map(|s| s.key()) {
            items.extend((0..tree.len()).map(Item::Tree));
            sel = at..items.len();
        }
    }
    let kinds: Vec<Kind> = items.iter().map(Item::kind).collect();
    let rows = usize::from(list.height);
    let win = window(&kinds, sel, rows);
    let hits = &cx.state.hits;
    let mut lines: Vec<Line> = Vec::new();
    let mut row_y = list.y;
    let more = |arrow: &str, n: usize| {
        Line::from(vec![
            gap(cols.indent()),
            Span::styled(format!("{arrow} {n} more"), t.muted()),
        ])
    };
    if win.above > 0 {
        lines.push(more("\u{2191}", win.above));
        row_y += 1;
    }
    if win.sticky {
        let g = items[..win.start].iter().rev().find_map(group_of);
        if let Some(g) = g {
            lines.push(heading(cx, g, &entries));
            row_y += 1;
        }
    }
    let row_target = |e: &Entry| match e {
        Entry::Order(r) => Target::Order(r.order.id),
        Entry::Draft(d) => Target::Draft(d.id),
    };
    for item in &items[win.start..win.end] {
        let rect = Rect::new(list.x, row_y, list.width, 1);
        let line = match item {
            Item::Blank => Line::raw(""),
            Item::Heading(g) => heading(cx, *g, &entries),
            Item::Row(e) => {
                hits.add(rect, row_target(e));
                let on = Some(e.key()) == selected.map(|s| s.key());
                let line = row(cx, &cols, *e, on);
                if on {
                    banded(line, list.width, t)
                } else {
                    line
                }
            }
            Item::Tree(i) => {
                let tl = &tree[*i];
                if let Some(e) = selected {
                    hits.add(rect, row_target(&e));
                }
                if let (Some(url), Some((dx, w))) = (&tl.link, span_x(&tl.line, t.link())) {
                    hits.add(
                        Rect::new(list.x + dx, row_y, w, 1),
                        Target::Link(url.clone()),
                    );
                }
                if let Some((dx, hint)) = &tl.hints {
                    hits.hints(list.x + *dx as u16, row_y, hint, list.right());
                }
                banded(tl.line.clone(), list.width, t)
            }
        };
        lines.push(line);
        row_y += 1;
    }
    if win.below > 0 {
        lines.push(more("\u{2193}", win.below));
    }
    let used = lines.len();
    frame.render_widget(Paragraph::new(lines), list);
    let free = rows.saturating_sub(used);
    if win.below == 0 && free >= RECENT_MIN {
        let r = Rect::new(
            list.x,
            list.y + used as u16 + 1,
            list.width,
            free as u16 - 1,
        );
        recent(frame, r, cx, &entries);
    }
}

fn group_of(item: &Item) -> Option<Group> {
    match item {
        Item::Heading(g) => Some(*g),
        Item::Row(e) => Some(e.group()),
        _ => None,
    }
}

pub fn group_hue(t: &Theme, g: Group) -> Color {
    match g {
        Group::Unpaid => t.unpaid,
        Group::Warranty => t.warranty,
        Group::InProgress => t.active,
        Group::Queued => t.queued,
        Group::Drafts | Group::Closed => t.archived,
    }
}

// Quote drafts have no price, so their heading shows a count only.
fn heading(cx: &RenderCx, g: Group, entries: &[Entry]) -> Line<'static> {
    let members: Vec<&Entry> = entries.iter().filter(|e| e.group() == g).collect();
    let mut summary = members.len().to_string();
    if g != Group::Drafts {
        let mut totals = text::totals_by_currency(members.iter().filter_map(|e| match e {
            Entry::Order(r) => Some((r.order.currency.as_str(), r.order.price_minor?)),
            Entry::Draft(_) => None,
        }));
        if totals.is_empty() {
            totals.push((cx.state.data.currency().to_string(), 0));
        }
        for (currency, total) in totals {
            summary.push_str(&format!(" {DOT} {} {currency}", text::money(total)));
        }
    }
    group_heading(cx.theme, g, summary)
}

pub fn group_heading(t: &Theme, g: Group, summary: String) -> Line<'static> {
    dot_heading(t, group_hue(t, g), g.label(), summary)
}

// `gig draft ls` heads its Promoted and Dropped drafts like a group of the
// list, though no group of the dashboard holds them.
pub fn dot_heading(t: &Theme, hue: Color, label: &str, summary: String) -> Line<'static> {
    Line::from(vec![
        Span::styled("\u{25cf}", Style::new().fg(hue)),
        Span::raw(" "),
        Span::styled(label.to_string(), t.title()),
        Span::raw("  "),
        Span::styled(summary, t.muted()),
    ])
}

pub fn chip_word(status: OrderStatus, short: bool) -> &'static str {
    match (status, short) {
        (OrderStatus::Delivered, true) => "owed",
        (OrderStatus::InProgress, true) => "doing",
        (OrderStatus::Archived | OrderStatus::Cancelled, true) => "closed",
        _ => super::status_word(status),
    }
}

// A paid order past its warranty waits for the archive: amber means "in
// warranty", so it takes the archived chip.
pub fn chip_colours(t: &Theme, status: OrderStatus, next_action: &str) -> (Color, Color) {
    if status == OrderStatus::Paid && next_action == "archive" {
        return t.chip(OrderStatus::Archived);
    }
    t.chip(status)
}

// Under NO_COLOR a fill shows nothing, so brackets mark the chip. The
// dashboard reads NO_COLOR off its theme; printed output has its own flag,
// since it keeps the terminal's inks even in colour.
pub fn chip_span(label: &str, colours: (Color, Color), color: bool) -> Span<'static> {
    if !color {
        return Span::styled(format!("[{label}]"), Style::new());
    }
    let (fg, fill) = colours;
    Span::styled(format!(" {label} "), Style::new().fg(fg).bg(fill))
}

// The pad stays unstyled, so the chip's fill ends with its label.
pub fn chip_cell(chip: Span<'static>, cells: usize) -> [Span<'static>; 2] {
    let body = text::truncate(&chip.content, cells);
    let pad = cells.saturating_sub(text::width(&body));
    [Span::styled(body, chip.style), gap(pad)]
}

// A quote draft is no order: its chip reads `draft` in the archived colours.
pub(crate) fn entry_chip(cx: &RenderCx, e: &Entry, short: bool) -> Span<'static> {
    let t = cx.theme;
    let (word, icon, colours) = match e {
        Entry::Draft(_) => ("draft", cx.icons.draft(), t.chip(OrderStatus::Archived)),
        Entry::Order(r) => {
            let s = r.order.status;
            (
                chip_word(s, short),
                cx.icons.status(s),
                chip_colours(t, s, &r.next_action),
            )
        }
    };
    chip_span(&cx.icons.label(icon, word), colours, !t.no_color())
}

pub(crate) fn chip(cx: &RenderCx, cols: &Columns, e: &Entry) -> [Span<'static>; 2] {
    let short = cols.class == WidthClass::Compact;
    chip_cell(entry_chip(cx, e, short), cols.chip)
}

pub fn days_style(t: &Theme, status: OrderStatus, days: i64) -> Style {
    if status == OrderStatus::Delivered && days >= OVERDUE_DAYS {
        return t.title().fg(t.unpaid);
    }
    t.muted()
}

// A quote draft's age has no deadline.
pub(crate) fn entry_days_style(t: &Theme, e: &Entry, days: i64) -> Style {
    match e {
        Entry::Order(r) => days_style(t, r.order.status, days),
        Entry::Draft(_) => t.muted(),
    }
}

// The year is the current one or the next; the column has no room for it.
pub fn next_text(next: &str) -> String {
    match next.strip_prefix("warranty until ") {
        Some(d) => format!("warranty until {}", d.get(5..).unwrap_or(d)),
        None => next.to_string(),
    }
}

// A confirmed order still waiting for the platform payout says so, as
// `gig show` does; an archived one has nothing else left to do.
pub fn next_with_payout(next: &str, awaiting: bool) -> String {
    let next = next_text(next);
    match (awaiting, next.as_str()) {
        (false, _) => next,
        (true, "none") => "awaiting payout".into(),
        (true, _) => format!("{next} \u{b7} awaiting payout"),
    }
}

pub fn row(cx: &RenderCx, cols: &Columns, e: Entry, selected: bool) -> Line<'static> {
    let t = cx.theme;
    let today = &cx.state.data.today;
    let mut spans = if selected {
        vec![
            Span::styled("\u{276f}", t.accent().add_modifier(Modifier::BOLD)),
            Span::raw(" "),
        ]
    } else {
        vec![gap(MARKER)]
    };
    if cols.icon > 0 {
        let icon = match e {
            Entry::Order(r) => cx.icons.project_type(r.order.project_type),
            Entry::Draft(_) => cx.icons.draft(),
        };
        spans.push(Span::styled(icon, t.muted()));
        spans.push(Span::raw(" "));
    }
    let slug = if selected { t.title() } else { t.text() };
    spans.push(Span::styled(text::fit(e.slug(), cols.slug), slug));
    spans.push(gap(GAP));
    spans.extend(chip(cx, cols, &e));
    spans.push(gap(GAP));
    if cols.days > 0 {
        spans.push(match e.days(today, &cx.state.data.zone) {
            Some(d) => right(&format!("{d}d"), cols.days, entry_days_style(t, &e, d)),
            None => right(DOT, cols.days, t.dim()),
        });
        spans.push(gap(GAP));
    }
    let price = match e {
        Entry::Order(r) => r.order.price_minor,
        Entry::Draft(_) => None,
    };
    spans.push(match price {
        Some(p) => right(&text::money(p), cols.price, t.text()),
        None => right(DOT, cols.price, t.dim()),
    });
    if cols.title > 0 {
        spans.push(gap(GAP));
        let title = if selected { t.text() } else { t.muted() };
        spans.push(Span::styled(
            text::fit(&text::flatten(e.title()), cols.title),
            title,
        ));
    }
    if cols.next > 0 {
        spans.push(gap(GAP));
        spans.push(match e {
            Entry::Order(r) => {
                let next = next_with_payout(&r.next_action, r.order.awaiting_payout());
                Span::styled(text::fit(&next, cols.next), t.muted())
            }
            Entry::Draft(_) => Span::styled(text::fit(DOT, cols.next), t.dim()),
        });
    }
    Line::from(spans)
}

pub fn clip(spans: Vec<Span<'static>>, room: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0;
    for s in spans {
        let w = text::width(&s.content);
        if used + w <= room {
            used += w;
            out.push(s);
            continue;
        }
        let left = room - used;
        if left > 0 {
            out.push(Span::styled(text::truncate(&s.content, left), s.style));
        }
        break;
    }
    out
}

fn tree_prefix(cx: &RenderCx, cols: &Columns, first: bool, label: &str) -> Vec<Span<'static>> {
    let t = cx.theme;
    let branch = if first { "\u{2514}" } else { " " };
    vec![
        gap(cols.indent()),
        Span::styled(branch, t.dim()),
        gap(2),
        Span::styled(text::fit(label, LABEL), t.muted()),
    ]
}

pub(crate) fn hint_spans(
    cx: &RenderCx,
    hints: &[(&'static str, &'static str)],
) -> Vec<Span<'static>> {
    let t = cx.theme;
    let mut out = Vec::new();
    for (i, (k, l)) in hints.iter().enumerate() {
        if i > 0 {
            out.push(gap(2));
        }
        out.push(Span::styled(*k, t.key()));
        out.push(Span::styled(format!(" {l}"), t.muted()));
    }
    out
}

// The value says something (the days moved there at Narrow and Compact),
// the hints repeat `?`: hints go first, the last one first, until the
// value fits; only then is the value cut.
pub(crate) fn hinted(
    cx: &RenderCx,
    prefix: Vec<Span<'static>>,
    value: Vec<Span<'static>>,
    mut hints: Vec<(&'static str, &'static str)>,
    width: usize,
) -> TreeLine {
    let lead = spans_width(&prefix);
    let value_w = spans_width(&value);
    let room = |hints: &[(&'static str, &'static str)]| {
        let h = spans_width(&hint_spans(cx, hints));
        width.saturating_sub(lead + if h > 0 { h + 2 } else { 0 })
    };
    while !hints.is_empty() && room(&hints) < value_w {
        hints.pop();
    }
    let value = clip(value, room(&hints));
    let hint = hint_spans(cx, &hints);
    let pad = width.saturating_sub(lead + spans_width(&value) + spans_width(&hint));
    let mut spans = prefix;
    spans.extend(value);
    let at = spans_width(&spans) + pad;
    spans.push(gap(pad));
    spans.extend(hint.iter().cloned());
    TreeLine {
        line: Line::from(spans),
        link: None,
        hints: (!hints.is_empty()).then(|| (at, Line::from(hint))),
    }
}

fn plain(prefix: Vec<Span<'static>>, value: Vec<Span<'static>>, width: usize) -> TreeLine {
    let room = width.saturating_sub(spans_width(&prefix));
    let mut spans = prefix;
    spans.extend(clip(value, room));
    TreeLine {
        line: Line::from(spans),
        link: None,
        hints: None,
    }
}

fn days_suffix(cx: &RenderCx, cols: &Columns, e: &Entry) -> Vec<Span<'static>> {
    let t = cx.theme;
    let days = e.days(&cx.state.data.today, &cx.state.data.zone);
    match days {
        Some(d) if cols.days == 0 => vec![
            Span::styled(format!(" {DOT} "), t.dim()),
            Span::styled(format!("{d}d"), entry_days_style(t, e, d)),
        ],
        _ => Vec::new(),
    }
}

// The registry decides which apply and names their keys, so a hint never
// offers what its key would refuse; while an upload runs, `u` refuses a
// second one, so its hint goes too.
pub fn order_hints(r: &OrderRow, uploading: bool) -> Vec<(&'static str, &'static str)> {
    let status = r.order.status;
    let next = match status {
        OrderStatus::Queued => Some("start"),
        OrderStatus::InProgress if !uploading => Some("upload"),
        OrderStatus::Delivered => Some("paid"),
        OrderStatus::Paid if r.next_action == "archive" => Some("archive"),
        OrderStatus::Paid if r.scorecard.is_none() => Some("score"),
        _ => None,
    };
    let link = matches!(status, OrderStatus::Delivered | OrderStatus::Paid).then_some("copy");
    let edit = (status == OrderStatus::InProgress).then_some("edit");
    let s = Subject::Order(r);
    [next, link, Some("note"), edit]
        .into_iter()
        .flatten()
        .filter_map(|name| commands::hint(name, s))
        .collect()
}

fn tree(cx: &RenderCx, cols: &Columns, e: Entry, width: usize) -> Vec<TreeLine> {
    let mut lines = match e {
        Entry::Order(r) => order_tree(cx, cols, &e, r, width),
        Entry::Draft(d) => draft_tree(cx, cols, &e, d, width),
    };
    lines.truncate(TREE_MAX);
    lines
}

fn order_tree(
    cx: &RenderCx,
    cols: &Columns,
    e: &Entry,
    r: &OrderRow,
    width: usize,
) -> Vec<TreeLine> {
    let t = cx.theme;
    let next = next_with_payout(&r.next_action, r.order.awaiting_payout());
    let mut value = vec![Span::styled(next, t.text())];
    value.extend(days_suffix(cx, cols, e));
    let mut out = vec![hinted(
        cx,
        tree_prefix(cx, cols, true, "Next"),
        value,
        order_hints(r, cx.state.upload.is_some()),
        width,
    )];
    let mut packages: Vec<&Package> = r
        .packages
        .iter()
        .filter(|p| p.status != PackageStatus::Legacy)
        .collect();
    packages.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    for p in packages.into_iter().take(2) {
        out.push(package_line(cx, cols, p, width));
    }
    if let Some(entry) = r.job.latest_status() {
        out.push(plain(
            tree_prefix(cx, cols, false, "Latest"),
            dated(t, entry),
            width,
        ));
    }
    let open = r.job.open_questions.len();
    if open > 0 {
        let noun = if open == 1 { "question" } else { "questions" };
        let value = vec![
            Span::styled(open.to_string(), t.text().fg(t.warranty)),
            Span::styled(format!(" open {noun}"), t.text()),
        ];
        out.push(plain(tree_prefix(cx, cols, false, "Client"), value, width));
    }
    out
}

fn package_line(cx: &RenderCx, cols: &Columns, p: &Package, width: usize) -> TreeLine {
    let t = cx.theme;
    let mut value = Vec::new();
    let icon = cx.icons.package();
    if !icon.is_empty() {
        value.push(Span::styled(icon, t.muted()));
        value.push(Span::raw(" "));
    }
    let status = if p.status == PackageStatus::Checked {
        t.text().fg(t.queued)
    } else {
        t.text()
    };
    value.push(Span::styled(p.kind.as_str(), t.text()));
    value.push(Span::styled(format!(" {DOT} "), t.dim()));
    value.push(Span::styled(p.status.as_str(), status));
    if let Some(c) = p.channel {
        let zone = &cx.state.data.zone;
        let day = p.sent_at.as_deref().map(|s| short_day(s, zone));
        let sent = match day {
            Some(d) => format!("{c} {d}"),
            None => c.to_string(),
        };
        value.push(Span::styled(format!(" {DOT} "), t.dim()));
        value.push(Span::styled(sent, t.text()));
    }
    let prefix = tree_prefix(cx, cols, false, "Package");
    let lead = spans_width(&prefix) + spans_width(&value);
    // A Folder Copy holds a path: no link, nothing to copy (CONTEXT.md).
    let folder = crate::actions::folder_package(p);
    let url = p.short_url.as_deref().or(p.remote_url.as_deref());
    let link_icon = cx.icons.link();
    let icon_w = if link_icon.is_empty() || folder { 0 } else { 2 };
    let room = width.saturating_sub(lead + 2 + icon_w);
    let mut line = plain(prefix, value, width);
    let Some(url) = url.filter(|_| room >= LINK_KEEP + 2) else {
        return line;
    };
    let shown = text::truncate_middle(text::strip_scheme(url), room, LINK_KEEP);
    line.line.spans.push(gap(2));
    if folder {
        line.line.spans.push(Span::styled(shown, t.muted()));
        return line;
    }
    if icon_w > 0 {
        line.line.spans.push(Span::styled(link_icon, t.accent()));
        line.line.spans.push(Span::raw(" "));
    }
    line.line.spans.push(Span::styled(shown, t.link()));
    line.link = Some(url.to_string());
    line
}

fn draft_tree(cx: &RenderCx, cols: &Columns, e: &Entry, d: &Draft, width: usize) -> Vec<TreeLine> {
    let t = cx.theme;
    let mut value = match d.material_path.as_deref() {
        Some(m) => vec![Span::styled(text::flatten(m), t.text())],
        None => vec![Span::styled(DOT, t.dim())],
    };
    value.extend(days_suffix(cx, cols, e));
    let hints = commands::hint("promote", Subject::Draft(d))
        .into_iter()
        .chain([("enter", "NOTES.md")])
        .collect();
    let mut out = vec![hinted(
        cx,
        tree_prefix(cx, cols, true, "Material"),
        value,
        hints,
        width,
    )];
    if let Some(last) = cx.state.data.last_notes_line.get(&d.id) {
        let item = last.trim_start_matches(['-', '*', ' ']);
        out.push(plain(
            tree_prefix(cx, cols, false, "Notes"),
            dated(t, item),
            width,
        ));
    }
    out
}

fn dated(t: &Theme, entry: &str) -> Vec<Span<'static>> {
    let (day, rest) = split_dated(entry);
    let mut value = Vec::new();
    if let Some(d) = day {
        value.push(Span::styled(format!("{d}  "), t.muted()));
    }
    value.push(Span::styled(text::flatten(rest), t.text()));
    value
}

/// `2026-09-20: text` split into `MM-DD` and the text.
pub(crate) fn split_dated(entry: &str) -> (Option<&str>, &str) {
    let day = date_prefix(entry);
    match day {
        Some(d) => {
            let rest = entry[10..].trim_start_matches([':', ' ']).trim_start();
            (d.get(5..10), rest)
        }
        None => (None, entry),
    }
}

// Only the orders the list shows, so a filter narrows Recent too.
fn recent(frame: &mut Frame, area: Rect, cx: &RenderCx, entries: &[Entry]) {
    let t = cx.theme;
    let shown: HashSet<i64> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Order(r) => Some(r.order.id),
            Entry::Draft(_) => None,
        })
        .collect();
    let items: Vec<data::RecentItem> = data::recent(&cx.state.data)
        .into_iter()
        .filter(|i| shown.contains(&i.order_id))
        .collect();
    if items.is_empty() || area.height < 2 {
        return;
    }
    let width = usize::from(area.width);
    let what_x = 2 + 5 + 2 + RECENT_SLUG + 2;
    let mut lines = vec![Line::from(Span::styled("Recent", t.title()))];
    for (k, item) in items.iter().take(usize::from(area.height) - 1).enumerate() {
        let y = area.y + 1 + k as u16;
        cx.state.hits.add(
            Rect::new(area.x, y, area.width, 1),
            Target::Order(item.order_id),
        );
        let spans = vec![
            Span::styled("\u{25cf}", t.dim()),
            Span::raw(" "),
            Span::styled(short_day(&item.at, &cx.state.data.zone), t.muted()),
            gap(2),
            Span::styled(text::fit(&item.slug, RECENT_SLUG), t.text()),
            gap(2),
            Span::styled(
                text::truncate(&item.what, width.saturating_sub(what_x)),
                t.muted(),
            ),
        ];
        lines.push(Line::from(clip(spans, width)));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::{Blank as B, Heading as H, Row as R, Tree as T};

    #[test]
    fn columns_follow_the_width_classes() {
        // 80 columns, inner 78: 2 + 2 + 24 + 2 + 15 + 2 + 9 + 2 = 58.
        let narrow = Columns::of(78, WidthClass::Narrow, true);
        assert_eq!((narrow.days, narrow.title, narrow.next), (0, 20, 0));
        assert_eq!(Columns::of(78, WidthClass::Narrow, false).title, 24);
        let medium = Columns::of(118, WidthClass::Medium, true);
        assert_eq!((medium.slug, medium.days, medium.title), (26, 5, 51));
        let wide = Columns::of(138, WidthClass::Wide, true);
        assert_eq!((wide.slug, wide.title, wide.next), (28, 42, NEXT));
        let compact = Columns::of(58, WidthClass::Compact, true);
        assert_eq!(
            (
                compact.icon,
                compact.slug,
                compact.chip,
                compact.price,
                compact.title
            ),
            (0, 22, 10, 8, 10)
        );
        assert_eq!(Columns::of(58, WidthClass::Compact, false).chip, 8);
        for (w, class) in [
            (58, WidthClass::Compact),
            (78, WidthClass::Narrow),
            (98, WidthClass::Medium),
            (138, WidthClass::Wide),
        ] {
            for icons in [true, false] {
                let c = Columns::of(w, class, icons);
                assert_eq!(c.fixed() + c.title, w, "{class:?}");
            }
        }
        assert_eq!(narrow.label_x(), 7);
        assert_eq!(narrow.value_x(), 16);
    }

    #[test]
    fn a_list_that_fits_is_not_scrolled() {
        let kinds = [H, R, R, T, T, B, H, R];
        let w = window(&kinds, 2..5, 8);
        assert_eq!(
            w,
            Window {
                start: 0,
                end: 8,
                above: 0,
                sticky: false,
                below: 0
            }
        );
        assert_eq!(w.height(), 8);
    }

    #[test]
    fn the_window_keeps_the_selection_and_marks_hidden_rows() {
        let kinds = [H, R, T, T, R, B, H, R, R, B, H, R, R];
        // The selection on top: the rest is cut and counted, and the cut
        // ends on a row, not on the blank line or heading after it.
        let w = window(&kinds, 1..4, 7);
        assert_eq!((w.start, w.end, w.above, w.below), (0, 5, 0, 4));
        assert_eq!(w.height(), 6);
        // From 5 rows every selection here fits with its markers.
        for rows in 5..kinds.len() {
            for sel in [1..4, 4..5, 7..8, 8..9, 11..12, 12..13] {
                let w = window(&kinds, sel.clone(), rows);
                assert!(w.height() <= rows, "{rows} {sel:?}: {w:?}");
                assert!(
                    w.start <= sel.start && sel.end <= w.end,
                    "{rows} {sel:?}: {w:?}"
                );
                assert_ne!(kinds[w.start], B, "{rows} {sel:?}");
                assert!(matches!(kinds[w.end - 1], R | T), "{rows} {sel:?}: {w:?}");
                assert_eq!(w.sticky, w.start > 0 && kinds[w.start] != H);
                let rows_of = |r: &[Kind]| r.iter().filter(|k| **k == R).count();
                assert_eq!(w.above, rows_of(&kinds[..w.start]));
                assert_eq!(w.below, rows_of(&kinds[w.end..]));
            }
        }
        // The last row: nothing below, no marker.
        let w = window(&kinds, 12..13, 6);
        assert_eq!((w.end, w.below), (13, 0));
        assert_eq!(w.above, 4);
        // A selection taller than the window starts at its row.
        let w = window(&kinds, 1..4, 2);
        assert_eq!(w.start, 1);
    }

    // A tall dialog can leave the list one to four rows: the selected row
    // stays, and the counting lines and the repeated heading go first.
    #[test]
    fn a_few_rows_keep_the_selected_row_before_the_markers() {
        let kinds = [H, R, T, T, R, B, H, R, R, B, H, R, R];
        for rows in 1..5 {
            for sel in [1..4, 4..5, 7..8, 8..9, 11..12, 12..13] {
                let w = window(&kinds, sel.clone(), rows);
                assert!(w.height() <= rows, "{rows} {sel:?}: {w:?}");
                assert!(
                    w.start <= sel.start && sel.start < w.end,
                    "{rows} {sel:?}: {w:?}"
                );
            }
        }
        // One row: the selected row alone.
        let w = window(&kinds, 11..12, 1);
        assert_eq!(
            (w.start, w.end, w.above, w.sticky, w.below),
            (11, 12, 0, false, 0)
        );
        // Two rows: the row, then what is hidden below it.
        let w = window(&kinds, 11..12, 2);
        assert_eq!((w.start, w.end, w.below, w.above), (11, 12, 1, 0));
        // Three: both counts.
        let w = window(&kinds, 11..12, 3);
        assert_eq!((w.above, w.below, w.sticky), (4, 1, false));
        assert_eq!(window(&kinds, 11..12, 0).height(), 0);
    }

    // The menu or a dialog acts on the selected row, so its tree is the
    // last thing to give way (TUI-SPEC 3.1 expands that row).
    #[test]
    fn a_few_rows_keep_the_tree_before_the_markers() {
        let kinds = [H, R, R, T, T, B, H, R];
        let w = window(&kinds, 2..5, 4);
        assert_eq!(
            (w.start, w.end, w.above, w.sticky, w.below),
            (2, 5, 0, false, 1)
        );
        let w = window(&kinds, 2..5, 5);
        assert_eq!(
            (w.start, w.end, w.above, w.sticky, w.below),
            (2, 5, 1, false, 1)
        );
        let w = window(&kinds, 2..5, 2);
        assert_eq!((w.start, w.end, w.above, w.below), (2, 4, 0, 0));
        let kinds = [H, R, T, T, R, B, H, R, R, B, H, R, R, T, T, T, B, H, R];
        for rows in 0..kinds.len() {
            for sel in [1..4, 4..5, 7..8, 8..9, 11..12, 12..16, 18..19] {
                let w = window(&kinds, sel.clone(), rows);
                assert!(w.height() <= rows, "{rows} {sel:?}: {w:?}");
                let shown = w.end.min(sel.end).saturating_sub(sel.start);
                assert_eq!(shown, sel.len().min(rows), "{rows} {sel:?}: {w:?}");
            }
        }
    }

    #[test]
    fn chips_take_their_word_and_colours_from_the_status() {
        use OrderStatus::*;
        let t = Theme::DARK;
        let words: Vec<_> = [Delivered, Paid, InProgress, Queued, Archived, Cancelled]
            .into_iter()
            .map(|s| (chip_word(s, false), chip_word(s, true)))
            .collect();
        assert_eq!(
            words,
            [
                ("delivered", "owed"),
                ("paid", "paid"),
                ("in progress", "doing"),
                ("queued", "queued"),
                ("archived", "closed"),
                ("cancelled", "closed"),
            ]
        );
        // A paid order past its warranty keeps its word in grey.
        assert_eq!(chip_colours(&t, Paid, "archive"), t.chip(Archived));
        assert_eq!(chip_colours(&t, Paid, "score"), t.chip(Paid));
        assert_eq!(chip_colours(&t, Delivered, "archive"), t.chip(Delivered));
    }

    #[test]
    fn a_chip_is_filled_or_bracketed_and_its_cell_pads_unfilled() {
        let colours = Theme::DARK.chip(OrderStatus::Delivered);
        let filled = chip_span("\u{f06a} delivered", colours, true);
        assert_eq!(filled.content, " \u{f06a} delivered ");
        assert_eq!(
            (filled.style.fg, filled.style.bg),
            (Some(colours.0), Some(colours.1))
        );
        let bare = chip_span("in progress", colours, false);
        assert_eq!(bare.content, "[in progress]");
        assert_eq!(bare.style, Style::new());
        let [body, pad] = chip_cell(filled.clone(), 15);
        assert_eq!(
            (body.content.as_ref(), body.style),
            (" \u{f06a} delivered ", filled.style)
        );
        assert_eq!((pad.content.as_ref(), pad.style), ("  ", Style::new()));
        let [body, pad] = chip_cell(filled, 6);
        assert_eq!(
            (body.content.as_ref(), pad.content.as_ref()),
            (" \u{f06a} de\u{2026}", "")
        );
    }

    #[test]
    fn only_a_delivered_order_turns_overdue_at_14_days() {
        let t = Theme::DARK;
        let overdue = t.title().fg(t.unpaid);
        assert_eq!(
            days_style(&t, OrderStatus::Delivered, OVERDUE_DAYS - 1),
            t.muted()
        );
        assert_eq!(
            days_style(&t, OrderStatus::Delivered, OVERDUE_DAYS),
            overdue
        );
        assert_eq!(days_style(&t, OrderStatus::InProgress, 40), t.muted());
    }

    #[test]
    fn a_group_heading_is_a_dot_in_its_hue_a_bold_label_and_a_muted_summary() {
        let t = Theme::DARK;
        let line = group_heading(&t, Group::Unpaid, "2 \u{b7} 2,600 CNY".into());
        let parts: Vec<(&str, Style)> = line
            .spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style))
            .collect();
        assert_eq!(
            parts,
            [
                ("\u{25cf}", Style::new().fg(t.unpaid)),
                (" ", Style::new()),
                ("Owed", t.title()),
                ("  ", Style::new()),
                ("2 \u{b7} 2,600 CNY", t.muted()),
            ]
        );
        let dropped = dot_heading(&t, t.archived, "Dropped", "1".into());
        assert_eq!(dropped.spans[0].style, Style::new().fg(t.archived));
        assert_eq!(dropped.to_string(), "\u{25cf} Dropped  1");
    }

    #[test]
    fn dated_entries_split() {
        assert_eq!(
            split_dated("2026-09-20: 预览已发送"),
            (Some("09-20"), "预览已发送")
        );
        assert_eq!(split_dated("no date"), (None, "no date"));
        assert_eq!(
            next_text("warranty until 2026-10-05"),
            "warranty until 10-05"
        );
        assert_eq!(
            next_with_payout("warranty until 2026-10-05", true),
            "warranty until 10-05 \u{b7} awaiting payout"
        );
        assert_eq!(next_with_payout("none", true), "awaiting payout");
        assert_eq!(next_with_payout("none", false), "none");
        assert_eq!(
            next_text("await client confirmation"),
            "await client confirmation"
        );
    }

    #[test]
    fn hints_follow_the_state() {
        use crate::data::tests::sample_snapshot;
        let s = sample_snapshot("2026-09-29");
        let keys = |r: &OrderRow, uploading| -> Vec<&str> {
            order_hints(r, uploading)
                .into_iter()
                .map(|(k, _)| k)
                .collect()
        };
        let row = |id: i64| s.order(id).unwrap().clone();
        assert_eq!(keys(&row(7), false), ["p", "n"], "delivered, no link");
        assert_eq!(keys(&row(1), false), ["s", "n"], "queued");
        assert_eq!(keys(&row(4), false), ["A", "n"], "paid, warranty over");
        assert_eq!(keys(&row(3), false), ["k", "n"], "paid, in warranty");
        assert_eq!(keys(&row(5), false), ["n"], "in progress, nothing checked");
        let mut checked = row(5);
        checked.packages.push(crate::data::tests::package(
            gig_core::models::PackageKind::Full,
            "o5-v1",
            None,
        ));
        assert_eq!(keys(&checked, false), ["u", "n"]);
        // One upload at a time: `u` would refuse while one runs.
        assert_eq!(keys(&checked, true), ["n"]);
    }
}
