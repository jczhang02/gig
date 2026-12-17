//! Application state, global key routing (spec section 2), and the event loop.

use crate::actions::{self, Action, Created, Effect};
use crate::clipboard::{Clipboard, Copied};
use crate::commands::{self, Subject};
use crate::data::{Calendar, Entry, EntryKey, JobCache, OrderRow, Snapshot};
use crate::dialog::{Dialog, Then};
use crate::dock::{Busy, Focus, InputMode, Panel, ResultLine};
use crate::form::Form;
use crate::icons::Icons;
use crate::mouse::{self, Click, Hits, Pane, Target};
use crate::picker::{PickCmd, Picker};
use crate::settings::{self, Cmd, Settings};
use crate::terminal::{self, Term};
use crate::theme::{Appearance, ColorMode, Theme};
use crate::themes::{Catalog, Stamps};
use crate::ui;
use crate::upload::{self, UploadJob};
use crate::views::detail::{self, Page};
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use gig_core::config::schema::{self, Kind, SelectSource};
use gig_core::config::{Config, Tui, THEME_AUTO};
use gig_core::delivery::{uploader_by_name, Uploader};
use gig_core::models::Draft;
use gig_core::services::Ctx;
use gig_core::Result;
use std::path::PathBuf;
use std::time::{Duration, Instant};

// Quote drafts are the last group of Orders (TUI-SPEC 3.1), so there is
// no Drafts view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Orders,
    Money,
    History,
}

impl View {
    pub const ALL: [View; 3] = [View::Orders, View::Money, View::History];

    pub fn index(self) -> usize {
        match self {
            View::Orders => 0,
            View::Money => 1,
            View::History => 2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            View::Orders => "orders",
            View::Money => "money",
            View::History => "history",
        }
    }

    /// `1`..`3`.
    pub fn from_digit(c: char) -> Option<View> {
        let n = c.to_digit(10)? as usize;
        n.checked_sub(1).and_then(|i| View::ALL.get(i).copied())
    }

    pub fn next(self) -> View {
        View::ALL[(self.index() + 1) % View::ALL.len()]
    }

    pub fn prev(self) -> View {
        View::ALL[(self.index() + View::ALL.len() - 1) % View::ALL.len()]
    }
}

/// Case-insensitive substring match of `filter` in any of `fields`; an
/// empty filter matches everything.
pub fn matches_filter(filter: &str, fields: &[&str]) -> bool {
    let needle = filter.trim().to_lowercase();
    needle.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(&needle))
}

// TUI-SPEC section 4: slug, title, platform.
fn order_matches(filter: &str, r: &OrderRow) -> bool {
    let o = &r.order;
    matches_filter(
        filter,
        &[&o.slug, &o.title, o.platform.as_deref().unwrap_or("")],
    )
}

/// Everything the renderer needs. Kept apart from `Ctx` so drawing can be
/// tested without a database.
#[derive(Debug, Clone, PartialEq)]
pub struct UiState {
    pub view: View,
    pub focus: Focus,
    // Per view, so each list keeps its own filter (TUI-SPEC section 4).
    pub filters: [String; 3],
    pub command: String,
    /// Full-screen Detail (`Enter` on an order or a quote draft).
    pub detail_open: bool,
    // Detail's scroll and the item `↑` `↓` focus; back to the top whenever
    // Detail opens on another row.
    pub detail: Page,
    // The files `/new` scaffolded, shown in that order's Detail until it
    // is left.
    pub created: Option<Created>,
    /// Last refresh error, shown in the activity line until the next success.
    pub error: Option<String>,
    pub result: Option<ResultLine>,
    pub busy: Option<Busy>,
    // The upload on the worker thread, as the spinner row and the quit
    // dialog show it; `App` holds the thread itself.
    pub upload: Option<upload::Running>,
    pub refreshed_at: Option<Instant>,
    pub theme_auto: bool,
    pub mouse_on: bool,
    pub data: Snapshot,
    // A numbered dialog docked in place of the input box; it takes every
    // key while open.
    pub dialog: Option<Dialog>,
    // A form docked in place of the input box (TUI-DESIGN 13.4); it takes
    // every key while open. A dialog that asks about it (discard) holds it
    // until answered, so the two never show at once.
    pub form: Option<Form>,
    pub menu_row: usize,
    // Rows of the shortcuts panel scrolled off when the dock is too short
    // for it.
    pub shortcuts_offset: usize,
    // Rows hidden below the first screen and rows shown, as the last frame
    // of the panel found them; zero hidden means arrows close it.
    pub shortcuts_fit: std::cell::Cell<(usize, usize)>,
    /// Selected order id in the Orders and History lists. An id rather than a
    /// row index so the selection survives re-sorting on refresh; `None` or a
    /// vanished id means the first row.
    pub selected: Option<i64>,
    /// The quote draft selected in Orders. While it is in the list it is
    /// the selection there, over `selected`; selecting an order clears it.
    pub selected_draft: Option<i64>,
    // `selected` of the views not shown, by view index, so moving in
    // History never moves the Orders selection.
    pub kept: [Option<i64>; 3],
    /// The last submitted form while its call is pending or was refused:
    /// closing the refusal brings it back with everything typed.
    pub last_form: Option<Form>,
    /// `,`: the full-screen Settings overlay (TUI-SPEC 8.1).
    pub settings: Option<Settings>,
    /// `T` or the theme row: the theme picker, docked, previewing as it
    /// moves.
    pub picker: Option<Picker>,
    /// Money: the chart month (`YYYY-MM`) whose paid orders are listed
    /// under the chart (a bar click, `←` `→`). A label, not a slot, so it
    /// stays put when the 12-month window moves on.
    pub money_month: Option<String>,
    /// What the last frame drew where, for mouse events (TUI-SPEC 8.2).
    pub hits: Hits,
    // Set by each frame: the last one showed only the size notice, so
    // nothing but q may act (TUI-DESIGN 6.1); a key typed there would
    // answer a dialog no one can see.
    pub too_small: std::cell::Cell<bool>,
    /// The last click, to spot a double-click.
    pub last_click: Option<Click>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            view: View::Orders,
            focus: Focus::List,
            filters: Default::default(),
            command: String::new(),
            detail_open: false,
            detail: Page::default(),
            created: None,
            error: None,
            result: None,
            busy: None,
            upload: None,
            refreshed_at: None,
            theme_auto: false,
            mouse_on: true,
            data: Snapshot::default(),
            dialog: None,
            form: None,
            menu_row: 0,
            shortcuts_offset: 0,
            shortcuts_fit: std::cell::Cell::new((0, 0)),
            selected: None,
            selected_draft: None,
            kept: [None; 3],
            last_form: None,
            settings: None,
            picker: None,
            money_month: None,
            hits: Hits::default(),
            too_small: std::cell::Cell::new(false),
            last_click: None,
        }
    }
}

/// What a key press asks the loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Quit,
    // Option 2 of the quit dialog: quit although an upload runs.
    QuitAnyway,
    /// Reload the snapshot. Returned by `r`, and by every action handler once
    /// its gig-core call has returned (success or refusal), so the lists
    /// show the new state (spec section 4).
    Refresh,
    /// An action key: carry out the effect (`App::apply`).
    Act(Effect),
    /// Ctrl+L: clear the terminal and draw everything again.
    Redraw,
    /// `,`: open Settings (the app reads config.toml for it).
    OpenSettings,
    /// `T` (`None`), or Enter on a theme row (its key): open the theme
    /// picker writing that key.
    OpenPicker(Option<&'static str>),
    /// A settings change to validate and write through gig-core.
    WriteSetting {
        key: &'static str,
        raw: String,
    },
    /// `c` in the picker: copy a built-in theme to a file and edit it.
    CopyTheme(String),
    /// `M`: mouse capture on or off for this session (native selection).
    ToggleMouse,
    /// Not a key of this app state: the current view may use it.
    Unhandled(KeyEvent),
}

// Split from `App::settle` because only the event loop holds the
// terminal, the system clipboard and the uploaders built from the config;
// tests drive the same routing and stand in for these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Needs {
    Quit,
    Redraw,
    EditField(usize),
    EditFile(PathBuf),
    // Not `EditFile`: the editor is followed by the picker on the copy,
    // not by a refresh.
    EditTheme(PathBuf),
    Copy(Clip),
    Upload(UploadJob),
}

// The result line says where the link went, so a copy carries the line it
// ends in: a plain copy's (`y`, a link click) or a finished upload's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clip {
    Link(String),
    Upload(UploadJob, upload::Uploaded),
}

impl Clip {
    pub fn link(&self) -> &str {
        match self {
            Clip::Link(link) => link,
            Clip::Upload(_, done) => done.link.as_deref().unwrap_or_default(),
        }
    }
}

impl UiState {
    pub fn filter(&self) -> &str {
        &self.filters[self.view.index()]
    }

    fn filter_mut(&mut self) -> &mut String {
        &mut self.filters[self.view.index()]
    }

    pub(crate) fn switch(&mut self, view: View) {
        if self.view != view {
            if self.focus == Focus::Input(InputMode::Filter) {
                self.focus = Focus::List;
            }
            self.kept[self.view.index()] = self.selected;
            self.view = view;
            self.selected = self.kept[view.index()];
            self.close_detail();
        }
    }

    // A filter shows the first matching row when the selected one is
    // filtered out; that shown row becomes the selection, so clearing the
    // filter keeps the order the user was looking at (and acting on).
    fn pin_selection(&mut self) {
        let shown = match self.view {
            View::Orders => self.selected_entry().map(|e| e.key()),
            View::History => self.selected_order().map(|r| EntryKey::Order(r.order.id)),
            View::Money => None,
        };
        if let Some(k) = shown {
            self.select(k);
        }
    }

    pub fn open_detail(&mut self) {
        // A double-click can open Detail while the filter box has the
        // focus; Detail's keys are order keys, so leave the box and keep
        // the filter, as Enter does.
        if self.focus == Focus::Input(InputMode::Filter) {
            self.focus = Focus::List;
        }
        self.detail_open = true;
        self.detail.reset();
    }

    pub fn close_detail(&mut self) {
        self.detail_open = false;
        self.detail.reset();
        self.created = None;
    }

    // The view whose rows can be typed into the input box to filter them.
    pub fn has_list(&self) -> bool {
        self.view != View::Money && !self.detail_open && self.settings.is_none()
    }

    /// The orders of the current view's list: History in History, else
    /// the active orders, filtered by the view's text, so actions always
    /// target a visible row. Orders also lists quote drafts (`entries`).
    pub fn order_list(&self) -> Vec<&OrderRow> {
        let list = if self.view == View::History {
            self.data.history()
        } else {
            self.data.active_orders()
        };
        let f = self.filter();
        list.into_iter().filter(|r| order_matches(f, r)).collect()
    }

    pub fn entries(&self) -> Vec<Entry<'_>> {
        let f = &self.filters[View::Orders.index()];
        self.data
            .orders_list()
            .into_iter()
            .filter(|e| match e {
                Entry::Order(r) => order_matches(f, r),
                Entry::Draft(d) => matches_filter(f, &[&d.slug, d.title.as_deref().unwrap_or("")]),
            })
            .collect()
    }

    pub fn selected_entry(&self) -> Option<Entry<'_>> {
        let list = self.entries();
        let wanted = self
            .selected_draft
            .map(EntryKey::Draft)
            .into_iter()
            .chain(self.selected.map(EntryKey::Order));
        for key in wanted {
            if let Some(e) = list.iter().find(|e| e.key() == key) {
                return Some(*e);
            }
        }
        list.first().copied()
    }

    /// The order actions apply to: the selected row of the view, else its
    /// first row. `None` in Orders while a quote draft is selected.
    pub fn selected_order(&self) -> Option<&OrderRow> {
        match self.view {
            View::Orders => match self.selected_entry()? {
                Entry::Order(r) => Some(r),
                Entry::Draft(_) => None,
            },
            View::History => {
                let list = self.order_list();
                self.selected
                    .and_then(|id| list.iter().find(|r| r.order.id == id))
                    .or(list.first())
                    .copied()
            }
            View::Money => self.selected_money().and_then(|id| self.data.order(id)),
        }
    }

    /// The quote draft `P` promotes and `Enter` shows: the selected row of
    /// Orders when it is a draft.
    pub fn selected_draft(&self) -> Option<&Draft> {
        if self.view != View::Orders {
            return None;
        }
        match self.selected_entry()? {
            Entry::Draft(d) => Some(d),
            Entry::Order(_) => None,
        }
    }

    // Money's lists are the month drill-down and the outstanding table, so
    // its commands act on the order selected there; Detail acts on the row
    // it was opened on.
    pub fn subject(&self) -> Subject<'_> {
        if self.settings.is_some() {
            return Subject::None;
        }
        if self.view == View::Orders {
            return match self.selected_entry() {
                Some(Entry::Order(r)) => Subject::Order(r),
                Some(Entry::Draft(d)) => Subject::Draft(d),
                None => Subject::None,
            };
        }
        self.selected_order().map_or(Subject::None, Subject::Order)
    }

    pub fn detail_items(&self) -> Vec<detail::Item> {
        if !self.detail_open {
            return Vec::new();
        }
        self.subject()
            .order()
            .map(detail::items)
            .unwrap_or_default()
    }

    // `Enter` on Detail's focused item: a package or an artifact opens its
    // dialog, a link is copied.
    fn detail_enter(&mut self) -> Outcome {
        let items = self.detail_items();
        let Some(item) = items.get(self.detail.focus.min(items.len().saturating_sub(1))) else {
            return Outcome::None;
        };
        let Some(r) = self.subject().order() else {
            return Outcome::None;
        };
        let zone = &self.data.zone;
        let d = match item {
            detail::Item::Link(url) => return Outcome::Act(Effect::Copy(url.clone())),
            detail::Item::Package(id) => r
                .packages
                .iter()
                .find(|p| &p.package_id == id)
                .map(|p| actions::detail_package_dialog(r, p, self.upload.as_ref(), zone)),
            detail::Item::Artifact(id) => r
                .artifacts
                .iter()
                .find(|a| a.id == *id)
                .map(|a| actions::detail_artifact_dialog(r, a, zone)),
        };
        if let Some(d) = d {
            self.open_dialog(d);
        }
        Outcome::None
    }

    // After `/new`: the new order's Detail, with the files it got.
    pub fn show_created(&mut self, c: Created) {
        self.switch(View::Orders);
        self.filters[View::Orders.index()].clear();
        self.select(EntryKey::Order(c.order_id));
        self.open_detail();
        self.created = Some(c);
    }

    pub fn open_dialog(&mut self, d: Dialog) {
        self.form = None;
        self.focus = Focus::List;
        self.command.clear();
        self.dialog = Some(d);
    }

    fn choose(&mut self, i: usize) -> Outcome {
        let Some(d) = self.dialog.take() else {
            return Outcome::None;
        };
        let Some(c) = d.choices.into_iter().nth(i) else {
            return Outcome::None;
        };
        match c.then {
            Then::Nothing => {
                self.last_form = None;
                Outcome::None
            }
            // One upload at a time (TUI-SPEC section 6), whichever dialog
            // leads to it.
            Then::Call(Action::UploadPreview { .. } | Action::ArtifactPreview { .. })
                if self.upload.is_some() =>
            {
                if let Some(running) = &self.upload {
                    self.result = Some(upload::refuse_second(running));
                }
                Outcome::None
            }
            Then::Call(action) => Outcome::Act(Effect::Call(action)),
            Then::Copy(link) => Outcome::Act(Effect::Copy(link)),
            Then::Form(form) => {
                actions::open(self, form);
                Outcome::None
            }
            Then::Upload(job) => Outcome::Act(Effect::Upload(job)),
            Then::Quit => Outcome::QuitAnyway,
        }
    }

    // Quitting ends the process, and an upload on the worker thread with
    // it, so a quit asks first while one runs (TUI-SPEC section 6). The
    // open form goes into the dialog and comes back with Wait.
    fn hold_quit(&mut self, out: Outcome) -> Outcome {
        if out != Outcome::Quit {
            return out;
        }
        let Some(running) = &self.upload else {
            return out;
        };
        if self.dialog.as_ref().is_some_and(Dialog::quits) {
            return Outcome::None;
        }
        let title = self
            .data
            .orders
            .iter()
            .find(|r| r.order.slug == running.job.slug())
            .map(|r| r.order.title.clone());
        let d = actions::quit_dialog(running, title.as_deref(), self.form.take());
        // The picker floats over the dock and would hide the dialog;
        // closing it keeps the theme in use, as its Esc does.
        self.picker = None;
        self.open_dialog(d);
        Outcome::None
    }

    // A quit dialog asking about the upload answers itself with Wait:
    // there is nothing left to wait for.
    pub fn end_upload(&mut self) {
        self.upload = None;
        if self.dialog.as_ref().is_some_and(Dialog::quits) {
            self.choose(0);
        }
    }

    pub fn select(&mut self, key: EntryKey) {
        match key {
            EntryKey::Order(id) => {
                self.selected = Some(id);
                self.selected_draft = None;
            }
            EntryKey::Draft(id) => self.selected_draft = Some(id),
        }
    }

    /// Select order `id` at start-up (spec 1: inside a project directory the
    /// dashboard preselects that order). A closed order is shown where it
    /// lives, in History.
    pub fn preselect(&mut self, id: i64) {
        if let Some(row) = self.data.order(id) {
            let view = if row.group == crate::data::Group::Closed {
                View::History
            } else {
                View::Orders
            };
            self.switch(view);
            self.select(EntryKey::Order(id));
            self.detail.reset();
        }
    }

    // What the selection moves through in the current view.
    fn list_keys(&self) -> Vec<EntryKey> {
        match self.view {
            View::Orders => self.entries().iter().map(Entry::key).collect(),
            View::History => self
                .order_list()
                .iter()
                .map(|r| EntryKey::Order(r.order.id))
                .collect(),
            View::Money => self.money_ids().into_iter().map(EntryKey::Order).collect(),
        }
    }

    fn selected_key(&self) -> Option<EntryKey> {
        if self.view == View::Orders {
            return self.selected_entry().map(|e| e.key());
        }
        self.selected.map(EntryKey::Order)
    }

    /// New snapshot. When the selected row left the list (cancelled,
    /// archived, promoted), the selection moves to its nearest neighbour
    /// that is still there instead of jumping to the first row.
    // Crate-only: tests reach it through `App::refresh`, as the loop does.
    pub(crate) fn replace_data(&mut self, data: Snapshot) {
        let before = self.list_keys();
        let at = self
            .selected_key()
            .and_then(|k| before.iter().position(|&x| x == k));
        self.data = data;
        let Some(at) = at else { return };
        let now = self.list_keys();
        if now.contains(&before[at]) {
            return;
        }
        // Detail would go on with the neighbour under the gone order's
        // title bar; the list shows where the selection went.
        if self.detail_open {
            self.close_detail();
        }
        let next = before[at + 1..]
            .iter()
            .chain(before[..at].iter().rev())
            .find(|k| now.contains(k));
        if let Some(&k) = next {
            self.select(k);
        }
    }

    pub fn month_ids(&self) -> Vec<i64> {
        let Some(label) = &self.money_month else {
            return Vec::new();
        };
        let months = &self.data.money.by_month;
        months
            .iter()
            .find(|m| &m.label == label)
            .map(|m| m.order_ids.clone())
            .unwrap_or_default()
    }

    /// Delivered, unpaid orders of the Money view, longest waiting first.
    pub fn owed_ids(&self) -> Vec<i64> {
        self.data.money.owed.iter().map(|o| o.order_id).collect()
    }

    // The month drill-down's rows, then the outstanding table's: one list
    // for `↑` `↓`, as the two never share an order (paid or owed).
    pub fn money_ids(&self) -> Vec<i64> {
        let mut ids = self.month_ids();
        ids.extend(self.owed_ids());
        ids
    }

    /// The selected row of Money, drill-down or outstanding table.
    pub fn selected_money(&self) -> Option<i64> {
        let ids = self.money_ids();
        self.selected
            .filter(|id| ids.contains(id))
            .or(ids.first().copied())
    }

    // `←` `→` pick the month before or after the picked one; with none
    // picked, both start at the current month, the last bar.
    fn step_month(&mut self, delta: isize) {
        let months = &self.data.money.by_month;
        let Some(last) = months.len().checked_sub(1) else {
            return;
        };
        let at = self
            .money_month
            .as_ref()
            .and_then(|l| months.iter().position(|m| &m.label == l));
        let next = match at {
            Some(i) => (i as isize + delta).clamp(0, last as isize) as usize,
            None => last,
        };
        self.money_month = Some(months[next].label.clone());
    }

    /// Up/Down in the current list, clamped at both ends.
    fn move_selection(&mut self, delta: isize) {
        fn step<K: Copy + PartialEq>(ids: &[K], current: Option<K>, delta: isize) -> Option<K> {
            let at = current
                .and_then(|id| ids.iter().position(|&x| x == id))
                .unwrap_or(0) as isize;
            let last = ids.len().checked_sub(1)? as isize;
            ids.get((at + delta).clamp(0, last) as usize).copied()
        }
        match self.view {
            View::Orders => {
                let keys: Vec<EntryKey> = self.entries().iter().map(Entry::key).collect();
                let cur = self.selected_entry().map(|e| e.key());
                if let Some(k) = step(&keys, cur, delta) {
                    self.select(k);
                }
            }
            View::History => {
                let ids: Vec<i64> = self.order_list().iter().map(|r| r.order.id).collect();
                let cur = self.selected_order().map(|r| r.order.id);
                if let Some(id) = step(&ids, cur, delta) {
                    self.select(EntryKey::Order(id));
                }
            }
            View::Money => {
                let ids = self.money_ids();
                let cur = self.selected_money();
                if let Some(id) = step(&ids, cur, delta) {
                    self.select(EntryKey::Order(id));
                }
            }
        }
    }

    /// A bracketed paste: typed into the focused text field of a form
    /// (a multi-line field keeps the line breaks) or into the input box,
    /// with newlines as spaces so it can never submit anything. Dropped
    /// everywhere else, so pasted text cannot run action keys.
    pub fn handle_paste(&mut self, text: &str) {
        if self.dialog.is_some() {
            return;
        }
        if let Some(form) = &mut self.form {
            form.paste(text);
            return;
        }
        let clean: String = text
            .trim_end_matches(['\r', '\n'])
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if self.picker.is_some() {
            return;
        }
        match self.focus {
            Focus::Input(InputMode::Filter) => self.filter_mut().push_str(&clean),
            Focus::Input(InputMode::Command) => {
                self.command.push_str(&clean);
                self.menu_row = 0;
            }
            Focus::Panel(_) => {}
            Focus::List => {
                if let Some(s) = &mut self.settings {
                    s.paste(&clean);
                }
            }
        }
    }

    /// Route one key press. Precedence: dialog, docked form, theme picker,
    /// docked panel, input box, Settings, Detail, then the list's keys. A
    /// quit during an upload asks first.
    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        let out = self.route_key(key);
        self.hold_quit(out)
    }

    fn route_key(&mut self, key: KeyEvent) -> Outcome {
        if key.kind != KeyEventKind::Press {
            return Outcome::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Outcome::Quit;
        }
        if ctrl && key.code == KeyCode::Char('l') {
            return Outcome::Redraw;
        }
        if self.too_small.get() {
            return match key.code {
                KeyCode::Char('q') if key.modifiers.is_empty() => Outcome::Quit,
                _ => Outcome::None,
            };
        }
        if let Some(d) = &mut self.dialog {
            return match d.key(key) {
                Some(i) => self.choose(i),
                None => Outcome::None,
            };
        }
        if self.form.is_some() {
            return Outcome::Act(actions::form_key(self, key));
        }
        if let Some(p) = &mut self.picker {
            return match p.key(key) {
                PickCmd::None => Outcome::None,
                PickCmd::Close => {
                    self.picker = None;
                    Outcome::None
                }
                PickCmd::Keep(name) => {
                    let key = p.key;
                    self.picker = None;
                    Outcome::WriteSetting { key, raw: name }
                }
                PickCmd::Copy(name) => Outcome::CopyTheme(name),
                PickCmd::NotBuiltin(name) => {
                    self.result = Some(ResultLine::warning(format!(
                        "c copies a built-in; {name} is a theme file already"
                    )));
                    Outcome::None
                }
            };
        }
        // A panel taller than the dock scrolls on the arrow and page keys;
        // any other key closes it and does nothing else.
        if let Focus::Panel(_) = self.focus {
            let (hidden, visible) = self.shortcuts_fit.get();
            let step = match key.code {
                _ if hidden == 0 => None,
                KeyCode::Down => Some(1),
                KeyCode::Up => Some(-1),
                KeyCode::PageDown => Some(visible.max(1) as isize),
                KeyCode::PageUp => Some(-(visible.max(1) as isize)),
                _ => None,
            };
            if let Some(step) = step {
                let at = self.shortcuts_offset.min(hidden);
                self.shortcuts_offset = at.saturating_add_signed(step).min(hidden);
                return Outcome::None;
            }
            self.shortcuts_offset = 0;
            self.focus = Focus::List;
            return Outcome::None;
        }
        if let Focus::Input(mode) = self.focus {
            return self.input_key(mode, key);
        }
        // `M` everywhere but while typing (TUI-SPEC 8.2).
        let typing = self.settings.as_ref().is_some_and(|s| s.edit.is_some());
        if key.code == KeyCode::Char('M') && !typing && !ctrl {
            return Outcome::ToggleMouse;
        }
        if let Some(s) = &mut self.settings {
            return match s.key(key) {
                Cmd::None => Outcome::None,
                Cmd::Close => {
                    self.settings = None;
                    Outcome::None
                }
                Cmd::Quit => Outcome::Quit,
                Cmd::Help => {
                    self.focus = Focus::Panel(Panel::Shortcuts);
                    Outcome::None
                }
                Cmd::Pick(key) => Outcome::OpenPicker(key),
                Cmd::Refresh => Outcome::Refresh,
                Cmd::Write { key, raw } => Outcome::WriteSetting { key, raw },
            };
        }
        // Ctrl and Alt chords are not keys of this app (Ctrl+C is above).
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Outcome::Unhandled(key);
        }
        match key.code {
            KeyCode::Char(c @ '1'..='3') => {
                if let Some(v) = View::from_digit(c) {
                    self.switch(v);
                }
                Outcome::None
            }
            KeyCode::Tab => {
                self.switch(self.view.next());
                Outcome::None
            }
            KeyCode::BackTab => {
                self.switch(self.view.prev());
                Outcome::None
            }
            // Money, Detail and Settings have no list to filter.
            KeyCode::Char('f') if self.has_list() => {
                self.focus = Focus::Input(InputMode::Filter);
                Outcome::None
            }
            KeyCode::Char('/') => {
                self.command = "/".into();
                self.menu_row = 0;
                self.focus = Focus::Input(InputMode::Command);
                Outcome::None
            }
            KeyCode::Esc => {
                if self.detail_open {
                    self.close_detail();
                } else if self.view == View::Money && self.money_month.is_some() {
                    self.money_month = None;
                } else {
                    self.pin_selection();
                    self.filter_mut().clear();
                }
                Outcome::None
            }
            KeyCode::Enter if self.detail_open => self.detail_enter(),
            KeyCode::Up if self.detail_open => {
                let n = self.detail_items().len();
                self.detail.move_focus(-1, n);
                Outcome::None
            }
            KeyCode::Down if self.detail_open => {
                let n = self.detail_items().len();
                self.detail.move_focus(1, n);
                Outcome::None
            }
            KeyCode::PageUp | KeyCode::PageDown | KeyCode::Home | KeyCode::End
                if self.detail_open =>
            {
                self.detail.key(key.code);
                Outcome::None
            }
            // An order or a quote draft opens its Detail.
            KeyCode::Enter if self.view != View::Money => {
                if self.subject().order().is_some() || self.subject().draft().is_some() {
                    self.open_detail();
                }
                Outcome::None
            }
            // Money: the selected row's order, where it lives.
            KeyCode::Enter => {
                if let Some(id) = self.selected_money() {
                    self.jump(id);
                }
                Outcome::None
            }
            // Not in Detail: another month would move Detail to another
            // order (TUI-SPEC 3.2).
            KeyCode::Left if self.view == View::Money && !self.detail_open => {
                self.step_month(-1);
                Outcome::None
            }
            KeyCode::Right if self.view == View::Money && !self.detail_open => {
                self.step_month(1);
                Outcome::None
            }
            KeyCode::Up => {
                self.move_selection(-1);
                Outcome::None
            }
            KeyCode::Down => {
                self.move_selection(1);
                Outcome::None
            }
            KeyCode::Char(c) => match commands::by_key(c) {
                Some(cmd) => commands::invoke(self, cmd),
                None => Outcome::Unhandled(key),
            },
            _ => Outcome::Unhandled(key),
        }
    }

    // The input box has the focus: the text filters the list live (`f`) or
    // names a command (`/`). Up and Down move the list while filtering, so
    // a filtered row can be picked without leaving the box, and the menu
    // while naming a command.
    fn input_key(&mut self, mode: InputMode, key: KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let chord = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let command = mode == InputMode::Command;
        if !command {
            self.pin_selection();
        }
        let text = match mode {
            InputMode::Filter => &mut self.filters[self.view.index()],
            InputMode::Command => &mut self.command,
        };
        let before = text.len();
        match key.code {
            KeyCode::Esc => {
                text.clear();
                self.focus = Focus::List;
            }
            KeyCode::Enter => {
                self.focus = Focus::List;
                if command {
                    let typed = std::mem::take(&mut self.command);
                    return self.run_typed(&typed);
                }
            }
            KeyCode::Backspace => {
                text.pop();
                // Deleting the `/` leaves command mode, as Claude Code does.
                if command && text.is_empty() {
                    self.focus = Focus::List;
                }
            }
            // Readline habits: Ctrl+U clears, Ctrl+W drops a word.
            KeyCode::Char('u') if ctrl => text.clear(),
            KeyCode::Char('w') if ctrl => {
                let kept = text.trim_end().rfind(' ').map_or(0, |i| i + 1);
                text.truncate(kept);
            }
            // Other chords (Ctrl+H on some terminals, Alt+x) type nothing.
            KeyCode::Char(_) if chord => {}
            KeyCode::Char(c) => text.push(c),
            KeyCode::Tab if command => {
                if let Some(item) = self.menu_items().get(self.menu_row) {
                    self.command = format!("/{}", item.cmd.name);
                }
            }
            KeyCode::Up if command => self.menu_row = self.menu_row.saturating_sub(1),
            KeyCode::Down if command => {
                let last = self.menu_items().len().saturating_sub(1);
                self.menu_row = (self.menu_row + 1).min(last);
            }
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            _ => {}
        }
        if command && self.command.len() != before {
            self.menu_row = 0;
        }
        if command && self.focus == Focus::List {
            self.command.clear();
        }
        if !command {
            self.pin_selection();
        }
        Outcome::None
    }

    pub fn menu_query(&self) -> &str {
        self.command.trim_start_matches('/')
    }

    pub fn menu_items(&self) -> Vec<commands::Item> {
        commands::menu(self.menu_query(), self.subject())
    }

    // Enter runs the highlighted command of the menu, not only an exact
    // name, as Claude Code does.
    fn run_typed(&mut self, typed: &str) -> Outcome {
        let query = typed.trim().trim_start_matches('/');
        let items = commands::menu(query, self.subject());
        let at = self.menu_row.min(items.len().saturating_sub(1));
        self.menu_row = 0;
        let Some(item) = items.get(at) else {
            self.result = Some(ResultLine::refused(format!(
                "unknown command /{query} \u{b7} ? lists the keys"
            )));
            return Outcome::None;
        };
        commands::invoke(self, item.cmd)
    }

    /// A plain key press, as a hint button or a double-click sends it.
    fn press(&mut self, code: KeyCode) -> Outcome {
        self.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// Route one mouse event (TUI-SPEC 8.2) against what the last frame
    /// recorded in `hits`. `now` is the event time, passed in so that
    /// double-clicks can be tested. Moves, drags, releases and the other
    /// buttons do nothing. A quit during an upload asks first.
    pub fn handle_mouse(&mut self, ev: MouseEvent, now: Instant) -> Outcome {
        let out = self.route_mouse(ev, now);
        self.hold_quit(out)
    }

    fn route_mouse(&mut self, ev: MouseEvent, now: Instant) -> Outcome {
        if self.too_small.get() {
            return Outcome::None;
        }
        let map = self.hits.map();
        let (x, y) = (ev.column, ev.row);
        match ev.kind {
            MouseEventKind::ScrollUp => self.wheel(map.pane_at(x, y), -1),
            MouseEventKind::ScrollDown => self.wheel(map.pane_at(x, y), 1),
            MouseEventKind::Down(MouseButton::Left) => {
                if map.outside_modal(x, y) {
                    // Outside the dock's open panel: exactly what Esc does
                    // there.
                    self.last_click = None;
                    return self.press(KeyCode::Esc);
                }
                let Some(target) = map.target_at(x, y).cloned() else {
                    self.last_click = None;
                    return Outcome::None;
                };
                let double = mouse::is_double(self.last_click.as_ref(), &target, now);
                // The second click of a double-click does not start another.
                self.last_click = (!double).then(|| Click {
                    at: now,
                    target: target.clone(),
                });
                self.click(target, double)
            }
            _ => Outcome::None,
        }
    }

    fn click(&mut self, target: Target, double: bool) -> Outcome {
        match target {
            // A hint is a button, not a toggle to click twice: the second
            // click of a double-click does nothing.
            Target::Key(_) if double => {}
            Target::Key(key) => {
                let settings_typing = self.settings.as_ref().is_some_and(|s| s.edit.is_some());
                if settings_typing && key.code == KeyCode::Char('?') {
                    // `?` is text while typing (12.5); its button opens the
                    // shortcuts.
                    self.focus = Focus::Panel(Panel::Shortcuts);
                    return Outcome::None;
                }
                // The input box would type the key as text; the status line
                // buttons act as their keys (TUI-SPEC 9), so leave the box
                // as Enter does without running a half-typed command. A
                // dialog, a form or the picker takes the key first.
                let to_input =
                    self.dialog.is_none() && self.form.is_none() && self.picker.is_none();
                if to_input && matches!(self.focus, Focus::Input(_)) {
                    if self.focus == Focus::Input(InputMode::Command) {
                        self.command.clear();
                    }
                    self.focus = Focus::List;
                }
                return self.handle_key(key);
            }
            // To filter where the view has a list, to type a command
            // elsewhere (TUI-SPEC 9).
            Target::Input => {
                self.focus = if self.has_list() {
                    Focus::Input(InputMode::Filter)
                } else {
                    self.command = "/".into();
                    self.menu_row = 0;
                    Focus::Input(InputMode::Command)
                };
            }
            Target::Order(id) => {
                if self.selected != Some(id) || self.selected_draft.is_some() {
                    self.select(EntryKey::Order(id));
                }
                if double {
                    self.open_detail();
                }
            }
            Target::Draft(id) => {
                self.select(EntryKey::Draft(id));
                if double {
                    self.open_detail();
                }
            }
            // A click focuses the item; a double-click acts as Enter on it.
            Target::DetailItem(i) => {
                self.detail.focus = i;
                self.detail.follow = true;
                if double {
                    return self.detail_enter();
                }
            }
            Target::View(view) => self.switch(view),
            // A double-click would pick the month and drop it again.
            Target::Month(_) if double => {}
            Target::Month(i) => {
                let label = self.data.money.by_month.get(i).map(|m| m.label.clone());
                self.money_month = if self.money_month == label {
                    None
                } else {
                    label
                };
            }
            Target::Link(url) => return Outcome::Act(Effect::Copy(url)),
            Target::Setting(i) => {
                if let Some(s) = &mut self.settings {
                    if s.cursor != i {
                        if s.edit.is_some() {
                            // Leaving a row being typed cancels, as Esc.
                            s.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                        }
                        s.move_to(i);
                    }
                }
                if double {
                    return self.press(KeyCode::Enter);
                }
            }
            Target::Theme(i) => {
                if let Some(p) = &mut self.picker {
                    if p.rows.get(i).is_some_and(|r| r.theme.is_some()) {
                        p.cursor = i;
                    }
                }
                if double {
                    return self.press(KeyCode::Enter);
                }
            }
            Target::Field(i) => {
                let Some(form) = &self.form else {
                    return Outcome::None;
                };
                if form.focus != i {
                    actions::focus_field(self, i);
                    return Outcome::None;
                }
                // A click on the focused field works it: a toggle flips, a
                // select moves on. A text field keeps its cursor.
                let works = form.fields.get(i).is_some_and(|f| {
                    matches!(
                        f.kind,
                        crate::form::FieldKind::Toggle(_) | crate::form::FieldKind::Select { .. }
                    )
                });
                if works {
                    return self.press(KeyCode::Char(' '));
                }
            }
            // The first click already chose; the second must not choose
            // in whatever dialog the first one opened.
            Target::Choice(_) | Target::Command(_) if double => {}
            Target::Choice(i) => return self.choose(i),
            Target::Command(name) => {
                self.command.clear();
                self.focus = Focus::List;
                self.menu_row = 0;
                if let Some(cmd) = commands::by_name(name) {
                    return commands::invoke(self, cmd);
                }
            }
        }
        Outcome::None
    }

    /// The wheel over `pane`: lists move their selection (a list has no
    /// scroll of its own; its window follows the selection), bodies scroll.
    fn wheel(&mut self, pane: Option<Pane>, delta: isize) -> Outcome {
        let code = if delta < 0 {
            KeyCode::Up
        } else {
            KeyCode::Down
        };
        let rows = delta * mouse::WHEEL_ROWS as isize;
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        match pane {
            Some(Pane::List) => self.move_selection(delta),
            Some(Pane::Detail) => self.detail.scroll(rows),
            Some(Pane::Settings) => {
                if let Some(s) = self.settings.as_mut().filter(|s| s.edit.is_none()) {
                    s.key(key);
                }
            }
            Some(Pane::Picker) => {
                if let Some(p) = &mut self.picker {
                    p.key(key);
                }
            }
            Some(Pane::Menu) => {
                let last = self.menu_items().len().saturating_sub(1);
                self.menu_row = self.menu_row.saturating_add_signed(delta).min(last);
            }
            // The panel clamps the offset to what is hidden as it draws.
            Some(Pane::Shortcuts) => {
                self.shortcuts_offset = self.shortcuts_offset.saturating_add_signed(delta);
            }
            None => {}
        }
        Outcome::None
    }

    /// Show order `id` where it lives: Orders, or History once it is closed
    /// (`Enter` on a Money row). A filter that would hide it is cleared.
    fn jump(&mut self, id: i64) {
        let open = self.data.active_orders().iter().any(|r| r.order.id == id);
        self.switch(if open { View::Orders } else { View::History });
        if !self.order_list().iter().any(|r| r.order.id == id) {
            self.filter_mut().clear();
        }
        self.select(EntryKey::Order(id));
    }
}

/// The running dashboard: the one database handle plus the UI state.
pub struct App {
    pub ctx: Ctx,
    pub ui: UiState,
    pub theme: Theme,
    /// Every available theme and the files that failed to load, as read
    /// from the themes directory (reloaded when a file changes).
    pub catalog: Catalog,
    /// How this terminal draws colour; applied to every theme.
    pub mode: ColorMode,
    // Dark when the terminal did not answer: TUI-SPEC section 7, no reply
    // means dark.
    pub appearance: Appearance,
    /// The running `[tui]` settings: config, flags and env at start, then
    /// every change accepted in Settings.
    pub running: Tui,
    pub icons: Icons,
    /// `None` when `refresh_seconds` is 0.
    pub refresh_every: Option<Duration>,
    /// When the refresh timer fires next; `None` while it is off.
    pub next_tick: Option<Instant>,
    /// Theme file modification times at the last check (hot reload).
    stamps: Stamps,
    clipboard: Clipboard,
    // The running upload's thread and channel; `ui.upload` is what it
    // shows.
    worker: Option<upload::Worker>,
    /// JOB.md parses kept between refreshes.
    jobs: JobCache,
    calendar: Calendar,
    late_reply: terminal::LateReply,
}

/// How long to wait for input when the refresh timer is off.
const IDLE_POLL: Duration = Duration::from_secs(60);

/// Most queued events handled before a redraw.
const EVENT_BATCH: usize = 256;

/// What one input event left to do.
enum Handled {
    Quit,
    Redraw,
    Nothing,
}

impl App {
    /// `theme` is the one picked from `catalog` for `settings` and
    /// `appearance` (`crate::theme_name`), already drawn in `mode`.
    pub fn new(
        ctx: Ctx,
        settings: &Tui,
        theme: Theme,
        catalog: Catalog,
        mode: ColorMode,
        appearance: Appearance,
        calendar: Calendar,
    ) -> Self {
        let stamps = Stamps::scan(&ctx.paths.themes_dir());
        let ui = UiState {
            theme_auto: settings.theme == THEME_AUTO,
            mouse_on: settings.mouse,
            ..UiState::default()
        };
        let mut app = Self {
            ctx,
            ui,
            theme,
            catalog,
            mode,
            appearance,
            running: settings.clone(),
            icons: Icons::new(settings.icons),
            refresh_every: None,
            next_tick: None,
            stamps,
            clipboard: Clipboard::default(),
            worker: None,
            jobs: JobCache::default(),
            calendar,
            late_reply: terminal::LateReply::default(),
        };
        app.set_refresh(settings.refresh_seconds);
        app
    }

    /// Start (or stop, at 0) the refresh timer. An absurd interval
    /// (`--refresh` of centuries) means no timer rather than an overflow.
    fn set_refresh(&mut self, seconds: u64) {
        self.refresh_every = (seconds > 0).then(|| Duration::from_secs(seconds));
        self.next_tick = self
            .refresh_every
            .and_then(|d| Instant::now().checked_add(d));
    }

    /// The running config as Settings compares it with the file.
    fn running_config(&self) -> Config {
        Config {
            general: self.ctx.config.general.clone(),
            tui: self.running.clone(),
            ..Config::default()
        }
    }

    /// Mouse capture on or off for the running dashboard. A terminal that
    /// refuses is reported on the message row.
    // Whether the terminal took it; a failure is already on the result line.
    pub fn set_mouse(&mut self, on: bool) -> bool {
        self.running.mouse = on;
        self.ui.last_click = None;
        // `M` writes nothing: the Settings row shows `this session no`.
        let running = self.running_config();
        if let Some(s) = &mut self.ui.settings {
            s.update_session(&running);
        }
        self.ui.mouse_on = on;
        match terminal::set_mouse(on) {
            Ok(()) => true,
            Err(e) => {
                self.ui.result = Some(ResultLine::refused(format!("mouse: {e}")));
                false
            }
        }
    }

    /// `,`: read config.toml and open the overlay.
    pub fn open_settings(&mut self) {
        let path = self.ctx.paths.config_file.clone();
        let file = settings::file_config(&path);
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        self.ui.settings = Some(Settings::new(
            file,
            &self.running_config(),
            &path,
            home.as_deref(),
        ));
    }

    /// The theme picker over the current catalog, writing `key`; `None`
    /// is `T`, which writes the key the theme on screen comes from: under
    /// `auto` the slot of the terminal's appearance, else `tui.theme`
    /// (TUI-SPEC section 7). The cursor starts on that key's theme. A key
    /// that takes `auto` lists it first, previewing the theme `auto` shows
    /// on this terminal.
    pub fn open_picker(&mut self, key: Option<&'static str>) {
        let in_use = crate::theme_key(&self.running, self.appearance);
        let key = key.unwrap_or(in_use);
        let auto = self.auto_theme(key);
        if key == in_use {
            let p = Picker::new(
                &self.catalog,
                &self.theme.name,
                key,
                self.mode,
                auto.as_ref(),
            );
            self.ui.picker = Some(p.with_in_use(&self.theme));
            return;
        }
        let current = settings::raw_value(&self.running_config(), key);
        self.ui.picker = Some(Picker::new(
            &self.catalog,
            &current,
            key,
            self.mode,
            auto.as_ref(),
        ));
    }

    fn auto_theme(&self, key: &str) -> Option<Theme> {
        let takes_auto =
            schema::entry(key).is_some_and(|e| e.kind == Kind::Select(SelectSource::ThemeOrAuto));
        if !takes_auto {
            return None;
        }
        let auto = Tui {
            theme: THEME_AUTO.to_string(),
            ..self.running.clone()
        };
        Some(
            self.catalog
                .pick(crate::theme_name(&auto, self.appearance))
                .0,
        )
    }

    /// One settings change: gig-core validates and writes it in place; a
    /// refusal goes under the row (or to the message row when Settings is
    /// closed) and nothing changes. An accepted value takes effect at once,
    /// over any flag or `GIG_*` variable that set it at start.
    pub fn write_setting(&mut self, key: &'static str, raw: &str) {
        let file = match Config::set_in_file(&self.ctx.paths.config_file, key, raw) {
            Ok(cfg) => cfg,
            Err(e) => {
                let msg = settings::describe(&e, &self.ctx.paths.config_file);
                match &mut self.ui.settings {
                    Some(s) if Settings::index(key).is_some() => s.refused(key, msg),
                    _ => self.ui.result = Some(ResultLine::refused(msg)),
                }
                return;
            }
        };
        let mut warning = None;
        match key {
            "tui.theme" | "tui.theme_dark" | "tui.theme_light" => {
                let (running, written) = match key {
                    "tui.theme" => (&mut self.running.theme, &file.tui.theme),
                    "tui.theme_dark" => (&mut self.running.theme_dark, &file.tui.theme_dark),
                    _ => (&mut self.running.theme_light, &file.tui.theme_light),
                };
                running.clone_from(written);
                self.ui.theme_auto = self.running.theme == THEME_AUTO;
                let name = crate::theme_name(&self.running, self.appearance);
                if name != self.theme.name {
                    let (theme, w) = self.catalog.pick(name);
                    self.theme = theme.for_mode(self.mode);
                    warning = w;
                }
            }
            "tui.icons" => {
                self.running.icons = file.tui.icons;
                self.icons = Icons::new(file.tui.icons);
            }
            "tui.refresh_seconds" => {
                self.running.refresh_seconds = file.tui.refresh_seconds;
                self.set_refresh(file.tui.refresh_seconds);
            }
            "tui.mouse" => {
                self.set_mouse(file.tui.mouse);
            }
            _ => {
                // `general.*`: the services read ctx.config, so new orders
                // pick the value up at once.
                if let Err(e) = self.ctx.config.set(key, raw) {
                    warning = Some(e.to_string());
                }
            }
        }
        let running = self.running_config();
        if let Some(s) = &mut self.ui.settings {
            s.accepted(key);
            s.update(&file, &running);
        }
        let shown = settings::raw_value(&file, key);
        self.ui.result = Some(match warning {
            Some(w) => ResultLine::warning(w),
            None => ResultLine::done(format!("saved {key} = {shown}")),
        });
    }

    /// `c` in the picker: write `<themes_dir>/<name>-copy.toml` (an existing
    /// copy is kept) and return it for `$EDITOR`. A failure is shown and
    /// gives `None`.
    pub fn copy_theme(&mut self, name: &str) -> Option<std::path::PathBuf> {
        match crate::themes::copy_builtin(&self.ctx.paths.themes_dir(), name) {
            Ok((path, _)) => Some(path),
            Err(e) => {
                self.ui.result = Some(ResultLine::refused(format!("theme copy: {e}")));
                None
            }
        }
    }

    /// After `$EDITOR` closed on a copied theme: reload the catalog and put
    /// the picker's cursor on the copy, previewing it.
    pub fn after_theme_edit(&mut self, path: &std::path::Path) {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.reload_themes();
        if let Some(p) = &self.ui.picker {
            let auto = self.auto_theme(p.key);
            self.ui.picker = Some(p.rebuilt(&self.catalog, &name, self.mode, auto.as_ref()));
        }
        if let Some(b) = self.catalog.broken.iter().find(|b| b.name == name) {
            self.ui.result = Some(ResultLine::warning(b.reason()));
        } else {
            self.ui.result = Some(ResultLine::done(format!(
                "theme {name} \u{b7} enter keeps it"
            )));
        }
    }

    /// The refresh tick: new data, then hot reload of theme files.
    pub fn tick(&mut self) {
        self.refresh();
        self.check_themes();
    }

    /// Hot reload (TUI-SPEC 8.1): when a file in the themes directory was
    /// added, removed or rewritten since the last check, reload the catalog;
    /// a changed current theme applies at once, a current file that broke
    /// keeps the colours loaded before and says why.
    pub fn check_themes(&mut self) {
        let stamps = Stamps::scan(&self.ctx.paths.themes_dir());
        if stamps == self.stamps {
            return;
        }
        self.stamps = stamps;
        let name = self.theme.name.to_string();
        let was_file = self.catalog.user.contains(&name);
        self.reload_themes();
        if !self.catalog.user.contains(&name) {
            if let Some(b) = self.catalog.broken.iter().find(|b| b.name == name) {
                self.ui.result = Some(ResultLine::warning(format!(
                    "{}, keeping the colours loaded before",
                    b.reason()
                )));
            } else if was_file {
                // The file in use was deleted: a built-in of that name
                // takes over, else the colours stay until the next start.
                self.ui.result = Some(match Theme::builtin(&name) {
                    Some(t) => {
                        self.theme = t.for_mode(self.mode);
                        ResultLine::warning(format!(
                            "theme {name} file removed, using the built-in"
                        ))
                    }
                    None => ResultLine::warning(format!(
                        "theme {name} file removed, keeping the colours loaded before"
                    )),
                });
            }
            self.rebuild_picker();
            return;
        }
        self.rebuild_picker();
        if let Some(t) = self.catalog.get(&name) {
            let t = t.for_mode(self.mode);
            if t != self.theme {
                self.theme = t;
                let note = match self.theme.contrast_failure() {
                    Some(f) => ResultLine::warning(format!("theme {name} reloaded: {f}")),
                    None => ResultLine::done(format!("theme {name} reloaded")),
                };
                self.ui.result = Some(note);
            }
        }
    }

    /// The open picker over the reloaded catalogue, its cursor kept.
    fn rebuild_picker(&mut self) {
        if let Some(p) = &self.ui.picker {
            let at = p.highlighted().unwrap_or_default().to_string();
            let auto = self.auto_theme(p.key);
            let p = p.rebuilt(&self.catalog, &at, self.mode, auto.as_ref());
            self.ui.picker = Some(if p.current == self.theme.name {
                p.with_in_use(&self.theme)
            } else {
                p
            });
        }
    }

    fn reload_themes(&mut self) {
        let dir = self.ctx.paths.themes_dir();
        self.stamps = Stamps::scan(&dir);
        self.catalog = Catalog::load(&dir);
    }

    /// Reload the snapshot. Errors land in the activity line; nothing is
    /// retried.
    pub fn refresh(&mut self) {
        match Snapshot::load(&self.ctx, &self.calendar, &mut self.jobs) {
            Ok(data) => {
                self.ui.replace_data(data);
                self.ui.error = None;
                self.ui.refreshed_at = Some(Instant::now());
            }
            Err(e) => self.ui.error = Some(format!("{}: {e}", e.code())),
        }
    }

    pub fn run_loop(&mut self, term: &mut Term) -> Result<()> {
        let mut redraw = true;
        loop {
            if redraw {
                self.draw(term)?;
            }
            redraw = true;

            if let Some(r) = &mut self.ui.result {
                r.shown(Instant::now());
            }
            let result_until = self.ui.result.as_ref().and_then(|r| r.until);
            let status = self
                .ui
                .refreshed_at
                .map(|r| crate::dock::next_status_change(r, Instant::now()));
            // crossterm's poll has no waker for another thread, so while an
            // upload runs the loop wakes at each spinner frame and takes
            // the worker's messages then.
            let spinner = self
                .ui
                .upload
                .as_ref()
                .map(|u| crate::dock::next_spinner_frame(u.since, Instant::now()));
            let wake = [self.next_tick, result_until, status, spinner]
                .into_iter()
                .flatten()
                .min();
            let timeout = match wake {
                Some(t) => t.saturating_duration_since(Instant::now()),
                None => IDLE_POLL,
            };
            if event::poll(timeout)? {
                // Everything already queued is handled before the next
                // draw, so a burst of wheel notches or keys costs one frame,
                // not one frame each. A click ends the batch: the next one
                // must hit-test against the frame that click produced.
                let mut any = false;
                for _ in 0..EVENT_BATCH {
                    let ev = event::read()?;
                    let click = matches!(
                        ev,
                        Event::Mouse(MouseEvent {
                            kind: MouseEventKind::Down(_),
                            ..
                        })
                    );
                    match self.event(ev, term)? {
                        Handled::Quit => return Ok(()),
                        Handled::Redraw => any = true,
                        Handled::Nothing => {}
                    }
                    if click || !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
                // The spinner turns whatever the events were.
                redraw = any || self.ui.upload.is_some();
                // Bytes crossterm left unread in the tty would wait for the
                // next key; make it read them now.
                terminal::nudge();
            }
            if let Some(clip) = self.poll_upload() {
                self.copy(clip);
            }
            if self
                .ui
                .result
                .as_ref()
                .is_some_and(|r| r.expired(Instant::now()))
            {
                self.ui.result = None;
                redraw = true;
            }
            if let (Some(t), Some(every)) = (self.next_tick, self.refresh_every) {
                if Instant::now() >= t {
                    self.tick();
                    self.next_tick = Instant::now().checked_add(every);
                    redraw = true;
                }
            }
        }
    }

    /// One input event. Pointer motion arrives often and changes nothing, so
    /// it asks for no redraw; resize and other events just redraw.
    fn event(&mut self, ev: Event, term: &mut Term) -> Result<Handled> {
        let outcome = match ev {
            Event::Key(key) if self.late_reply.swallow(&key, Instant::now()) => {
                return Ok(Handled::Nothing)
            }
            Event::Key(key) => self.ui.handle_key(key),
            Event::Paste(text) => {
                self.ui.handle_paste(&text);
                Outcome::None
            }
            Event::Mouse(m)
                if !matches!(
                    m.kind,
                    MouseEventKind::Down(MouseButton::Left)
                        | MouseEventKind::ScrollUp
                        | MouseEventKind::ScrollDown
                ) =>
            {
                return Ok(Handled::Nothing);
            }
            Event::Mouse(m) => self.ui.handle_mouse(m, Instant::now()),
            _ => Outcome::None,
        };
        Ok(if self.outcome(outcome, term)? {
            Handled::Quit
        } else {
            Handled::Redraw
        })
    }

    /// Carry out the outcomes that need no terminal (settings, the theme
    /// picker, refresh); the others are handed back.
    pub fn settle(&mut self, outcome: Outcome) -> Option<Needs> {
        match outcome {
            Outcome::Refresh => {
                self.refresh();
                self.check_themes();
                None
            }
            Outcome::OpenSettings => {
                self.open_settings();
                None
            }
            Outcome::OpenPicker(key) => {
                self.open_picker(key);
                None
            }
            Outcome::WriteSetting { key, raw } => {
                self.write_setting(key, &raw);
                None
            }
            Outcome::ToggleMouse => {
                let on = !self.running.mouse;
                if self.set_mouse(on) {
                    self.ui.result = Some(ResultLine::done(if on {
                        "mouse on"
                    } else {
                        "mouse off, the terminal selects text; M turns it on"
                    }));
                }
                None
            }
            Outcome::Act(effect) => self.apply(effect),
            Outcome::CopyTheme(name) => self.copy_theme(&name).map(Needs::EditTheme),
            Outcome::Quit | Outcome::QuitAnyway => Some(Needs::Quit),
            Outcome::Redraw => Some(Needs::Redraw),
            Outcome::None | Outcome::Unhandled(_) => None,
        }
    }

    /// Carry out what a key asked for; true means quit.
    fn outcome(&mut self, outcome: Outcome, term: &mut Term) -> Result<bool> {
        // `r` asks the terminal again (TUI-SPEC section 7); crossterm is
        // between reads here, so the reply cannot reach it as keys.
        if outcome == Outcome::Refresh {
            self.redetect();
        }
        // Slow calls first draw a spinner in the activity line, and keys
        // typed while the UI thread was blocked are dropped so they cannot
        // act on what the call opens.
        let busy = match &outcome {
            Outcome::Act(Effect::Call(action)) => action.busy_text(),
            _ => None,
        };
        if let Some(text) = busy {
            self.ui.busy = Some(Busy {
                text: text.into(),
                since: Instant::now(),
            });
            self.draw(term)?;
        }
        let needs = self.settle(outcome);
        if busy.is_some() {
            self.ui.busy = None;
            while event::poll(Duration::ZERO)? {
                event::read()?;
            }
        }
        match needs {
            Some(needs) => self.carry_out(needs, term),
            None => Ok(false),
        }
    }

    /// Carry out an action effect. gig-core calls end with a refresh whether
    /// they succeeded or were refused (spec section 4).
    fn apply(&mut self, effect: Effect) -> Option<Needs> {
        match effect {
            Effect::None => None,
            Effect::Refresh => {
                self.refresh();
                None
            }
            Effect::Call(action) => {
                actions::perform(&self.ctx, &mut self.ui, &action);
                self.refresh();
                None
            }
            Effect::EditField(index) => Some(Needs::EditField(index)),
            Effect::EditFile(path) => Some(Needs::EditFile(path)),
            Effect::Copy(link) => Some(Needs::Copy(Clip::Link(link))),
            Effect::Upload(job) => Some(Needs::Upload(job)),
        }
    }

    fn carry_out(&mut self, needs: Needs, term: &mut Term) -> Result<bool> {
        match needs {
            Needs::Quit => return Ok(true),
            Needs::Redraw => terminal::full_clear(term)?,
            Needs::EditField(index) => {
                let initial = actions::field_text(&self.ui, index);
                // A failed editor (`:cq`) leaves the field as it was and
                // keeps the half-filled form; an editor that cannot be
                // started is reported in the activity line, the form stays.
                // The terminal may have switched to light or dark meanwhile:
                // `suspend` asks it again.
                match self.suspend(term, || crate::editor::edit_text(&initial))? {
                    Ok(text) => actions::set_edited_field(&mut self.ui, index, &text),
                    Err(e) if crate::editor::is_exit_failure(&e) => {}
                    Err(e) => self.editor_failed(e),
                }
            }
            Needs::EditFile(path) => {
                if let Err(e) = self.suspend(term, || crate::editor::edit_file(&path))? {
                    self.editor_failed(e);
                }
                self.refresh();
            }
            Needs::EditTheme(path) => {
                match self.suspend(term, || crate::editor::edit_file(&path))? {
                    Ok(()) => {}
                    Err(e) if crate::editor::is_exit_failure(&e) => {}
                    Err(e) => self.editor_failed(e),
                }
                self.after_theme_edit(&path);
            }
            Needs::Copy(clip) => self.copy(clip),
            Needs::Upload(job) => self.upload(job),
        }
        Ok(false)
    }

    /// Confirmed `u` or `U`: build the uploader the dialog chose (a
    /// secrets or config error is shown verbatim at once) and start the
    /// upload on the worker thread.
    pub fn upload(&mut self, job: UploadJob) {
        match uploader_by_name(&self.ctx.config, &self.ctx.paths, &job.uploader) {
            Ok(uploader) => self.start_upload(job, uploader),
            Err(e) => self.ui.result = Some(ResultLine::refusal(&e)),
        }
    }

    // Public so tests can hand in an uploader they hold back.
    pub fn start_upload(&mut self, job: UploadJob, uploader: Box<dyn Uploader>) {
        if let Some(running) = &self.ui.upload {
            self.ui.result = Some(upload::refuse_second(running));
            return;
        }
        let worker = upload::spawn(
            self.ctx.paths.clone(),
            self.ctx.config.clone(),
            job.clone(),
            uploader,
        );
        match worker {
            Ok(w) => {
                self.worker = Some(w);
                self.ui.upload = Some(upload::Running::new(job, Instant::now()));
            }
            Err(e) => self.ui.result = Some(ResultLine::refusal(&e)),
        }
    }

    // A finished upload's link comes back for the clipboard, which only
    // the loop holds.
    pub fn poll_upload(&mut self) -> Option<Clip> {
        let worker = self.worker.as_ref()?;
        let job = worker.job.clone();
        let mut clip = None;
        for msg in worker.drain() {
            match msg {
                upload::Msg::Progress { sent, total } => {
                    if let Some(r) = &mut self.ui.upload {
                        r.sent = sent;
                        r.total = total;
                    }
                }
                upload::Msg::Done(result) => clip = self.finish_upload(&job, result),
            }
        }
        clip
    }

    fn finish_upload(&mut self, job: &UploadJob, result: Result<upload::Uploaded>) -> Option<Clip> {
        self.worker = None;
        self.ui.end_upload();
        let clip = match result {
            // Its line says whether the link reached the clipboard.
            Ok(done) if done.link.is_some() => Some(Clip::Upload(job.clone(), done)),
            Ok(done) => {
                self.ui.result = Some(upload::result_line(job, &done, None));
                None
            }
            Err(e) => {
                self.ui.result = Some(ResultLine::refusal(&e));
                None
            }
        };
        self.refresh();
        clip
    }

    fn draw(&self, term: &mut Term) -> Result<()> {
        self.draw_on(term)?;
        Ok(())
    }

    /// Draw one frame on any backend (the tests use `TestBackend`); this
    /// also records the mouse regions of the frame.
    pub fn draw_on<B: ratatui::backend::Backend>(
        &self,
        term: &mut ratatui::Terminal<B>,
    ) -> std::result::Result<(), B::Error> {
        term.draw(|frame| {
            let cx = ui::RenderCx {
                state: &self.ui,
                theme: &self.theme,
                icons: &self.icons,
                now: Instant::now(),
            };
            ui::draw(frame, &cx);
        })?;
        Ok(())
    }

    fn editor_failed(&mut self, e: std::io::Error) {
        self.ui.result = Some(ResultLine::refused(format!(
            "editor {}: {e}",
            crate::editor::command().join(" ")
        )));
    }

    // Every way back from `$EDITOR` asks the terminal for its background
    // again: the system may have switched to dark or light meanwhile.
    fn suspend<T>(&mut self, term: &mut Term, f: impl FnOnce() -> T) -> Result<T> {
        let out = terminal::suspend_while(term, f)?;
        self.redetect();
        Ok(out)
    }

    // No reply keeps what the dashboard has: only the start falls back to
    // dark (TUI-SPEC section 7).
    fn redetect(&mut self) {
        if let Some(a) = terminal::background() {
            self.set_appearance(a);
        }
    }

    // Kept for a pinned theme too: choosing auto later must take the slot
    // of the real background at once (TUI-SPEC section 7).
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
        let name = crate::theme_name(&self.running, appearance);
        if name == self.theme.name {
            return;
        }
        let (theme, warning) = self.catalog.pick(name);
        self.theme = theme.for_mode(self.mode);
        if let Some(w) = warning {
            self.ui.result = Some(ResultLine::warning(w));
        }
    }

    /// `y` and finished uploads: the link to the clipboard, else to the
    /// terminal's through OSC 52 on the screen's own output.
    fn copy(&mut self, clip: Clip) {
        let how = self.clipboard.copy(clip.link(), &mut std::io::stdout());
        self.copied(clip, how);
    }

    // Public so tests can stand in for the clipboard.
    pub fn copied(&mut self, clip: Clip, how: std::io::Result<Copied>) {
        self.ui.result = Some(match clip {
            Clip::Link(link) => match how {
                Ok(how) => ResultLine::done(how.words()).with_link(link),
                Err(_) => ResultLine::refused("not copied").with_link(link),
            },
            Clip::Upload(job, done) => upload::result_line(&job, &done, Some(how)),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock::{Focus, InputMode, Panel};

    fn press(state: &mut UiState, code: KeyCode) -> Outcome {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn digits_and_tab_switch_views() {
        let mut s = UiState::default();
        assert_eq!(s.view, View::Orders);
        press(&mut s, KeyCode::Char('2'));
        assert_eq!(s.view, View::Money);
        press(&mut s, KeyCode::Tab);
        assert_eq!(s.view, View::History);
        press(&mut s, KeyCode::Tab);
        assert_eq!(s.view, View::Orders);
        press(&mut s, KeyCode::BackTab);
        assert_eq!(s.view, View::History);
        press(&mut s, KeyCode::Char('1'));
        assert_eq!(s.view, View::Orders);
        // Three views: no Drafts view, so `4` is no key.
        assert_eq!(View::from_digit('3'), Some(View::History));
        assert_eq!(View::from_digit('4'), None);
        assert_eq!(View::from_digit('0'), None);
    }

    #[test]
    fn quit_refresh_and_shortcuts() {
        let mut s = UiState::default();
        assert_eq!(press(&mut s, KeyCode::Char('q')), Outcome::Quit);
        assert_eq!(press(&mut s, KeyCode::Char('r')), Outcome::Refresh);
        press(&mut s, KeyCode::Char('?'));
        assert_eq!(s.focus, Focus::Panel(Panel::Shortcuts));
        // Any key closes the panel and does nothing else.
        assert_eq!(press(&mut s, KeyCode::Char('2')), Outcome::None);
        assert_eq!(s.focus, Focus::List);
        assert_eq!(s.view, View::Orders);
        press(&mut s, KeyCode::Char('?'));
        assert_eq!(press(&mut s, KeyCode::Char('q')), Outcome::None);
        assert_eq!(s.focus, Focus::List);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        press(&mut s, KeyCode::Char('?'));
        assert_eq!(s.handle_key(ctrl_c), Outcome::Quit);
    }

    #[test]
    fn f_filters_live_enter_keeps_and_esc_clears() {
        let mut s = with_orders();
        let all = s.order_list().len();
        press(&mut s, KeyCode::Char('f'));
        assert_eq!(s.focus, Focus::Input(InputMode::Filter));
        for c in "q1x".chars() {
            // Typed into the filter, not treated as quit or view keys.
            assert_eq!(press(&mut s, KeyCode::Char(c)), Outcome::None);
        }
        press(&mut s, KeyCode::Backspace);
        assert_eq!(s.filter(), "q1");
        assert_eq!(s.order_list().len(), 0, "filtered as typed");
        press(&mut s, KeyCode::Backspace);
        press(&mut s, KeyCode::Backspace);
        press(&mut s, KeyCode::Char('o'));
        press(&mut s, KeyCode::Char('7'));
        assert_eq!(s.order_list().len(), 1);
        // Up and Down still move the list while typing.
        press(&mut s, KeyCode::Down);
        assert_eq!(s.focus, Focus::Input(InputMode::Filter));
        press(&mut s, KeyCode::Enter);
        assert_eq!(s.focus, Focus::List);
        assert_eq!(s.filter(), "o7");
        assert_eq!(s.view, View::Orders);
        // Filters are per view.
        press(&mut s, KeyCode::Char('3'));
        assert_eq!(s.filter(), "");
        press(&mut s, KeyCode::Char('1'));
        assert_eq!(s.filter(), "o7");
        // Esc with the list focused clears it; so does Esc while typing.
        press(&mut s, KeyCode::Esc);
        assert_eq!(s.filter(), "");
        assert_eq!(s.order_list().len(), all);
        press(&mut s, KeyCode::Char('f'));
        press(&mut s, KeyCode::Char('x'));
        press(&mut s, KeyCode::Esc);
        assert_eq!((s.filter(), s.focus), ("", Focus::List));
        // Money has no list: `f` does nothing there.
        press(&mut s, KeyCode::Char('2'));
        press(&mut s, KeyCode::Char('f'));
        assert_eq!(s.focus, Focus::List);
    }

    fn typed(s: &mut UiState, text: &str) -> Outcome {
        let mut out = Outcome::None;
        for c in text.chars() {
            out = press(s, KeyCode::Char(c));
        }
        out
    }

    #[test]
    fn slash_opens_the_menu_and_enter_runs_the_highlighted_command() {
        let mut s = with_orders();
        press(&mut s, KeyCode::Char('/'));
        assert_eq!(s.focus, Focus::Input(InputMode::Command));
        assert_eq!(s.command, "/");
        assert_eq!(s.menu_items().len(), commands::ALL.len());
        typed(&mut s, "theme");
        assert_eq!(s.command, "/theme");
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::OpenPicker(None));
        assert_eq!((s.focus, s.command.as_str()), (Focus::List, ""));
        // A command acts on the selected order as its key does: o7 is
        // delivered, `/paid` opens its dialog.
        s.selected = Some(7);
        press(&mut s, KeyCode::Char('/'));
        typed(&mut s, "pa");
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::None);
        assert_eq!(s.dialog.as_ref().unwrap().title, "Record payment");
        s.dialog = None;
        // Unknown names are refused in the activity line.
        press(&mut s, KeyCode::Char('/'));
        typed(&mut s, "zzz");
        assert!(s.menu_items().is_empty());
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::None);
        let r = s.result.take().unwrap();
        assert_eq!(r.kind, crate::dock::ResultKind::Refused);
        assert!(r.text.starts_with("unknown command /zzz"), "{}", r.text);
        // Backspace over the slash leaves the box; Esc drops the text.
        press(&mut s, KeyCode::Char('/'));
        press(&mut s, KeyCode::Backspace);
        assert_eq!(s.focus, Focus::List);
        press(&mut s, KeyCode::Char('/'));
        press(&mut s, KeyCode::Char('q'));
        assert_eq!(press(&mut s, KeyCode::Esc), Outcome::None);
        assert_eq!((s.focus, s.command.as_str()), (Focus::List, ""));
        press(&mut s, KeyCode::Char('/'));
        typed(&mut s, "quit");
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::Quit);
        // A command that does not apply says why; in Money the target is
        // the outstanding row, o7, which `/start` would revise.
        press(&mut s, KeyCode::Char('/'));
        typed(&mut s, "cancel");
        press(&mut s, KeyCode::Enter);
        let r = s.result.take().unwrap();
        assert_eq!(r.kind, crate::dock::ResultKind::Warning);
        assert_eq!(r.text, "/cancel needs a queued or in-progress order");
        assert_eq!(s.dialog, None);
    }

    #[test]
    fn the_menu_moves_completes_and_resets_as_text_changes() {
        let mut s = with_orders();
        s.selected = Some(7);
        press(&mut s, KeyCode::Char('/'));
        typed(&mut s, "p");
        let names =
            |s: &UiState| -> Vec<&str> { s.menu_items().iter().map(|i| i.cmd.name).collect() };
        assert_eq!(names(&s)[..3], ["paid", "price", "promote"]);
        press(&mut s, KeyCode::Down);
        press(&mut s, KeyCode::Down);
        assert_eq!(s.menu_row, 2);
        press(&mut s, KeyCode::Up);
        assert_eq!(s.menu_row, 1);
        // Tab completes the highlighted name.
        press(&mut s, KeyCode::Tab);
        assert_eq!(s.command, "/price");
        assert_eq!(s.menu_row, 0, "a new text starts at the top");
        assert_eq!(names(&s)[0], "price");
        // Down stops at the last match; typing starts at the top again.
        for _ in 0..40 {
            press(&mut s, KeyCode::Down);
        }
        assert_eq!(s.menu_row, s.menu_items().len() - 1);
        press(&mut s, KeyCode::Backspace);
        assert_eq!(s.menu_row, 0);
        // Enter runs the highlighted one, not only an exact name.
        assert_eq!(s.command, "/pric");
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::None);
        match &s.form {
            Some(f) => assert_eq!(f.title, "Change the price \u{b7} o7"),
            None => panic!("the price form, got {:?}", s.dialog),
        }
    }

    #[test]
    fn pastes_go_to_the_focused_input() {
        let mut s = with_orders();
        s.handle_paste("o7");
        assert_eq!(s.filter(), "", "the list takes no paste");
        press(&mut s, KeyCode::Char('f'));
        s.handle_paste("o\n7");
        assert_eq!(s.filter(), "o 7");
        press(&mut s, KeyCode::Esc);
        press(&mut s, KeyCode::Char('/'));
        s.handle_paste("paid");
        assert_eq!(s.command, "/paid");
    }

    #[test]
    fn enter_opens_detail_of_an_order_and_of_a_quote_draft() {
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let mut s = UiState::default();
        assert_eq!(s.handle_key(enter), Outcome::None);
        assert!(!s.detail_open, "nothing to open");
        let mut s = with_orders();
        s.selected = Some(6);
        s.handle_key(enter);
        assert!(s.detail_open);
        assert_eq!(s.subject().order().map(|r| r.order.id), Some(6));
        // Esc goes back to the list with the same row selected.
        press(&mut s, KeyCode::Esc);
        assert!(!s.detail_open);
        assert_eq!(s.selected_order().map(|r| r.order.id), Some(6));
        press(&mut s, KeyCode::Char('3'));
        s.handle_key(enter);
        assert!(s.detail_open);
        // A quote draft's Detail shows its NOTES.md; `P` still promotes.
        let mut s = with_drafts();
        s.selected_draft = Some(21);
        s.handle_key(enter);
        assert!(s.detail_open);
        assert_eq!(s.subject().draft().map(|d| d.id), Some(21));
        assert_eq!(s.result, None);
        press(&mut s, KeyCode::Char('P'));
        assert_eq!(s.form.as_ref().map(|f| f.get("slug")), Some("dr-a".into()));
    }

    // Detail's packages, artifacts and links take the focus; Enter opens
    // the item's dialog or copies the link.
    #[test]
    fn detail_arrows_move_over_items_and_enter_acts_on_them() {
        use crate::data::tests::package;
        use gig_core::models::{Channel, PackageKind};
        let mut s = with_orders();
        let r = s.data.orders.iter_mut().find(|r| r.order.id == 5).unwrap();
        let mut sent = package(
            PackageKind::Preview,
            "o5-preview",
            Some("2026-09-12T00:00:00Z"),
        );
        sent.channel = Some(Channel::Oss);
        sent.short_url = Some("https://go.test/abc".into());
        let mut checked = package(PackageKind::Full, "o5-v1", None);
        checked.created_at = "2026-09-20T00:00:00Z".into();
        r.packages = vec![sent, checked];
        s.selected = Some(5);
        press(&mut s, KeyCode::Enter);
        let items = s.detail_items();
        assert_eq!(
            items,
            [
                detail::Item::Package("o5-v1".into()),
                detail::Item::Package("o5-preview".into()),
                detail::Item::Link("https://go.test/abc".into()),
            ],
            "newest package first, its link after it"
        );
        // The checked package offers Upload and Mark sent.
        press(&mut s, KeyCode::Enter);
        let d = s.dialog.take().expect("the package dialog");
        assert_eq!(d.title, "Client package");
        let labels: Vec<&str> = d.choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Upload", "Mark sent by hand", "No"]);
        // While an upload runs, Upload is left out and the dialog says why.
        uploading(&mut s);
        press(&mut s, KeyCode::Enter);
        let d = s.dialog.take().unwrap();
        let labels: Vec<&str> = d.choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Mark sent by hand", "No"]);
        assert!(d
            .facts
            .iter()
            .any(|f| f.text().contains("one upload at a time")));
        s.upload = None;
        // A sent package offers its link; the link itself copies at once.
        press(&mut s, KeyCode::Down);
        assert_eq!(s.detail.focus, 1);
        press(&mut s, KeyCode::Enter);
        let d = s.dialog.as_ref().unwrap();
        assert_eq!(d.choices[0].label, "Copy link");
        assert_eq!(
            press(&mut s, KeyCode::Char('1')),
            Outcome::Act(Effect::Copy("https://go.test/abc".into()))
        );
        press(&mut s, KeyCode::Down);
        press(&mut s, KeyCode::Down);
        assert_eq!(s.detail.focus, 2, "clamped at the last item");
        assert_eq!(
            press(&mut s, KeyCode::Enter),
            Outcome::Act(Effect::Copy("https://go.test/abc".into()))
        );
        assert_eq!(s.dialog, None);
        // The order's single keys still work in Detail.
        press(&mut s, KeyCode::Char('n'));
        assert_eq!(
            s.form.as_ref().map(|f| f.title.as_str()),
            Some("Add a note \u{b7} o5")
        );
        // A package chosen for an upload is refused while one runs.
        s.form = None;
        s.detail.focus = 0;
        press(&mut s, KeyCode::Enter);
        uploading(&mut s);
        assert_eq!(press(&mut s, KeyCode::Char('1')), Outcome::None);
        let r = s.result.take().unwrap();
        assert_eq!(r.text, "one upload at a time: o7-v1 has not finished");
        // Esc leaves Detail, the order still selected.
        press(&mut s, KeyCode::Esc);
        assert!(!s.detail_open);
        assert_eq!(s.selected, Some(5));
    }

    // Draft 21 is older than 22, so it sorts first.
    fn with_drafts() -> UiState {
        use crate::data::tests::draft;
        let mut s = with_orders();
        s.data.drafts = vec![
            draft(22, "dr-b", "2026-09-20T00:00:00Z"),
            draft(21, "dr-a", "2026-09-10T00:00:00Z"),
        ];
        s
    }

    #[test]
    fn the_selection_moves_through_orders_into_drafts() {
        let mut s = with_drafts();
        let keys: Vec<EntryKey> = s.entries().iter().map(Entry::key).collect();
        assert_eq!(keys.len(), 10);
        assert_eq!(keys[8..], [EntryKey::Draft(21), EntryKey::Draft(22)]);
        s.selected = Some(2); // the last order
        press(&mut s, KeyCode::Down);
        assert_eq!(s.selected_draft().map(|d| d.id), Some(21));
        assert_eq!(s.selected_order(), None);
        // Order keys say they need an order; `P` promotes the draft.
        assert_eq!(press(&mut s, KeyCode::Char('p')), Outcome::None);
        assert_eq!(s.result.take().unwrap().text, "/paid needs an order");
        assert_eq!(press(&mut s, KeyCode::Char('P')), Outcome::None);
        match &s.form {
            Some(f) => assert_eq!(f.get("slug"), "dr-a"),
            None => panic!("new order form expected, got {:?}", s.dialog),
        }
        s.form = None;
        press(&mut s, KeyCode::Down);
        press(&mut s, KeyCode::Down);
        assert_eq!(
            s.selected_draft().map(|d| d.id),
            Some(22),
            "clamped at the end"
        );
        press(&mut s, KeyCode::Up);
        press(&mut s, KeyCode::Up);
        assert_eq!((s.selected, s.selected_draft), (Some(2), None));
        assert_eq!(s.selected_order().map(|r| r.order.id), Some(2));
        // `P` on an order says it needs a draft; `D` opens the new draft
        // form anywhere.
        press(&mut s, KeyCode::Char('P'));
        assert_eq!(
            s.result.take().unwrap().text,
            "/promote needs a quote draft"
        );
        assert_eq!(s.form, None);
        assert_eq!(press(&mut s, KeyCode::Char('D')), Outcome::None);
        match &s.form {
            Some(f) => assert_eq!(f.title, "New quote draft"),
            None => panic!("new draft form expected, got {:?}", s.dialog),
        }
        // The filter narrows drafts by slug and title too.
        s.form = None;
        s.filters[0] = "dr-b".into();
        let keys: Vec<EntryKey> = s.entries().iter().map(Entry::key).collect();
        assert_eq!(keys, [EntryKey::Draft(22)]);
        assert_eq!(crate::views::filter_count(&s), "1 of 10");
    }

    fn with_orders() -> UiState {
        use crate::data::tests::sample_snapshot;
        UiState {
            data: sample_snapshot("2026-09-29"),
            ..UiState::default()
        }
    }

    #[test]
    fn clearing_a_filter_keeps_the_row_it_showed() {
        for esc_in_box in [true, false] {
            let mut s = with_orders();
            s.selected = Some(6);
            press(&mut s, KeyCode::Char('f'));
            typed(&mut s, "o5");
            assert_eq!(s.selected_order().unwrap().order.id, 5);
            if !esc_in_box {
                press(&mut s, KeyCode::Enter);
            }
            press(&mut s, KeyCode::Esc);
            assert_eq!(s.filter(), "");
            assert_eq!(s.selected_order().unwrap().order.id, 5, "{esc_in_box}");
        }
    }

    #[test]
    fn each_view_keeps_its_own_selection() {
        let mut s = with_orders();
        s.selected = Some(5);
        press(&mut s, KeyCode::Char('3'));
        press(&mut s, KeyCode::Down);
        let in_history = s.selected_order().unwrap().order.id;
        press(&mut s, KeyCode::Char('1'));
        assert_eq!(s.selected_order().unwrap().order.id, 5);
        press(&mut s, KeyCode::Char('3'));
        assert_eq!(s.selected_order().unwrap().order.id, in_history);
    }

    #[test]
    fn filter_narrows_the_list_actions_use() {
        let mut s = with_orders();
        let all = s.order_list().len();
        assert!(all > 2);
        s.filters[0] = "O7".into();
        let ids: Vec<i64> = s.order_list().iter().map(|r| r.order.id).collect();
        assert_eq!(ids, vec![7]);
        // A selection hidden by the filter falls back to the first visible row.
        s.selected = Some(6);
        assert_eq!(s.selected_order().unwrap().order.id, 7);
        press(&mut s, KeyCode::Down);
        assert_eq!(s.selected, Some(7));
        // The filter is per view: History is unfiltered.
        s.view = View::History;
        assert_eq!(s.order_list().len(), s.data.orders.len());
    }

    #[test]
    fn chords_are_not_action_keys() {
        let mut s = with_orders();
        for c in ['s', 'n', 'u', 'a'] {
            let chord = KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
            assert!(matches!(s.handle_key(chord), Outcome::Unhandled(_)));
            let alt = KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
            assert!(matches!(s.handle_key(alt), Outcome::Unhandled(_)));
        }
        assert_eq!(s.form, None);
        // `a` toggled archived orders in; History holds them now.
        assert!(matches!(
            press(&mut s, KeyCode::Char('a')),
            Outcome::Unhandled(_)
        ));
        // Shift stays allowed: `N` opens the new order form.
        let shift_n = KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT);
        assert_eq!(s.handle_key(shift_n), Outcome::None);
        assert!(s.form.is_some());
    }

    #[test]
    fn preselect_shows_closed_orders_in_history() {
        let mut s = with_drafts();
        s.selected_draft = Some(21);
        s.preselect(5);
        assert_eq!(s.view, View::Orders);
        assert_eq!(s.selected_order().unwrap().order.id, 5);
        s.preselect(8); // archived
        assert_eq!(s.view, View::History);
        assert_eq!(s.selected_order().unwrap().order.id, 8);
        s.preselect(999);
        assert_eq!((s.view, s.selected), (View::History, Some(8)));
    }

    #[test]
    fn selection_moves_to_a_neighbour_when_its_order_leaves() {
        let mut s = with_orders();
        let ids: Vec<i64> = s.order_list().iter().map(|r| r.order.id).collect();
        assert!(ids.len() >= 3);
        s.selected = Some(ids[1]);
        let mut data = s.data.clone();
        data.orders.retain(|r| r.order.id != ids[1]);
        s.replace_data(data);
        assert_eq!(s.selected, Some(ids[2]), "the next row, not the first");
        // The last row falls back to the one above it.
        let last = *s
            .order_list()
            .iter()
            .map(|r| r.order.id)
            .collect::<Vec<_>>()
            .last()
            .unwrap();
        s.selected = Some(last);
        let before: Vec<i64> = s.order_list().iter().map(|r| r.order.id).collect();
        let mut data = s.data.clone();
        data.orders.retain(|r| r.order.id != last);
        s.replace_data(data);
        assert_eq!(s.selected, Some(before[before.len() - 2]));
        let ctrl_l = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(s.handle_key(ctrl_l), Outcome::Redraw);
        // An order that leaves the list while its Detail is open (cancelled
        // from Detail) closes it on the neighbour.
        s.selected = Some(ids[0]);
        s.open_detail();
        let mut data = s.data.clone();
        data.orders.retain(|r| r.order.id != ids[0]);
        s.replace_data(data);
        assert!(!s.detail_open);
        assert_eq!(s.selected, Some(ids[2]));
        // A promoted draft leaves the list: its neighbour takes over.
        let mut s = with_drafts();
        s.selected_draft = Some(21);
        let mut data = s.data.clone();
        data.drafts.retain(|d| d.id != 21);
        s.replace_data(data);
        assert_eq!(s.selected_draft().map(|d| d.id), Some(22));
    }

    #[test]
    fn t_opens_the_picker_and_money_enter_goes_to_the_order() {
        let mut s = with_orders();
        assert_eq!(press(&mut s, KeyCode::Char('T')), Outcome::OpenPicker(None));
        assert_eq!(press(&mut s, KeyCode::Char(',')), Outcome::OpenSettings);
        s.data.drafts = with_drafts().data.drafts;
        s.selected_draft = Some(21);
        press(&mut s, KeyCode::Char('2'));
        // Owed: o7 (59 days), o6 (1 day), o10 (unknown).
        assert_eq!(s.selected_money(), Some(7));
        press(&mut s, KeyCode::Down);
        assert_eq!(s.selected_money(), Some(6));
        // Enter goes to the order where it lives, selected there.
        press(&mut s, KeyCode::Enter);
        assert!(!s.detail_open);
        assert_eq!(s.view, View::Orders);
        assert_eq!(
            s.selected_entry().map(|e| e.key()),
            Some(EntryKey::Order(6))
        );
    }

    #[test]
    fn arrows_pick_a_month_and_its_rows_come_before_the_owed_ones() {
        let mut s = with_orders();
        // o3 paid in September (the current month), o4 in August.
        let orders: Vec<_> = s.data.orders.iter().map(|r| r.order.clone()).collect();
        s.data.money = crate::data::money::Money::compute(
            &orders,
            "2026-09-29",
            &gig_core::clock::Zone::utc(),
            "CNY",
        );
        press(&mut s, KeyCode::Char('2'));
        assert_eq!(s.money_month, None);
        press(&mut s, KeyCode::Right);
        assert_eq!(
            s.money_month.as_deref(),
            Some("2026-09"),
            "the current month"
        );
        press(&mut s, KeyCode::Left);
        assert_eq!(s.money_month.as_deref(), Some("2026-08"));
        assert_eq!(s.month_ids(), [4]);
        assert_eq!(s.money_ids(), [4, 7, 6, 10]);
        press(&mut s, KeyCode::Up);
        assert_eq!(s.selected_money(), Some(4));
        assert_eq!(s.subject().order().map(|r| r.order.id), Some(4));
        // Enter on a paid row goes to Orders, where o4 waits for its
        // archive; an archived one would go to History.
        press(&mut s, KeyCode::Enter);
        assert_eq!((s.view, s.selected), (View::Orders, Some(4)));
        press(&mut s, KeyCode::Char('2'));
        for _ in 0..20 {
            press(&mut s, KeyCode::Left);
        }
        assert_eq!(s.money_month.as_deref(), Some("2025-10"), "the oldest bar");
        press(&mut s, KeyCode::Esc);
        assert_eq!(s.money_month, None);
    }

    // Another month would take the Detail order out of money_ids and
    // Detail would go on showing another order.
    #[test]
    fn left_and_right_in_a_detail_opened_from_money_keep_its_order() {
        let mut s = with_orders();
        let orders: Vec<_> = s.data.orders.iter().map(|r| r.order.clone()).collect();
        s.data.money = crate::data::money::Money::compute(
            &orders,
            "2026-09-29",
            &gig_core::clock::Zone::utc(),
            "CNY",
        );
        press(&mut s, KeyCode::Char('2'));
        press(&mut s, KeyCode::Right);
        press(&mut s, KeyCode::Left);
        press(&mut s, KeyCode::Up);
        assert_eq!(s.selected_money(), Some(4));
        s.open_detail();
        for code in [KeyCode::Left, KeyCode::Right, KeyCode::Right, KeyCode::Left] {
            press(&mut s, code);
            assert!(s.detail_open);
            assert_eq!(s.money_month.as_deref(), Some("2026-08"), "{code:?}");
            assert_eq!(s.subject().order().map(|r| r.order.id), Some(4), "{code:?}");
        }
    }

    #[test]
    fn keys_that_are_no_command_pass_through_and_commands_without_a_target_say_so() {
        let mut s = UiState::default();
        assert!(matches!(
            press(&mut s, KeyCode::Char('z')),
            Outcome::Unhandled(_)
        ));
        assert!(matches!(
            press(&mut s, KeyCode::F(2)),
            Outcome::Unhandled(_)
        ));
        assert_eq!(press(&mut s, KeyCode::Char('s')), Outcome::None);
        assert_eq!(s.result.take().unwrap().text, "/start needs an order");
    }

    #[test]
    fn the_target_follows_the_view() {
        let mut s = with_drafts();
        s.selected = Some(5);
        assert_eq!(s.subject().order().map(|r| r.order.id), Some(5));
        s.selected_draft = Some(21);
        assert_eq!(s.subject().draft().map(|d| d.id), Some(21));
        // History: its own row, archived ones included.
        press(&mut s, KeyCode::Char('3'));
        s.selected = Some(8);
        assert_eq!(s.subject().order().map(|r| r.order.id), Some(8));
        // Money: the outstanding row, whatever is selected elsewhere.
        press(&mut s, KeyCode::Char('2'));
        assert_eq!(s.subject().order().map(|r| r.order.id), Some(7));
        // Detail: the order it shows; Settings: nothing.
        s.open_detail();
        assert_eq!(s.subject().order().map(|r| r.order.id), Some(7));
        s.settings = Some(crate::settings::Settings::new(
            Ok(Config::default()),
            &Config::default(),
            std::path::Path::new("/x/config.toml"),
            None,
        ));
        assert!(matches!(s.subject(), Subject::None));
    }

    #[test]
    fn a_dialog_takes_every_key_until_it_is_answered() {
        let mut s = with_orders();
        s.selected = Some(7);
        press(&mut s, KeyCode::Char('p'));
        assert!(s.dialog.is_some());
        // Quit, the slash, other commands and digits past the last option
        // are not keys of a dialog.
        for c in ['q', '/', 'x', '4', '0'] {
            assert_eq!(press(&mut s, KeyCode::Char(c)), Outcome::None, "{c}");
        }
        assert_eq!((s.view, s.focus), (View::Orders, Focus::List));
        assert!(s.dialog.is_some());
        // 2 opens the paid form; 3 or Esc closes.
        press(&mut s, KeyCode::Char('2'));
        assert_eq!(s.dialog, None);
        assert!(s.form.is_some());
        s.form = None;
        press(&mut s, KeyCode::Char('p'));
        assert_eq!(press(&mut s, KeyCode::Esc), Outcome::None);
        assert_eq!((&s.dialog, &s.form), (&None, &None));
        // Ctrl+C still quits.
        press(&mut s, KeyCode::Char('p'));
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(s.handle_key(ctrl_c), Outcome::Quit);
    }

    fn uploading(s: &mut UiState) {
        let job = UploadJob::new(
            upload::UploadKind::Package {
                slug: "o7".into(),
                package_id: "o7-v1".into(),
            },
            "s3:r2",
        );
        s.upload = Some(upload::Running::new(job, Instant::now()));
    }

    fn options(s: &UiState) -> Vec<String> {
        let d = s.dialog.as_ref().expect("a dialog");
        d.choices.iter().map(|c| c.label.clone()).collect()
    }

    #[test]
    fn quitting_during_an_upload_asks_first() {
        let mut s = with_orders();
        assert_eq!(press(&mut s, KeyCode::Char('q')), Outcome::Quit);
        uploading(&mut s);
        assert_eq!(press(&mut s, KeyCode::Char('q')), Outcome::None);
        let d = s.dialog.clone().expect("the quit dialog");
        assert_eq!(d.title, "Quit during an upload");
        assert_eq!(d.target, Some(("o7".into(), "Order 7".into())));
        assert_eq!(
            options(&s),
            ["Wait for the upload", "Quit anyway (the upload stops)"]
        );
        assert_eq!(d.chosen, 0, "starts on Wait");
        // Esc waits: the dashboard runs on with the upload.
        assert_eq!(press(&mut s, KeyCode::Esc), Outcome::None);
        assert_eq!(s.dialog, None);
        assert!(s.upload.is_some());
        // Ctrl+C asks too; again, it keeps the dialog it opened.
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(s.handle_key(ctrl_c), Outcome::None);
        assert!(s.dialog.as_ref().is_some_and(Dialog::quits));
        assert_eq!(s.handle_key(ctrl_c), Outcome::None);
        assert_eq!(press(&mut s, KeyCode::Char('1')), Outcome::None);
        assert_eq!(s.dialog, None);
        // So does /quit from the menu; 2 quits anyway.
        press(&mut s, KeyCode::Char('/'));
        typed(&mut s, "quit");
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::None);
        assert!(s.dialog.as_ref().is_some_and(Dialog::quits));
        assert_eq!(press(&mut s, KeyCode::Char('2')), Outcome::QuitAnyway);
    }

    #[test]
    fn a_form_open_at_the_quit_comes_back_with_wait_or_when_the_upload_ends() {
        let mut s = with_orders();
        s.selected = Some(7);
        uploading(&mut s);
        press(&mut s, KeyCode::Char('n'));
        typed(&mut s, "half a note");
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(s.handle_key(ctrl_c), Outcome::None);
        assert_eq!(s.form, None, "the dialog holds it");
        press(&mut s, KeyCode::Char('1'));
        assert_eq!(
            s.form.as_ref().map(|f| f.get("text")),
            Some("half a note".into())
        );
        // The upload ends while the dialog asks: it answers Wait itself.
        s.handle_key(ctrl_c);
        assert!(s.dialog.is_some());
        s.end_upload();
        assert_eq!((&s.dialog, &s.upload), (&None, &None));
        assert_eq!(
            s.form.as_ref().map(|f| f.get("text")),
            Some("half a note".into())
        );
        // Another dialog stays open when an upload ends. The uploading
        // order itself refuses /paid until then.
        uploading(&mut s);
        s.form = None;
        press(&mut s, KeyCode::Char('p'));
        assert_eq!(s.dialog, None);
        assert_eq!(
            s.result.take().map(|r| r.text).as_deref(),
            Some("o7-v1 is uploading; wait for it to finish")
        );
        s.selected = Some(6);
        press(&mut s, KeyCode::Char('p'));
        s.end_upload();
        assert_eq!(
            s.dialog.as_ref().map(|d| d.title.as_str()),
            Some("Record payment")
        );
    }

    #[test]
    fn a_second_upload_is_refused_before_its_form() {
        let mut s = with_orders();
        s.selected = Some(5);
        uploading(&mut s);
        assert_eq!(press(&mut s, KeyCode::Char('U')), Outcome::None);
        assert_eq!(s.form, None);
        let r = s.result.take().expect("a refusal");
        assert_eq!(r.kind, crate::dock::ResultKind::Refused);
        assert_eq!(r.text, "one upload at a time: o7-v1 has not finished");
        // Without one running, the path form opens.
        s.upload = None;
        press(&mut s, KeyCode::Char('U'));
        assert!(s.form.is_some());
    }

    #[test]
    fn a_docked_form_takes_every_key_until_it_is_closed() {
        let mut s = with_orders();
        s.selected = Some(7);
        press(&mut s, KeyCode::Char('n'));
        let form = |s: &UiState| s.form.clone().expect("the note form");
        assert_eq!(form(&s).title, "Add a note \u{b7} o7");
        // Command keys, digits and the slash are text in the field.
        typed(&mut s, "q1/ p");
        assert_eq!((s.view, s.focus), (View::Orders, Focus::List));
        assert_eq!(form(&s).get("text"), "q1/ p");
        // Enter breaks the line in a multi-line field; a paste keeps its
        // line breaks there.
        press(&mut s, KeyCode::Enter);
        s.handle_paste("second\nthird");
        assert_eq!(form(&s).get("text"), "q1/ p\nsecond\nthird");
        // Ctrl+E asks the app for $EDITOR on that field.
        let ctrl_e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(s.handle_key(ctrl_e), Outcome::Act(Effect::EditField(0)));
        crate::actions::set_edited_field(&mut s, 0, "edited");
        assert_eq!(form(&s).get("text"), "edited");
        // Ctrl+S submits the note through gig-core's call.
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(
            s.handle_key(ctrl_s),
            Outcome::Act(Effect::Call(Action::Note {
                slug: "o7".into(),
                text: "edited".into(),
            }))
        );
        assert_eq!(s.form, None);
        assert!(s.last_form.is_some(), "kept until the call succeeds");
        // A changed form asks before Esc drops it; Ctrl+C still quits.
        press(&mut s, KeyCode::Char('n'));
        typed(&mut s, "x");
        press(&mut s, KeyCode::Esc);
        assert_eq!(s.dialog.as_ref().unwrap().title, "Discard changes");
        assert_eq!(s.form, None, "the dialog holds the form");
        press(&mut s, KeyCode::Char('2'));
        assert_eq!(form(&s).get("text"), "x");
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(s.handle_key(ctrl_c), Outcome::Quit);
    }
}
